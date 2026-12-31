#!/bin/sh
# Builds Renver Clips for Windows on Linux:
# renver-clips-<version>-windows-x86_64.zip with the program, FFmpeg, libmpv and
# every licence, and its SHA-256. The version is that of Renver.
#   packaging/windows/package-clips.sh DIR
set -eu

[ $# -eq 1 ] || { echo "usage: $0 DIR" >&2; exit 2; }
mkdir -p "$1"
out=$(cd "$1" && pwd)
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
commit=$(git -C "$root" rev-parse HEAD)
[ -z "$(git -C "$root" status --porcelain)" ] || { echo "There are changes that are not committed, so no commit is the source of this build." >&2; exit 1; }

# The one of package.sh.
ffmpeg=$root/crates/nvr-windows/target/ffmpeg
[ -d "$ffmpeg/lib" ] || "$here/../build-ffmpeg.sh" windows "$ffmpeg"

cd "$root/crates/renver-clips"
# mpv has no build of its own for Windows. mpv.io links to this one.
day=20261210
mpv=$PWD/target/mpv-$day
if [ ! -f "$mpv/libmpv-2.dll" ]; then
    mkdir -p "$mpv"
    curl -fsSL -o "$mpv/mpv.7z" "https://github.com/shinchiro/mpv-winbuild-cmake/releases/download/$day/mpv-dev-x86_64-$day-git-afd386480c.7z"
    echo "9f7cb0c52e4e1297aa5ab2e33fe59273b81646a8d93b9361042d8d4c875d3af5  $mpv/mpv.7z" | sha256sum -c --quiet
    bsdtar -xf "$mpv/mpv.7z" -C "$mpv" libmpv-2.dll
fi

target=x86_64-pc-windows-gnu
FFMPEG_DIR=$ffmpeg cargo build --release --locked --target $target

version=$(sed -n 's/^version = "\(.*\)"/\1/p' ../nvr-windows/Cargo.toml | head -1)
name=renver-clips-$version-windows-x86_64
# A new folder each time, so that no file of an older build gets in.
mkdir -p target/package
work=$(mktemp -d "$PWD/target/package/XXXXXX")
files=$work/files
mkdir -p "$files/licenses"

cp "target/$target/release/renver-clips.exe" "$mpv/libmpv-2.dll" "$ffmpeg/bin/ffmpeg.exe" "$ffmpeg/bin/ffprobe.exe" "$files/"
cp "$ffmpeg"/bin/av*.dll "$ffmpeg"/bin/sw*.dll "$files/"
cp "$root/LICENSE" "$files/LICENSE.txt"
cp "$ffmpeg/LICENSE.txt" "$files/licenses/FFmpeg.txt"
cp "$ffmpeg/LICENSE-libvpl.txt" "$files/licenses/libvpl.txt"
cp ../nvr-core/assets/Archivo-OFL.txt "$files/licenses/Archivo-OFL.txt"
cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" "$files/licenses/Rust-library.html"
cp /usr/share/licenses/mingw-w64-winpthreads/COPYING.MinGW-w64-runtime.txt "$files/licenses/MinGW-w64-runtime.txt"
sed "s/@COMMIT@/$commit/g; s/@VERSION@/$version/g" "$here/SOURCES-clips.txt" > "$files/licenses/SOURCES.txt"
cargo metadata --format-version 1 --locked --filter-platform $target | python3 -I "$here/crate-licences.py" > "$files/licenses/Rust-crates.txt"

(cd "$files" && zip -qr9 "$work/$name.zip" .)
mv -f "$work/$name.zip" "$out/$name.zip"
(cd "$out" && sha256sum "$name.zip" > "$name.zip.sha256")
echo "$out/$name.zip"
