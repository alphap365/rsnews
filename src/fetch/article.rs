//! Single-article fetch + extraction — mirrors `fetch/article.py`.
//!
//! Never fails: HTTP/extraction failures degrade to an empty `Article`
//! with `url` set (Python's `_empty_result`), so callers can treat
//! “no text” as the failure signal. (Python's Playwright `js` path was
//! dropped in the Phase 5 slim-down; there is no JS rendering here.)

use crate::rsnews::extract::ExtractedArticle;
use crate::rsnews::http::{Client, Request, Transport};
use crate::rsnews::model::Article;
use crate::rsnews::util::url::UrlExt as _;

pub const DEFAULT_TIMEOUT: u64 = 15;

/// Convert an extraction result into the shared `Article` shape.
pub fn article_from_extracted(url: &str, extracted: &ExtractedArticle) -> Article {
    let mut article = Article::new(
        extracted.title.clone(),
        url.to_string(),
        extracted.source.clone(),
    );
    article.publish_date = extracted.publish_date.as_ref().map(|dt| dt.to_iso_offset());
    article.description = if extracted.description.is_empty() {
        extracted.meta_description.clone()
    } else {
        extracted.description.clone()
    };
    article.text = extracted.text.clone();
    article.authors = extracted.authors.clone();
    article.category = extracted.category.clone();
    article.top_image = extracted.top_image.clone();
    article.images = extracted.images.clone();
    article.videos = extracted.videos.clone();
    article.keywords = extracted.keywords.clone();
    article.language = extracted.language.clone();
    article.site_name = extracted.site_name.clone();
    article.canonical = extracted.canonical.clone();
    article.aggregator = extracted.source_is_aggregator;
    article.source_resolved = extracted.source_resolved;
    article
}

fn empty_result(url: &str) -> Article {
    Article::new("", url, "")
}

/// Fetch `url` and extract a full article. Never errors.
pub fn get_article<T: Transport>(client: &Client<T>, url: &str, timeout_secs: u64) -> Article {
    let response = match client.send(Request::get(url).timeout(timeout_secs)) {
        Ok(resp) if resp.is_success() => resp,
        _ => return empty_result(url),
    };
    let html = response.text();
    let extracted = crate::rsnews::extract::extract_article(&html, Some(url));
    let mut article = article_from_extracted(url, &extracted);
    if article.source.is_empty() {
        if let Some(parsed) = crate::rsnews::util::url::parse(url) {
            article.source = parsed.bare_domain();
        }
    }
    article
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rsnews::http::mock::MockTransport;
    use crate::rsnews::http::RetryPolicy;

    fn client(mock: MockTransport) -> Client<MockTransport> {
        Client::new(mock).with_retry(RetryPolicy { max_attempts: 1, base_delay_ms: 0, max_delay_ms: 0 })
    }

    #[test]
    fn extracts_article() {
        let mock = MockTransport::new();
        mock.on_get(
            "https://a.com/story",
            200,
            "<html><head><title>Budget Story</title><meta name=\"author\" content=\"Jane Doe\"></head>\
             <body><article><p>The city council approved the annual budget on Tuesday after a long debate.</p>\
             <p>Officials said the budget will fund schools and roads across the district this year.</p></article></body></html>",
        );
        let article = get_article(&client(mock), "https://a.com/story", 15);
        assert_eq!(article.title, "Budget Story");
        assert!(article.text.contains("city council"));
        assert_eq!(article.url, "https://a.com/story");
    }

    #[test]
    fn failures_degrade_to_empty_article() {
        let mock = MockTransport::new();
        mock.fail_with("boom");
        let article = get_article(&client(mock), "https://a.com/x", 15);
        assert_eq!(article.url, "https://a.com/x");
        assert!(article.text.is_empty());
    }
}
