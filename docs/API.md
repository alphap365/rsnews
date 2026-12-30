# API reference

Every surface works with the same `Article` record. Its JSON shape
(`Article::to_json()` / `Article::from_json()`) is the contract the
CLI, the Python wrapper, and saved exports all share. Cluster records
add `cluster_id/size/score`, `first_seen`/`last_seen`, `sources`, and
`similar_articles`.

## Rust library

Most functions are re-exported at the crate root
(`rsnews::fetch`, `rsnews::Article`, ...). The modules are
`api`, `feeds`, `fetch`, `extract`, `process`, `export`, `cache`,
`http`, `config`, `util`, and `pdf`, plus feature-gated `ui` (`tui`),
`serve` (`serve`), `index` (`index`), and `mcp` (`mcp`).

Acquisition functions take `&Client<T: Transport>`. Use
`http::default_client()` in production and `http::MockTransport` in
tests. `FetchConfig`/`SearchConfig` (with the shared
`DiscoveryConfig`) come from `rsnews::config`; the `api::*` entry
points validate them for you.

| Function | Returns | Notes |
|---|---|---|
| `api::fetch(client, &FetchConfig)` | `Result<Vec<Article>>` | Category/location news, Google → Bing → Yahoo → DDG fallback, then pipeline |
| `api::search(client, &SearchConfig, country)` | `Result<Vec<Article>>` | Google News keyword search (modes, exclusions, date ranges) |
| `api::search_source(client, source, query, limit)` | `Result<Vec<Article>>` | Keyless sources: `hackernews`, `bluesky`, `arxiv`, `pubmed`. Also `search_hackernews` etc. |
| `api::search_gdelt(client, &SearchConfig, &GdeltOptions)` | `Result<Vec<Article>>` | GDELT ArtList search, then pipeline |
| `api::search_site(client, keyword, domain, limit, mode, language, full_content)` | `Vec<Article>` | Google `site:` search, then pipeline |
| `api::discover_and_get(client, url, limit, &DiscoverOptions)` | `Vec<Article>` | RSS discovery first if `prefer_rss`, else sitemap-seeded crawl |
| `api::articles_from_opml(client, xml, per_feed, max)` | `Vec<Article>` | Every feed in an OPML document |
| `api::get_article(client, url, timeout_secs)` | `Article` | Never fails; on error returns an empty article with `url` set. PDF responses are extracted when the `pdf` feature is on |
| `api::get_article_with_rules(client, url, timeout_secs, &SiteRules)` | `Article` | Same, with site rules applied first |
| `api::stream_search(client, SearchConfig, country)` | `Result<SearchStream>` | Polling iterator; each item is the articles that are new in that cycle |
| `feeds::from_rss(client, feed_url, limit, resolve)` | `Vec<Article>` | Fetch and parse one feed directly |

Processing (`rsnews::process`) is pure and offline-testable:

| Function | Purpose |
|---|---|
| `dedupe_articles(articles)` | Merge records with the same normalized URL; union their sources |
| `dedupe_articles_near(articles, &NearDedupeOptions)` | The above, plus SimHash near-duplicates over title+body (`simhash64`, `hamming_distance`) |
| `filter_articles(articles, &FilterOptions)` | Query/topic/exclusion filtering on word boundaries |
| `filter_by_domain(articles, whitelist, blacklist)` | Domain allow/deny; whitelist wins |
| `filter_by_language(articles, lang)` | Drop articles in the wrong language (whatlang); short texts pass through |
| `rank_articles(articles, query, method, search_in, top_k)` | BM25/TF-IDF/basic relevance; sets `rank_score` |
| `sort_articles(articles, by)` | Order by date, relevance, or popularity |
| `cluster_articles(articles, &ClusterOptions)` | Group related stories; `Cluster::cluster_to_article()` flattens one back to an `Article` |
| `summarize_text` / `summarize_with_keywords` | Extractive summary of one text (+ keywords/coverage) |
| `summarize_articles(&[Article])` | One summary for a whole cluster, with cross-source coverage and an MMR redundancy penalty |
| `batch_summarize(client, urls, &BatchOptions)` | Fetch and summarize many URLs on threads |
| `run_pipeline(client, articles, &PipelineOptions)` | The full chain the `api` functions run |
| `feed_engine::FeedEngine::build(articles, limit)` | Clusters ranked by freshness (`FeedConfig` is tunable) |

