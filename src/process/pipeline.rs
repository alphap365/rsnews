//! End-to-end processing pipeline — mirrors `processing/pipeline.py`
//! (sync path): language → domain → token filters → dedupe → optional
//! body-filtered enrichment windows → clustering → story articles →
//! optional full-content enrichment.
//!
//! Python enriches concurrently; this sync port enriches sequentially
//! (same semantics, slower per page). `js` falls back to plain HTTP
//! enrichment, matching Python's renderer-failure fallback.

use serde_json::Value;

use crate::http::{Client, Transport};
use crate::model::Article;
use crate::util::url;

use super::cluster::{self, ClusterOptions};
use super::dedupe;
use super::domain_filter;
use super::language_guard;
use super::token_filter::{self, FilterOptions};

pub const DEFAULT_ENRICH_CONCURRENCY: usize = 8; // scoped-thread batch size for enrichment
pub const BODY_SEARCH_BATCH_FACTOR: usize = 3;

#[derive(Clone, Debug)]
pub struct PipelineOptions {
    pub max_results: usize,
    pub language: Option<String>,
    pub query: Option<String>,
    pub query_mode: String,
    pub exclude_terms: Option<Vec<String>>,
    pub search_in: Option<Vec<String>>,
    pub whitelist: Option<Vec<String>>,
    pub blacklist: Option<Vec<String>>,
    pub sort_by: String,
    pub full_content: bool,
}

impl Default for PipelineOptions {
    fn default() -> Self {
        PipelineOptions {
            max_results: 20,
            language: None,
            query: None,
            query_mode: "any".into(),
            exclude_terms: None,
            search_in: None,
            whitelist: None,
            blacklist: None,
            sort_by: "date".into(),
            full_content: false,
        }
    }
}

fn value_is_empty(value: &Value) -> bool {
    matches!(value, Value::Null)
        || value.as_str().is_some_and(|s| s.is_empty())
        || value.as_array().is_some_and(|a| a.is_empty())
        || value.as_object().is_some_and(|o| o.is_empty())
}

/// Overlay fetched fields onto the pipeline article, keeping existing
/// source attribution (`source`/`sources`) when present.
fn merge_enriched(base: &Article, fetched: &Article) -> Article {
    let mut merged = base.to_json();
    let fetched_obj = fetched.to_json();
    if let (Some(merged_obj), Some(fetched_obj)) = (merged.as_object_mut(), fetched_obj.as_object()) {
        for (key, value) in fetched_obj {
            if (key == "source" || key == "sources")
                && merged_obj.get(key).is_some_and(|existing| !value_is_empty(existing))
            {
                continue;
            }
            if !value_is_empty(value) {
                merged_obj.insert(key.clone(), value.clone());
            }
        }
    }
    Article::from_json(&merged)
}

fn enrich_one<T: Transport + Sync>(client: &Client<T>, article: &Article) -> Article {
    if article.full_content == Some(true) {
        return article.clone();
    }
    if url::is_hub(&article.url) {
        let mut skipped = article.clone();
        skipped.full_content = Some(false);
        skipped.full_content_reason = Some("hub_or_listing_page".into());
        return skipped;
    }
    let fetched = crate::fetch::article::get_article(client, &article.url, 15);
    if !fetched.text.is_empty() {
        let mut merged = merge_enriched(article, &fetched);
        merged.full_content = Some(true);
        merged
    } else {
        let mut failed = article.clone();
        failed.full_content = Some(false);
        failed.full_content_reason = Some("extraction_returned_no_text".into());
        failed
    }
}

fn enrich_all<T: Transport + Sync>(client: &Client<T>, articles: Vec<Article>) -> Vec<Article> {
    // Scoped-thread batches (order preserved), mirroring batch.rs and
    // Python's bounded-concurrency enrichment (semaphore of 8).
    let workers = DEFAULT_ENRICH_CONCURRENCY.max(1);
    let mut out: Vec<Article> = Vec::with_capacity(articles.len());
    for chunk in articles.chunks(workers) {
        let results: Vec<Article> = std::thread::scope(|scope| {
            let handles: Vec<_> =
                chunk.iter().map(|a| scope.spawn(|| enrich_one(client, a))).collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_else(|_| chunk[0].clone()))
                .collect()
        });
        out.extend(results);
    }
    out
}

fn has_search_text(article: &Article, search_in: &[String]) -> bool {
    search_in.iter().any(|field| match field.as_str() {
        "title" => !article.title.is_empty(),
        "description" => !article.description.is_empty(),
        "body" => !article.text.is_empty(),
        _ => false,
    })
}

