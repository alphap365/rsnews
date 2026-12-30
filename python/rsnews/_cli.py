"""Console-script entry points: forward argv to the bundled binaries.

`main` backs the `rsnews` venv executable (created by pip/uv from
`[project.scripts]` in pyproject.toml); `mcp_main` backs `rsnews-mcp`.
Both inherit stdio instead of capturing it, so interactive
subcommands such as the TUI work from a real terminal.
"""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path
from typing import Optional, Sequence

from ._api import RsnewsError, binary_path

_SUFFIX = ".exe" if sys.platform.startswith("win") else ""


def _forward(binary: Path, argv: Optional[Sequence[str]]) -> int:
    args = argv if argv is not None else sys.argv[1:]
    try:
        proc = subprocess.run([str(binary), *args])
    except KeyboardInterrupt:
        # Ctrl+C lands on the child too; exit quietly like a CLI would.
        return 130
    return proc.returncode


def main(argv: Optional[Sequence[str]] = None) -> int:
    try:
        return _forward(binary_path(), argv)
    except RsnewsError as error:
        print(f"Error: {error}", file=sys.stderr)
        return 127


def mcp_main(argv: Optional[Sequence[str]] = None) -> int:
    try:
        binary = binary_path().parent / f"rsnews-mcp{_SUFFIX}"
    except RsnewsError as error:
        print(f"Error: {error}", file=sys.stderr)
        return 127
    if not binary.exists():
        print(
            f"Error: bundled MCP server not found: {binary} "
            "(this wheel was built without it; use a desktop wheel, "
            "or build the binaries with --features mcp)",
            file=sys.stderr,
        )
        return 127
    return _forward(binary, argv)


if __name__ == "__main__":
    raise SystemExit(main())
