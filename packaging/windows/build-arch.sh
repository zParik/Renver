#!/bin/sh
# Builds the Windows release in an Arch Linux container and puts it into DIR.
# Used by the release workflow. It needs a clone with its history, and git:
#   packaging/windows/build-arch.sh DIR
set -eu

[ $# -eq 1 ] || { echo "usage: $0 DIR" >&2; exit 2; }
root=$(cd "$(dirname "$0")/../.." && pwd)

# rustup, because the Rust of Arch has no library for Windows.
pacman -Syu --noconfirm --needed rustup clang llvm nasm cmake mingw-w64-gcc git python zip >/dev/null
rustup toolchain install stable --profile minimal --target x86_64-pc-windows-gnu
rustup default stable
# The clone belongs to another user than the one in the container.
git config --global --add safe.directory "$root"

"$root/packaging/windows/package.sh" "$1"
"$root/packaging/windows/package-clips.sh" "$1"
