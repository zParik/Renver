#!/bin/sh
# Builds and tests the Windows version on Linux: cross-compiled with MinGW and
# run under Wine. Arguments are passed on to `cargo test`.
set -eu

# cargo reads .cargo/config.toml from the directory it is started in.
cd "$(dirname "$0")/../../crates/nvr-windows"
ffmpeg=$PWD/target/ffmpeg
[ -d "$ffmpeg/lib" ] || ../../packaging/build-ffmpeg.sh windows "$ffmpeg"

export FFMPEG_DIR="$ffmpeg" WINEPATH="$ffmpeg/bin" WINEPREFIX="$PWD/target/wine" WINEDEBUG=-all
# A test prefix needs no .NET or browser engine, must not add menu entries, and
# must not open a debugger window on the desktop when a test crashes.
export WINEDLLOVERRIDES="mscoree,mshtml,winemenubuilder.exe,winedbg.exe="
mkdir -p "$WINEPREFIX"
cargo test --target x86_64-pc-windows-gnu -p nvr-windows -p nvr-core "$@"
