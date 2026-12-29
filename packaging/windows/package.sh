#!/bin/sh
# Builds the Windows release on Linux: renver-<version>-windows-x86_64.zip with
# the programs, the FFmpeg libraries and every licence, and its SHA-256.
#   packaging/windows/package.sh DIR
set -eu

[ $# -eq 1 ] || { echo "usage: $0 DIR" >&2; exit 2; }
mkdir -p "$1"
out=$(cd "$1" && pwd)
here=$(cd "$(dirname "$0")" && pwd)
root=$here/../..

# cargo reads .cargo/config.toml from the directory it is started in.
cd "$root/crates/nvr-windows"
ffmpeg=$PWD/target/ffmpeg
[ -d "$ffmpeg/lib" ] || "$here/../build-ffmpeg.sh" windows "$ffmpeg"
target=x86_64-pc-windows-gnu
FFMPEG_DIR=$ffmpeg cargo build --release --locked --target $target

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
name=renver-$version-windows-x86_64
files=$PWD/target/package/$name
rm -rf "$files"
mkdir -p "$files/licenses"

cp "target/$target/release/renver.exe" "$ffmpeg/bin/ffmpeg.exe" "$ffmpeg/bin/ffprobe.exe" "$here/install.ps1" "$files/"
cp "$ffmpeg"/bin/av*.dll "$ffmpeg"/bin/sw*.dll "$files/"
cp "$root/LICENSE" "$files/LICENSE.txt"
cp "$ffmpeg/LICENSE.txt" "$files/licenses/FFmpeg.txt"
cp "$ffmpeg/LICENSE-libvpl.txt" "$files/licenses/libvpl.txt"
cp ../nvr-core/assets/Archivo-OFL.txt "$files/licenses/Archivo-OFL.txt"
cp ../nvr-core/assets/NotoSans-OFL.txt "$files/licenses/NotoSans-OFL.txt"
cp ../nvr-core/assets/NotoSansArabic-OFL.txt "$files/licenses/NotoSansArabic-OFL.txt"
cp ../nvr-core/assets/NotoSansCJK-OFL.txt "$files/licenses/NotoSansCJK-OFL.txt"
# What the compilers add to every program: Rust's library and the MinGW-w64 runtime.
cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" "$files/licenses/Rust-library.html"
cp /usr/share/licenses/mingw-w64-winpthreads/COPYING.MinGW-w64-runtime.txt "$files/licenses/MinGW-w64-runtime.txt"
# The commit that this is built from is what the GPL asks for as source.
commit=$(git rev-parse HEAD)
[ -z "$(git status --porcelain)" ] || { echo "There are changes that are not committed, so no commit is the source of this build." >&2; exit 1; }
sed "s/@COMMIT@/$commit/g; s/@VERSION@/$version/g" "$here/SOURCES.txt" > "$files/licenses/SOURCES.txt"
cargo metadata --format-version 1 --locked --filter-platform $target | python3 -I "$here/crate-licences.py" > "$files/licenses/Rust-crates.txt"

rm -f "$out/$name.zip" "$out/$name.zip.sha256"
(cd "$files" && zip -qr9 "$out/$name.zip" .)
(cd "$out" && sha256sum "$name.zip" > "$name.zip.sha256")
echo "$out/$name.zip"
