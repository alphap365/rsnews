//! Named watchlists / saved searches with "what's new since last run"
//! diffing. Definitions and seen-URL sets live in the `FeedCache` under the
//! `watchlists` and `watchlist_seen` namespaces, so they work with both
//! `RedbCache` (persistent) and `InMemoryCache` (tests/sessions).

use std::collections::HashSet;

use serde_json::{json, Value};

use crate::api;
use crate::config::{DiscoveryConfig, FetchConfig, SearchConfig};
use crate::error::{Error, Result};
use crate::http::{Client, Transport};
use crate::model::Article;
use crate::util::url::normalize as normalize_url;

use super::FeedCache;

pub const WATCHLIST_NS: &str = "watchlists";
pub const WATCHLIST_SEEN_NS: &str = "watchlist_seen";

const KNOWN_SOURCES: &[&str] = &["hackernews", "hn", "bluesky", "arxiv", "pubmed"];

/// A saved query that can be re-run and diffed against previously seen URLs.
#[derive(Clone, Debug, PartialEq)]
pub struct Watchlist {
    pub name: String,
    /// Keyword query (required unless `category` is set for a fetch watchlist).
    pub query: String,
    /// Optional additional keyless source (`hackernews`, `bluesky`, `arxiv`,
    /// `pubmed`). `None` means Google News search (or category fetch when
    /// `query` is empty and `category` is set).
    pub source: Option<String>,
    /// Category feed to use when `query` is empty and `source` is `None`.
    pub category: Option<String>,
    pub language: Option<String>,
    pub country: Option<String>,
    pub mode: String,
    pub limit: usize,
}

impl Watchlist {
    pub fn new(name: impl Into<String>, query: impl Into<String>) -> Self {
        Watchlist {
            name: name.into(),
            query: query.into(),
            source: None,
            category: None,
            language: None,
            country: None,
            mode: "any".into(),
            limit: 20,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(Error::config("watchlist name must be non-empty"));
        }
        if self.limit < 1 {
            return Err(Error::config("watchlist limit must be >= 1"));
        }
        if let Some(source) = &self.source {
            if !KNOWN_SOURCES.contains(&source.to_ascii_lowercase().as_str()) {
                return Err(Error::config(format!(
                    "watchlist source={source:?} is unsupported; use hackernews, bluesky, arxiv, or pubmed"
                )));
            }
            if self.query.trim().is_empty() {
                return Err(Error::config(
                    "watchlist with a `source` requires a non-empty query",
                ));
            }
        } else if self.query.trim().is_empty() && self.category.is_none() {
            return Err(Error::config(
                "watchlist requires a query or a category",
            ));
        }
        if !crate::config::VALID_QUERY_MODES.contains(&self.mode.as_str()) {
            return Err(Error::config(format!(
                "watchlist mode={:?} is invalid; must be one of {:?}",
                self.mode,
                crate::config::VALID_QUERY_MODES
            )));
        }
        Ok(())
    }

    pub fn to_value(&self) -> Value {
        json!({
            "name": self.name,
            "query": self.query,
            "source": self.source,
            "category": self.category,
            "language": self.language,
            "country": self.country,
            "mode": self.mode,
            "limit": self.limit,
        })
    }

    pub fn from_value(value: &Value) -> Option<Self> {
        let name = value.get("name")?.as_str()?.to_string();
        let query = value
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let opt_string = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        Some(Watchlist {
            name,
            query,
            source: opt_string("source"),
            category: opt_string("category"),
            language: opt_string("language"),
            country: opt_string("country"),
            mode: opt_string("mode").unwrap_or_else(|| "any".into()),
            limit: value
                .get("limit")
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(20),
        })
    }
}

/// Store (or overwrite) a watchlist by name.
pub fn save_watchlist(cache: &dyn FeedCache, watchlist: &Watchlist) -> Result<()> {
    watchlist.validate()?;
    cache.set(
        WATCHLIST_NS,
        watchlist.name.trim(),
        watchlist.to_value(),
        None,
    );
    Ok(())
}

/// Load a watchlist by name.
pub fn load_watchlist(cache: &dyn FeedCache, name: &str) -> Result<Option<Watchlist>> {
    Ok(cache
        .get(WATCHLIST_NS, name.trim())
        .and_then(|value| Watchlist::from_value(&value)))
}

/// List all saved watchlists, sorted by name.
pub fn list_watchlists(cache: &dyn FeedCache) -> Vec<Watchlist> {
    let mut lists: Vec<Watchlist> = cache
        .keys(WATCHLIST_NS)
        .into_iter()
        .filter_map(|key| cache.get(WATCHLIST_NS, &key))
        .filter_map(|value| Watchlist::from_value(&value))
        .collect();
    lists.sort_by(|a, b| a.name.cmp(&b.name));
    lists
}

/// Remove a watchlist and its seen-state.
pub fn delete_watchlist(cache: &dyn FeedCache, name: &str) -> Result<bool> {
    let name = name.trim();
    let existed = cache.delete(WATCHLIST_NS, name);
    cache.delete(WATCHLIST_SEEN_NS, name);
    Ok(existed)
}

