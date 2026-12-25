# rsnews API reference

All surfaces share the same `Article` record and JSON shape
(`Article::to_json()` / `Article::from_json()`; cluster records add
`cluster_id/size/score`, `first_seen/last_seen`, `sources`, and
`similar_articles`).

## Rust library

Crate root re-exports (`rsnews::fetch`, `rsnews::Article`, …) plus
modules `rsnews::api`, `::feeds`, `::fetch`, `::extract`, `::process`,
`::export`, `::cache`, `::http`, `::config`, `::util`.

### Acquisition (all take `&Client<T: Transport>`; use `http::default_client()`)

| Function | Returns | Notes |
|---|---|---|
| `api::fetch(client, &FetchConfig)` | `Result<Vec<Article>>` | Category/location via Google→Bing→Yahoo→DDG fallback chain, then pipeline |
| `api::search(client, &SearchConfig, country)` | `Result<Vec<Article>>` | Google News keyword search (modes, exclusions, date ranges) |
| `api::search_gdelt(client, &SearchConfig, &GdeltOptions)` | `Result<Vec<Article>>` | GDELT ArtList search, then pipeline |
| `api::search_site(client, keyword, domain, limit, query_mode, language, full_content)` | `Vec<Article>` | Google `site:` search + pipeline |
| `api::discover_and_get(client, url, limit, &DiscoverOptions)` | `Vec<Article>` | RSS first (if `prefer_rss`), else sitemap-seeded crawl; then pipeline |
| `api::articles_from_opml(client, xml, per_feed_limit, max_results)` | `Vec<Article>` | Every feed in an OPML document, then pipeline |
| `api::get_article(client, url, timeout_secs)` | `Article` | Never fails: HTTP/extract failure → empty article with `url` set |
| `api::stream_search(client, SearchConfig, country)` | `Result<SearchStream>` | Polling iterator yielding new stories per cycle |
| `feeds::from_rss(client, feed_url, limit, resolve_google_urls)` | `Vec<Article>` | Direct feed fetch/parse |
| `feeds::discover_rss_feed(client, website_url, timeout_secs)` | `Option<String>` | Advertised feed discovery |
| `feeds::opml::{parse_opml, to_opml}` | `Vec<FeedRef>` / `String` | OPML parse/export (pure) |
| `feeds::gdelt::search_raw(client, query, max, &GdeltOptions)` | `Vec<Article>` | Raw GDELT results (pre-pipeline) |
| `fetch::crawl_site(client, url, &CrawlOptions)` | `Vec<Article>` | Robots-aware BFS crawl; `crawl_many_with_stats` for seeds |

Configs: `FetchConfig`/`SearchConfig` (with shared `DiscoveryConfig`)
from `rsnews::config`; call `.validate()?` before use — `api::*`
entry points validate for you.

### Processing (`rsnews::process`, pure/offline-testable)

| Function | Purpose |
|---|---|
| `dedupe_articles(Vec<Article>)` | Merge exact normalized-URL records, union sources |
| `filter_articles(Vec<Article>, &FilterOptions)` | Query/topic/exclusion word-boundary filtering |
| `filter_by_domain(articles, whitelist, blacklist)` | Domain allow/deny (whitelist wins) |
| `filter_by_language(articles, Option<&str>)` | Language guard (whatlang) |
| `rank_articles(articles, query, method, search_in, top_k)` | BM25/TF-IDF/basic relevance, sets `rank_score` |
| `sort_articles(articles, sort_by)` | date/relevance/popularity ordering |
| `cluster_articles(articles, &ClusterOptions) -> Vec<Cluster>` | Story grouping; `Cluster::cluster_to_article()` flattens |
| `summarize_text(text, sentences)` / `summarize_with_keywords(text, sentences, top_words)` | Extractive summary (+keywords/coverage) |
| `batch_summarize(client, urls, &BatchOptions)` | Threaded fetch+summarize per URL |
| `run_pipeline(client, articles, &PipelineOptions)` | Full chain: filters → dedupe → (body filter/enrich) → cluster → enrich |
| `feed_engine::FeedEngine::build(articles, limit)` | Cluster + freshness ranking (`FeedConfig` tunable) |

### Extraction (`rsnews::extract`)

`extract_article(html, url) -> ExtractedArticle` and
`ArticleExtractor::{extract, extract_at}` run JSON-LD → OpenGraph →
heuristic strategies. `fetch::article::article_from_extracted(url, &e)`
converts to the shared `Article`.

### Export (`rsnews::export`)

