# Changelog

All notable changes to rsnews are recorded here. Format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions
follow [Semantic Versioning](https://semver.org/).

## [0.1.1] - 2026-12-25

### Added

- Parallelism throughout the sync core: parallel Google decode
  resolution, pipeline enrichment (scoped threads), and cluster
  similarity (order-preserving).
- Faster cluster prefilters (exact quick-ratio/length bounds) and
  byte-scan decode-parameter extraction; two-phase Google decode
  (embedded-token first, online only for final stories) with the
  direct final-page URL.
- JSON-LD publish-date selection prefers the earliest plausible
  article-block `datePublished`.

### Performance

- Offline pipeline vs Python implementation: ~15x (164 ms vs
  2,495 ms per iteration on the 300-article benchmark).
- Live Google search: ~3.3s median with publisher URLs decoded.

## [0.1.0] - 2026-12-25

First standalone release of the pure-Rust news toolkit.

### Added

- **Discovery**: Google News top/topic/search feeds (locale, date
  ranges, `when:`), Bing News (HTML + RSS), Yahoo News, DuckDuckGo HTML,
  GDELT Doc API (ArtList, throttled), RSS/Atom/RDF/JSON feeds, OPML
  import/export, RSS auto-discovery, sitemap seeding (robots/index,
  `lastmod`-sorted), Google News redirect decoding (embedded-token +
  online batchexecute, direct final-page URL, parallel finalists)
- **Fetching**: ureq/rustls transport with retries and connection
  reuse; blocking BFS crawler with robots.txt; charset-aware decoding
  (Latin-1/Shift-JIS/GBK/UTF-16 via `encoding_rs`)
- **Extraction**: JSON-LD (earliest plausible `datePublished` wins),
  OpenGraph/meta, DOM-heuristic strategies over html5ever; authors,
  dates, images/videos, keywords, language, canonical, aggregator
  source resolution
- **Processing**: language guard (whatlang), domain/token/topic
  filters, exact-URL dedupe, story clustering (difflib-ratio port with
  quick-ratio prefilters, parallel similarity), BM25/TF-IDF ranking,
  extractive summarizer + keywords, batch summarize (threaded),
  generic freshness feed engine, full-content enrichment (parallel),
  `stream_search` polling
- **Interfaces**: Rust library (`fetch/search/get_article/discover/
  search_site/stream_search/…`), CLI (fetch, search, extract, discover,
  search-site, cluster, summarize, export, opml), Python wrapper
  package with bundled per-platform binary, MCP server `rsnews-mcp`
  (13 tools + capabilities resource + briefing prompt, feature `mcp`)
- **Cache**: `FeedCache` trait, in-memory and persistent plain-`redb`
  backends with TTL/stats/purge, user profiles
- **Export**: schema-versioned JSON, JSON-LD ItemList, CSV, Markdown
  (TOC/slugs), plain text — for articles and clusters
- **Packaging/CI**: platform wheels (Windows/macOS/Linux, Android/iOS
  best-effort) + sdist via uv-native GitHub workflows; Python ≥3.11

### Performance (measured, same machine/corpus)

- Feed parsing ~20× feedparser; extraction ~5× trafilatura;
  offline processing pipeline ~15× the Python implementation;
  live Google search ~3.3s with publisher URLs decoded

- **Licensing**: dual MIT / Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`)

### Removed / deferred

- TUI (stub), JS rendering, `stream_fetch`, personalized feeds —
  deliberately cut before 0.1.0 (see `docs/ARCHITECTURE.md`)
