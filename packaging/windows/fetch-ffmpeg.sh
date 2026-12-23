#!/bin/sh
# Downloads the FFmpeg build the Windows version is built against and unpacks
# it into DIR, which then holds bin, include and lib.
#   packaging/windows/fetch-ffmpeg.sh DIR
set -eu

[ $# -eq 1 ] || { echo "usage: $0 DIR" >&2; exit 2; }

# A month-end build, because the project deletes daily ones.
release=autobuild-2026-11-30-12-45
name=ffmpeg-n9.1-7-gb19b76de55-win64-gpl-shared-9.1
sum=65b78c3dd8e2885e1ac98f8ff39ae04fde4d88e9373fe30f24b87a4644ff3df4

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
curl -fsSL --retry 3 -o "$work/ffmpeg.zip" "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/$release/$name.zip"
echo "$sum  $work/ffmpeg.zip" | sha256sum -c - >/dev/null
unzip -q "$work/ffmpeg.zip" -d "$work"
mkdir -p "$1"
cp -R "$work/$name/." "$1/"
