"""Build a platform-tagged rsnews wheel with the Rust binaries bundled.

Run via `uv run python scripts/build_wheel.py` (dev deps from `uv sync`).
Steps: cargo build --release --features full (unless --skip-cargo), copy
the `rsnews` and `rsnews-mcp` binaries into python/rsnews/_bin/, then
`python -m build --wheel` with RSNEWS_PLATFORM_TAG set for the host
platform. Desktop wheels bundle the full feature set so every CLI
subcommand (tui/serve/index/pdf) and the MCP server work from a plain
pip/uv install; mobile CI legs use `--features mcp` only (see
.github/workflows/build.yml). On this Windows dev machine, first put a
full MinGW GCC + perl on PATH and set CC_x86_64_pc_windows_gnu (see
docs/ARCHITECTURE.md toolchain note); in CI the standard toolchains
work. For manylinux/macOS wheels use .github/workflows/build.yml in
this repo instead of cross-compiling from here.
"""

from __future__ import annotations

import argparse
import os
import platform
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BIN_NAME = "rsnews.exe" if sys.platform.startswith("win") else "rsnews"
MCP_BIN_NAME = "rsnews-mcp.exe" if sys.platform.startswith("win") else "rsnews-mcp"
BIN_NAMES = (BIN_NAME, MCP_BIN_NAME)


def default_tag() -> str:
    machine = platform.machine().lower()
    arch = "arm64" if machine.startswith(("arm", "aarch")) else "x86_64"
    if sys.platform.startswith("win"):
        return "win_amd64"
    if sys.platform == "darwin":
        return "macosx_11_0_arm64" if arch == "arm64" else "macosx_10_9_x86_64"
    return f"manylinux_2_28_{arch}"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", default=default_tag(), help="wheel platform tag")
    parser.add_argument(
        "--features",
        default="full",
        help="Cargo features for the bundled binaries (desktop default: full)",
    )
    parser.add_argument("--skip-cargo", action="store_true", help="reuse target/release binaries")
    parser.add_argument("--sdist", action="store_true", help="also build an sdist")
    args = parser.parse_args()

    if not args.skip_cargo:
        subprocess.run(
            [
                "cargo", "build", "--release",
                "--features", args.features,
                "--bin", "rsnews", "--bin", "rsnews-mcp",
            ],
            cwd=ROOT,
            check=True,
        )
    dest_dir = ROOT / "python" / "rsnews" / "_bin"
    dest_dir.mkdir(parents=True, exist_ok=True)
    for bin_name in BIN_NAMES:
        built = ROOT / "target" / "release" / bin_name
        if not built.exists():
            raise SystemExit(
                f"built binary not found at {built} "
                "(run without --skip-cargo, with --features including mcp)"
            )
        dest = dest_dir / bin_name
        shutil.copy2(built, dest)
        print(f"copied {built} -> {dest}")

    env = dict(os.environ, RSNEWS_PLATFORM_TAG=args.tag)
    outdir = ROOT / "dist"
    if args.sdist:
        # Sdist first (binary pruned via MANIFEST.in), then the wheel from
        # the source tree directly so the bundled binary is included —
        # building the wheel *from* the sdist would lose it.
        subprocess.run(
            [sys.executable, "-m", "build", "--sdist", "--outdir", str(outdir)],
            cwd=ROOT,
            env=env,
            check=True,
        )
    subprocess.run(
        [sys.executable, "-m", "build", "--wheel", "--outdir", str(outdir)],
        cwd=ROOT,
        env=env,
        check=True,
    )
    print(f"wheel tag: {args.tag}; dist in {outdir}:")
    for dist_file in sorted(outdir.glob("*")):
        print(f"  {dist_file.name} ({dist_file.stat().st_size / 1e6:.1f} MB)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
