//! rsnews — a news engine built on pure-Rust dependencies.
//!
//! # Layering (dependency rule: a layer may only use layers above it)
//!
//! ```text
//! util        URL (url crate), text (unicode crates), dates (jiff), user agents
//! model       Article record + serde (de)serialization   ┐
//! config      FetchConfig / SearchConfig validation      ├─ leaf data types
//! error       single Error type                          ┘
//! http        Transport trait + backends (ureq/rustls, mock)
//! html        tolerant document parser (scraper)
//! feeds       Google News, RSS, Bing, Yahoo, DuckDuckGo -> Article
//! extract     JSON-LD, OpenGraph, DOM heuristics
//! fetch       get_article, same-domain crawler, Google URL resolver
//! process     filter, dedupe, cluster, rank, summarize, feed engine
//! export      markdown, json, jsonld, csv, text, RSS/Atom/JSON Feed,
//!             HTML digest, NDJSON
//! cache       plain persistent redb cache, HTTP validators, user profiles,
//!             watchlists (no encryption)
//! index       optional Tantivy full-text index (`index` feature)
//! api         orchestration: fetch / search / stream / discover / sources
//! mcp / ui / serve  feature-gated (`mcp`, `tui`, `serve`) front-ends over `api`
//! ```
//!
//! `process` depends only on leaf types (`model`, `util`, `config`), so it
//! stays offline-testable. `cli`/`mcp`/`ui`/`serve` depend only on `api`.
//!
//! Dependencies are pure-Rust crates only (rustls TLS, no FFI); see
//! `docs/ARCHITECTURE.md` for the Python-to-Rust mapping and migration phases.
//!
//! Layout follows the standard Cargo convention: library modules live
//! directly under `src/`; `src/main.rs` is the CLI binary,
//! `src/bin/rsnews-mcp.rs` the MCP server, integration tests live in
//! `tests/`, benchmarks in `benches/`, and runnable demos in `examples/`.

#![forbid(unsafe_code)]

pub mod api;
pub mod cache;
pub mod config;
pub mod error;
pub mod export;
pub mod extract;
pub mod fetch;
pub mod feeds;
pub mod html;
pub mod http;
#[cfg(feature = "index")]
pub mod index;
pub mod model;
#[cfg(feature = "mcp")]
pub mod mcp;
pub mod pdf;
pub mod process;
#[cfg(feature = "serve")]
pub mod serve;
#[cfg(feature = "tui")]
pub mod ui;
pub mod util;

pub use api::{
    batch_summarize, discover_and_get, fetch, get_article, get_article_with_rules,
    rank_articles, search, search_and_summarize, search_arxiv, search_bluesky,
    search_hackernews, search_pubmed, search_site, search_source, stream_search,
};
pub use cache::{
    load_user_profile, store_user_profile, RedbCache, UserProfile, Watchlist,
    delete_watchlist, list_watchlists, load_watchlist, run_watchlist, save_watchlist,
};
pub use config::{DiscoveryConfig, FetchConfig, SearchConfig};
pub use error::{Error, Result};
pub use export::{
    to_atom, to_csv, to_html_digest, to_html_digest_clusters, to_json, to_json_feed,
    to_jsonld, to_markdown, to_ndjson, to_ndjson_clusters, to_rss, to_text,
};
#[cfg(feature = "index")]
pub use index::{ArticleIndex, IndexQuery};
pub use model::Article;
pub use process::cluster::Cluster;
pub use process::feed_engine::{FeedConfig, FeedEngine};
pub use process::{
    cluster_articles, dedupe_articles, dedupe_articles_near, filter_articles,
    summarize_articles, summarize_text, summarize_with_keywords, NearDedupeOptions,
};
