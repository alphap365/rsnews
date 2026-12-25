#!/usr/bin/env bash
# CLI smoke tour (bash, Linux/macOS). Needs internet for live commands.
# Usage: bash examples/cli.sh
set -u
BIN="${RSNEWS_BIN:-}"
if [ -z "$BIN" ]; then
  if [ -x target/debug/rsnews ]; then BIN=target/debug/rsnews
  elif [ -x target/release/rsnews ]; then BIN=target/release/rsnews
  else echo "build first: cargo build (see README)" >&2; exit 1; fi
fi

echo "== version =="; "$BIN" --version
echo; echo "== fetch (live, json) =="; "$BIN" fetch --category tech --limit 2 --format json | head -12
echo; echo "== search (live) =="; "$BIN" search "artificial intelligence" --limit 2
echo; echo "== extract (live) =="; "$BIN" extract https://example.com
echo; echo "== summarize (live) =="; "$BIN" summarize https://example.com --sentences 1
echo; echo "== export round-trip (offline) =="
tmp="$(mktemp -d)"
printf '%s' '{"articles":[{"title":"Demo Story","url":"https://x/1","source":"Wire","description":"A demo."}]}' > "$tmp/in.json"
"$BIN" export "$tmp/in.json" --md "$tmp/out.md" --json "$tmp/out.json"
head -6 "$tmp/out.md"
echo; echo "CLI tour done."
