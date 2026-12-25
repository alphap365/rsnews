"""Offline wrapper demo: export a saved JSON file to md/json/csv/text.

No network. Prerequisite: the wheel installed (or RSNEWS_BINARY set):
    uv run --with ./dist/rsnews-0.1.0-py3-none-win_amd64.whl \
        python examples/python/offline_export.py
"""

import json
import tempfile
from pathlib import Path

import rsnews

SAMPLE = {
    "articles": [
        {
            "title": "Union budget presented amid opposition walkout",
            "url": "https://example.com/budget",
            "source": "Example News",
            "description": "The finance minister presented the annual budget on Tuesday.",
            "published": "2026-08-01T10:00:00Z",
            "authors": ["Jane Doe"],
        }
    ]
}


def main() -> None:
    tmp = Path(tempfile.mkdtemp(prefix="rsnews-offline-"))
    input_path = tmp / "in.json"
    input_path.write_text(json.dumps(SAMPLE), encoding="utf-8")

    written = rsnews.export_file(
        input_path,
        md=tmp / "out.md",
        json=tmp / "out.json",
        jsonld=tmp / "out.jsonld",
        csv=tmp / "out.csv",
        text=tmp / "out.txt",
    )
    print("wrote:", written)
    print("--- markdown ---")
    print((tmp / "out.md").read_text(encoding="utf-8"))


if __name__ == "__main__":
    main()
