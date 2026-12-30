//! The article record shared by every pipeline stage.
//!
//! A news item starts life as a feed hit (title, url, source, date), grows
//! full content after extraction, and picks up processing annotations
//! (`rank_score`, cluster fields) along the way. One struct instead of the
//! Python code's free-form dict keeps the export schema explicit.

use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Article {
    pub title: String,
    pub url: String,
    pub source: String,
    /// Human-readable publication string, as found in the feed.
    pub published: String,
    /// ISO-8601 publication timestamp produced by extraction, when known.
    pub publish_date: Option<String>,
    /// Alternate publication field accepted from JSON inputs.
    pub published_at: String,
    pub description: String,
    pub text: String,
    pub summary: String,
    pub authors: Vec<String>,
    pub top_image: Option<String>,
    pub images: Vec<String>,
    pub videos: Vec<String>,
    pub keywords: Vec<String>,
    pub category: String,
    pub categories: Vec<String>,
    pub language: String,
    pub site_name: String,
    pub canonical: String,
    /// Which acquisition tier produced the record ("google_news", "rss", ...).
    pub tier: String,
    pub aggregator: bool,
    pub source_resolved: bool,
    /// Set by `process::rank`.
    pub rank_score: Option<f64>,
    /// Union of source names after URL dedupe.
    pub sources: Vec<String>,
    pub cluster_id: Option<usize>,
    pub cluster_size: Option<usize>,
    pub cluster_score: Option<f64>,
    pub first_seen: Option<String>,
    pub last_seen: Option<String>,
    pub similar_articles: Vec<Article>,
    /// Full-content enrichment outcome, when the pipeline attempted it.
    pub full_content: Option<bool>,
    pub full_content_reason: Option<String>,
    /// Set by `process::feed_engine`.
    pub feed_score: Option<f64>,
    /// Parsed publication time (Unix seconds), when available.
    pub published_ts: Option<i64>,
}

impl Article {
    pub fn new(title: impl Into<String>, url: impl Into<String>, source: impl Into<String>) -> Self {
        Article {
            title: title.into(),
            url: url.into(),
            source: source.into(),
            ..Default::default()
        }
    }

    pub fn with_tier(mut self, tier: impl Into<String>) -> Self {
        self.tier = tier.into();
        self
    }

    pub fn with_published(mut self, published: impl Into<String>) -> Self {
        self.published = published.into();
        self
    }

    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    /// Body used for length-based heuristics and fallback descriptions.
    pub fn body(&self) -> &str {
        if !self.text.is_empty() { &self.text } else { &self.description }
    }

