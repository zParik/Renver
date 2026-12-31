#!/bin/sh
# Builds the Windows installer from the ZIP of a release, and its SHA-256. It
# needs NSIS, which Debian has as a package:
#   packaging/windows/setup.sh renver-<version>-windows-x86_64.zip DIR
# The ZIP of Renver Clips, renver-clips-<version>-..., works as well.
set -eu

[ $# -eq 2 ] || { echo "usage: $0 ZIP DIR" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$2"
out=$(cd "$2" && pwd)
name=$(basename "$1" .zip)
app=renver script=setup.nsi
case $name in renver-clips-*) app=renver-clips script=setup-clips.nsi ;; esac
version=${name#"$app"-}
version=${version%-windows-x86_64}
[ "$name" = "$app-$version-windows-x86_64" ] || { echo "$1 is not named like a release for Windows." >&2; exit 1; }

files=$(mktemp -d)
trap 'rm -rf "$files"' EXIT
unzip -q "$1" -d "$files"
# Windows wants four numbers there, so 0.2.2-alpha becomes 0.2.2.0.
makensis -V2 -WX "-DVERSION=$version" "-DNUMBERS=${version%%-*}.0" "-DFILES=$files" \
    "-DSIZE=$(du -sk --apparent-size "$files" | cut -f1)" \
    "-DASSETS=$here/../../crates/nvr-windows/assets" \
    "-DOUT=$out/$name-setup.exe" "$here/$script"
(cd "$out" && sha256sum "$name-setup.exe" > "$name-setup.exe.sha256")
echo "$out/$name-setup.exe"
