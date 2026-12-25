# rsnews

**A pure-Rust news toolkit — discovery → extraction → processing → export —
with a CLI, a Python wrapper, and an MCP server. No API keys for the core
paths, and faster than the Python libraries it was benchmarked against.**

```
discover ─► fetch ─► extract ─► process ─► export
 (Google/    (RSS,     (JSON-LD/  (filter,    (JSON/JSON-LD,
  Bing/Yahoo/ feeds,    OG/meta/   dedupe,     CSV/Markdown/
  DDG/GDELT,  crawl,    heuristic) cluster,   text)
  OPML,       sitemap)             rank,
  sitemaps)                        summarize)
```

## Benchmarks

Measured on the same machine/corpus (methodology in
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#benchmarks-free-libraries-only-2026-12-25-this-machine)):

| Workload | rsnews | Comparison |
|---|---|---|
| Parse 300-item RSS | **3.8 ms** | feedparser 75 ms (~20×) |
| Extract a news article | **8.5 ms** | trafilatura 43 ms · goose3 138 ms · newspaper4k 418 ms |
| Offline pipeline (dedupe→rank→cluster) | **164 ms/iter** | Python implementation 2,495 ms (~15×) |
| Live Google search (5 results) | **~3.3 s, publisher URLs decoded** | gnews 5.8 s raw · pygooglenews 2.0 s raw (no decode) |

## Features

- **Discovery**: Google News (topics/locale/search operators), Bing
  (HTML+RSS), Yahoo, DuckDuckGo HTML fallback chain; GDELT Doc API;
  RSS/Atom/RDF/JSON feeds, RSS auto-discovery, OPML import/export,
  sitemap seeding; Google redirect decoding (embedded + online tiers)
- **Extraction**: JSON-LD → OpenGraph → DOM heuristics over html5ever;
  charset-aware HTTP (ureq + rustls, gzip, retries); robots-aware
  same-domain crawler
- **Processing**: language guard, domain/token/topic filters, exact-URL
  dedupe, story clustering, BM25/TF-IDF ranking, extractive summaries,
  parallel full-content enrichment, streaming search
- **Interfaces**: Rust library, CLI (`fetch search extract discover
  search-site cluster summarize export opml`), Python package, MCP
  server (`rsnews-mcp`, 13 tools)
- **Cache**: plain persistent redb cache (JSON + TTL) behind a trait,
  plus in-memory backend; user profiles

Everything runs on pure-Rust crates (rustls TLS, no FFI). Paid-API
clients (NewsAPI, Newscatcher, EventRegistry, MediaCloud) are
deliberately out of scope — see the free-vs-paid survey in
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## Install

```bash
pip install rsnews                 # Python wrapper (per-platform wheel, binary bundled)
uvx rsnews --version               # or one-off via uvx
cargo build --release              # Rust CLI + library
cargo build --release --features mcp   # + rsnews-mcp server
```

Python ≥ 3.11. Windows/macOS/Linux wheels (arm64 + x86_64); Android/iOS
wheels are CI-built best-effort (see architecture doc for sandbox notes).

## Quickstart

```bash
rsnews fetch --category tech --limit 5
rsnews search "artificial intelligence" --limit 10 --format json
rsnews extract https://example.com/story
```

```rust
use rsnews::config::SearchConfig;
use rsnews::http::default_client;

let client = default_client();
let config = SearchConfig::new("climate policy");
let stories = rsnews::search(&client, &config, Some("IN"))?;
```

```python
import rsnews

stories = rsnews.search("climate policy", country="IN", limit=5)
article = rsnews.get_article("https://example.com/story")
clusters = rsnews.cluster(query="budget", threshold=0.75)
```

Runnable demos live in [examples/](examples/README.md) (offline pipeline,
live fetch/search, Python scripts, CLI tours).

## Documentation

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — system design, layering,
  dependency survey (free-to-build vs paid-API), benchmarks, packaging
- [docs/BUILDING.md](docs/BUILDING.md) — exact per-platform build recipes
- [docs/API.md](docs/API.md) — Rust library, CLI, Python wrapper, and MCP
  tool reference
- [CHANGELOG.md](CHANGELOG.md) — release history

## Development

```bash
cargo test                                        # Rust unit tests (offline)
uv sync                                           # dev tools: ruff, ty, build
uv run ruff check python scripts setup.py examples/python
uv run ty check
uv run python scripts/build_wheel.py --sdist      # platform wheel + sdist
```

Releases: bump versions in `pyproject.toml` + `Cargo.toml`, tag `vX.Y.Z`,
then run the **Publish** workflow (validates tag↔versions, builds all
platform wheels from the tag, uploads to PyPI via trusted publishing).

## License

Dual-licensed under MIT ([LICENSE-MIT](LICENSE-MIT)) or Apache-2.0
([LICENSE-APACHE](LICENSE-APACHE)), at your option.
