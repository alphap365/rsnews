//! Article fetching: single-article retrieval and same-domain crawling.
//!
//! Mirrors `fetch/` in the Python package:
//!
//! - `article`: `get_article(url)` — HTTP fetch + `extract`; failures
//!   degrade to an empty article, never an error.
//! - `crawler`: `crawl_site(...)` — bounded BFS same-domain crawl with
//!   robots.txt support, used by `api::discover_and_get`.
//! - `url_resolver`: Google News redirect decoding + hub/aggregator
//!   classification helpers shared by every feed engine.

pub mod article;
pub mod crawler;
pub mod url_resolver;

pub use article::get_article;
pub use crawler::{
    crawl_many_with_stats, crawl_site, crawl_site_with_stats, discover_sitemap_entries,
    parse_sitemap, CrawlOptions, CrawlStats, SitemapEntry,
};
