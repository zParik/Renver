#!/bin/sh
# Builds renver_<version>_amd64.deb, renver-input-helper_<version>_amd64.deb and
# renver-clips_<version>_amd64.deb in DIR, and two archives for every other
# distribution: renver-<version>-x86_64-linux.tar.gz and the same for
# renver-clips. One package for Debian 12, Ubuntu 23.04 and everything newer or based
# on them: it is built on the oldest of these, and FFmpeg's libraries, whose
# versions differ on each, are inside nvr. Runs as root in a container:
#   docker run --rm -v "$PWD":/src -w /src debian:12 packaging/build-deb.sh dist
set -eu

[ $# -eq 1 ] || { echo "usage: $0 DIR" >&2; exit 2; }
mkdir -p "$1"
out=$(cd "$1" && pwd)
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq curl ca-certificates git build-essential nasm pkg-config clang libclang-dev ffmpeg \
    libva-dev libdrm-dev libpipewire-0.3-dev libegl-dev libopengl-dev libxkbcommon-dev libfontconfig-dev >/dev/null
command -v cargo >/dev/null || {
    curl -fsSL https://sh.rustup.rs | sh -s -- -y -q --profile minimal
    . "$HOME/.cargo/env"
}

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target/debian}"
ffmpeg=$CARGO_TARGET_DIR/ffmpeg
[ -d "$ffmpeg/lib" ] || packaging/build-ffmpeg.sh linux "$ffmpeg"
export PKG_CONFIG_PATH="$ffmpeg/lib/pkgconfig" LIBAVCODEC_STATIC=1 LIBAVFORMAT_STATIC=1 LIBAVUTIL_STATIC=1
cargo build --release --locked
cargo test --release --locked
cargo build --release --locked --manifest-path crates/renver-clips/Cargo.toml
cargo test --release --locked --manifest-path crates/renver-clips/Cargo.toml

programs=$CARGO_TARGET_DIR/release
version=$("$programs/nvr" --version | cut -d' ' -f2)
# 0.2.0~alpha sorts before 0.2.0, which 0.2.0-alpha would not. The names of the
# files keep the hyphen, because GitHub changes a ~ in them.
deb=$(echo "$version" | tr - '~')
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# pack NAME: makes the package from $work/NAME and packaging/debian/NAME.*
pack() {
    mkdir -p "$work/$1/DEBIAN"
    size=$(du -sk --exclude=DEBIAN "$work/$1" | cut -f1)
    sed "s/@VERSION@/$deb/g; s/@SIZE@/$size/" "packaging/debian/$1.control" > "$work/$1/DEBIAN/control"
    if [ -f "packaging/debian/$1.postinst" ]; then install -m755 "packaging/debian/$1.postinst" "$work/$1/DEBIAN/postinst"; fi
    if [ -d "$work/$1/etc" ]; then (cd "$work/$1" && find etc -type f | sed 's|^|/|') > "$work/$1/DEBIAN/conffiles"; fi
    chmod -R u=rwX,go=rX "$work/$1"
    dpkg-deb --build --root-owner-group "$work/$1" "$out/$1_${version}_amd64.deb"
}

files=$work/renver
install -Dm755 -s -t "$files/usr/bin" "$programs/nvr" "$programs/nvr-kms-helper"
cp -r packaging/share "$files/usr/share"
install -Dm644 packaging/debian/renver.desktop -t "$files/etc/xdg/autostart"
install -Dm644 -t "$files/usr/share/doc/renver" README.md crates/nvr-core/assets/Archivo-OFL.txt crates/nvr-core/assets/NotoSans-OFL.txt crates/nvr-core/assets/NotoSansArabic-OFL.txt crates/nvr-core/assets/NotoSansCJK-OFL.txt packaging/debian/copyright
cp "$ffmpeg/LICENSE.txt" "$files/usr/share/doc/renver/FFmpeg-LGPL-2.1.txt"
install -Dm644 -t "$files/usr/share/doc/renver/docs" docs/*.md
pack renver

files=$work/renver-input-helper
install -Dm755 -s -t "$files/usr/bin" "$programs/nvr-input-helper"
install -Dm644 -t "$files/usr/share/doc/renver-input-helper" packaging/debian/copyright
pack renver-input-helper

files=$work/renver-clips
install -Dm755 -s -t "$files/usr/bin" "$programs/renver-clips"
install -Dm644 -t "$files/usr/share/applications" packaging/clips/renver-clips.desktop
install -Dm644 site/icon.svg "$files/usr/share/icons/hicolor/scalable/apps/renver-clips.svg"
install -Dm644 -t "$files/usr/share/doc/renver-clips" crates/nvr-core/assets/Archivo-OFL.txt packaging/debian/copyright
pack renver-clips

# archive NAME: makes the archive from $work/NAME
archive() {
    chmod -R u=rwX,go=rX "$work/$1"
    tar -C "$work" --owner=0 --group=0 -czf "$out/$1.tar.gz" "$1"
    (cd "$out" && sha256sum "$1.tar.gz" > "$1.tar.gz.sha256")
}

name=renver-$version-x86_64-linux
mkdir "$work/$name"
install -m755 -s -t "$work/$name" "$programs/nvr" "$programs/nvr-kms-helper" "$programs/nvr-input-helper"
install -m644 -t "$work/$name" README.md LICENSE crates/nvr-core/assets/Archivo-OFL.txt crates/nvr-core/assets/NotoSans-OFL.txt crates/nvr-core/assets/NotoSansArabic-OFL.txt crates/nvr-core/assets/NotoSansCJK-OFL.txt packaging/debian/copyright
install -m644 "$ffmpeg/LICENSE.txt" "$work/$name/FFmpeg-LGPL-2.1.txt"
cp -r packaging/share "$work/$name/share"
cp -r docs "$work/$name/docs"
archive "$name"

name=renver-clips-$version-x86_64-linux
mkdir "$work/$name"
install -m755 -s -t "$work/$name" "$programs/renver-clips"
install -m644 -t "$work/$name" LICENSE crates/nvr-core/assets/Archivo-OFL.txt packaging/debian/copyright packaging/clips/renver-clips.desktop
install -m644 site/icon.svg "$work/$name/renver-clips.svg"
archive "$name"
