#!/usr/bin/env bash
# Runs site/install.sh and site/uninstall.sh as a new user would and checks
# what they leave behind.
# It adds a user, installs packages and writes to /usr/local/bin, so run it
# as root in a throwaway Arch Linux container:
#
#   docker run --rm -v "$PWD":/src:ro archlinux:base-devel /src/packaging/test-installer.sh

set -euo pipefail

site="$(cd "$(dirname "$0")/.." && pwd)/site"
installer="$site/install.sh"
home=/home/player
classic="$home/.config/hypr/hyprland.conf"
lua="$home/rice/hyprland.lua"

fail() {
  echo "FAIL: $1" >&2
  exit 1
}

# Counts the lines of file $1 that contain the text $2.
count() { grep -cF -- "$2" "$1" || true; }

pacman -Syu --noconfirm --needed sudo libcap >/dev/null
useradd -m player
echo 'player ALL=(ALL) NOPASSWD: ALL' >/etc/sudoers.d/player
install -d -o player -g player "$home/.config/hypr" "$home/rice"
sudo -u player sh -c "echo '# classic config' >'$classic'; echo '-- lua config' >'$lua'"

as_player() { sudo -H -u player bash "$installer" --yes "$@"; }
remove_as_player() { sudo -H -u player bash "$site/uninstall.sh" "$@"; }

echo "--- the config in the default location"
as_player
[[ $(/usr/local/bin/nvr --version) == nvr\ * ]] || fail "nvr does not run"
[[ $(getcap /usr/local/bin/nvr-kms-helper) == *cap_sys_admin=ep* ]] || fail "the helper has no capability"
[[ $(count "$classic" 'exec-once = nvr daemon') == 1 ]] || fail "the classic config has no start line"
[[ $(head -n 1 "$classic") == '# classic config' ]] || fail "the classic config lost its own lines"
[[ $(cat "$classic.renver.bak") == '# classic config' ]] || fail "no copy of the classic config as it was"

echo "--- a second run"
as_player
[[ $(count "$classic" 'exec-once = nvr daemon') == 1 ]] || fail "a second run added the start line again"

echo "--- a Lua config somewhere else"
as_player --config "$lua"
[[ $(count "$lua" 'hl.exec_cmd("nvr daemon")') == 1 ]] || fail "the Lua config has no start line"
[[ $(count "$classic" 'exec-once = nvr daemon') == 1 ]] || fail "--config changed the default config too"

echo "--- no config edit"
sudo -u player sh -c "echo '# classic config' >'$classic'"
as_player --no-autostart
[[ $(count "$classic" 'nvr daemon') == 0 ]] || fail "--no-autostart edited the config"

echo "--- a release that does not exist"
if as_player --version 0.0.0-none; then fail "a missing release did not stop the installer"; fi

echo "--- NVIDIA drivers that the FFmpeg of Arch does not take"
# with_driver VERSION ARGUMENTS: installs as if that driver were loaded.
with_driver() {
  echo "$1" >/tmp/driver
  sed 's|/sys/module/nvidia/version|/tmp/driver|g' "$site/install.sh" >/tmp/install.sh
  installer=/tmp/install.sh as_player "${@:2}"
}
# Whether the installed nvr needs the FFmpeg of Arch.
needs_ffmpeg() { [[ $(ldd /usr/local/bin/nvr) == *libavcodec* ]]; }
with_driver 580.119.02
if needs_ffmpeg; then fail "driver 580 got the build that cannot record with it"; fi
[[ $(getcap /usr/local/bin/nvr-kms-helper) == *cap_sys_admin=ep* ]] || fail "the helper of the linux archive has no capability"
with_driver 580.119.02 --version 0.2.3-alpha
needs_ffmpeg || fail "a release whose linux archive does not help was taken from it"
with_driver 610.43.02
needs_ffmpeg || fail "driver 610 did not get the build for Arch"

echo "--- the context menu"
menu="$home/.local/share/kio/servicemenus/renver-compress.desktop"
# Releases before the one that can compress have no entries.
if [[ $(/usr/local/bin/nvr --help 2>&1) == *'nvr compress'* ]]; then
  [[ -x $menu ]] || fail "the entry for Dolphin is missing or may not be executed"
  as_player --no-context-menu
  [[ ! -e $menu ]] || fail "--no-context-menu left the entry behind"
  as_player --context-menu
  [[ -x $menu ]] || fail "--context-menu did not add the entry"
