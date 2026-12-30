//! Processing pipeline: filter → dedupe → cluster → rank → summarize.
//!
//! Mirrors `processing/` in the Python package. Submodules are pure logic
//! over `Article` (offline-testable) except `pipeline`, whose full-content
//! enrichment goes through `fetch::article` — the one deliberate
//! layering exception, mirroring Python's `pipeline.py` importing
//! `fetch.article`.
//!
//! Async/concurrency in Python is emulated synchronously: sequential
//! filtering/enrichment, scoped threads only in `batch`.

pub mod batch;
pub mod cluster;
pub mod dedupe;
pub mod domain_filter;
pub mod feed_engine;
pub mod language_guard;
pub mod pipeline;
pub mod rank;
pub mod ranker;
pub mod summarizer;
pub mod token_filter;

pub use batch::{batch_summarize, BatchOptions, BatchResult};
pub use cluster::{cluster_articles, Cluster, ClusterOptions};
pub use dedupe::{
    dedupe_articles, dedupe_articles_near, hamming_distance, normalize_url, simhash64,
    NearDedupeOptions,
};
pub use domain_filter::filter_by_domain;
pub use feed_engine::{FeedConfig, FeedEngine};
pub use language_guard::filter_by_language;
pub use pipeline::{run_pipeline, PipelineOptions};
pub use rank::rank_articles;
pub use ranker::sort_articles;
pub use summarizer::{
    summarize_articles, summarize_text, summarize_with_keywords, ClusterSummary,
    SummaryWithKeywords,
};
pub use token_filter::{filter_articles, FilterOptions};
