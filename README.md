# rsnews

rsnews searches news sources, downloads articles, extracts their text,
groups related stories together, and exports the result as JSON,
Markdown, feeds, or plain text. It runs as a Rust library, a CLI, a
Python package (which shells out to the same binary), and an MCP
server for agent/IDE clients.

The sources it uses need no API keys: Google News, Bing, Yahoo,
DuckDuckGo, GDELT, direct RSS/Atom feeds, plus Hacker News, Bluesky,
arXiv, and PubMed. All dependencies are pure-Rust crates; TLS uses
rustls.

## Install

With Python (a wheel contains the compiled binary for your platform):

```bash
pip install rsnews    # or: uv pip install rsnews
uvx rsnews --version  # one-off, no install
```

Installing the package also creates `rsnews` and `rsnews-mcp`
commands in your venv's scripts folder. Desktop wheels include every
feature (TUI, HTTP server, full-text index, PDF, MCP server); mobile
wheels (Android/iOS) include only the MCP server and are best-effort —
mobile sandboxes may not let you run a bundled binary at all.

From source:

```bash
cargo build --release                       # CLI + library
cargo build --release --features full       # everything: mcp, tui, serve, index, pdf
cargo build --release --features tui        # just one optional piece
```

## Use

```bash
rsnews fetch --category tech --limit 5
rsnews search "artificial intelligence" --limit 10 --format json
rsnews source hackernews rust
rsnews extract https://example.com/story
rsnews tui                                  # interactive reader (tui feature)
rsnews serve --port 8787                    # HTTP/JSON + SSE API (serve feature)
rsnews search climate --export-rss feed.xml --export-html digest.html
```

Watchlists remember which articles a query has already returned, so
re-running one shows only what's new:

```bash
rsnews watchlist add ai "artificial intelligence"
rsnews watchlist run ai
```

Saved articles can go into a local full-text index (Tantivy) for
offline search:

```bash
rsnews index saved.json
rsnews query "climate policy" --from 2026-01-01
```

In Rust:

```rust
use rsnews::config::SearchConfig;
use rsnews::http::default_client;

let client = default_client();
let config = SearchConfig::new("climate policy");
let stories = rsnews::search(&client, &config, Some("IN"))?;
```

In Python:

```python
import rsnews

stories = rsnews.search("climate policy", country="IN", limit=5)
article = rsnews.get_article("https://example.com/story")
```

The Python functions return plain dicts parsed from the binary's JSON
output. Interactive commands (`tui`, `serve`) are not wrapped — run
the `rsnews` command from your venv instead.

## What it does

- Discovery falls back through Google News, Bing, Yahoo, and
  DuckDuckGo, and can also read a feed URL, an OPML file, or crawl a
  site within robots.txt rules.
- Extraction tries JSON-LD, then OpenGraph, then page heuristics. A
  JSON rules file (CSS selectors per domain) can override fields for
  stubborn sites: `rsnews extract URL --rules rules.json`.
- Processing filters by language, domain, and topic; merges duplicate
  and near-duplicate articles; groups what's left into story clusters;
  ranks by BM25/TF-IDF; and summarizes.
- Responses are cached in a local redb database (including HTTP
  `ETag`/`Last-Modified` validators), so repeated runs are cheaper.
  Set `RSNEWS_NO_CACHE=1` to turn that off.
- Exports: JSON, JSON-LD, CSV, Markdown, text, RSS, Atom, JSON Feed,
  HTML digest, NDJSON.

Optional pieces are Cargo features so the default build stays small:
`mcp` (stdio MCP server, 13 tools), `tui` (terminal reader), `serve`
(local HTTP API with an SSE stream), `index` (Tantivy search), `pdf`
(text extraction from PDF URLs), and `full` (all of them). Without
the feature, the matching subcommand exits with a "rebuild with
--features" error.

Not included, by design: JavaScript rendering, paid news APIs, an
encrypted cache, and anything needing a C/C++ library.

## Docs

- [docs/API.md](docs/API.md) — library functions, CLI flags, Python
  and MCP surfaces.
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — how the code is put
  together, packaging, and benchmark notes.
- [CHANGELOG.md](CHANGELOG.md) — what changed in each release.

## Development

```bash
cargo test                          # offline unit + integration tests
cargo test --features full          # also the feature-gated modules
cargo bench                         # feed / extract / pipeline (no input files needed)
RUST_LOG=debug rsnews fetch -l 3    # tracing goes to stderr
uv sync                             # Python dev tools (ruff, ty, build)
uv run ruff check python scripts
uv run python scripts/build_wheel.py --sdist
```

Releases: set the same version in `Cargo.toml` and `pyproject.toml`,
tag `vX.Y.Z`, and run the Publish workflow. It checks the versions
match and uploads the wheels built by the tag's Build run to PyPI.

Runnable examples are in [examples/](examples/README.md).

## License

MIT or Apache-2.0, at your option. See [LICENSE-MIT](LICENSE-MIT) and
[LICENSE-APACHE](LICENSE-APACHE).
