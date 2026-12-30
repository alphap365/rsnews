# Architecture

rsnews is a Rust library with three front ends: the `rsnews` CLI, the
Python package (a thin subprocess wrapper around the same binary, one
wheel per platform), and the `rsnews-mcp` MCP server. The work is
always the same shape:

```text
find articles -> fetch pages -> extract text -> process -> export
```

Everything is synchronous. Network-bound stages (Google URL decoding,
full-content enrichment, cluster similarity, batch summaries) fan out
on scoped threads and keep their input order. Tokio appears only in
the MCP binary; the HTTP service uses blocking threads.

One hard rule: pure-Rust dependencies only. TLS is rustls via ureq.
No OpenSSL, libxml, SQLite, or other C/C++ libraries. When a crate
offers an optional C-backed feature we turn it off — for example,
Tantivy is built without its `zstd-sys` compression.

## Layout

```text
src/lib.rs        crate root and re-exports
src/main.rs       the rsnews CLI
src/bin/          rsnews-mcp.rs (MCP server, feature "mcp")
src/<module>.rs   library modules, layered as below
tests/            integration tests (public API only)
benches/          feed / extract / pipeline benchmarks (plain mains)
examples/         small runnable demos
python/rsnews/    stdlib-only wrapper; the binary sits in _bin/
scripts/          build_wheel.py (local wheel build)
.github/          CI: tests, wheel builds, publish
```

Unit tests live next to the code they test. `tests/` only uses the
public API.

## Layers

A module may only use modules above it:

```text
util      URLs, text normalization, dates, user agents
model     the Article record and its JSON shape
config    FetchConfig / SearchConfig, validation
error     one Error type for the whole crate
http      Transport trait; ureq backend (rustls, gzip, redirects,
          retries) and a conditional-GET cache on top of cache::FeedCache
html      a small DOM facade over html5ever/scraper
feeds     Google News, Bing, Yahoo, DuckDuckGo, GDELT, RSS/OPML,
          Hacker News, Bluesky, arXiv, PubMed -> Vec<Article>
extract   JSON-LD, OpenGraph, heuristics, CSS site rules, PDF text
fetch     get_article, a robots-aware same-domain crawler, and
          Google News redirect decoding
process   filters, dedupe (exact and SimHash near-duplicate),
          clustering, ranking, summarizing, the pipeline
export    JSON, JSON-LD, CSV, Markdown, text, RSS, Atom, JSON Feed,
          HTML digest, NDJSON
cache     redb storage (plain JSON + TTL), user profiles, watchlists
api       fetch / search / stream / discover / source orchestration
```

On top of `api` sit the CLI, the MCP server, the TUI (`ui`, ratatui),
and the HTTP service (`serve`, tiny_http + Server-Sent Events). The
Tantivy index (`index`) is standalone: it reads `Article` records and
writes nothing else.

`process` is pure logic over `Article` and is tested offline; only
pipeline enrichment touches the network, through `fetch`.

## Decisions worth knowing

- **Synchronous core.** A blocking client with a small thread pool
  covers every workload we have, and the public API stays simple.
  Async runtimes live only at the edges (MCP).
- **Hand-rolled where it matters.** Extraction heuristics and the
  site-rule selector engine, clustering (a difflib-ratio port with
  cheap prefilters), SimHash near-duplicate detection, ranking,
  summarizing, the crawler, and the feed/digest serializers are ours.
  Parsing, TLS, dates, storage, search, and PDF come from maintained
  pure-Rust crates.
- **No paid APIs.** NewsAPI, Newscatcher, EventRegistry, MediaCloud
  and similar services charge for the data itself, so we don't client
  them. Keyless sources only.
- **Plain cache.** redb holds plain JSON values with TTLs, including
  HTTP validators and watchlist definitions. No encryption, by
  decision.
- **Stable shapes.** `Article::to_json()` output and the `Error`
  enum are public surface; changes there would break the Python
  wrapper and saved exports, so we add rather than rename.

Deliberately out of scope for now: JavaScript rendering (there is no
pure-Rust Playwright equivalent), MCP over HTTP/SSE (stdio only),
WASM/mobile/PyO3 bindings, and neural embeddings. The 0.2.0 changelog
lists what shipped instead.

## Packaging

Rust: `cargo build --release` for the CLI and library,
`--features mcp` adds the server, `--features full` adds everything.

Python wheels bundle both binaries (`rsnews`, `rsnews-mcp`) under
`rsnews/_bin/`. Desktop wheels (Windows, macOS universal2, Linux
glibc/musl) are built `--features full`; Android and iOS wheels use
`--features mcp` only and are best-effort — mobile sandboxes may
refuse to execute a bundled binary, in which case `RSNEWS_BINARY`
can point at one you built yourself.

`[project.scripts]` in `pyproject.toml` creates `rsnews` and
`rsnews-mcp` commands in the venv when the package is installed with
pip or uv. The Python shims forward arguments to the bundled binaries
and inherit the terminal, so `rsnews tui` works from a venv install.

Wheel tags: `win_amd64`, `win_arm64`, `win32`,
`macosx_11_0_universal2`, `manylinux2014_*`, `musllinux_1_2_*`,
`android_24_*`, `ios_17_0_*`. Building wheels locally is
`scripts/build_wheel.py`; the full per-platform matrix is
`.github/workflows/build.yml`, which also stamps the platform tag.
The same workflow builds the macOS universal binary with `lipo`, the
musl binaries with cargo-zigbuild, and the mobile binaries with the
NDK/Xcode clang wrappers (ring's C build needs `CC_<target>` set, not
just the rustc linker).

Publishing is manual: bump `Cargo.toml` and `pyproject.toml` to the
same version, tag `vX.Y.Z` (pre-releases are rejected), then run the
Publish workflow. It verifies tag == both versions and uploads the
already-built artifacts to PyPI via trusted publishing. Wheels are
always built from the source tree, never from the sdist — the sdist
excludes `_bin/`. The same dispatch also publishes
the crate to crates.io (first publish needs a classic crates.io
token to claim the name, after which it can switch to GitHub OIDC
trusted publishing).

## Benchmarks

`cargo bench` at the repo root runs all three benches with generated
sample data (a 300-item feed, a sample article page, 300 synthetic
articles). Pass a file to use your own:

```bash
cargo bench --bench feed -- myfeed.xml 50
cargo bench --bench extract -- page.html https://example.com/a 50
cargo bench --bench pipeline -- articles.json 10
```

Older comparisons, measured in December 2026 on one Windows machine
against the Python libraries we replaced (same corpus; treat as
orientation, not gospel):

| Workload | rsnews | Comparison |
|---|---|---|
| Parse 300-item RSS feed | 3.8 ms | feedparser 75 ms |
| Extract one article | 8.5 ms | trafilatura 43 ms, goose3 138 ms |
| Offline pipeline, 300 articles | 164 ms/iter | previous Python code 2,495 ms |
| Live Google search, 5 results | ~3.3 s, URLs decoded | gnews 5.8 s (no decode) |

## Development notes

```bash
cargo test                               # offline
cargo test --features full
cargo check --features full --all-targets
uv sync                                  # dev tools: ruff, ty, build
uv run ruff check python scripts
uv run ty check
cargo test live_get -- --ignored         # one live HTTPS smoke test
```

Dev caches are unified under `.cache/` (`UV_CACHE_DIR=.cache/uv`,
`TY_CACHE_DIR=.cache/ty`, ruff's `cache-dir=.cache/ruff`). On Windows
the GNU toolchain + MinGW setup used locally is described in git
history; elsewhere plain `cargo` works.
