#!/usr/bin/env bash
# Installs the packages with pacman and runs renver-setup as a new user would.
# Makes a user and edits its files, so run it in a throwaway container:
#
#   packaging/test-pacman.sh REPOSITORY_URL PUBLIC_KEY_FILE
set -euo pipefail

home=/home/player
config="$home/.config/hypr/hyprland.conf"

fail() {
  echo "FAIL: $1" >&2
  exit 1
}

pacman-key --init >/dev/null 2>&1
pacman-key --populate >/dev/null 2>&1
pacman-key --add "$2" >/dev/null 2>&1
key=$(gpg --show-keys --with-colons "$2" 2>/dev/null | awk -F: '$1 == "fpr" { print $10; exit }')
pacman-key --lsign-key "$key" >/dev/null 2>&1
printf '\n[renver]\nServer = %s\n' "$1" >>/etc/pacman.conf

pacman -Syu --noconfirm --needed sudo renver >/dev/null
useradd -m player
echo 'player ALL=(ALL) NOPASSWD: ALL' >/etc/sudoers.d/player
install -d -o player -g player "$home/.config/hypr"
sudo -u player sh -c "echo '# my config' >'$config'"
setup() { sudo -H -u player renver-setup --yes "$@"; }

echo "--- the package"
[[ $(nvr --version) == nvr\ * ]] || fail "nvr does not run"
[[ $(getcap /usr/bin/nvr-kms-helper) == *cap_sys_admin=ep* ]] || fail "the screen helper has no capability"
if renver-setup --yes >/dev/null 2>&1; then fail "renver-setup ran as root"; fi

echo "--- setup"
touch /usr/local/bin/nvr /usr/local/bin/nvr-kms-helper
setup
[[ ! -e /usr/local/bin/nvr && ! -e /usr/local/bin/nvr-kms-helper ]] || fail "the older programs are still there"
[[ $(grep -cF 'exec-once = nvr daemon' "$config") == 1 ]] || fail "the config has no start line"
[[ $(cat "$config.renver.bak") == '# my config' ]] || fail "no copy of the config as it was"
if pacman -Q renver-input-helper >/dev/null 2>&1; then fail "the key reader was installed without a yes"; fi

echo "--- the key reader"
setup --key-reader
[[ $(stat -c '%U %G %a' /usr/bin/nvr-input-helper) == 'root input 2755' ]] || fail "the key reader has the wrong owner or mode"
setup
pacman -Q renver-input-helper >/dev/null || fail "another setup removed the key reader"
[[ $(grep -cF 'exec-once = nvr daemon' "$config") == 1 ]] || fail "another setup added the start line again"
setup --no-key-reader
if pacman -Q renver-input-helper >/dev/null 2>&1; then fail "--no-key-reader left the key reader behind"; fi

echo "--- Renver Clips"
if pacman -Q renver-clips >/dev/null 2>&1; then fail "Renver Clips was installed without a yes"; fi
setup --clips
pacman -Q renver-clips >/dev/null || fail "--clips did not install Renver Clips"
setup
pacman -Q renver-clips >/dev/null || fail "another setup removed Renver Clips"
setup --no-clips
if pacman -Q renver-clips >/dev/null 2>&1; then fail "--no-clips left Renver Clips behind"; fi

echo "--- removal"
setup --key-reader --clips
setup --uninstall
if pacman -Qq renver renver-input-helper renver-clips 2>/dev/null; then fail "a package is still installed"; fi
[[ $(cat "$config") == '# my config' ]] || fail "the config is not as it was"
echo "The packages and renver-setup passed."
