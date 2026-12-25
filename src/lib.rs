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
//! html        tolerant document parser (scraper in Phase 3)
//! feeds       Google News, RSS, Bing, Yahoo, DuckDuckGo -> Article
//! extract     JSON-LD, OpenGraph, DOM heuristics
//! fetch       get_article, same-domain crawler, Google URL resolver
//! process     filter, dedupe, cluster, rank, summarize, feed engine
//! export      markdown, json, jsonld, csv, text
//! cache       plain persistent redb cache + user profiles (no encryption)
//! api         orchestration: fetch / search / stream / discover
//! mcp / ui    feature-gated (`mcp`, `tui`) front-ends over `api`
//! ```
//!
//! `process` depends only on leaf types (`model`, `util`, `config`), so it
//! stays offline-testable. `cli`/`mcp`/`ui` depend only on `api`.
//!
//! Dependencies are pure-Rust crates only (rustls TLS, no FFI); see
//! `docs/ARCHITECTURE.md` for the Python-to-Rust mapping and migration phases.
//!
//! Layout: library code lives in the `rsnews` module under `src/rsnews/`;
//! this root re-exports its surface (`rsnews::api::…` also reachable as
//! `rsnews::fetch` etc.). Binaries: `src/main.rs` (CLI), `src/bin/rsnews_mcp.rs`.

#![forbid(unsafe_code)]

pub mod rsnews;

pub use rsnews::{
    api, cache, config, error, export, extract, fetch, feeds, html, http, model, process,
    util,
};
#[cfg(feature = "mcp")]
pub use rsnews::mcp;
#[cfg(feature = "tui")]
pub use rsnews::ui;

pub use rsnews::api::{
    batch_summarize, discover_and_get, fetch, get_article, rank_articles, search,
    search_and_summarize, search_site, stream_search,
};
pub use rsnews::cache::{load_user_profile, store_user_profile, RedbCache, UserProfile};
pub use rsnews::config::{DiscoveryConfig, FetchConfig, SearchConfig};
pub use rsnews::error::{Error, Result};
pub use rsnews::export::{to_csv, to_json, to_jsonld, to_markdown, to_text};
pub use rsnews::model::Article;
pub use rsnews::process::cluster::Cluster;
pub use rsnews::process::feed_engine::{FeedConfig, FeedEngine};
pub use rsnews::process::{
    cluster_articles, dedupe_articles, filter_articles, summarize_text, summarize_with_keywords,
};
