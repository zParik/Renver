#!/bin/sh
# Builds and tests Renver inside an Arch Linux container, then packs the
# programs into dist/. Used by the CI and release workflows; it also runs
# locally:  docker run --rm -v "$PWD":/src -w /src archlinux:base-devel packaging/build-arch.sh
set -eu

# rustup, because the Rust of Arch writes its own build paths into every program.
# Rustyard then takes the libraries of Rust itself for ones that Cargo.lock lacks.
pacman -Syu --noconfirm --needed rustup clang ffmpeg pipewire libglvnd libxkbcommon git >/dev/null
rustup toolchain install stable --profile minimal >/dev/null
rustup default stable

cargo build --release --locked
cargo test --release --locked

version=$(./target/release/nvr --version | cut -d' ' -f2)
name="renver-$version-x86_64-archlinux"
rm -rf dist
mkdir -p "dist/$name"
cp target/release/nvr target/release/nvr-kms-helper target/release/nvr-input-helper README.md LICENSE crates/nvr-core/assets/Archivo-OFL.txt crates/nvr-core/assets/NotoSans-OFL.txt crates/nvr-core/assets/NotoSansArabic-OFL.txt crates/nvr-core/assets/NotoSansCJK-OFL.txt "dist/$name/"
cp -r packaging/share "dist/$name/share"
cp -r docs "dist/$name/docs"
tar -C dist -czf "dist/$name.tar.gz" "$name"
(cd dist && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
rm -rf "dist/$name"
ls -l dist
