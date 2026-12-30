//! GDELT 2.0 Doc API client (keyless) — the `gdeltdoc` surface, minus
//! timelines: `mode=ArtList` article search only. GDELT asks for roughly
//! one request per 5 seconds; `GdeltOptions::min_interval` enforces that
//! politeness by default (tests set it to zero). No API key required.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::rsnews::http::{Client, Request, Transport};
use crate::rsnews::model::Article;
use crate::rsnews::util::dates;
use crate::rsnews::util::url;

use super::common::{build_url, env_skip};

const ENDPOINT: &str = "https://api.gdeltproject.org/api/v2/doc/doc";
const TIER: &str = "gdelt";

#[derive(Clone, Debug)]
pub struct GdeltOptions {
    /// GDELT timespan expression, e.g. "24h", "7d" (default "24h").
    pub timespan: Option<String>,
    /// ISO language name filter (`sourcelang`, e.g. "english").
    pub language: Option<String>,
    /// Source country filter (`sourcecountry`, e.g. "India").
    pub country: Option<String>,
    /// Domain filter (`domain`, e.g. "bbc.com").
    pub domain: Option<String>,
    /// Sort order (`sort`), default "DateDesc".
    pub sort: Option<String>,
    /// Anti-hammer delay between requests (default 5s per GDELT guidance).
    pub min_interval: Duration,
}

impl Default for GdeltOptions {
    fn default() -> Self {
        GdeltOptions {
            timespan: None,
            language: None,
            country: None,
            domain: None,
            sort: None,
            min_interval: Duration::from_secs(5),
        }
    }
}

static LAST_REQUEST: Mutex<Option<Instant>> = Mutex::new(None);

fn throttle(min_interval: Duration) {
    if min_interval.is_zero() {
        return;
    }
    let mut last = LAST_REQUEST.lock().unwrap();
    if let Some(previous) = *last {
        let elapsed = previous.elapsed();
        if elapsed < min_interval {
            std::thread::sleep(min_interval - elapsed);
        }
    }
    *last = Some(Instant::now());
}

/// Raw GDELT article search. `query` is passed through in GDELT's query
/// syntax (quoted phrases and `domain:`/`sourcecountry:` operators work
/// as-is). Returns [] on any failure or when `OPEN_NEWS_SKIP_GDELT=1`.
pub fn search_raw<T: Transport>(
    client: &Client<T>,
    query: &str,
    max_results: usize,
    options: &GdeltOptions,
) -> Vec<Article> {
    if env_skip("OPEN_NEWS_SKIP_GDELT") || query.trim().is_empty() || max_results == 0 {
        return Vec::new();
    }
    throttle(options.min_interval);
    let timespan = options.timespan.as_deref().unwrap_or("24h");
    let sort = options.sort.as_deref().unwrap_or("DateDesc");
    let maxrecords = max_results.clamp(1, 75).to_string();
    let mut params: Vec<(&str, &str)> = vec![
        ("query", query),
        ("mode", "ArtList"),
        ("format", "json"),
        ("timespan", timespan),
        ("sort", sort),
        ("maxrecords", &maxrecords),
    ];
    if let Some(language) = &options.language {
        params.push(("sourcelang", language));
    }
    if let Some(country) = &options.country {
        params.push(("sourcecountry", country));
    }
    if let Some(domain) = &options.domain {
        params.push(("domain", domain));
    }
    let request_url = build_url(ENDPOINT, &params);
    let request = Request::get(request_url).timeout(20);
    let Ok(response) = client.send(request) else { return Vec::new() };
    if !response.is_success() {
        return Vec::new();
    }
    parse_artlist(&response.text(), max_results)
}

/// `"20260801T120000Z"` (GDELT seendate) -> ISO-8601 offset string.
fn seendate_to_iso(value: &str) -> String {
    let digits: String = value.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() >= 14 {
        let iso = format!(
            "{}-{}-{}T{}:{}:{}Z",
            &digits[0..4], &digits[4..6], &digits[6..8], &digits[8..10], &digits[10..12], &digits[12..14]
        );
        if let Some(dt) = dates::parse_iso(&iso) {
            return dt.to_iso_offset();
        }
    }
    value.to_string()
}

pub fn parse_artlist(json_text: &str, limit: usize) -> Vec<Article> {
    let Ok(parsed) = serde_json::from_str::<Value>(json_text) else {
        return Vec::new();
    };
    let Some(items) = parsed.get("articles").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut results = Vec::new();
    for item in items {
        let get_str = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or("").trim().to_string();
        let url = get_str("url");
        if url.is_empty() || url::is_hub(&url) {
            continue;
        }
        let title = get_str("title");
        let domain = get_str("domain");
        let mut article = Article::new(
            if title.is_empty() { "No title".to_string() } else { title },
            url,
            if domain.is_empty() { "Unknown".to_string() } else { domain },
        );
        article.published = seendate_to_iso(&get_str("seendate"));
        let image = get_str("socialimage");
        if !image.is_empty() {
            article.top_image = Some(image);
            article.images = vec![article.top_image.clone().unwrap()];
        }
        let language = get_str("language");
        if !language.is_empty() {
            article.language = language;
        }
        let country = get_str("sourcecountry");
        if !country.is_empty() {
            article.categories = vec![country];
        }
        article.tier = TIER.into();
        results.push(article);
        if results.len() >= limit {
            break;
        }
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rsnews::http::RetryPolicy;

    fn test_options() -> GdeltOptions {
        GdeltOptions { min_interval: Duration::ZERO, ..Default::default() }
    }

    #[test]
    fn parses_artlist_payload() {
        let json = r#"{"articles":[
            {"url":"https://pub.example/story","title":"Big Story","seendate":"20260801T120000Z","socialimage":"https://pub.example/img.jpg","domain":"pub.example","language":"English","sourcecountry":"India"},
            {"url":"https://www.reuters.com/topic/x","title":"Hub","seendate":"20260801T120000Z","domain":"reuters.com"}
        ]}"#;
        let out = parse_artlist(json, 10);
        assert_eq!(out.len(), 1); // hub dropped
        assert_eq!(out[0].source, "pub.example");
        assert_eq!(out[0].top_image.as_deref(), Some("https://pub.example/img.jpg"));
        assert!(out[0].published.contains("2026-08-01"));
        assert_eq!(out[0].tier, "gdelt");
    }

    #[test]
    fn search_raw_hits_endpoint_and_maps() {
        use crate::rsnews::http::mock::MockTransport;
        let query = "climate+summit";
        let expected_url = format!(
            "{ENDPOINT}?query={query}&mode=ArtList&format=json&timespan=24h&sort=DateDesc&maxrecords=10"
        );
        let mock = MockTransport::new();
        mock.on_get(
            &expected_url,
            200,
            r#"{"articles":[{"url":"https://pub.example/a","title":"A","seendate":"20260801T120000Z","domain":"pub.example"}]}"#,
        );
        let client = Client::new(mock).with_retry(RetryPolicy { max_attempts: 1, base_delay_ms: 0, max_delay_ms: 0 });
        let out = search_raw(&client, "climate summit", 10, &test_options());
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].title, "A");
    }
}
