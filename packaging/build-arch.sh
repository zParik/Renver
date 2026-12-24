#!/bin/sh
# Builds and tests Renver inside an Arch Linux container, then packs the
# programs into dist/. Used by the CI and release workflows; it also runs
# locally:  docker run --rm -v "$PWD":/src -w /src archlinux:base-devel packaging/build-arch.sh
set -eu

pacman -Syu --noconfirm --needed rust clang ffmpeg pipewire libglvnd libxkbcommon git >/dev/null

cargo build --release --locked
cargo test --release --locked

version=$(./target/release/nvr --version | cut -d' ' -f2)
name="renver-$version-x86_64-archlinux"
rm -rf dist
mkdir -p "dist/$name"
cp target/release/nvr target/release/nvr-kms-helper target/release/nvr-input-helper README.md LICENSE crates/nvr-core/assets/Archivo-OFL.txt "dist/$name/"
cp -r packaging/share "dist/$name/share"
tar -C dist -czf "dist/$name.tar.gz" "$name"
(cd dist && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
rm -rf "dist/$name"
ls -l dist
