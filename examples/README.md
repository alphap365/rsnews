# Examples

Run from the repository root. The offline examples need nothing; the
live ones need internet.

| Example | What it shows | Run | Network |
|---|---|---|---|
| `offline_pipeline.rs` | dedupe → rank → cluster → summarize → Markdown | `cargo run --example offline_pipeline` | No |
| `fetch_and_search.rs` | library API: `fetch` + `search` end to end | `cargo run --example fetch_and_search` | Yes |
| `python/offline_export.py` | wrapper `export_file` in every format | `uv run --with dist/*.whl python examples/python/offline_export.py` | No |
| `python/quickstart.py` | wrapper `search` + `get_article` | `uv run --with dist/*.whl python examples/python/quickstart.py` | Yes |
| `cli.ps1` / `cli.sh` | CLI tour: fetch, search, extract, summarize, export | `pwsh -File examples/cli.ps1` / `bash examples/cli.sh` | Mostly |

Expected output: `offline_pipeline` prints two stories (a budget
cluster with a similar-coverage link, and a monsoon singleton), a
two-sentence summary, and the start of a Markdown export.
`fetch_and_search` prints three tech headlines and three search
results. The Python offline example writes every export format to a
temp directory and prints the Markdown one.
