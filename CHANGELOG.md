# Changelog

Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/);
versions follow [Semantic Versioning](https://semver.org/).

## [0.2.0] - 2026-12-28

A feature release. The core API and the `Article` JSON shape are
unchanged; new dependencies sit behind Cargo features (`tui`, `serve`,
`index`, `pdf`, and `full` for all of them).

### Added

- Terminal reader (`rsnews tui`, `tui` feature): article list,
  reader view, story clusters, reload, export to Markdown/JSON, and
  offline browsing of a saved JSON file.
- HTTP service (`rsnews serve`, `serve` feature): JSON endpoints for
  fetch/search/extract/source/discover (GET, or POST with a JSON
  body) plus an SSE stream of new search results at `/stream`.
- Full-text index (`index` feature): Tantivy-backed `ArticleIndex`
  with URL-keyed updates and source/language/category/date filters,
  exposed as `rsnews index FILE` and `rsnews query QUERY`. Tantivy
  is built without its C `zstd-sys` dependency.
- Watchlists (`rsnews watchlist add|list|remove|run`): saved queries
  stored in the cache; `run` returns only articles not seen before.
- Four more keyless sources — Hacker News, Bluesky, arXiv, PubMed —
  via `api::search_source` and `rsnews source NAME QUERY`.
- Conditional HTTP caching: `Client::with_cache` keeps ETag and
  Last-Modified responses in redb and answers `304`s from cache. The
  CLI enables it by default (`RSNEWS_NO_CACHE=1` turns it off).
- Near-duplicate detection (`dedupe_articles_near`, CLI
  `--near-dedupe`): 64-bit SimHash with LSH banding, on top of exact
  URL dedupe.
- Multi-article summaries: `summarize_articles` returns a
  `ClusterSummary` with cross-source coverage.
- Declarative extraction rules: JSON `SiteRules` with CSS selectors
  (including `@attr` reads and removals), used via
  `extract --rules FILE` or `api::get_article_with_rules`.
- PDF text extraction (`pdf` feature), selected by `Content-Type`.
- New exports: RSS 2.0, Atom, JSON Feed, a self-contained HTML
  digest (articles or clusters), and NDJSON. Available as
  `--export-*` flags everywhere and as `--rss` etc. on
  `rsnews export`.
- Tracing: `RUST_LOG` filtering (default `warn`), spans in the `api`
  functions, debug events for HTTP cache hits and retries.
- `rsnews completions SHELL` and `rsnews man`; crate metadata
  (keywords, categories, docs.rs all-features).
- Python: installs now create `rsnews` and `rsnews-mcp` commands in
  the venv (like `ruff`/`ty`), wheels bundle both binaries (desktop
  wheels are `--features full`, mobile ones `mcp`-only), and
  `rsnews.mcp_binary_path()` returns the bundled MCP server path.

### Changed

- `FeedCache` grows `keys(namespace)` (default: empty);
  `InMemoryCache::delete` and `RedbCache::delete` now report whether
  a key existed.
- Google News feed/search descriptions are now stored as plain text
  (HTML stripped, whitespace collapsed) instead of raw markup; the
  TUI reader also strips tags when falling back to a description.
- Extraction hardening (from trafilatura/newspaper/feedparser):
  schema.org microdata strategy between JSON-LD and OpenGraph,
  duplicate-paragraph removal in extracted text, and parsed
  `published_ts` populated on feed articles for date sorting.
- TUI: live filter (`/`), split list/preview pane, help overlay
  (`?`), open-in-browser (`o`), copy URL (`y`), and a full-content
  reload toggle (`f`); exports respect the active filter.
- TUI reader now loads full article text lazily in the background
  when opened (listings are metadata-only); when extraction fails it
  labels the feed description instead of presenting it as the body.
- Benches need no input files anymore; `cargo bench` uses generated
  sample data, and a file argument still overrides it.
- Docs slimmed down: the roadmap survey and the per-platform build
  recipes were removed (the CI workflow is the build recipe now).

### Deferred

Not in this release: WASM/WASI builds, neural embeddings and
semantic clustering, mobile/PyO3 bindings, MCP over HTTP/SSE, a
scheduler/daemon, WebSub and notifications, JS rendering, paid news
APIs, and an encrypted cache.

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
