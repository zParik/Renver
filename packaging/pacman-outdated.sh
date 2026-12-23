#!/usr/bin/env bash
# Tells whether the published pacman packages still fit Arch's libraries.
# Prints the version and the pkgrel for a rebuild when they do not, and
# nothing when they do. Runs as root in an Arch Linux container:
#
#   packaging/pacman-outdated.sh [REPOSITORY_URL]
set -euo pipefail

repo=${1:-https://github.com/zParik/Renver/releases/latest/download}
work=$(mktemp -d)
curl -fsSL --retry 3 -o "$work/renver.db" "$repo/renver.db"
tar -xf "$work/renver.db" -C "$work"
desc=("$work"/renver-[0-9]*/desc)

# The lines under a heading such as %DEPENDS%.
field() { awk -v name="%$1%" '$0 == name { on = 1; next } /^$/ { on = 0 } on' "${desc[0]}"; }

pacman -Syu --noconfirm --needed ffmpeg libpipewire libxkbcommon >/dev/null
mapfile -t libraries < <(field DEPENDS | grep '\.so=')
if ((${#libraries[@]} == 0)); then
  echo "the database lists no libraries" >&2
  exit 1
fi
# Prints what is missing, and fails when something is.
if missing=$(pacman -T "${libraries[@]}"); then exit 0; fi
echo "no longer in Arch: ${missing//$'\n'/ }" >&2
full=$(field VERSION)
echo "${full%-*} $((${full##*-} + 1))"
