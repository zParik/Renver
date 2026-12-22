#!/usr/bin/env bash
# Removes Renver from a machine where install.sh put it.
#
#   curl -fsSL https://zparik.github.io/Renver/uninstall.sh | bash
#
# It stops the daemon, deletes nvr and nvr-kms-helper, and takes the line
# that starts the daemon back out of your Hyprland config. Your clips, your
# settings and the packages stay. `--help` lists the options.
#
# The steps live in install.sh, which knows what it wrote. This script runs
# it with --uninstall: the copy beside it when there is one, otherwise the
# copy on the website.

set -euo pipefail

URL="https://zparik.github.io/Renver/install.sh"

main() {
  local self=${BASH_SOURCE[0]:-} script
  if [[ -n $self && -f $(dirname "$self")/install.sh ]]; then
    exec bash "$(dirname "$self")/install.sh" --uninstall "$@"
  fi
  script=$(mktemp)
  trap 'rm -f "$script"' EXIT
  if ! curl -fsSL --retry 2 -o "$script" "$URL"; then
    echo "Could not download $URL" >&2
    exit 1
  fi
  bash "$script" --uninstall "$@"
}

main "$@"
