# Examples

Run from the repository root. Offline examples need nothing; live ones
need internet. On this Windows machine, prefix cargo commands with the
GNU-toolchain env from `docs/ARCHITECTURE.md` (or use a plain
`cargo` where MSVC linking works).

| Example | Shows | Run | Network |
|---|---|---|---|
| `offline_pipeline.rs` | dedupe → rank → cluster → summarize → Markdown export | `cargo run --example offline_pipeline` | No |
| `fetch_and_search.rs` | library API: `fetch` + `search` end-to-end | `cargo run --example fetch_and_search` | Yes |
| `python/offline_export.py` | wrapper `export_file` (all 5 formats) | `uv run --with dist/rsnews-0.1.0-py3-none-win_amd64.whl python examples/python/offline_export.py` | No |
| `python/quickstart.py` | wrapper `search` + `get_article` | `uv run --with dist/rsnews-0.1.0-py3-none-win_amd64.whl python examples/python/quickstart.py` | Yes |
| `cli.ps1` / `cli.sh` | CLI tour: fetch, search, extract, summarize, export | `pwsh -File examples/cli.ps1` / `bash examples/cli.sh` | Yes (export part offline) |
| `bench_feed.rs` / `bench_extract.rs` | Benchmark feed parsing / extraction over local files | `cargo run --release --example bench_feed -- feed.xml 20` | No |\n| `bench_pipeline.rs` | Offline benchmark: dedupe→rank→cluster over a JSON dataset, timed | `cargo run --release --example bench_pipeline -- articles.json 5` | No |

Expected: `offline_pipeline` prints 2 stories (budget cluster with a
similar-coverage entry + monsoon singleton), a 2-sentence summary, and a
Markdown head. `fetch_and_search` prints 3 tech headlines and 3 search
results. The Python offline example writes md/json/jsonld/csv/text into
a temp dir and prints the Markdown.
