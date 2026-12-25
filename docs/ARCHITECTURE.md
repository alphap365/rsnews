# rsnews architecture

rsnews is a standalone, pure-Rust news toolkit: **discovery → fetching →
article extraction → processing → export**, exposed as a Rust library,
a CLI (`rsnews`), a Python wrapper package (same name, binary bundled
per platform wheel), and an MCP server (`rsnews-mcp`, feature `mcp`).
Rule: pure-Rust crates only — rustls TLS, no OpenSSL/libxml FFI.

## Project structure

```
src/rsnews/     Library modules (layered, below)
src/lib.rs      Thin crate root re-exporting the module surface
src/main.rs     CLI binary (`rsnews`)
src/bin/        MCP server binary (`rsnews-mcp`, feature `mcp`)
python/rsnews/  Python wrapper package (stdlib-only; bundles the binary)
examples/       Runnable demos (Rust cargo examples, Python, CLI tours)
scripts/        Wheel build helper
docs/           This file
.github/        CI tests + platform wheel builds
```

## Layering

A layer may only use layers above it:

```
util        URL (url crate), text (unicode crates), dates (jiff), user agents
model       Article record + JSON shape
config      FetchConfig / SearchConfig validation
error       single Error type
http        Transport trait (blocking ureq/rustls, gzip, redirects, retries)
html        html5ever DOM flattened into an arena facade (scraper)
feeds       Google News, Bing, Yahoo, DuckDuckGo, GDELT, RSS/OPML -> Article
extract     JSON-LD, OpenGraph, DOM-heuristic strategies
fetch       get_article, same-domain crawler, Google URL resolver
process     filters, dedupe, cluster, rank, summarize, pipeline, feed engine
export      JSON, JSON-LD, CSV, Markdown, plain text
cache       plain redb cache (JSON + TTL) and user profiles — no encryption
api         orchestration: fetch / search / stream_search / discover
front-ends  CLI (src/main.rs), MCP (src/bin), Python wrapper (subprocess+JSON)
```

`process` is pure logic over `Article` (offline-testable) except
`pipeline` enrichment via `fetch::article`. The core is synchronous;
network stages parallelize with scoped threads (Google decode,
enrichment, cluster similarity, batch summarize) — order-preserving,
no tokio outside the MCP binary.

## Data flow

```
fetch/search ──► raw Articles (tiered fallback chain, env-skippable)
discover ──────► RSS discovery → sitemap seeds → BFS crawl (robots.txt)
extract ───────► ExtractedArticle → Article (get_article)
process ───────► language/domain/token filters → dedupe → cluster stories
                 → representative + similar_articles + cluster fields
export ────────► serialized string (+ optional file write)
```

Google News URLs decode in two phases: embedded-token decode is free at
the raw stage; online batchexecute decode (direct final-page URL,
byte-scan parameter extraction) runs in parallel only for final
pipeline stories. Undecodable links fall back to the raw URL.

## Key decisions

- **Sync core + scoped threads** over async: simpler API, ureq blocking
  client pools connections across threads; tokio only in `rsnews-mcp`.
- **Hand-rolled only where it differentiates**: extraction heuristics,
  clustering (difflib-ratio port with exact quick-ratio prefilters),
  rank/filters/summarizer, crawler. Everything else is a maintained
  pure-Rust crate (serde_json, url, jiff, scraper, feed-rs, lingua→
  whatlang for size, redb, rmcp).
- **No encryption by decision**: cache values are plain JSON in redb.
- **No paid APIs**: NewsAPI/Newscatcher/EventRegistry/MediaCloud/
  SearchApi are deliberately not client-ed — data access there is the
  paid part. Keyless sources only (Google/Bing/Yahoo/DDG/GDELT).
- **Deferred**: TUI (stub), JS rendering (removed — no pure-Rust
  Playwright equivalent), personalized feeds, `stream_fetch`.

## Packaging & distribution

- Rust: `cargo build --release` (+ `--features mcp` for the server).
- Python: platform wheels (`py3-none-<plat>`, Python ≥3.11) bundle the
  matching `rsnews` binary under `rsnews/_bin/`; the wrapper is
  stdlib-only subprocess+JSON. Built by `scripts/build_wheel.py`
  locally and by `.github/workflows/build.yml` in CI on
  `v*` tags / manual dispatch:

  | Platform | Arch | Wheel tag |
  |---|---|---|
  | Windows | x86_64 / ARM64 / x86 | `win_amd64` / `win_arm64` / `win32` |
  | macOS | universal2 (x86_64 + arm64, min 11.0) | `macosx_11_0_universal2` |
  | Linux glibc | x86_64, aarch64, armv7l, i686, ppc64le, s390x | `manylinux2014_*` |
  | Linux musl | x86_64, aarch64, armv7l, i686 | `musllinux_1_2_*` |
  | Android | arm64-v8a, armeabi-v7a, x86_64, x86 (API 24+) | `android_24_*` |
  | iOS | arm64 device, arm64+x86_64 simulator (17.0+) | `ios_17_0_arm64_iphoneos`, `ios_17_0_*_iphonesimulator` |

  Android/iOS legs are best-effort CI artifacts: mobile sandboxes may
  block executing a bundled binary from package data (Termux on Android
  works via `RSNEWS_BINARY`; iOS apps would need the binary embedded
  through the host app). Native legs smoke-test the wheel in CI;
  cross/mobile legs verify wheel contents only.

Exact per-platform recipes: [BUILDING.md](BUILDING.md).

Publishing (`publish.yml`, manual dispatch with tag + build run_id
inputs; PyPI only — the first release goes straight to PyPI): validates
tag == pyproject == Cargo.toml version (pre-releases rejected), then
uploads that Build run's already-built artifacts via PyPI trusted
publishing (environment `pypi` gates the upload) — no rebuild at
publish time. The same tag/version check runs inside `build.yml` legs
on tag pushes, and CI checks pyproject/Cargo agreement on every
push/PR.

## Benchmarks (summary)

Same-corpus measurements vs Python counterparts/free libraries
(details and methodology in git history of this file's predecessor;
rerun via `examples/bench_*.rs`):

- Feed parsing (300 items): rsnews 3.8ms vs feedparser 75ms
- Extraction (CIO article): rsnews 8.5ms vs trafilatura 43ms,
  goose3 138ms, newspaper4k 418ms (full text + metadata)
- Offline pipeline (300 articles): rsnews 164ms/iter vs Python 2,495ms
- Live Google search (5): rsnews ~3.3s decoded vs gnews 5.8s raw,
  pygooglenews 2.0s raw (no decode)

## Development

```bash
cargo test                                        # Rust unit tests (offline)
uv sync                                           # dev tools: ruff, ty, build
uv run ruff check python scripts setup.py examples/python
uv run ty check
uv run python scripts/build_wheel.py --sdist      # platform wheel + sdist
cargo test live_get -- --ignored                  # live HTTPS smoke test
```

Unified local caches under `.cache/` (`UV_CACHE_DIR=.cache/uv`,
`TY_CACHE_DIR=.cache/ty`, `PYTHONPYCACHEPREFIX=.cache/pycache`, ruff
`cache-dir=.cache/ruff`). On this Windows machine cargo needs the GNU
toolchain + MinGW env (see `README.md` development notes in git
history / CI for the portable form: plain `cargo test` elsewhere).
