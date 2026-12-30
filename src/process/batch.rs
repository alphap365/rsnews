//! Batch URL summarization — mirrors `processing/batch.py`.
//!
//! Python runs articles concurrently on an event loop; this sync port
//! uses scoped threads in `max_workers` chunks (order preserved), which
//! the shared `Client` (connection-pooled ureq / thread-safe mock)
//! supports. `search_and_summarize` lives in `api` (it needs `api::search`,
//! which would be circular here — Python does the same deferred import).

use serde_json::Value;

use crate::rsnews::http::{Client, Transport};
use crate::rsnews::model::Article;

use super::dedupe;
use super::summarizer;

#[derive(Clone, Debug, PartialEq)]
pub struct BatchResult {
    pub url: String,
    pub status: String, // "success" | "failed"
    pub title: String,
    pub summary: String,
    pub text: Option<String>,
    pub images: Vec<String>,
    pub videos: Vec<String>,
    pub top_image: Option<String>,
    pub error: Option<String>,
}

impl BatchResult {
    fn failed(url: &str, summary: &str, error: &str) -> Self {
        BatchResult {
            url: url.to_string(),
            status: "failed".into(),
            title: String::new(),
            summary: summary.into(),
            text: None,
            images: Vec::new(),
            videos: Vec::new(),
            top_image: None,
            error: Some(error.into()),
        }
    }

    pub fn to_value(&self) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("url".into(), self.url.clone().into());
        obj.insert("status".into(), self.status.clone().into());
        obj.insert("title".into(), self.title.clone().into());
        obj.insert("summary".into(), self.summary.clone().into());
        if let Some(text) = &self.text {
            obj.insert("text".into(), text.clone().into());
        }
        if !self.images.is_empty() {
            obj.insert("images".into(), self.images.clone().into());
        }
        if !self.videos.is_empty() {
            obj.insert("videos".into(), self.videos.clone().into());
        }
        if let Some(top) = &self.top_image {
            obj.insert("top_image".into(), top.clone().into());
        }
        if let Some(error) = &self.error {
            obj.insert("error".into(), error.clone().into());
        }
        Value::Object(obj)
    }
}

#[derive(Clone, Debug)]
pub struct BatchOptions {
    pub sentence_count: usize,
    pub include_full_text: bool,
    pub include_images_videos: bool,
    pub max_workers: usize,
    pub timeout_per_article: u64,
    pub dedupe: bool,
}

impl Default for BatchOptions {
    fn default() -> Self {
        BatchOptions {
            sentence_count: 3,
            include_full_text: false,
            include_images_videos: false,
            max_workers: 5,
            timeout_per_article: 30,
            dedupe: true,
        }
    }
}

fn process_one<T: Transport>(
    client: &Client<T>,
    url: &str,
    options: &BatchOptions,
) -> BatchResult {
    let article = crate::rsnews::fetch::article::get_article(client, url, options.timeout_per_article);
    if article.text.is_empty() {
        return BatchResult::failed(url, "Could not extract article content", "Empty text");
    }
    let mut result = BatchResult {
        url: url.to_string(),
        status: "success".into(),
        title: article.title.clone(),
        summary: summarizer::summarize_text(&article.text, options.sentence_count),
        text: None,
        images: Vec::new(),
        videos: Vec::new(),
        top_image: None,
        error: None,
    };
    if options.include_full_text {
        result.text = Some(article.text.clone());
    }
    if options.include_images_videos {
        result.images = article.images.clone();
        result.videos = article.videos.clone();
        result.top_image = article.top_image.clone();
    }
    result
}

pub fn batch_summarize<T: Transport + Sync>(
    client: &Client<T>,
    urls: &[String],
    options: &BatchOptions,
) -> Vec<BatchResult> {
    let mut urls: Vec<String> = urls.to_vec();
    if options.dedupe {
        let stubs: Vec<Article> =
            urls.iter().map(|u| Article::new("", u.clone(), "")).collect();
        urls = dedupe::dedupe_articles(stubs).into_iter().map(|a| a.url).collect();
    }
    let workers = options.max_workers.max(1);
    let mut results: Vec<BatchResult> = Vec::with_capacity(urls.len());
    for chunk in urls.chunks(workers) {
        let chunk_results: Vec<BatchResult> = std::thread::scope(|scope| {
            let handles: Vec<_> =
                chunk.iter().map(|url| scope.spawn(|| process_one(client, url, options))).collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_else(|_| BatchResult::failed("", "", "worker panicked")))
                .collect()
        });
        results.extend(chunk_results);
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rsnews::http::mock::MockTransport;
    use crate::rsnews::http::RetryPolicy;

    fn client(mock: MockTransport) -> Client<MockTransport> {
        Client::new(mock).with_retry(RetryPolicy { max_attempts: 1, base_delay_ms: 0, max_delay_ms: 0 })
    }

    const HTML: &str = "<html><head><title>Budget Story</title></head><body><article>\
        <p>The city council approved the annual budget on Tuesday after a long debate in the chamber.</p>\
        <p>Officials said the budget will fund schools and roads across the district this year.</p>\
        <p>The mayor praised the budget as a milestone for residents everywhere in the city.</p>\
        </article></body></html>";

    #[test]
    fn batch_summarize_success_and_failure() {
        let mock = MockTransport::new();
        mock.on_get("https://a.com/story", 200, HTML);
        let client = client(mock);
        let results = batch_summarize(
            &client,
            &["https://a.com/story".into(), "https://missing.example/x".into()],
            &BatchOptions::default(),
        );
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].status, "success");
        assert!(!results[0].summary.is_empty());
        assert_eq!(results[1].status, "failed");
    }

    #[test]
    fn batch_dedupes_tracking_variants() {
        let mock = MockTransport::new();
        mock.on_get("https://a.com/story?utm_source=x", 200, HTML);
        mock.on_get("https://a.com/story", 200, HTML);
        let client = client(mock);
        let results = batch_summarize(
            &client,
            &["https://a.com/story?utm_source=x".into(), "https://a.com/story".into()],
            &BatchOptions::default(),
        );
        assert_eq!(results.len(), 1);
    }
}