fn filter_by_body<T: Transport + Sync>(
    client: &Client<T>,
    articles: Vec<Article>,
    max_results: usize,
    options: &PipelineOptions,
) -> Vec<Article> {
    if max_results == 0 || articles.is_empty() {
        return Vec::new();
    }
    let fields_owned: Vec<String> = vec!["title".into(), "description".into()];
    let fields: &[String] = options.search_in.as_deref().unwrap_or(&fields_owned);
    let batch_size = (max_results * BODY_SEARCH_BATCH_FACTOR).max(1);
    let mut matched: Vec<Article> = Vec::new();
    let mut confirmed = 0usize;
    for chunk in articles.chunks(batch_size) {
        let pool = enrich_all(client, chunk.to_vec());
        let kept = token_filter::filter_articles(
            pool,
            &FilterOptions {
                query: options.query.clone(),
                query_mode: options.query_mode.clone(),
                exclude_terms: options.exclude_terms.clone(),
                search_in: options.search_in.clone(),
                ..Default::default()
            },
        );
        for art in kept {
            if has_search_text(&art, fields) {
                confirmed += 1;
            }
            matched.push(art);
        }
        if confirmed >= max_results {
            break;
        }
    }
    matched
}

pub fn run_pipeline<T: Transport + Sync>(
    client: &Client<T>,
    articles: Vec<Article>,
    options: &PipelineOptions,
) -> Vec<Article> {
    // Stamp parsed publish timestamps once (feedparser's
    // published_parsed equivalent) so date sorting shares one parsed
    // value instead of re-parsing strings downstream.
    let mut articles = articles;
    for article in &mut articles {
        if article.published_ts.is_none() && !article.published.is_empty() {
            article.published_ts =
                crate::util::dates::parse_datetime(&article.published).map(|dt| dt.unix());
        }
    }

    let needs_body = options.search_in.as_ref().is_some_and(|fields| fields.iter().any(|f| f == "body"))
        && (options.query.is_some() || options.exclude_terms.is_some());

    let articles = language_guard::filter_by_language(articles, options.language.as_deref());
    let articles = domain_filter::filter_by_domain(
        articles,
        options.whitelist.as_deref(),
        options.blacklist.as_deref(),
    );
    let articles = if !needs_body {
        token_filter::filter_articles(
            articles,
            &FilterOptions {
                query: options.query.clone(),
                query_mode: options.query_mode.clone(),
                exclude_terms: options.exclude_terms.clone(),
                search_in: options.search_in.clone(),
                ..Default::default()
            },
        )
    } else {
        articles
    };
    let articles = dedupe::dedupe_articles(articles);
    let articles = if needs_body {
        filter_by_body(client, articles, options.max_results, options)
    } else {
        articles
    };

    let cluster_sort = match options.sort_by.as_str() {
        "date" => "date",
        "popularity" => "size",
        _ => "score",
    };
    let clusters = cluster::cluster_articles(
        articles,
        &ClusterOptions {
            rank_query: options.query.clone(),
            search_in: options.search_in.clone(),
            sort_by: cluster_sort.into(),
            ..Default::default()
        },
    );
    let mut stories: Vec<Article> = clusters
        .iter()
        .take(options.max_results)
        .map(|cluster| cluster.cluster_to_article())
        .collect();

    if options.full_content {
        stories = enrich_all(client, stories);
    }
    stories
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::mock::MockTransport;
    use crate::http::RetryPolicy;

    fn client(mock: MockTransport) -> Client<MockTransport> {
        Client::new(mock).with_retry(RetryPolicy { max_attempts: 1, base_delay_ms: 0, max_delay_ms: 0 })
    }

    #[test]
    fn pipeline_groups_similar_stories() {
        let mock = MockTransport::new();
        let mut a = Article::new("India budget 2026 key announcements", "https://a.com/1", "A");
        a.description = "budget details".into();
        let mut b = Article::new("India budget 2026 key announcements today", "https://b.com/2", "B");
        b.description = "budget details".into();
        let out = run_pipeline(
            &client(mock),
            vec![a, b],
            &PipelineOptions { max_results: 10, ..Default::default() },
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].similar_articles.len(), 1);
    }

    #[test]
    fn pipeline_filters_by_query() {
        let mock = MockTransport::new();
        let out = run_pipeline(
            &client(mock),
            vec![Article::new("Climate summit", "https://a.com/1", "A"), Article::new("Sports final", "https://a.com/2", "B")],
            &PipelineOptions { max_results: 10, query: Some("climate".into()), ..Default::default() },
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].title, "Climate summit");
    }
}