fn seen_urls(cache: &dyn FeedCache, name: &str) -> HashSet<String> {
    cache
        .get(WATCHLIST_SEEN_NS, name)
        .and_then(|value| value.as_array().cloned())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn store_seen_urls(cache: &dyn FeedCache, name: &str, seen: &HashSet<String>) {
    let mut urls: Vec<String> = seen.iter().cloned().collect();
    urls.sort();
    cache.set(
        WATCHLIST_SEEN_NS,
        name,
        Value::Array(urls.into_iter().map(Value::String).collect()),
        None,
    );
}

fn fetch_for_watchlist<T: Transport + Sync>(
    client: &Client<T>,
    watchlist: &Watchlist,
) -> Result<Vec<Article>> {
    if let Some(source) = &watchlist.source {
        return api::search_source(client, source, &watchlist.query, watchlist.limit);
    }
    if watchlist.query.trim().is_empty() {
        let config = FetchConfig {
            discovery: DiscoveryConfig {
                max_results: watchlist.limit,
                language: watchlist.language.clone(),
                ..Default::default()
            },
            category: watchlist
                .category
                .clone()
                .unwrap_or_else(|| "general".into()),
            ..Default::default()
        };
        return api::fetch(client, &config);
    }
    let config = SearchConfig {
        discovery: DiscoveryConfig {
            max_results: watchlist.limit,
            language: watchlist.language.clone(),
            ..Default::default()
        },
        query: watchlist.query.clone(),
        query_mode: watchlist.mode.clone(),
        ..Default::default()
    };
    api::search(client, &config, watchlist.country.as_deref())
}

/// Run a watchlist and return only articles whose normalized URL has not been
/// seen on a previous run. Updates the stored seen-URL set. With
/// `include_all = true`, returns every result (still recording seen URLs).
pub fn run_watchlist<T: Transport + Sync>(
    client: &Client<T>,
    cache: &dyn FeedCache,
    name: &str,
    include_all: bool,
) -> Result<Vec<Article>> {
    let name = name.trim();
    let Some(watchlist) = load_watchlist(cache, name)? else {
        return Err(Error::config(format!("watchlist {name:?} not found")));
    };
    let articles = fetch_for_watchlist(client, &watchlist)?;
    let mut seen = seen_urls(cache, name);
    let mut out = Vec::new();
    for article in &articles {
        let key = normalize_url(&article.url);
        let is_new = key.is_empty() || !seen.contains(&key);
        if include_all || is_new {
            out.push(article.clone());
        }
        if !key.is_empty() {
            seen.insert(key);
        }
    }
    store_seen_urls(cache, name, &seen);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::InMemoryCache;
    use crate::http::RetryPolicy;
    use crate::http::mock::MockTransport;

    #[test]
    fn watchlist_crud_roundtrip() {
        let cache = InMemoryCache::new();
        let mut first = Watchlist::new("climate", "climate policy");
        first.language = Some("en".into());
        first.limit = 5;
        save_watchlist(&cache, &first).unwrap();
        save_watchlist(&cache, &Watchlist::new("sports", "championship")).unwrap();

        assert_eq!(load_watchlist(&cache, "climate").unwrap(), Some(first.clone()));
        let listed = list_watchlists(&cache);
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].name, "climate");
        assert_eq!(listed[1].name, "sports");
        assert!(delete_watchlist(&cache, "climate").unwrap());
        assert!(load_watchlist(&cache, "climate").unwrap().is_none());
        assert!(!delete_watchlist(&cache, "climate").unwrap());
    }

    #[test]
    fn rejects_invalid_watchlists() {
        let cache = InMemoryCache::new();
        let mut watchlist = Watchlist::new("", "ai");
        assert!(save_watchlist(&cache, &watchlist).is_err());
        watchlist.name = "x".into();
        watchlist.limit = 0;
        assert!(save_watchlist(&cache, &watchlist).is_err());
        watchlist.limit = 5;
        watchlist.source = Some("newsapi".into());
        assert!(save_watchlist(&cache, &watchlist).is_err());
    }

    #[test]
    fn run_watchlist_diffs_seen_urls() {
        let cache = InMemoryCache::new();
        let mut watchlist = Watchlist::new("rust", "rust");
        watchlist.source = Some("hackernews".into());
        watchlist.limit = 2;
        save_watchlist(&cache, &watchlist).unwrap();

        let body = r#"{"hits": [
            {"objectID": "1", "title": "Rust release", "url": "https://example.com/rust",
             "author": "alice", "created_at": "2026-06-01T10:00:00.000Z"},
            {"objectID": "2", "title": "Unrelated sports", "url": "https://example.com/sport",
             "author": "bob", "created_at": "2026-06-02T10:00:00.000Z"}
        ]}"#;
        let mock = MockTransport::new();
        mock.on_get(
            "https://hn.algolia.com/api/v1/search?query=rust&tags=story&hitsPerPage=4",
            200,
            body,
        );
        let client = Client::new(mock).with_retry(RetryPolicy {
            max_attempts: 1,
            base_delay_ms: 0,
            max_delay_ms: 0,
        });

        let first = run_watchlist(&client, &cache, "rust", false).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].title, "Rust release");
        let second = run_watchlist(&client, &cache, "rust", false).unwrap();
        assert!(second.is_empty());
        let all = run_watchlist(&client, &cache, "rust", true).unwrap();
        assert_eq!(all.len(), 1);
        assert!(run_watchlist(&client, &cache, "missing", false).is_err());
    }
}
