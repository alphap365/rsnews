//! Typed request configuration, mirroring `config.py` in the Python package.
//!
//! `api` entry points take these configs instead of long parameter lists.
//! Validation mirrors Python `__post_init__` semantics: invalid choices,
//! `max_results < 1`, unsupported `search_in` fields, empty search queries,
//! inverted date ranges and `refresh_interval < 5` are `Error::Config`.

use crate::rsnews::error::{Error, Result};

pub const VALID_TIME_LIMITS: &[&str] = &["d", "w", "m"];
pub const VALID_SORT_FETCH: &[&str] = &["date", "relevance", "popularity"];
pub const VALID_SORT_SEARCH: &[&str] = &["date", "relevance"];
pub const VALID_QUERY_MODES: &[&str] = &["any", "all", "exact_phrase"];
pub const VALID_CATEGORIES: &[&str] = &[
    "general",
    "business",
    "tech",
    "sports",
    "health",
    "science",
    "entertainment",
];
pub const VALID_SEARCH_IN: &[&str] = &["title", "description", "body"];

fn validate_choice(value: &str, valid: &[&str], field: &str) -> Result<()> {
    if valid.contains(&value) {
        Ok(())
    } else {
        Err(Error::config(format!(
            "{field}={value:?} is invalid; must be one of {valid:?}"
        )))
    }
}

/// Accept `YYYY-MM-DD` or an ISO-8601 datetime string, return `YYYY-MM-DD`.
pub fn normalize_date(value: Option<&str>, field: &str) -> Result<Option<String>> {
    let Some(value) = value else { return Ok(None) };
    let v = value.trim();
    if v.is_empty() {
        return Ok(None);
    }
    let v = v.strip_suffix(['Z', 'z']).unwrap_or(v);
    match crate::rsnews::util::dates::parse_iso(v) {
        // Local date as written (offset preserved by parse_iso).
        Some(dt) => Ok(Some(dt.to_iso_offset()[..10].to_string())),
        None => Err(Error::config(format!(
            "{field}={value:?} is not a valid date; use 'YYYY-MM-DD' or an ISO-8601 datetime string"
        ))),
    }
}

/// Fields shared by both fetch() and search().
#[derive(Clone, Debug, PartialEq)]
pub struct DiscoveryConfig {
    pub time_limit: String,
    pub max_results: usize,
    pub language: Option<String>,
    pub whitelist: Option<Vec<String>>,
    pub blacklist: Option<Vec<String>>,
    pub full_content: bool,
    pub search_in: Vec<String>,
}

impl Default for DiscoveryConfig {
    fn default() -> Self {
        DiscoveryConfig {
            time_limit: "d".to_string(),
            max_results: 20,
            language: None,
            whitelist: None,
            blacklist: None,
            full_content: false,
            search_in: vec!["title".to_string(), "description".to_string()],
        }
    }
}