    pub fn source_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for candidate in [&self.source, &self.site_name] {
            let trimmed = candidate.trim();
            if !trimmed.is_empty() && !names.iter().any(|n| n == trimmed) {
                names.push(trimmed.to_string());
            }
        }
        for name in &self.sources {
            let trimmed = name.trim();
            if !trimmed.is_empty() && !names.iter().any(|n| n == trimmed) {
                names.push(trimmed.to_string());
            }
        }
        names
    }

    /// Stable JSON shape used by exports and the MCP layer.
    /// (serde_json::Value; key order preserved via the preserve_order feature.)
    pub fn to_json(&self) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("title".into(), self.title.clone().into());
        obj.insert("url".into(), self.url.clone().into());
        obj.insert("source".into(), self.source.clone().into());
        obj.insert("published".into(), self.published.clone().into());
        if let Some(date) = &self.publish_date {
            obj.insert("publish_date".into(), date.clone().into());
        }
        if !self.published_at.is_empty() {
            obj.insert("published_at".into(), self.published_at.clone().into());
        }
        obj.insert("description".into(), self.description.clone().into());
        if !self.text.is_empty() {
            obj.insert("text".into(), self.text.clone().into());
        }
        if !self.summary.is_empty() {
            obj.insert("summary".into(), self.summary.clone().into());
        }
        if !self.authors.is_empty() {
            obj.insert("authors".into(), self.authors.clone().into());
        }
        if let Some(image) = &self.top_image {
            obj.insert("top_image".into(), image.clone().into());
        }
        if !self.images.is_empty() {
            obj.insert("images".into(), self.images.clone().into());
        }
        if !self.videos.is_empty() {
            obj.insert("videos".into(), self.videos.clone().into());
        }
        if !self.keywords.is_empty() {
            obj.insert("keywords".into(), self.keywords.clone().into());
        }
        obj.insert("category".into(), self.category.clone().into());
        if !self.categories.is_empty() {
            obj.insert("categories".into(), self.categories.clone().into());
        }
        if !self.language.is_empty() {
            obj.insert("language".into(), self.language.clone().into());
        }
        if !self.site_name.is_empty() {
            obj.insert("site_name".into(), self.site_name.clone().into());
        }
        if !self.canonical.is_empty() {
            obj.insert("canonical".into(), self.canonical.clone().into());
        }
        if !self.tier.is_empty() {
            obj.insert("_tier".into(), self.tier.clone().into());
        }
        if self.aggregator {
            obj.insert("_aggregator_source".into(), true.into());
        }
        if let Some(score) = self.rank_score {
            obj.insert("_rank_score".into(), score.into());
        }
        if !self.sources.is_empty() {
            obj.insert("sources".into(), self.sources.clone().into());
        }
        if let Some(id) = self.cluster_id {
            obj.insert("cluster_id".into(), id.into());
        }
        if let Some(size) = self.cluster_size {
            obj.insert("cluster_size".into(), size.into());
        }
        if let Some(score) = self.cluster_score {
            obj.insert("cluster_score".into(), score.into());
        }
        if let Some(first) = &self.first_seen {
            obj.insert("first_seen".into(), first.clone().into());
        }
        if let Some(last) = &self.last_seen {
            obj.insert("last_seen".into(), last.clone().into());
        }
        if !self.similar_articles.is_empty() {
            obj.insert(
                "similar_articles".into(),
                Value::Array(self.similar_articles.iter().map(Article::to_json).collect()),
            );
        }
        if let Some(full) = self.full_content {
            obj.insert("_full_content".into(), full.into());
        }
        if let Some(reason) = &self.full_content_reason {
            obj.insert("_full_content_reason".into(), reason.clone().into());
        }
        if let Some(score) = self.feed_score {
            obj.insert("_feed_score".into(), score.into());
        }
        Value::Object(obj)
    }

    pub fn from_json(value: &Value) -> Self {
        let str_list = |key: &str| -> Vec<String> {
            value
                .get(key)
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        let opt_str = |key: &str| -> Option<String> {
            value.get(key).and_then(Value::as_str).map(str::to_string)
        };
        let get_str = |key: &str| -> String { opt_str(key).unwrap_or_default() };
        Article {
            title: get_str("title"),
            url: get_str("url"),
            source: get_str("source"),
            published: get_str("published"),
            publish_date: opt_str("publish_date"),
            published_at: get_str("published_at"),
            description: get_str("description"),
            text: get_str("text"),
            summary: get_str("summary"),
            authors: str_list("authors"),
            top_image: opt_str("top_image"),
            images: str_list("images"),
            videos: str_list("videos"),
            keywords: str_list("keywords"),
            category: get_str("category"),
            categories: str_list("categories"),
            language: get_str("language"),
            site_name: get_str("site_name"),
            canonical: get_str("canonical"),
            tier: get_str("_tier"),
            aggregator: value.get("_aggregator_source").and_then(Value::as_bool).unwrap_or(false),
            source_resolved: value
                .get("sn_source_resolved")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            rank_score: value.get("_rank_score").and_then(Value::as_f64),
            sources: str_list("sources"),
            cluster_id: value.get("cluster_id").and_then(Value::as_u64).map(|n| n as usize),
            cluster_size: value.get("cluster_size").and_then(Value::as_u64).map(|n| n as usize),
            cluster_score: value.get("cluster_score").and_then(Value::as_f64),
            first_seen: opt_str("first_seen"),
            last_seen: opt_str("last_seen"),
            similar_articles: value
                .get("similar_articles")
                .and_then(Value::as_array)
                .map(|items| items.iter().map(Article::from_json).collect())
                .unwrap_or_default(),
            full_content: value.get("_full_content").and_then(Value::as_bool),
            full_content_reason: opt_str("_full_content_reason"),
            feed_score: value.get("_feed_score").and_then(Value::as_f64),
            published_ts: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_roundtrip() {
        let mut a = Article::new("Headline", "https://example.com/a", "Example");
        a.description = "desc".into();
        a.authors = vec!["Jane Doe".into()];
        a.rank_score = Some(1.5);
        a.aggregator = true;
        a.cluster_id = Some(3);
        a.tier = "google_news".into();

        let json = a.to_json();
        let back = Article::from_json(&json);
        assert_eq!(back.title, a.title);
        assert_eq!(back.url, a.url);
        assert_eq!(back.authors, a.authors);
        assert_eq!(back.rank_score, Some(1.5));
        assert!(back.aggregator);
        assert_eq!(back.cluster_id, Some(3));
        assert_eq!(back.tier, "google_news");
    }

    #[test]
    fn source_names_dedupe_and_preserve_order() {
        let mut a = Article::new("t", "u", "Reuters");
        a.site_name = "Reuters".into();
        a.sources = vec!["Reuters".into(), "BBC".into(), " ".into()];
        assert_eq!(a.source_names(), vec!["Reuters", "BBC"]);
    }

    #[test]
    fn body_prefers_text() {
        let mut a = Article::new("t", "u", "s");
        a.description = "short".into();
        assert_eq!(a.body(), "short");
        a.text = "long body".into();
        assert_eq!(a.body(), "long body");
    }
}