`to_json`, `to_jsonld`, `to_csv`, `to_text`, `to_markdown` —
each in an `_<thing>` (articles) and `_<thing>_clusters` variant,
returning serialized `String` and optionally writing to a path:
`to_json(&[Article], Option<&Path>, &JsonOptions)`,
`to_jsonld(&[Article], Option<&Path>)`,
`to_csv(&[Article], Option<&Path>, &CsvOptions)`,
`to_text(&[Article], Option<&Path>, include_text, max_chars)`,
`to_markdown(&[Article], Option<&Path>, &MarkdownOptions)`.

### Cache (`rsnews::cache`)

Trait `FeedCache { get(namespace,key) -> Option<Value>;
set(namespace,key,Value,ttl); delete(...) -> bool }` with backends
`RedbCache::new(path)` (persistent) and `InMemoryCache`.
`UserProfile` + `store_user_profile` / `load_user_profile`.

### HTTP (`rsnews::http`)

`Transport` trait (`send(&Request) -> Result<Response>`),
`Client<T>` (default UA, retries, `get`, `post_form`),
`default_client() -> Client<UreqTransport>`, `MockTransport` for tests.
`Response::text()` decode honors Content-Type charset.

Errors: single `rsnews::Error` (`Io`, `Json`, `Http{status,url}`,
`Transport`, `Parse`, `Config`, `Unsupported`) behind `Result<T>`.

## CLI

```
rsnews fetch    [--category C] [--location CC] [--limit N] [--language L]
                [--sort date|relevance|popularity] [--time-limit d|w|m]
                [--full-content] [--whitelist D] [--blacklist D]
                [--topic T] [--rank-query Q] [--rank-method M] [output flags]
rsnews search   <QUERY> [--mode any|all|exact_phrase] [--exclude T]
                [--start-date/--end-date YYYY-MM-DD] [--country CC]
                [--stream SECONDS] [fetch flags…]
rsnews extract  <URL> [--timeout SECS]
rsnews discover <URL> [--limit N] [--max-pages N] [--max-depth N] [--no-rss] [--full-content]
rsnews search-site <KEYWORD> <DOMAIN> [--limit N] [--mode …] [--language L] [--topic …]
rsnews cluster  (--query Q | --category C) [--location CC] [--threshold F]
                [--drop-singletons] [--sort-clusters score|size|date] …
rsnews summarize (<URL>… | --query Q) [--limit N] [--sentences N] [--workers N]
rsnews export   <INPUT.json> (--md|--json|--jsonld|--csv|--text FILE)…
rsnews opml     <INPUT.opml> [--per-feed N] [--limit N]
```

Shared output flags on most commands: `--format pretty|json`, `--save
FILE`, `--export-md/-json/-jsonld/-csv/-text FILE`, `--export-title`,
`--export-all-members`. Defaults can come from
`~/.config/open-news/config.json` (`category`, `language`, `sort_by`,
`format`).

## Python wrapper (`import rsnews`)

Stdlib-only; each call runs the bundled binary and parses its JSON.
Set `RSNEWS_BINARY` to override the binary path.

| Function | Mirrors |
|---|---|
| `fetch(category, location, limit, language, sort, time_limit, full_content, whitelist, blacklist, topic, topic_mode, rank_query, rank_method, timeout=None)` | CLI `fetch` |
| `search(query, mode, exclude, limit, language, sort, time_limit, start_date, end_date, country, full_content, whitelist, blacklist, topic, topic_mode, rank_query, rank_method, timeout=None)` | CLI `search` |
| `get_article(url, timeout=15)` / `extract(url, timeout=15)` | CLI `extract` |
| `discover(url, limit, max_pages, max_depth, no_rss, full_content, timeout=None)` | CLI `discover` |
| `search_site(keyword, domain, limit, mode, language, full_content, topic, topic_mode, rank_query, rank_method, timeout=None)` | CLI `search-site` |
| `cluster(query=None, category=None, …, threshold=0.75, …)` | CLI `cluster` |
| `batch_summarize(urls, sentence_count=3, workers=5, timeout=None)` / `search_and_summarize(query, …)` / `summarize(urls=…, query=…)` | CLI `summarize` |
| `opml(input_path, per_feed=10, limit=20, timeout=None)` | CLI `opml` |
| `export_file(input_path, md=…, json=…, jsonld=…, csv=…, text=…, title=…, all_members=False)` | CLI `export` |
| `binary_path()` | Resolved bundled binary path |

Failures raise `rsnews.RsnewsError`. Internet is required for
fetch/search/extract/discover/summarize/opml; `export_file` is offline.

## MCP server (`rsnews-mcp`, `--features mcp`)

Stdio transport. Tools: `search_news`, `fetch_news`, `get_article`,
`search_site_news`, `discover_site_news`, `summarize_articles`,
`search_and_summarize_news`, `summarize_text_content`,
`summarize_text_with_keywords`, `filter_news`, `rank_news`,
`cluster_news`, `export_news`. Resource: `open-news://capabilities`.
Prompt: `news_briefing` (query, country, max_articles).