impl DiscoveryConfig {
    pub fn validate(self) -> Result<Self> {
        validate_choice(&self.time_limit, VALID_TIME_LIMITS, "time_limit")?;
        if self.max_results < 1 {
            return Err(Error::config("max_results must be >= 1"));
        }
        let bad: Vec<&String> = self
            .search_in
            .iter()
            .filter(|f| !VALID_SEARCH_IN.contains(&f.as_str()))
            .collect();
        if !bad.is_empty() {
            return Err(Error::config(format!(
                "search_in contains unsupported field(s): {bad:?}"
            )));
        }
        Ok(self)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FetchConfig {
    pub discovery: DiscoveryConfig,
    pub category: String,
    pub location: Option<String>,
    pub sort_by: String,
    pub refresh_interval: Option<u64>,
}

impl Default for FetchConfig {
    fn default() -> Self {
        FetchConfig {
            discovery: DiscoveryConfig::default(),
            category: "general".to_string(),
            location: None,
            sort_by: "date".to_string(),
            refresh_interval: None,
        }
    }
}

impl FetchConfig {
    pub fn validate(self) -> Result<Self> {
        let discovery = self.discovery.clone().validate()?;
        validate_choice(&self.category, VALID_CATEGORIES, "category")?;
        validate_choice(&self.sort_by, VALID_SORT_FETCH, "sort_by")?;
        if let Some(secs) = self.refresh_interval {
            if secs < 5 {
                return Err(Error::config(
                    "refresh_interval must be >= 5 seconds to avoid hammering the engine",
                ));
            }
        }
        Ok(FetchConfig { discovery, ..self })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SearchConfig {
    pub discovery: DiscoveryConfig,
    pub query: String,
    pub query_mode: String,
    pub exclude_terms: Option<Vec<String>>,
    pub sort_by: String,
    /// `YYYY-MM-DD` after validation (normalized from any ISO input).
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub refresh_interval: Option<u64>,
}

impl Default for SearchConfig {
    fn default() -> Self {
        SearchConfig {
            discovery: DiscoveryConfig::default(),
            query: String::new(),
            query_mode: "any".to_string(),
            exclude_terms: None,
            sort_by: "date".to_string(),
            start_date: None,
            end_date: None,
            refresh_interval: None,
        }
    }
}

impl SearchConfig {
    pub fn new(query: impl Into<String>) -> Self {
        SearchConfig { query: query.into(), ..Default::default() }
    }

    pub fn validate(mut self) -> Result<Self> {
        self.discovery = self.discovery.clone().validate()?;
        if self.query.trim().is_empty() {
            return Err(Error::config("query must be a non-empty string"));
        }
        validate_choice(&self.query_mode, VALID_QUERY_MODES, "query_mode")?;
        validate_choice(&self.sort_by, VALID_SORT_SEARCH, "sort_by")?;
        self.start_date = normalize_date(self.start_date.as_deref(), "start_date")?;
        self.end_date = normalize_date(self.end_date.as_deref(), "end_date")?;
        if let (Some(start), Some(end)) = (&self.start_date, &self.end_date) {
            if start > end {
                return Err(Error::config(format!(
                    "start_date ({start}) must not be after end_date ({end})"
                )));
            }
        }
        if let Some(secs) = self.refresh_interval {
            if secs < 5 {
                return Err(Error::config(
                    "refresh_interval must be >= 5 seconds to avoid hammering the engine",
                ));
            }
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid_fetch() {
        let cfg = FetchConfig::default().validate().unwrap();
        assert_eq!(cfg.category, "general");
        assert_eq!(cfg.discovery.max_results, 20);
    }

    #[test]
    fn rejects_bad_discovery_values() {
        let bad_time = DiscoveryConfig { time_limit: "y".into(), ..Default::default() };
        assert!(bad_time.validate().is_err());
        let bad_max = DiscoveryConfig { max_results: 0, ..Default::default() };
        assert!(bad_max.validate().is_err());
        let bad_field = DiscoveryConfig { search_in: vec!["url".into()], ..Default::default() };
        assert!(bad_field.validate().is_err());
    }

    #[test]
    fn search_requires_query_and_valid_choices() {
        assert!(SearchConfig::default().validate().is_err());
        let cfg = SearchConfig { query_mode: "sometimes".into(), ..SearchConfig::new("ai") };
        assert!(cfg.validate().is_err());
        assert!(SearchConfig::new("ai").validate().is_ok());
    }

    #[test]
    fn search_normalizes_and_orders_dates() {
        let cfg = SearchConfig {
            start_date: Some("2026-01-01T10:00:00Z".into()),
            end_date: Some("2026-01-31".into()),
            ..SearchConfig::new("ai")
        }
        .validate()
        .unwrap();
        assert_eq!(cfg.start_date.as_deref(), Some("2026-01-01"));
        assert_eq!(cfg.end_date.as_deref(), Some("2026-01-31"));

        let inverted = SearchConfig {
            start_date: Some("2026-02-01".into()),
            end_date: Some("2026-01-01".into()),
            ..SearchConfig::new("ai")
        };
        assert!(inverted.validate().is_err());
        assert!(normalize_date(Some("not-a-date"), "start_date").is_err());
        assert_eq!(normalize_date(Some("  "), "start_date").unwrap(), None);
    }

    #[test]
    fn refresh_interval_floor() {
        let cfg = FetchConfig { refresh_interval: Some(2), ..Default::default() };
        assert!(cfg.validate().is_err());
    }
}