Extraction: `extract_article(html, url)` (and
`ArticleExtractor::extract`) tries JSON-LD, then OpenGraph, then DOM
heuristics; `fetch::article::article_from_extracted` converts the
result to an `Article`. JSON site rules (`extract::SiteRules`,
loaded with `from_json`/`from_file`) add per-domain CSS selectors —
fields `title`, `author`, `date`, `content`, `description`, `image`,
plus `remove` and `@attr` reads — applied before the standard chain.
With the `pdf` feature, `rsnews::pdf::extract_text(bytes)` extracts
PDF text and `get_article` dispatches on `Content-Type`.

Export (`rsnews::export`): every function returns a `String` and
optionally writes it to a path (parent directories are created).

- `to_json` / `to_json_clusters`, `to_jsonld`, `to_csv`, `to_text`,
  `to_markdown` — the original five formats, each with an articles
  and a clusters variant. Options structs: `JsonOptions`,
  `CsvOptions`, `MarkdownOptions`.
- `to_rss(articles, path, title)`, `to_atom(...)`,
  `to_json_feed(...)` — syndication feeds.
- `to_html_digest(articles, path, title)` and
  `to_html_digest_clusters(clusters, path, title)` — one
  self-contained HTML file, inline CSS.
- `to_ndjson(articles, path, include_internal)` and
  `to_ndjson_clusters(...)` — one JSON object per line.

Cache (`rsnews::cache`): the `FeedCache` trait (`get`, `set`,
`delete`, `keys`) with two backends, `RedbCache::new(path)` for
persistence and `InMemoryCache` for tests/sessions.
`default_cache_path()` honors `RSNEWS_CACHE_DIR`, then
`XDG_CACHE_HOME`/the platform cache dir. User profiles use
`store_user_profile` / `load_user_profile`.

Watchlists live in the cache too (`Watchlist`, `save_watchlist`,
`load_watchlist`, `list_watchlists`, `delete_watchlist`). Running one
with `run_watchlist(client, cache, name, include_all)` returns only
articles whose normalized URL hasn't been seen in earlier runs, and
records the rest as seen.

HTTP (`rsnews::http`): `Client::new(transport)` with a default
user agent and retries; `get` and `post_form` helpers;
`default_client()` (ureq over rustls) and
`default_client_with_cache(cache)`. `Response::text()` decodes the
declared charset. When a cache is attached, successful GET responses
are stored and revalidated with `If-None-Match` /
`If-Modified-Since`; a `304` is answered from the cache. POSTs and
`Cache-Control: no-cache/no-store` responses are never cached. The
default TTL is 24 hours.

Errors are a single `rsnews::Error` behind `Result<T>`:
`Io`, `Json`, `Http { status, url }`, `Transport`, `Parse`,
`Config`, `Unsupported`.

Feature-gated modules:

- `rsnews::index` (`index`): `ArticleIndex::open(dir)` or
  `in_memory()`, `add_articles(&[Article])` (insert-or-update by
  URL), `delete_url(url)`, and `search(query, &IndexQuery)` where
  `IndexQuery` carries `limit` and optional `source`, `language`,
  `category`, `from_date`, `to_date` (YYYY-MM-DD) filters. Hits come
  back as `Article`s with `rank_score` set.
- `rsnews::serve` (`serve`): `serve(Arc<Client>, host, port)` runs a
  blocking HTTP server. `route(client, method, target, body)` is the
  same routing without sockets, which is how it's tested.
