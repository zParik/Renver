#!/bin/sh
# Installs, uses and removes the packages in DIR as a new user would. It runs
# as root in a throwaway container of any system that they are for:
#   docker run --rm --cap-add SYS_ADMIN -v "$PWD":/src:ro ubuntu:24.04 /src/packaging/test-deb.sh /src/dist
set -eu
fail() { echo "FAIL: $1" >&2; exit 1; }
export DEBIAN_FRONTEND=noninteractive
. /etc/os-release
apt-get update -qq
apt-get install -y -qq "$1"/renver_*.deb "$1"/renver-input-helper_*.deb >/tmp/install.log 2>&1 || { tail -5 /tmp/install.log; fail "the packages do not install"; }

[ "$(nvr --version | cut -d' ' -f2 | tr - '~')" = "$(dpkg-query -W -f '${Version}' renver)" ] || fail "nvr does not run or has another version"
for helper in nvr-kms-helper nvr-input-helper; do $helper --version >/dev/null || fail "$helper does not run"; done
getcap /usr/bin/nvr-kms-helper | grep -q 'cap_sys_admin=ep' || fail "the screen helper has no capability"
[ "$(stat -c '%U %G %a' /usr/bin/nvr-input-helper)" = 'root input 2755' ] || fail "the key reader has the wrong owner or mode"
case $(nvr status 2>&1) in *'daemon is not running'*) ;; *) fail "nvr status says something else" ;; esac

cd "$(mktemp -d)"
ffmpeg -v error -f lavfi -i testsrc2=s=1280x720:r=60:d=5,noise=alls=60:allf=t -f lavfi -i sine=d=5 -c:v libx264 -preset ultrafast -b:v 30M -c:a aac clip.mp4
nvr compress --size 10 clip.mp4 >/dev/null 2>&1 || fail "no small copy"
[ "$(stat -c %s clip_10MB.mp4)" -le 10485760 ] || fail "the small copy is too large"

apt-get install -y -qq --reinstall "$1"/renver_*.deb >/dev/null 2>&1 || fail "the package does not install a second time"
getcap /usr/bin/nvr-kms-helper | grep -q 'cap_sys_admin=ep' || fail "an update lost the capability"
apt-get purge -y -qq renver renver-input-helper >/dev/null 2>&1 || fail "the packages do not go away"
[ ! -e /usr/bin/nvr ] && [ ! -e /etc/xdg/autostart/renver.desktop ] || fail "files stayed behind"
echo "OK: $PRETTY_NAME"
