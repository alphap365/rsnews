//! DuckDuckGo orchestration + DDG HTML tier — mirrors
//! `feeds/duckduckgo_engine.py` minus the `ddgs` native tier (no
//! pure-Rust ddgs client exists; the direct DDG HTML endpoint below is
//! the same source Python's tier 5 scrapes).
//!
//! `fetch_raw` fallback chain: Google News → Bing → Yahoo → DDG HTML,
//! each respecting its `OPEN_NEWS_SKIP_*` env escape hatch.

use crate::rsnews::config::FetchConfig;
use crate::rsnews::html::Document;
use crate::rsnews::http::{Client, Request, Transport};
use crate::rsnews::model::Article;
use crate::rsnews::util::url;

use super::common::{env_skip, finalize_pure, region_prefix, source_fallback};

const DEFAULT_HTML_ENDPOINT: &str = "https://html.duckduckgo.com/html/";
const TIER: &str = "ddg_html";

const CATEGORY_TO_QUERY: &[(&str, &str)] = &[
    ("general", "breaking news today"),
    ("business", "business news today"),
    ("tech", "technology news today"),
    ("sports", "sports news today"),
    ("health", "health news today"),
    ("science", "science news today"),
    ("entertainment", "entertainment news today"),
];

fn category_query(config: &FetchConfig) -> String {
    let base = CATEGORY_TO_QUERY
        .iter()
        .find(|(key, _)| *key == config.category)
        .map(|(_, query)| *query)
        .unwrap_or("news today");
    match region_prefix(config.location.as_deref()) {
        Some(region) => format!("{region} {base}"),
        None => base.to_string(),
    }
}

fn region_param(location: Option<&str>) -> String {
    match location {
        None => "wt-wt".into(),
        Some(loc) if loc == "wt-wt" => "wt-wt".into(),
        Some(loc) if loc.contains('-') => loc.to_string(),
        Some(loc) => format!("{loc}-en"),
    }
}

/// Five-tier chain from Python, with the ddgs-library tier omitted
/// (see module docs): Google News → Bing → Yahoo → DDG HTML.
pub fn fetch_raw<T: Transport + Sync>(client: &Client<T>, config: &FetchConfig) -> Vec<Article> {
    if !env_skip("OPEN_NEWS_SKIP_GOOGLE_NEWS") {
        let results = super::fetch_raw(
            client,
            &config.category,
            config.location.as_deref(),
            config.discovery.max_results,
        );
        if !results.is_empty() {
            return results;
        }
    }
    let results = super::bing::fetch_raw(client, config);
    if !results.is_empty() {
        return results;
    }
    let results = super::yahoo::fetch_raw(client, config);
    if !results.is_empty() {
        return results;
    }
    if env_skip("OPEN_NEWS_SKIP_DDG_HTML") {
        return Vec::new();
    }
    fetch_via_ddg_html(client, config)
}

pub fn fetch_via_ddg_html<T: Transport>(client: &Client<T>, config: &FetchConfig) -> Vec<Article> {
    let endpoint = std::env::var("OPEN_NEWS_DDG_HTML_ENDPOINT")
        .unwrap_or_else(|_| DEFAULT_HTML_ENDPOINT.to_string());
    let pairs: Vec<(String, String)> = vec![
        ("q".into(), category_query(config)),
        ("kl".into(), region_param(config.location.as_deref())),
        ("df".into(), config.discovery.time_limit.clone()),
        ("kp".into(), "-1".into()),
        ("ia".into(), "news".into()),
        ("iar".into(), "news".into()),
    ];
    let body = url::encode_query(&pairs);
    for attempt in 0..3u32 {
        let request = Request::post(&endpoint, body.clone().into_bytes())
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("User-Agent", crate::rsnews::util::user_agents::DEFAULT_USER_AGENT)
            .header("Accept-Language", "en-US,en;q=0.9")
            .header("Referer", "https://duckduckgo.com/")
            .timeout(20);
        match client.send(request) {
            Ok(response) if response.status == 202 => {
                let wait = (2u64.pow(attempt)).min(8);
                std::thread::sleep(std::time::Duration::from_secs(wait));
                continue;
            }
            Ok(response) if response.is_success() => {
                return parse_ddg_html(&response.text(), config.discovery.max_results * 2);
            }
            _ => {
                if attempt == 2 {
                    return Vec::new();
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        }
    }
    Vec::new()
}

fn decode_uddg(href: &str) -> String {
    if href.is_empty() {
        return String::new();
    }
    let owned;
    let href = if let Some(rest) = href.strip_prefix("//") {
        owned = format!("https:{rest}");
        &owned
    } else {
        href
    };
    if !href.contains("uddg=") {
        return href.to_string();
    }
    if let Some(parsed) = url::parse(href) {
        if let Some(query) = parsed.query() {
            for (key, value) in url::parse_query(query) {
                if key == "uddg" && !value.is_empty() {
                    return value;
                }
            }
        }
    }
    href.to_string()
}

pub fn parse_ddg_html(html_text: &str, limit: usize) -> Vec<Article> {
    if html_text.trim().is_empty() || limit == 0 {
        return Vec::new();
    }
    let doc = Document::parse_html(html_text);
    let mut results = Vec::new();
    for node in doc.by_class_contains(Some("div"), "result") {
        let Some(anchor) = doc
            .descendants_by_tag(node, "a")
            .into_iter()
            .find(|a| doc.attr(*a, "class").is_some_and(|c| c.split_whitespace().any(|cls| cls == "result__a")))
        else {
            continue;
        };
        let title = doc.text_content(anchor).trim().to_string();
        let raw_url = decode_uddg(doc.attr(anchor, "href").unwrap_or(""));
        if title.is_empty() {
            continue;
        }
        let Some(real_url) = finalize_pure(&raw_url) else { continue };
        let snippet = doc
            .descendants(node)
            .into_iter()
            .find(|id| {
                doc.attr(*id, "class")
                    .is_some_and(|c| c.split_whitespace().any(|cls| cls == "result__snippet"))
            })
            .map(|id| doc.text_content(id).trim().to_string())
            .unwrap_or_default();
        let agg = url::aggregator_domain_name(&real_url).map(str::to_string);
        let source = agg.clone().unwrap_or_else(|| source_fallback(&real_url));
        let mut article = Article::new(title, real_url, source);
        article.description = crate::rsnews::util::text::take_chars(snippet.trim(), 500);
        article.tier = TIER.into();
        article.aggregator = agg.is_some() || url::is_aggregator_source(&article.source);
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

    #[test]
    fn parses_ddg_html_and_decodes_uddg() {
        let html = r#"<div class="result"><h2><a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fpub.example%2Fstory&amp;rut=x">DDG Story</a></h2>
            <a class="result__snippet">Snippet text</a></div>"#;
        let out = parse_ddg_html(html, 10);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].url, "https://pub.example/story");
        assert_eq!(out[0].description, "Snippet text");
        assert_eq!(out[0].tier, "ddg_html");
    }

    #[test]
    fn ddg_html_tier_fetches_and_parses() {
        use crate::rsnews::http::mock::MockTransport;
        use crate::rsnews::http::RetryPolicy;
        let mock = MockTransport::new();
        mock.on_post(
            DEFAULT_HTML_ENDPOINT,
            200,
            r#"<div class="result"><a class="result__a" href="https://pub.example/s">S</a></div>"#,
        );
        let client = Client::new(mock).with_retry(RetryPolicy { max_attempts: 1, base_delay_ms: 0, max_delay_ms: 0 });
        let config = FetchConfig::default();
        let out = fetch_via_ddg_html(&client, &config);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].tier, "ddg_html");
    }
}