else
  [[ ! -e $menu ]] || fail "an entry for a command that this release does not have"
fi

echo "--- uninstall with nobody to say yes"
if remove_as_player; then fail "uninstall went ahead without a yes"; fi
[[ -x /usr/local/bin/nvr ]] || fail "uninstall without a yes deleted nvr"

echo "--- the key reader"
reader=/usr/local/bin/nvr-input-helper
[[ ! -e $reader ]] || fail "the key reader was installed without a yes"
as_player --key-reader
[[ $(stat -c '%U %G %a' "$reader") == 'root input 2755' ]] || fail "the key reader has the wrong owner or mode"
as_player
[[ -e $reader ]] || fail "an update removed the key reader"
as_player --no-key-reader
[[ ! -e $reader ]] || fail "--no-key-reader left the key reader behind"
as_player --key-reader
echo "--- Renver Clips"
clips=/usr/local/bin/renver-clips
entry="$home/.local/share/applications/renver-clips.desktop"
[[ ! -e $clips ]] || fail "Renver Clips was installed without a yes"
as_player --clips
if [[ $(/usr/local/bin/nvr --version) =~ ^nvr\ 0\.(1\.|2\.[0-5]-) ]]; then
  [[ ! -e $clips ]] || fail "a Renver Clips that this release does not have"
else
  [[ -x $clips && -f $entry ]] || fail "--clips did not install Renver Clips"
  if [[ $(ldd "$clips") == *'not found'* ]]; then fail "Renver Clips lacks a library"; fi
  pacman -T mpv >/dev/null || fail "Renver Clips came without mpv"
  as_player
  [[ -x $clips ]] || fail "an update removed Renver Clips"
  as_player --no-clips
  [[ ! -e $clips && ! -e $entry ]] || fail "--no-clips left Renver Clips behind"
  as_player --clips
fi
echo "--- uninstall"
sudo -u player sh -c "printf '# classic config\nmonitor = , preferred, auto, 1\n' >'$classic'"
sudo -u player cp "$classic" "$home/classic.before"
as_player
[[ $(count "$classic" 'exec-once = nvr daemon') == 1 ]] || fail "the classic config has no start line before the uninstall"
# A stand-in for the daemon: a process whose command line ends in "nvr daemon".
sudo -u player sh -c "printf '#!/bin/sh\nsleep 300\n' >'$home/nvr'; chmod +x '$home/nvr'"
sudo -u player setsid -f "$home/nvr" daemon >/dev/null 2>&1
sleep 0.5
pgrep -f '/nvr daemon' >/dev/null || fail "the stand-in daemon did not start"
remove_as_player --yes
if pgrep -f '/nvr daemon' >/dev/null; then fail "uninstall left the daemon running"; fi
[[ ! -e /usr/local/bin/nvr && ! -e /usr/local/bin/nvr-kms-helper && ! -e /usr/local/bin/nvr-input-helper && ! -e $clips && ! -e $entry ]] || fail "uninstall left a program behind"
cmp -s "$classic" "$home/classic.before" || fail "the classic config is not as it was before the install"
[[ ! -e $classic.renver.bak ]] || fail "uninstall left the config copy behind"
[[ $(count "$lua" 'nvr daemon') == 1 ]] || fail "uninstall edited a config it was not pointed at"

[[ ! -e $menu ]] || fail "uninstall left the context menu behind"

echo "--- uninstall again, for the Lua config"
remove_as_player --yes --config "$lua"
[[ $(cat "$lua") == '-- lua config' ]] || fail "the Lua config is not as it was before the install"

echo "--- a start line the installer did not write"
sudo -u player sh -c "printf '# classic config\nexec-once = nvr daemon\n' >'$classic'"
remove_as_player --yes
[[ $(count "$classic" 'exec-once = nvr daemon') == 1 ]] || fail "uninstall removed a line it did not write"

echo "The installer and the uninstaller passed."