- `rsnews::ui` (`tui`): `run_tui(Arc<Client>, &FetchConfig, Option<&str>)`
  opens the interactive reader; the `Option` is an offline JSON file
  to browse instead of fetching live. Live loads and reloads run on
  a background thread, so the UI stays responsive while fetching.

## CLI

```text
rsnews fetch     [--category C] [--location CC] [--limit N] [--language L]
                 [--sort date|relevance|popularity] [--time-limit d|w|m]
                 [--full-content] [--whitelist D] [--blacklist D]
                 [--topic T] [--rank-query Q] [--rank-method M] [--near-dedupe] [output]
rsnews search    <QUERY> [--mode any|all|exact_phrase] [--exclude T]
                 [--start-date/--end-date YYYY-MM-DD] [--country CC]
                 [--stream SECONDS] [fetch flags]
rsnews extract   <URL> [--timeout SECS] [--rules FILE]
rsnews discover  <URL> [--limit N] [--max-pages N] [--max-depth N] [--no-rss] [--full-content]
rsnews search-site <KEYWORD> <DOMAIN> [--limit N] [--mode M] [--language L] [--topic T]
rsnews cluster   (--query Q | --category C) [--threshold F] [--drop-singletons]
                 [--sort-clusters score|size|date] [output]
rsnews summarize (<URL>... | --query Q) [--limit N] [--sentences N] [--workers N]
rsnews source    (hackernews|bluesky|arxiv|pubmed) <QUERY> [--limit N]
rsnews export    <INPUT.json> (--md|--json|--jsonld|--csv|--text|--rss|--atom|--jsonfeed|--html|--ndjson FILE)...
rsnews opml      <INPUT.opml> [--per-feed N] [--limit N]
rsnews watchlist add <NAME> [QUERY] [--source S|--category C] [--limit N] ...
rsnews watchlist list | remove <NAME> | run <NAME> [--all] [output]
rsnews index     <INPUT.json> [--dir DIR]                       # index feature
rsnews query     <QUERY> [--dir DIR] [--limit N] [--source S] [--language L]
                 [--category C] [--from YYYY-MM-DD] [--to YYYY-MM-DD] [output]
rsnews serve     [--host 127.0.0.1] [--port 8787]               # serve feature
rsnews tui       [FILE] [--category C] [--language L] [--sort date|relevance]
rsnews completions (bash|zsh|fish|powershell|elvish)
rsnews man
```

Most commands accept the same output flags: `--format pretty|json`,
`--save FILE` (raw JSON, internal keys included), and one
`--export-*` flag per export format (`--export-md`, `--export-rss`,
...), plus `--export-title` and `--export-all-members`. Defaults for
`category`, `language`, `sort_by`, and `format` can be preset in
`~/.config/open-news/config.json`.

The CLI caches HTTP responses by default
(`RSNEWS_CACHE_DIR` or the platform cache dir; `RSNEWS_NO_CACHE=1`
disables). The index directory is `RSNEWS_INDEX_DIR` or
`<cache dir>/index`. `RUST_LOG=debug` turns on tracing (stderr).

Subcommands belonging to a feature you didn't build (`tui`, `serve`,
`index`, `query`) exit with an "Unsupported" error rather than being
hidden, so scripts fail loudly instead of silently doing nothing.

TUI keys: `j`/`k` or arrows to move, `PgUp`/`PgDn`, `g`/`G` for
top/bottom, `/` to filter (type to narrow by title/source/URL;
`Esc` in the list clears), `Enter` to read (full text is loaded
lazily in the background when the listing has none; the list shows a
live preview pane), `Esc` to go back, `c` to toggle the cluster
view, `r` to reload, `f` to toggle full-content extraction on
reload, `o` to open in the browser, `y` to copy the URL, `e` to
export `rsnews-tui.md` and `rsnews-tui.json` (the filtered view when
a filter is active), `?` for the help overlay, `q` or Ctrl+C to quit.

