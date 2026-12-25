# Building rsnews — exact recipes

Wheel filename anatomy (PEP 425):
`{distribution}-{version}(-{build tag})?-{python tag}-{abi tag}-{platform tag}.whl`
— ours are e.g. `rsnews-0.1.0-py3-none-win_amd64.whl` (no build tag,
`py3`/`none` because the Python is stdlib-only and the payload is the
bundled binary). CI (`.github/workflows/build.yml`) stamps the platform
tag via `RSNEWS_PLATFORM_TAG` (see `setup.py`).

## Prerequisites

- Rust stable (`rustup`), plus per-target toolchains below
- `uv` (Python 3.11+; `uv python install 3.12`)
- `lipo` is part of Xcode CLT (macOS legs)

## Local build (host platform wheel)

```bash
uv sync                                        # dev tools: ruff, ty, build
cargo build --release --bin rsnews             # 1. Rust binary
uv run python scripts/build_wheel.py --sdist   # 2. copy binary + uv build wheel/sdist
```

`scripts/build_wheel.py` copies `target/release/rsnews[.exe]` into
`python/rsnews/_bin/`, then runs `uv build --wheel` with
`RSNEWS_PLATFORM_TAG` set from the host platform. On Windows with the
GNU toolchain, see the MinGW/linker env in `ARCHITECTURE.md` first.

## Per-platform recipes (as in CI)

### Windows x86_64 / ARM64 / x86 — MSVC targets

```bash
rustup target add aarch64-pc-windows-msvc i686-pc-windows-msvc
cargo build --release --target aarch64-pc-windows-msvc --bin rsnews
cargo build --release --target i686-pc-windows-msvc   --bin rsnews
# x86_64 is the host default on windows-latest; ARM64 leg runs natively
# on windows-11-arm. GitHub windows images ship VS2022 incl. ARM64 tools;
# ring needs clang on PATH for ARM64 C code.
```

Tags: `win_amd64`, `win_arm64`, `win32`.

### macOS universal2 (one wheel, min macOS 11.0)

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
export MACOSX_DEPLOYMENT_TARGET=11.0
cargo build --release --target aarch64-apple-darwin --bin rsnews
cargo build --release --target x86_64-apple-darwin  --bin rsnews
lipo -create \
  target/aarch64-apple-darwin/release/rsnews \
  target/x86_64-apple-darwin/release/rsnews \
  -output target/universal/release/rsnews
```

Tag: `macosx_11_0_universal2` (x86_64 + arm64 slices; 11.0 floor comes
from the arm64 slice, rustc honors `MACOSX_DEPLOYMENT_TARGET`).

### Linux manylinux2014 (glibc 2.17 tags) — apt cross gcc

```bash
sudo apt-get install -y gcc-aarch64-linux-gnu gcc-arm-linux-gnueabihf \
  gcc-i686-linux-gnu gcc-powerpc64le-linux-gnu gcc-s390x-linux-gnu
rustup target add aarch64-unknown-linux-gnu armv7-unknown-linux-gnueabihf \
  i686-unknown-linux-gnu powerpc64le-unknown-linux-gnu s390x-unknown-linux-gnu

# per target, e.g. aarch64:
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
  cargo build --release --target aarch64-unknown-linux-gnu --bin rsnews
# x86_64 builds natively: cargo build --release --bin rsnews
```

Tags: `manylinux2014_x86_64`, `_aarch64`, `_armv7l`, `_i686`, `_ppc64le`,
`_s390x`. (Built with cross gcc on modern Ubuntu; binaries link only
basic libc symbols, but audit with `auditwheel` before claiming strict
2.17 compatibility.)

### Linux musllinux_1_2 — cargo-zigbuild

```bash
# zig + cargo-zigbuild (CI: mlugg/setup-zig@v2, taiki-e/install-action)
cargo install cargo-zigbuild   # or taiki-e/install-action in CI
rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl \
  armv7-unknown-linux-musleabihf i686-unknown-linux-musl
