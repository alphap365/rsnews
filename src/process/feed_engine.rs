//! Generic feed ranking — slimmed from `processing/feed_engine.py` in
//! the Phase 5 cut-down: the personalized path (user profiles, blocked
//! sources, cached calculated feeds) was removed by decision; generic
//! freshness ranking over clustered stories remains. `FeedConfig`
//! weights are kept for config compatibility but no longer scored.

use std::collections::{BTreeMap, HashSet};

use crate::rsnews::error::{Error, Result};
use crate::rsnews::model::Article;
use crate::rsnews::util::dates;

use super::cluster::{self, ClusterOptions};

pub const DEFAULT_FEED_WEIGHTS: &[(&str, f64)] = &[
    ("interest", 0.55),
    ("category", 0.15),
    ("language", 0.10),
    ("source", 0.10),
    ("freshness", 0.10),
];

#[derive(Clone, Debug, PartialEq)]
pub struct FeedConfig {
    pub cache_ttl: u64,
    pub max_items: usize,
    pub cluster_threshold: f64,
    pub drop_singletons: bool,
    pub weights: BTreeMap<String, f64>,
}

impl Default for FeedConfig {
    fn default() -> Self {
        FeedConfig {
            cache_ttl: 300,
            max_items: 50,
            cluster_threshold: cluster::DEFAULT_THRESHOLD,
            drop_singletons: false,
            weights: DEFAULT_FEED_WEIGHTS.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        }
    }
}

impl FeedConfig {
    pub fn validate(mut self) -> Result<Self> {
        if !(0.0..=1.0).contains(&self.cluster_threshold) {
            return Err(Error::config("cluster_threshold must be between 0 and 1"));
        }
        let known: HashSet<&str> = DEFAULT_FEED_WEIGHTS.iter().map(|(k, _)| *k).collect();
        for key in self.weights.keys() {
            if !known.contains(key.as_str()) {
                return Err(Error::config(format!("unknown feed weight(s): [{key:?}]")));
            }
        }
        for (key, default) in DEFAULT_FEED_WEIGHTS {
            self.weights.entry(key.to_string()).or_insert(*default);
        }
        if self.weights.values().any(|v| *v < 0.0) {
            return Err(Error::config("feed weights must be non-negative"));
        }
        Ok(self)
    }

    pub fn weight(&self, name: &str) -> f64 {
        self.weights.get(name).copied().unwrap_or(0.0)
    }
}

fn article_freshness_unix(article: &Article) -> Option<i64> {
    let candidates: [Option<&str>; 3] = [
        article.last_seen.as_deref(),
        Some(article.published_at.as_str()),
        Some(article.published.as_str()),
    ];
    for raw in candidates.into_iter().flatten().filter(|s| !s.is_empty()) {
        if let Some(dt) = dates::parse_datetime(raw) {
            return Some(dt.unix());
        }
    }
    super::ranker::article_unix(article)
}

fn freshness_score(unix: Option<i64>, now_unix: i64) -> f64 {
    match unix {
        Some(ts) => {
            let age_hours = ((now_unix - ts).max(0) as f64) / 3600.0;
            (-age_hours / 48.0).exp()
        }
        None => 0.0,
    }
}

/// Generic feed builder: cluster into stories, score by freshness
/// (`_feed_score`), newest first, capped at `limit`/`max_items`.
#[derive(Clone, Debug, Default)]
pub struct FeedEngine {
    pub config: FeedConfig,
}

impl FeedEngine {
    pub fn new(config: FeedConfig) -> Self {
        FeedEngine { config }
    }

    pub fn build(&self, articles: Vec<Article>, limit: Option<usize>) -> Vec<Article> {
        let clusters = cluster::cluster_articles(
            articles,
            &ClusterOptions {
                threshold: self.config.cluster_threshold,
                drop_singletons: self.config.drop_singletons,
                sort_by: "date".into(),
                ..Default::default()
            },
        );
        let stories: Vec<Article> =
            clusters.iter().map(|cluster| cluster.cluster_to_article()).collect();
        if stories.is_empty() {
            return Vec::new();
        }
        let now = dates::now_unix();
        let mut scored: Vec<Article> = stories
            .into_iter()
            .map(|mut article| {
                article.feed_score = Some(freshness_score(article_freshness_unix(&article), now));
                article
            })
            .collect();
        scored.sort_by(|a, b| {
            b.feed_score
                .unwrap_or(0.0)
                .partial_cmp(&a.feed_score.unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        scored.truncate(limit.unwrap_or(self.config.max_items));
        scored
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn art(title: &str, source: &str) -> Article {
        let mut a = Article::new(title, format!("https://x/{title}"), source);
        a.published = "2026-08-01T10:00:00Z".into();
        a
    }

    #[test]
    fn generic_build_scores_and_limits() {
        let engine = FeedEngine::default();
        let out = engine.build(vec![art("One story", "A"), art("Two other", "B")], Some(1));
        assert_eq!(out.len(), 1);
        assert!(out[0].feed_score.is_some());
    }

    #[test]
    fn config_validation_merges_weights() {
        let cfg = FeedConfig { weights: BTreeMap::from([("interest".into(), 0.9)]), ..Default::default() }
            .validate()
            .unwrap();
        assert_eq!(cfg.weight("interest"), 0.9);
        assert_eq!(cfg.weight("category"), 0.15);
        let bad = FeedConfig { weights: BTreeMap::from([("nope".into(), 1.0)]), ..Default::default() };
        assert!(bad.validate().is_err());
    }
}