## Python

`import rsnews` gives you plain functions that run the bundled
binary and parse its JSON. Standard library only; set
`RSNEWS_BINARY` to use a binary you built yourself. Failures raise
`rsnews.RsnewsError`.

| Function | CLI equivalent |
|---|---|
| `fetch(category="general", location=None, limit=10, language=None, sort="date", time_limit="d", full_content=False, whitelist=None, blacklist=None, topic=None, topic_mode="any", rank_query=None, rank_method="auto", timeout=None)` | `fetch` |
| `search(query, mode="any", exclude=None, limit=10, language=None, sort="date", time_limit="d", start_date=None, end_date=None, country=None, full_content=False, whitelist=None, blacklist=None, topic=None, topic_mode="any", rank_query=None, rank_method="auto", timeout=None)` | `search` |
| `get_article(url, timeout=15)` / `extract(...)` | `extract` |
| `discover(url, limit=10, max_pages=None, max_depth=None, no_rss=False, full_content=False, timeout=None)` | `discover` |
| `search_site(keyword, domain, limit=10, mode="any", language=None, full_content=False, topic=None, topic_mode="any", rank_query=None, rank_method="auto", timeout=None)` | `search-site` |
| `cluster(query=None, category=None, ..., threshold=0.75, ...)` | `cluster` |
| `batch_summarize(urls, sentence_count=3, workers=5, timeout=None)`, `search_and_summarize(query, ...)`, `summarize(urls=..., query=...)` | `summarize` |
| `search_source(source, query, limit=10, timeout=None)` | `source` |
| `opml(input_path, per_feed=10, limit=20, timeout=None)` | `opml` |
| `export_file(input_path, md=None, json=None, jsonld=None, csv=None, text=None, rss=None, atom=None, jsonfeed=None, html=None, ndjson=None, title=None, all_members=False, timeout=None)` | `export` |
| `binary_path()` / `mcp_binary_path()` | paths to the bundled binaries (the latter for MCP client configs) |

Everything except `export_file` needs internet. Watchlists, the
index, `serve`, and the TUI are not wrapped — they are interactive or
long-running, so they stay CLI commands (below).

Installing the package also puts `rsnews` and `rsnews-mcp` commands
in your venv's scripts folder, like `ruff` or `ty`. Those forward to
the bundled binaries with the terminal attached, so
`rsnews tui` and `rsnews serve` work from a pip/uv install. Desktop
wheels bundle `--features full` builds; mobile wheels bundle an
`mcp`-only build.

## HTTP service (`serve` feature)

`rsnews serve --host 127.0.0.1 --port 8787` starts a blocking
`tiny_http` server (no async runtime). Each connection runs on its
own thread, which is what lets the SSE stream below coexist with
ordinary requests.

| Route | What it does |
|---|---|
| `GET /` | Service name, version, endpoint list |
| `GET /health` | `{"status": "ok", "version": ...}` |
| `GET /fetch`, `/search`, `/extract`, `/source`, `/discover` | Same parameters as the CLI/query string; also `POST` with a JSON object body using the same keys |
| `GET /stream?q=...&interval=60` | Server-Sent Events. Sends `: connected`, then `event: articles` messages, each a JSON array of newly-seen search results |

Errors are `{"error": "..."}` with a 400/404/405 status as
appropriate. Articles in responses use the standard `Article` JSON
shape.

## MCP server (`rsnews-mcp`, `mcp` feature)

Stdio transport. Tools: `search_news`, `fetch_news`, `get_article`,
`search_site_news`, `discover_site_news`, `summarize_articles`,
`search_and_summarize_news`, `summarize_text_content`,
`summarize_text_with_keywords`, `filter_news`, `rank_news`,
`cluster_news`, `export_news`. One resource,
`open-news://capabilities`, and one prompt, `news_briefing`.