cargo zigbuild --release --target aarch64-unknown-linux-musl --bin rsnews
```

Tags: `musllinux_1_2_x86_64`, `_aarch64`, `_armv7l`, `_i686`
(zig bundles musl + clang; no per-leg CC env needed).

### Android (API 24+, NDK r28c clang wrappers)

```bash
# NDK via nttld/setup-ndk (output: steps.ndk.outputs.ndk-path)
NDK_BIN=$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin
API=24
export CC_aarch64_linux_android=$NDK_BIN/aarch64-linux-android${API}-clang
export CXX_aarch64_linux_android=$NDK_BIN/aarch64-linux-android${API}-clang++
export AR_aarch64_linux_android=$NDK_BIN/llvm-ar
export CFLAGS_aarch64_linux_android="--target=aarch64-linux-android${API}"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$NDK_BIN/aarch64-linux-android${API}-clang
export CARGO_TARGET_AARCH64_LINUX_ANDROID_AR=$NDK_BIN/llvm-ar
rustup target add aarch64-linux-android armv7-linux-androideabi \
  x86_64-linux-android i686-linux-android
cargo build --release --target aarch64-linux-android --bin rsnews
```

Wrappers exist for all four ABIs at API 35 in NDK r28; API 24 chosen for
the widest device compatibility. ABI→triple/wrapper mapping:
`arm64-v8a→aarch64-linux-android`, `armeabi-v7a→armv7a-linux-androideabi`
(rust target `armv7-linux-androideabi`), `x86_64→x86_64-linux-android`,
`x86→i686-linux-android`. Tags: `android_24_arm64_v8a`,
`android_24_armeabi_v7a`, `android_24_x86_64`, `android_24_x86`.

### iOS 17.0+ (Xcode SDK via xcrun, deployment target 17.0)

```bash
# device (iphoneos) and simulators (iphonesimulator)
rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios

SDKROOT="$(xcrun --sdk iphoneos --show-sdk-path)"
export IPHONEOS_DEPLOYMENT_TARGET=17.0
export CC_aarch64_apple_ios="$(xcrun --sdk iphoneos --find clang)"
export CXX_aarch64_apple_ios="$(xcrun --sdk iphoneos --find clang++)"
export AR_aarch64_apple_ios="$(xcrun --sdk iphoneos --find ar)"
export CFLAGS_aarch64_apple_ios="-isysroot $SDKROOT -target aarch64-apple-ios17.0"
export CARGO_TARGET_AARCH64_APPLE_IOS_LINKER="$CC_aarch64_apple_ios"
cargo build --release --target aarch64-apple-ios --bin rsnews
# simulator legs: same with --sdk iphonesimulator and
# -target aarch64-apple-ios17.0-simulator / x86_64-apple-ios17.0-simulator
```

Tags: `ios_17_0_arm64_iphoneos`, `ios_17_0_arm64_iphonesimulator`,
`ios_17_0_x86_64_iphonesimulator`. Note: macOS `/bin/bash` is 3.2 —
avoid bash-4 expansions (`${var^^}`) in build scripts; use `tr`.

## Verifying a build

```bash
uv build --wheel --out-dir dist   # RSNEWS_PLATFORM_TAG=<tag> in env
python -c "import zipfile,glob; print([n for n in zipfile.ZipFile(sorted(glob.glob('dist/*.whl'))[0]).namelist() if '_bin/' in n])"
uv run --no-project --python 3.12 --with dist/*.whl rsnews --version   # native legs only
```

## Troubleshooting (hit during bring-up)

- `cc-rs: failed to find tool "<target>-clang"` — set `CC_<target>` /
  `CXX_<target>` / `AR_<target>` to the NDK/Xcode clang paths above;
  the rustc linker env alone doesn't reach C builds (ring).
- setup-ndk output is `ndk-path` (not `android-ndk-path`).
- `uv build` flag is `--out-dir` (not `--outdir`).
- Wheel built from sdist lacks the binary (MANIFEST prunes `_bin/`):
  always build the wheel from the source tree after copying the binary.
- uv won't install `win32`/`musllinux` wheels into the host Python —
  smoke-test those by executing the extracted `_bin/rsnews` directly.
