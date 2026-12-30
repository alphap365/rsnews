//! Yahoo News engine (Bing white-label results via Yahoo's front-end).
//! Mirrors `feeds/yahoonews_engine.py`.

use crate::rsnews::config::FetchConfig;
use crate::rsnews::html::Document;
use crate::rsnews::http::{Client, Request, Transport};
use crate::rsnews::model::Article;
use crate::rsnews::util::dates;
use crate::rsnews::util::url;

use super::common::{build_url, env_skip, finalize_pure, region_prefix, relative_date_iso, source_fallback};

const TIER: &str = "yahoo";
const SEARCH_URL: &str = "https://news.search.yahoo.com/search";
const DEFAULT_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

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

fn unwrap_yahoo_url(u: &str) -> String {
    let Some((_, rest)) = u.split_once("/RU=") else { return u.to_string() };
    let segment = rest.split("/RK=").next().unwrap_or(rest).split('?').next().unwrap_or("");
    url::form_decode(segment)
}

pub fn fetch_raw<T: Transport>(client: &Client<T>, config: &FetchConfig) -> Vec<Article> {
    if env_skip("OPEN_NEWS_SKIP_YAHOO_NEWS") {
        return Vec::new();
    }
    let query = category_query(config);
    let mut params: Vec<(&str, &str)> = vec![("p", &query)];
    let time_limit = config.discovery.time_limit.as_str();
    if ["d", "w", "m", "y"].contains(&time_limit) {
        params.push(("btf", time_limit));
    }
    let url = build_url(SEARCH_URL, &params);
    let request = Request::get(url)
        .header("User-Agent", DEFAULT_UA)
        .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("Referer", "https://news.search.yahoo.com/");
    let Ok(response) = client.send(request) else { return Vec::new() };
    if !response.is_success() {
        return Vec::new();
    }
    parse_yahoo_html(&response.text(), config.discovery.max_results * 2, dates::now_unix())
}

pub fn parse_yahoo_html(html_text: &str, limit: usize, now_unix: i64) -> Vec<Article> {
    if html_text.trim().is_empty() || limit == 0 {
        return Vec::new();
    }
    let doc = Document::parse_html(html_text);
    let mut results = Vec::new();
    for li in doc.by_tag("li") {
        // Link lives inside <h4> (Python fix), not as a direct child.
        let Some(h4) = doc.descendants_by_tag(li, "h4").into_iter().next() else { continue };
        let title = doc.text_content(h4).split_whitespace().collect::<Vec<_>>().join(" ");
        if title.is_empty() {
            continue;
        }
        let Some(anchor) = doc.descendants_by_tag(h4, "a").into_iter().next() else { continue };
        let Some(href) = doc.attr(anchor, "href") else { continue };
        let Some(real_url) = finalize_pure(&unwrap_yahoo_url(href)) else { continue };

        let body: String = doc
            .descendants_by_tag(li, "p")
            .iter()
            .map(|p| doc.text_content(*p))
            .collect::<Vec<_>>()
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let body = crate::rsnews::util::text::take_chars(&body, 500);

        let date_text = doc
            .descendants_by_tag(li, "span")
            .into_iter()
            .filter(|span| doc.attr(*span, "class").is_some_and(|c| c.contains("time")))
            .map(|span| doc.text_content(span))
            .next()
            .unwrap_or_default();
        let published = relative_date_iso(&date_text, now_unix);

        let mut source = doc
            .descendants_by_tag(li, "span")
            .into_iter()
            .filter(|span| doc.attr(*span, "class").is_some_and(|c| c.contains("source")))
            .map(|span| doc.text_content(span).trim().to_string())
            .next()
            .unwrap_or_default();
        source = source.split(" ·  via Yahoo").next().unwrap_or("").trim().to_string();
        if source.is_empty() {
            source = source_fallback(&real_url);
        }

        let mut article = Article::new(title, real_url, source);
        article.published = published;
        article.description = body;
        article.tier = TIER.into();
        article.aggregator = url::is_aggregator_source(&article.source);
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
    fn parses_yahoo_html_and_unwraps_ru() {
        let encoded = "https%3A%2F%2Fpub.example%2Fstory";
        let html = format!(
            r#"<div id="web"><ol><li><h4><a href="https://r.search.yahoo.com/_ylt=x/RU={encoded}/RK=0/RS=abc">Yahoo Story</a></h4>
            <p>Snippet body text here</p><span class="time">3 hours ago</span><span class="source">Wire ·  via Yahoo</span></li></ol></div>"#
        );
        let out = parse_yahoo_html(&html, 10, 1_700_000_000);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].url, "https://pub.example/story");
        assert_eq!(out[0].source, "Wire");
        assert_eq!(out[0].tier, "yahoo");
    }
}
