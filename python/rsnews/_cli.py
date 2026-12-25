"""Console-script entry point: forward argv to the bundled binary."""

from __future__ import annotations

import subprocess
import sys
from typing import Optional, Sequence

from ._api import RsnewsError, binary_path


def main(argv: Optional[Sequence[str]] = None) -> int:
    try:
        binary = binary_path()
    except RsnewsError as error:
        print(f"Error: {error}", file=sys.stderr)
        return 127
    proc = subprocess.run([str(binary), *(argv if argv is not None else sys.argv[1:])])
    return proc.returncode


if __name__ == "__main__":
    raise SystemExit(main())
