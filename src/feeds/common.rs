//! Shared helpers for the Bing/Yahoo/DuckDuckGo feed engines.

use crate::rsnews::util::dates::{self, DateTime};
use crate::rsnews::util::text::{strip_tags, take_chars};
use crate::rsnews::util::url::{self, UrlExt as _};

pub(crate) fn build_url(base: &str, params: &[(&str, &str)]) -> String {
    let query: Vec<(String, String)> =
        params.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    format!("{}?{}", base, url::encode_query(&query))
}

/// Hub check without network resolution (pure parse helpers).
pub(crate) fn finalize_pure(url: &str) -> Option<String> {
    if url.is_empty() || url::is_hub(url) {
        None
    } else {
        Some(url.to_string())
    }
}

pub(crate) fn source_fallback(real_url: &str) -> String {
    if let Some(name) = url::aggregator_domain_name(real_url) {
        return name.to_string();
    }
    url::parse(real_url).map(|u| u.bare_domain()).unwrap_or_default()
}

pub(crate) fn strip_html_truncate(text: &str, max_chars: usize) -> String {
    take_chars(strip_tags(text).trim(), max_chars)
}

/// "2 hours ago" / "3h ago" style labels -> ISO offset string; otherwise
/// the original string (or the parsed absolute date when one is present).
pub(crate) fn relative_date_iso(value: &str, now_unix: i64) -> String {
    let value = value.trim();
    if value.is_empty() {
        return String::new();
    }
    if let Some(dt) = dates::parse_relative(value, now_unix) {
        return dt.to_iso_offset();
    }
    // Loose scan: <number><optional space><unit word>
    let lower = value.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let n: i64 = lower[start..i].parse().unwrap_or(0);
            let mut j = i;
            while j < bytes.len() && bytes[j] == b' ' {
                j += 1;
            }
            let unit_start = j;
            while j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                j += 1;
            }
            let unit = &lower[unit_start..j];
            let secs: Option<i64> = match unit {
                u if u.starts_with("minute") || u == "min" || u == "m" && n > 0 => Some(60),
                u if u.starts_with("hour") || u == "h" || u == "hr" => Some(3600),
                u if u.starts_with("day") || u == "d" => Some(86_400),
                u if u.starts_with("week") || u == "w" => Some(7 * 86_400),
                u if u.starts_with("month") || u == "mo" => Some(30 * 86_400),
                u if u.starts_with("year") || u == "y" => Some(365 * 86_400),
                _ => None,
            };
            if let Some(per_unit) = secs {
                return DateTime::from_unix(now_unix - n * per_unit).to_iso_offset();
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    match dates::parse_datetime(value) {
        Some(dt) => dt.to_iso_offset(),
        None => value.to_string(),
    }
}

pub(crate) fn env_skip(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v == "1")
}

pub(crate) fn region_name(location: Option<&str>) -> (String, String) {
    // -> (country_lower, lang_lower); None/wt-wt -> us/en (Bing semantics)
    match location {
        None => ("us".into(), "en".into()),
        Some(loc) if loc == "wt-wt" => ("us".into(), "en".into()),
        Some(loc) => {
            if let Some((country, lang)) = loc.split_once('-') {
                (country.to_ascii_lowercase(), lang.to_ascii_lowercase())
            } else {
                (loc.to_ascii_lowercase(), "en".into())
            }
        }
    }
}

pub(crate) const REGION_NAMES: &[(&str, &str)] = &[
    ("in", "India"),
    ("us", "US"),
    ("gb", "UK"),
    ("uk", "UK"),
    ("au", "Australia"),
    ("ca", "Canada"),
    ("nz", "New Zealand"),
    ("pk", "Pakistan"),
    ("bd", "Bangladesh"),
    ("lk", "Sri Lanka"),
];

pub(crate) fn region_prefix(location: Option<&str>) -> Option<String> {
    let loc = location?.trim();
    if loc.is_empty() || loc == "wt-wt" {
        return None;
    }
    let key = loc.to_ascii_lowercase().split('-').next().unwrap_or("").to_string();
    Some(
        REGION_NAMES
            .iter()
            .find(|(code, _)| *code == key)
            .map(|(_, name)| name.to_string())
            .unwrap_or_else(|| key.to_ascii_uppercase()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_dates() {
        let now = 1_700_000_100;
        assert_eq!(relative_date_iso("2 hours ago", now), DateTime::from_unix(now - 7200).to_iso_offset());
        assert_eq!(relative_date_iso("3d ago", now), DateTime::from_unix(now - 3 * 86_400).to_iso_offset());
        assert_eq!(relative_date_iso("sometime", now), "sometime");
    }
}
