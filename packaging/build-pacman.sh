#!/usr/bin/env bash
# Builds the pacman packages of a released version and a signed repository
# database for them. Runs as root in an Arch Linux container:
#
#   packaging/build-pacman.sh VERSION OUTPUT_DIR [PKGREL]
#
# PACMAN_KEY holds the private key that signs, as text.
set -euo pipefail

version=$1
mkdir -p "$2"
out=$(realpath "$2")
release=${3:-1}
here=$(dirname "$(realpath "$0")")
: "${PACMAN_KEY:?holds no signing key}"

pacman -Syu --noconfirm --needed rustup clang ffmpeg pipewire libglvnd libxkbcommon pacman-contrib >/dev/null

# makepkg refuses to run as root.
id builder >/dev/null 2>&1 || useradd -m builder
work=$(mktemp -d)
cp "$here"/arch/* "$work"
cp "$here/../site/install.sh" "$work/renver-setup"
sed -i "s/^_version=.*/_version=$version/; s/^pkgrel=.*/pkgrel=$release/" "$work/PKGBUILD"
chown -R builder "$work"

as_builder() { (cd "$work" && runuser -u builder -- env HOME=/home/builder PACKAGER='zParik <72788587+zParik@users.noreply.github.com>' "$@"); }
# As build-arch.sh, which may have run before. rustup keeps Rust in the home of
# each user.
as_builder rustup toolchain install stable --profile minimal >/dev/null
as_builder rustup default stable
as_builder gpg --batch --quiet --import <<<"$PACMAN_KEY"
key=$(as_builder gpg --batch --list-secret-keys --with-colons | awk -F: '$1 == "fpr" { print $10; exit }')

as_builder updpkgsums
# The programs that the packages need to run are not needed to build them.
as_builder makepkg --nodeps --sign --key "$key"
as_builder bash -c 'repo-add --sign --key "$1" renver.db.tar.gz ./*.pkg.tar.zst' _ "$key"

# A release holds files and no links, and pacman asks for these names.
for name in db files; do
  cp -L "$work/renver.$name" "$out/renver.$name"
  cp -L "$work/renver.$name.sig" "$out/renver.$name.sig"
done
cp "$work"/*.pkg.tar.zst "$work"/*.pkg.tar.zst.sig "$out"
ls -l "$out"
