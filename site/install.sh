#!/usr/bin/env bash
# Renver installer for Arch Linux with Hyprland.
#
#   curl -fsSL https://renver.app/install.sh | bash
#
# It installs the packages Renver needs, downloads a release from GitHub and
# checks it against the SHA-256 published with that release, copies the two
# programs into /usr/local/bin, gives nvr-kms-helper the capability it needs
# to read the screen, adds one line to your Hyprland config that starts the
# daemon, and starts the daemon. It asks whether to add nvr-input-helper, the
# optional program that reads the keyboard for the input overlay, and Renver
# Clips, an app to look through your clips, and leaves both out unless you say
# yes. Options go after `bash -s --`; `--help`
# lists them. With --uninstall it takes all of that out again, which is what
# uninstall.sh at the same address runs.
#
# The pacman package has this same file as renver-setup. Under that name it
# downloads nothing: it sets up the programs that pacman installed.
#
# Everything runs from main, called on the last line, so a download that
# stops halfway runs nothing.

set -euo pipefail

REPO="zParik/Renver"
PACKAGES=(ffmpeg pipewire libglvnd libxkbcommon libnotify)
# What an install puts into the program folder.
PROGRAMS=(nvr nvr-kms-helper nvr-input-helper renver-clips)
# What Renver Clips needs beside those.
CLIPS_PACKAGES=(mpv fontconfig glib2 libxcursor libxi libxkbcommon-x11 wayland)
STEPS=7
# The comment the installer writes above its line in a Hyprland config. The
# uninstaller removes that comment and the line under it, and no other line.
MARK="Renver: start the replay daemon with the session."

PREFIX="/usr/local/bin"
VERSION=""
# The version of the Renver that is in $PREFIX before this run, if one is.
BEFORE=""
CONFIG=""
AUTOSTART=1
START=1
ASSUME_YES=0
UNINSTALL=0
# 1 when this runs as renver-setup from the pacman package.
SETUP=0
READER_PACKAGE="renver-input-helper"
CLIPS_PACKAGE="renver-clips"
# 1 when the NVIDIA driver is too old for the FFmpeg of Arch.
OLD_NVIDIA=0
# Whether to install the key reader: 1, 0, or empty to ask.
KEY_READER=""
# Whether to add the entries to the file managers: 1, 0, or empty to ask.
CONTEXT_MENU=""
# Whether to install Renver Clips: 1, 0, or empty to ask.
CLIPS=""

usage() {
  if ((SETUP)); then
    cat <<'EOF_SETUP'
Sets up Renver after 'pacman -S renver'. Run it again to change an answer.

  renver-setup [options]

Options:
  --config FILE    The Hyprland config file that gets the line starting the
                   daemon. Without this the file Hyprland uses is found, and
                   you are asked before it is written to.
  --no-autostart   Leave the Hyprland config alone.
  --no-start       Do not start the daemon now.
  --key-reader     Install the package renver-input-helper, which reads the
                   keyboard and the mouse for the input overlay, without asking.
  --no-key-reader  Leave it out without asking, and remove it if it is there.
  --clips          Install the package renver-clips, an app to look through your
                   clips and trim them, without asking.
  --no-clips       Leave it out without asking, and remove it if it is there.
  --yes            Ask nothing and take the default answers.
  --uninstall      Stop the daemon, remove the packages and take the start line
                   out of the Hyprland config. It keeps your clips and settings.
  --help           Show this text.
EOF_SETUP
    return 0
  fi
  cat <<'EOF'
Renver installer for Arch Linux with Hyprland.

  curl -fsSL https://renver.app/install.sh | bash
  curl -fsSL https://renver.app/install.sh | bash -s -- [options]

Options:
  --config FILE    The Hyprland config file that gets the line starting the
                   daemon. Without this the installer finds the file Hyprland
                   uses and asks before it writes.
  --no-autostart   Leave the Hyprland config alone.
  --no-start       Do not start the daemon now.
  --key-reader     Also install nvr-input-helper, which reads the keyboard and
                   the mouse for the input overlay, without asking.
  --no-key-reader  Leave it out without asking, and delete it if it is there.
  --context-menu   Add "Edit with Renver" to the right-click menu of
                   videos in Dolphin, Nautilus, Nemo and Thunar, without asking.
  --no-context-menu
                   Leave it out without asking, and delete it if it is there.
  --clips          Also install Renver Clips, an app to look through your clips
                   and trim them, without asking.
  --no-clips       Leave it out without asking, and delete it if it is there.
  --version X      Install release X, for example 0.2.7-alpha.
                   Default: the newest release.
  --prefix DIR     Where the programs go. Default: /usr/local/bin.
  --yes            Ask nothing and take the default answers.
  --uninstall      Remove Renver: stop the daemon, delete the programs and
                   take the start line out of the Hyprland config. It keeps
                   your clips and your settings. --config, --prefix,
                   --no-autostart and --yes apply here too.
  --help           Show this text.
EOF
}

# --- Output ------------------------------------------------------------------

setup_ui() {
  TTY=0
  COLOUR=0
  TRUECOLOUR=0
  UTF=0
  INTERACTIVE=0
  if [[ -t 1 ]]; then TTY=1; fi
  if ((TTY)) && [[ -z ${NO_COLOR:-} && ${TERM:-dumb} != dumb ]]; then COLOUR=1; fi
  if [[ ${COLORTERM:-} == truecolor || ${COLORTERM:-} == 24bit ]]; then TRUECOLOUR=1; fi
  if [[ $(locale charmap 2>/dev/null || true) == UTF-8 ]]; then UTF=1; fi
  # Questions are read from the terminal, because under `curl | bash` the
  # script itself arrives on standard input.
  if ((TTY)) && ((!ASSUME_YES)) && { : </dev/tty; } 2>/dev/null; then INTERACTIVE=1; fi

  PINK='' BLUSH='' GREY='' DIM='' BOLD='' TAG='' RESET=''
  if ((COLOUR)); then
    RESET=$'\033[0m'
    BOLD=$'\033[1m'
    if ((TRUECOLOUR)); then
      PINK=$'\033[38;2;255;45;138m'
      BLUSH=$'\033[38;2;255;194;221m'
      GREY=$'\033[38;2;150;150;158m'
      DIM=$'\033[38;2;68;68;74m'
      TAG=$'\033[1;38;2;5;5;5;48;2;255;45;138m'
    else
      PINK=$'\033[38;5;198m'
      BLUSH=$'\033[38;5;218m'
      GREY=$'\033[38;5;246m'
      DIM=$'\033[38;5;238m'
      TAG=$'\033[1;38;5;232;48;5;198m'
    fi
  fi

  if ((UTF)); then G_OK='✓' G_NO='✗'; else G_OK='ok' G_NO='xx'; fi
  if ((UTF && COLOUR)); then
    G_FULL='━' G_EMPTY='━'
  else
    G_FULL='#' G_EMPTY='-'
  fi
}

# Sets SH to the colour for position $1 of $2 on the ramp from dark pink to
# hot pink, the one the buffer bar on the website uses.
shade() {
  SH=''
  if ((!COLOUR)); then return 0; fi
  local i=$1 n=$(($2 > 1 ? $2 - 1 : 1))
  if ((TRUECOLOUR)); then
    printf -v SH '\033[38;2;%d;%d;%dm' $((140 + 115 * i / n)) $((20 + 25 * i / n)) $((84 + 54 * i / n))
  else
    local ramp=(125 161 162 197 198 198)
    printf -v SH '\033[38;5;%dm' "${ramp[i * 5 / n]}"
  fi
}

# Sets SH to the colour for banner row $1 of $2, pale pink down to hot pink.
tint() {
  SH=''
  if ((!COLOUR)); then return 0; fi
  local i=$1 n=$(($2 > 1 ? $2 - 1 : 1))
  if ((TRUECOLOUR)); then
    printf -v SH '\033[38;2;255;%d;%dm' $((194 - 149 * i / n)) $((221 - 83 * i / n))
  else
    local ramp=(218 218 212 212 205 198)
    printf -v SH '\033[38;5;%dm' "${ramp[i * 5 / n]}"
  fi
}

banner() {
  local cols row i=0
  cols=$(tput cols 2>/dev/null || echo 80)
  printf '\n'
  if ((UTF)) && ((cols >= 56)); then
    while IFS= read -r row; do
      tint "$i" 6
      printf '  %s%s%s\n' "$SH" "$row" "$RESET"
      i=$((i + 1))
    done <<'EOF'
██████╗ ███████╗███╗   ██╗██╗   ██╗███████╗██████╗
██╔══██╗██╔════╝████╗  ██║██║   ██║██╔════╝██╔══██╗
██████╔╝█████╗  ██╔██╗ ██║██║   ██║█████╗  ██████╔╝
██╔══██╗██╔══╝  ██║╚██╗██║╚██╗ ██╔╝██╔══╝  ██╔══██╗
██║  ██║███████╗██║ ╚████║ ╚████╔╝ ███████╗██║  ██║
╚═╝  ╚═╝╚══════╝╚═╝  ╚═══╝  ╚═══╝  ╚══════╝╚═╝  ╚═╝
EOF
  else
    printf '  %sRENVER%s\n' "$BOLD$PINK" "$RESET"
  fi
  printf '  %sInstant replay for Linux gamers%s\n' "$GREY" "$RESET"
}

# Prints $2 cells, the first $1 of them filled.
bar() {
  local filled=$1 width=$2 i out=''
  for ((i = 0; i < width; i++)); do
    if ((i < filled)); then
      shade "$i" "$width"
      out+="$SH$G_FULL"
    else
      out+="$DIM$G_EMPTY"
    fi
  done
  printf '%s%s' "$out" "$RESET"
}

# The heading of a step: its name, then one segment for every step, filled
# up to this one.
step() {
  local number=$1 name=$2 i out=''
  for ((i = 1; i <= STEPS; i++)); do
    if ((i <= number)); then
      shade $((i - 1)) "$STEPS"
      out+="$SH$G_FULL$G_FULL$G_FULL$G_FULL "
    else
      out+="$DIM$G_EMPTY$G_EMPTY$G_EMPTY$G_EMPTY "
    fi
  done
  printf '\n  %s %-8s %s  %s%s %s%d/%d%s\n' "$TAG" "$name" "$RESET" "$out" "$RESET" "$GREY" "$number" "$STEPS" "$RESET"
}

ok() { printf '    %s%s%s %s\n' "$PINK" "$G_OK" "$RESET" "$1"; }
note() { printf '      %s%s%s\n' "$GREY" "$1" "$RESET"; }
warn() { printf '    %s!%s %s\n' "$BLUSH$BOLD" "$RESET" "$1"; }

# Renver records with NVIDIA's own driver, and through VA-API on AMD and Intel.
check_graphics() {
  local found="" driver
  if [[ -r /sys/module/nvidia/version ]]; then
    driver=$(</sys/module/nvidia/version)
    ok "NVIDIA driver $driver"
    found=1
    # The FFmpeg of Arch refuses drivers before 610. GTX 900 and 1000 and
    # Quadro M and P cards stay on 580.
    driver=${driver%%.*}
    if [[ $driver =~ ^[0-9]+$ ]] && ((driver < 610)); then OLD_NVIDIA=1; fi
  fi
  if [[ -d /sys/module/amdgpu ]]; then
    ok "AMD graphics"
    found=1
  fi
  if [[ -d /sys/module/i915 || -d /sys/module/xe ]]; then
    ok "Intel graphics"
    # Beside an NVIDIA or AMD card, Intel's graphics rarely record.
    if [[ -z $found ]] && ! pacman -T intel-media-driver >/dev/null 2>&1; then
      warn "Recording on Intel graphics needs the package intel-media-driver."
    fi
    found=1
  fi
  if [[ -z $found ]]; then warn "No driver for NVIDIA, AMD or Intel graphics is loaded. Renver cannot record without one."; fi
}

# Stops the installer. $1 says what failed, further arguments say what to do.
die() {
  printf '\n    %s%s %s%s\n' "$PINK$BOLD" "$G_NO" "$1" "$RESET" >&2
  shift
  local line
  for line in "$@"; do printf '      %s%s%s\n' "$GREY" "$line" "$RESET" >&2; done
  exit 1
}

# A path with the home folder written as ~.
short() {
  case $1 in
    "$HOME"/*) printf '~%s' "${1#"$HOME"}" ;;
    *) printf '%s' "$1" ;;
  esac
}

megabytes() { awk -v bytes="$1" 'BEGIN { printf "%.1f", bytes / 1048576 }'; }

# Runs a command with its output in $LOG and a spinner beside $1. Shows the
# end of that output when the command fails.
quietly() {
  local label=$1 pid i=0 status=0 frames='⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏'
  shift
  if ((TTY && UTF)); then
    "$@" >"$LOG" 2>&1 &
    pid=$!
    printf '\033[?25l'
    while kill -0 "$pid" 2>/dev/null; do
      printf '\r    %s%s%s %s\033[K' "$PINK" "${frames:i % 10:1}" "$RESET" "$label"
      i=$((i + 1))
      sleep 0.08
    done
    printf '\r\033[K\033[?25h'
    wait "$pid" || status=$?
  else
    "$@" >"$LOG" 2>&1 || status=$?
  fi
  if ((status)); then tail -n 8 "$LOG" >&2 || true; fi
  return "$status"
}

# Asks a yes or no question. $2 is the answer when nobody can be asked.
confirm() {
  local reply
  if ((!INTERACTIVE)); then
    [[ $2 == y ]]
    return
  fi
  if [[ $2 == y ]]; then
    printf '    %s?%s %s [Y/n] ' "$BLUSH$BOLD" "$RESET" "$1"
  else
    printf '    %s?%s %s [y/N] ' "$BLUSH$BOLD" "$RESET" "$1"
  fi
  IFS= read -r reply </dev/tty || reply=''
  case ${reply:-$2} in
    y | Y | yes | Yes) return 0 ;;
    *) return 1 ;;
  esac
}

as_root() {
  if ((EUID == 0)); then "$@"; else sudo "$@"; fi
}

# Gets sudo ready before the first step that needs it. $1 says what for.
get_root() {
  if ((EUID == 0)); then return 0; fi
  if ! command -v sudo >/dev/null; then die "This needs sudo, or to be run as root."; fi
  note "$1"
  if ! sudo -v; then die "sudo did not give access."; fi
}

# --- Steps -------------------------------------------------------------------

# Whether version $1 is older than version $2.
older() { [[ $1 != "$2" && $(printf '%s\n' "$1" "$2" | sort -V | head -n 1) == "$1" ]]; }

# Whether this run updates the Renver that is there. An older version over a
# newer one is an install.
updating() { [[ -n $BEFORE ]] && ! older "$VERSION" "$BEFORE"; }

check() {
  local tool version source="https://github.com/$REPO#build-from-source"
  if [[ $(uname -m) != x86_64 ]]; then
    die "The release is built for x86_64 and this machine is $(uname -m)." "Build from source: $source"
  fi
  if ! command -v pacman >/dev/null; then
    if command -v apt >/dev/null; then
      die "This installer is for Arch Linux. For this system there is a .deb package:" "https://github.com/$REPO#debian-ubuntu-and-linux-mint-early-test"
    fi
    die "The release is built on Arch Linux and this system has no pacman." "Build from source: $source"
  fi
  for tool in curl tar sha256sum install setcap awk; do
    if ! command -v "$tool" >/dev/null; then die "The installer needs $tool and cannot find it."; fi
  done
  ok "Arch Linux on x86_64"

  if command -v Hyprland >/dev/null || command -v hyprland >/dev/null; then
    version=$({ Hyprland --version 2>/dev/null || hyprland --version 2>/dev/null || true; } | awk 'NR == 1 { print $2 }')
    ok "Hyprland${version:+ $version}"
  else
    warn "Hyprland is not installed. Elsewhere, bind 'nvr save' to a key."
  fi

  check_graphics

  # Without the helper beside it, an nvr there is some other program.
  if [[ -x $PREFIX/nvr && -e $PREFIX/nvr-kms-helper ]]; then
    BEFORE=$("$PREFIX/nvr" --version 2>/dev/null | awk 'NR == 1 { print $2 }' || true)
    if [[ -n $BEFORE ]]; then ok "Renver $BEFORE is installed already"; fi
  fi

  get_root "Root is needed for pacman, for $PREFIX and for setcap."
}

packages() {
  local missing=()
  # pacman -T prints the packages that nothing installed provides.
  mapfile -t missing < <(pacman -T "${PACKAGES[@]}" 2>/dev/null || true)
  if ((${#missing[@]} == 0)); then
    ok "${PACKAGES[*]}"
    note "All installed already."
    return 0
  fi
  if ! quietly "Installing ${missing[*]}" as_root pacman -S --needed --noconfirm "${missing[@]}"; then
    die "pacman could not install ${missing[*]}." "Run 'sudo pacman -Syu', then start the installer again."
  fi
  ok "Installed ${missing[*]}"
}

# Downloads $1 to $2 and draws a bar from the size of the file on disk.
fetch() {
  local url=$1 dest=$2 total got pid percent
  if ((!TTY)); then
    curl -fsSL --retry 2 -o "$dest" "$url"
    return
  fi
  total=$(curl -fsSLI "$url" 2>/dev/null | tr -d '\r' | awk 'tolower($1) == "content-length:" { n = $2 } END { print n + 0 }' || true)
  total=${total:-0}
  curl -fsSL --retry 2 -o "$dest" "$url" &
  pid=$!
  printf '\033[?25l'
  while :; do
    got=$(stat -c %s "$dest" 2>/dev/null || echo 0)
    percent=0
    if ((total > 0)); then percent=$((got * 100 / total)); fi
    if ((percent > 100)); then percent=100; fi
    printf '\r    '
    bar $((percent * 28 / 100)) 28
    printf ' %s%3d%%%s  %s%s of %s MB%s\033[K' "$BOLD" "$percent" "$RESET" "$GREY" "$(megabytes "$got")" "$(megabytes "$total")" "$RESET"
    if ! kill -0 "$pid" 2>/dev/null; then break; fi
    sleep 0.05
  done
  if wait "$pid"; then
    printf '\r    '
    bar 28 28
    printf ' %s100%%%s  %s%s MB%s\033[K\n\033[?25h' "$BOLD" "$RESET" "$GREY" "$(megabytes "$(stat -c %s "$dest")")" "$RESET"
  else
    printf '\r\033[K\033[?25h'
    return 1
  fi
}

download() {
  if [[ -z $VERSION ]]; then
    # This page forwards to the newest release. GitHub's API would tell it too,
    # but answers an address only 60 times an hour.
    VERSION=$(curl -fsS --retry 2 --max-time 10 -o /dev/null -w '%{redirect_url}' "https://github.com/$REPO/releases/latest" 2>/dev/null || true)
    if [[ $VERSION != */releases/tag/v* ]]; then
      die "GitHub did not name the newest release. Try again, or choose one with --version."
    fi
    VERSION=${VERSION##*/tag/}
  fi
  VERSION=${VERSION#v}
  if [[ ! $VERSION =~ ^[0-9A-Za-z.+-]+$ ]]; then die "'$VERSION' is not a version."; fi

  ARCHIVE="renver-$VERSION-x86_64-archlinux"
  if ((OLD_NVIDIA)); then
    # This archive has an FFmpeg of its own, which takes drivers from 530 on
    # since 0.2.3-alpha.1.
    if [[ $VERSION =~ ^0\.(1\.|2\.[0-2]-|2\.3-alpha$) ]]; then
      warn "Renver $VERSION cannot record with this NVIDIA driver. 0.2.3-alpha.1 and newer can."
    else
      ARCHIVE="renver-$VERSION-x86_64-linux"
      note "The FFmpeg of Arch needs NVIDIA driver 610, so this takes the build that brings its own."
    fi
  fi
  note "Renver $VERSION from github.com/$REPO"
  if updating; then
    get_archive "$ARCHIVE" "Nothing was changed."
  else
    get_archive "$ARCHIVE" "Nothing was installed."
  fi
}

# Downloads the archive $1 of the release and checks it. $2 is what to say
# about the install when that fails.
get_archive() {
  local archive=$1 left=$2 base="https://github.com/$REPO/releases/download/v$VERSION"
  if ! fetch "$base/$archive.tar.gz" "$TMP/$archive.tar.gz"; then
    die "Could not download $archive.tar.gz." "Releases are listed at https://github.com/$REPO/releases"
  fi
  if ! curl -fsSL --retry 2 -o "$TMP/$archive.tar.gz.sha256" "$base/$archive.tar.gz.sha256"; then
    die "Could not download the checksum of $archive.tar.gz."
  fi
  if ! (cd "$TMP" && sha256sum -c --status "$archive.tar.gz.sha256"); then
    die "The download does not match its published SHA-256." "$left Run the installer again."
  fi
  if ((!TTY)); then ok "$archive.tar.gz, $(megabytes "$(stat -c %s "$TMP/$archive.tar.gz")") MB"; fi
  ok "The SHA-256 matches the one published with the release"
  check_origin
}

# The checksum lies next to the archive, so who can swap one can swap both.
# GitHub's signed proof names the commit and the workflow that built the
# archive. Only GitHub's own program gh can check it, and it needs no login.
# It takes the names of get_archive, which calls it.
check_origin() {
  if ! command -v gh >/dev/null || ! gh attestation verify --help >/dev/null 2>&1; then
    note "With GitHub's program gh installed, this would also check who built the archive."
    return 0
  fi
  # The first releases have the proof only on GitHub, not as a file.
  if [[ $VERSION =~ ^0\.1\.[0-8]- ]]; then
    note "Release $VERSION has no proof file, so who built it is not checked."
    return 0
  fi
  if ! curl -fsSL --retry 2 -o "$TMP/proof.jsonl" "$base/renver-$VERSION.attestation.jsonl"; then
    die "Could not download the proof of who built $archive.tar.gz." "$left Run the installer again."
  fi
  if ! gh attestation verify "$TMP/$archive.tar.gz" --repo "$REPO" --source-ref "refs/tags/v$VERSION" \
    --bundle "$TMP/proof.jsonl" >/dev/null 2>"$TMP/proof.log"; then
    die "gh could not confirm that $REPO built this archive: $(tail -n 1 "$TMP/proof.log")" "$left"
  fi
  ok "Built by $REPO on GitHub from the tag v$VERSION, checked with gh"
}

# Asks about the key reader unless an option answered. $1 is y if it is
# installed already. It then stays when nobody can be asked, and $2 is what
# this run does with it: Update or Keep.
ask_for_key_reader() {
  if [[ -n $KEY_READER ]]; then return 0; fi
  if [[ $1 == y ]]; then
    KEY_READER=1
    if ((INTERACTIVE)); then
      note "The key reader is installed. If you answer no, it is removed."
      if ! confirm "$2 the key reader?" y; then KEY_READER=0; fi
    fi
    return 0
  fi
  note "Optional: Renver can draw the keys and mouse buttons you hold into your clips."
  note "That needs nvr-input-helper, a program that reads your keyboard and mouse. It"
  note "reports 28 keys and buttons, the wheel and how the mouse moves. It runs only while"
  note "Renver records with the overlay on, and the overlay is off until you turn it on."
  if confirm "Install the key reader?" n; then KEY_READER=1; else KEY_READER=0; fi
}

# Installs, updates or leaves out the program that reads the keyboard for the
# input overlay. $1 is the file from the archive.
key_reader() {
  local from=$1 to="$PREFIX/nvr-input-helper" present=n
  # Releases before 0.1.4 have no key reader.
  if [[ ! -f $from ]]; then return 0; fi
  if [[ -e $to ]]; then present=y; fi
  if updating; then ask_for_key_reader "$present" Update; else ask_for_key_reader "$present" Keep; fi
  if ((!KEY_READER)); then
    if [[ -e $to ]]; then as_root rm -f "$to"; fi
    ok "The key reader is not installed. To add it later, run the installer with --key-reader"
    return 0
  fi
  if ! as_root install -D -m 2755 -g input "$from" "$to"; then
    die "Could not install $to for the group input." "Run the installer with --no-key-reader to leave it out."
  fi
  ok "nvr-input-helper may read the keyboard and the mouse (group input)"
}

install_programs() {
  local from="$TMP/$ARCHIVE" installed
  tar -xzf "$TMP/$ARCHIVE.tar.gz" -C "$TMP"
  if [[ ! -f $from/nvr || ! -f $from/nvr-kms-helper ]]; then
    die "The archive does not hold nvr and nvr-kms-helper."
  fi
  if [[ -w $PREFIX ]] || { [[ ! -e $PREFIX ]] && mkdir -p "$PREFIX" 2>/dev/null; }; then
    install -Dm755 "$from/nvr" "$from/nvr-kms-helper" -t "$PREFIX"
  else
    as_root install -Dm755 "$from/nvr" "$from/nvr-kms-helper" -t "$PREFIX"
  fi
  installed=$("$PREFIX/nvr" --version 2>/dev/null || true)
  if [[ -z $installed ]]; then
    die "$PREFIX/nvr does not run." "Run it by hand to see the error: $PREFIX/nvr --version"
  fi
  if updating && [[ $installed != "nvr $BEFORE" ]]; then
    ok "Updated from $BEFORE to ${installed#nvr }: nvr and nvr-kms-helper in $(short "$PREFIX")"
  else
    ok "$installed and nvr-kms-helper in $(short "$PREFIX")"
  fi

  # Replacing the helper drops the capability, so it is set on every run.
  if ! as_root setcap cap_sys_admin+ep "$PREFIX/nvr-kms-helper"; then
    die "setcap failed on $PREFIX/nvr-kms-helper." "Without it Renver cannot read the screen. The README explains the step."
  fi
  ok "nvr-kms-helper may read the screen (cap_sys_admin)"
  key_reader "$from/nvr-input-helper"

  # The Hyprland line and the hints name the program by path when a plain
  # `nvr` would not be found.
  NVR="$PREFIX/nvr"
  case ":$PATH:" in
    *":$PREFIX:"*) NVR="nvr" ;;
    *) warn "$(short "$PREFIX") is not on your PATH, so commands below use the full path." ;;
  esac
}

# --- File managers -----------------------------------------------------------

# Every file manager reads entries from this folder of the user.
MENUS="${XDG_DATA_HOME:-$HOME/.local/share}"
MENU_FILES=(
  kio/servicemenus/renver-compress.desktop
  nautilus-python/extensions/renver-compress.py
  nemo/actions/renver-{compress-{10,50,500},copy}.nemo_action
  Thunar/sendto/renver-{compress-{10,50,500},copy}.desktop
)

# Deletes the entries. Fails when there were none.
remove_menus() {
  local file found=()
  for file in "${MENU_FILES[@]}"; do
    if [[ -e $MENUS/$file ]]; then found+=("$MENUS/$file"); fi
  done
  if ((${#found[@]} == 0)); then return 1; fi
  rm -f "${found[@]}"
}

# Adds the entries for videos, or leaves them out.
context_menu() {
  local from="$TMP/$ARCHIVE/share" file text present=n
  if [[ ! -d $from ]]; then
    note "Renver $VERSION has no entries for file managers."
    return 0
  fi
  for file in "${MENU_FILES[@]}"; do
    if [[ -e $MENUS/$file ]]; then present=y; fi
  done
  if [[ -z $CONTEXT_MENU && $present == y ]]; then
    if ((INTERACTIVE)); then note "Renver is in the context menu of videos. If you answer no, it is removed."; fi
    if confirm "Do you want to update its entries?" y; then CONTEXT_MENU=1; else CONTEXT_MENU=0; fi
  elif [[ -z $CONTEXT_MENU ]]; then
    note "Right-click a video in Dolphin, Nautilus, Nemo or Thunar to make a smaller copy"
    note "or one with other audio tracks. The video itself stays as it is."
    if confirm "Do you want to add Renver to the context menu?" y; then CONTEXT_MENU=1; else CONTEXT_MENU=0; fi
  fi
  if ((!CONTEXT_MENU)); then
    remove_menus || true
    ok "The context menu is left alone. To add it later, run the installer with --context-menu"
    return 0
  fi
  for file in "${MENU_FILES[@]}"; do
    # Releases up to 0.2.5-alpha have fewer entries.
    [[ -e $from/$file ]] || continue
    text=$(<"$from/$file")
    # A file manager finds a plain `nvr` only on the PATH.
    if [[ $NVR != nvr ]]; then
      text=${text//Exec=nvr/"Exec=$NVR"}
      text=${text//Dependencies=nvr;/"Dependencies=$NVR;"}
      text=${text//'"nvr"'/"\"$NVR\""}
    fi
    # Dolphin runs only entries that may be executed.
    if ! { mkdir -p "$MENUS/${file%/*}" && printf '%s\n' "$text" >"$MENUS/$file" && chmod 755 "$MENUS/$file"; } 2>/dev/null; then
      warn "Could not write $(short "$MENUS/$file"), so the context menu is not complete."
      return 0
    fi
  done
  if [[ $present == y ]]; then
    ok "Updated the context menu. Close and reopen your file manager to see it"
  else
    ok "Added to the context menu. Close and reopen your file manager to see it"
  fi
  if command -v nautilus >/dev/null && ! pacman -Qq nautilus-python >/dev/null 2>&1; then
    note "Nautilus also needs a package for it: sudo pacman -S nautilus-python"
  fi
}

# --- Renver Clips ------------------------------------------------------------

CLIPS_FILES=(applications/renver-clips.desktop icons/hicolor/scalable/apps/renver-clips.svg)

# Asks about Renver Clips unless an option answered. $1 is the answer when
# nobody can be asked. $2 is what this run does with a Renver Clips that is
# installed already: update or keep.
ask_for_clips() {
  if [[ -n $CLIPS ]]; then return 0; fi
  if [[ -n ${2:-} ]]; then
    if ((INTERACTIVE)); then note "Renver Clips is installed. If you answer no, it is removed."; fi
    if confirm "Do you want to $2 Renver Clips?" "$1"; then CLIPS=1; else CLIPS=0; fi
    return 0
  fi
  note "Optional: Renver Clips is an app to look through your clips. It plays all audio"
  note "tracks at once, cuts out the good part, and makes copies for Discord."
  if confirm "Do you want to install the Renver Clips companion app?" "$1"; then CLIPS=1; else CLIPS=0; fi
}

# Deletes Renver Clips from the app menu.
remove_clips_entry() { rm -f "${CLIPS_FILES[@]/#/$MENUS/}"; }

# Installs, updates or leaves out Renver Clips. When that fails, the rest of
# the install goes on.
clips() {
  local to="$PREFIX/renver-clips" done=installed
  if [[ $VERSION =~ ^0\.(1\.|2\.[0-5]-) ]]; then
    note "Renver $VERSION has no Renver Clips."
    return 0
  fi
  if pacman -Qq "$CLIPS_PACKAGE" >/dev/null 2>&1; then
    ok "Renver Clips is installed with pacman already"
    return 0
  fi
  if [[ -e $to ]] && updating; then
    done=updated
    ask_for_clips y update
  elif [[ -e $to ]]; then
    ask_for_clips y keep
  else
    ask_for_clips n
  fi
  if ((!CLIPS)); then
    if [[ -e $to ]]; then as_root rm -f "$to"; fi
    remove_clips_entry
    ok "Renver Clips is not installed. To add it later, run the installer with --clips"
    return 0
  fi
  # In a shell of its own, so that a failure ends only this part.
  if (install_clips "$to" "$done"); then
    if [[ $done == updated ]]; then ok "Renver Clips is updated"; else ok "Renver Clips is in your app menu"; fi
  else
    warn "Renver Clips was not $done. Renver itself is. To try again, run the installer with --clips"
  fi
}

# Puts Renver Clips into file $1. $2 is the word for it: installed or updated.
install_clips() {
  local to=$1 name="renver-clips-$VERSION-x86_64-linux" missing=() run=renver-clips
  mapfile -t missing < <(pacman -T "${CLIPS_PACKAGES[@]}" 2>/dev/null || true)
  if ((${#missing[@]})) && ! quietly "Installing ${missing[*]}" as_root pacman -S --needed --noconfirm "${missing[@]}"; then
    die "pacman could not install ${missing[*]}." "Run 'sudo pacman -Syu', then start the installer again."
  fi
  get_archive "$name" "Renver Clips was not $2."
  tar -xzf "$TMP/$name.tar.gz" -C "$TMP" || die "The archive of Renver Clips cannot be unpacked."
  if [[ -w $PREFIX ]]; then
    install -Dm755 "$TMP/$name/renver-clips" "$to" || die "Could not write $to."
  else
    as_root install -Dm755 "$TMP/$name/renver-clips" "$to" || die "Could not write $to."
  fi
  # The app menu finds a plain name only on the PATH.
  if [[ $NVR != nvr ]]; then run="\"$to\""; fi
  mkdir -p "$MENUS/applications" "$MENUS/icons/hicolor/scalable/apps" || die "Could not write to $(short "$MENUS")."
  sed "s|^Exec=.*|Exec=$run|" "$TMP/$name/renver-clips.desktop" >"$MENUS/${CLIPS_FILES[0]}" || die "Could not write to $(short "$MENUS")."
  install -m644 "$TMP/$name/renver-clips.svg" "$MENUS/${CLIPS_FILES[1]}" || die "Could not write to $(short "$MENUS")."
}

# The same for the pacman package.
clips_package() {
  local present=n
  if pacman -Qq "$CLIPS_PACKAGE" >/dev/null 2>&1; then present=y; fi
  # Releases before 0.2.6 have no such package.
  if [[ $present == n ]] && ! pacman -Si "$CLIPS_PACKAGE" >/dev/null 2>&1; then
    note "The package $CLIPS_PACKAGE is not in your repositories. Run 'sudo pacman -Syu' and try again."
    return 0
  fi
  if [[ $present == y ]]; then
    ask_for_clips y keep
  elif [[ -n $CLIPS_BEFORE ]]; then
    ask_for_clips y
  else
    ask_for_clips n
  fi
  if ((CLIPS)); then
    if [[ $present == n ]]; then
      get_root "Root is needed for pacman."
      if ! quietly "Installing $CLIPS_PACKAGE" as_root pacman -S --needed --noconfirm "$CLIPS_PACKAGE"; then
        warn "pacman could not install $CLIPS_PACKAGE. Try: sudo pacman -Syu $CLIPS_PACKAGE"
        return 0
      fi
    fi
    ok "Renver Clips is in your app menu"
    return 0
  fi
  if [[ $present == y ]]; then
    get_root "Root is needed for pacman."
    if ! quietly "Removing $CLIPS_PACKAGE" as_root pacman -R --noconfirm "$CLIPS_PACKAGE"; then
      die "pacman could not remove $CLIPS_PACKAGE."
    fi
  fi
  ok "Renver Clips is not installed. To add it later, run renver-setup again"
}

# --- Setup of the pacman package ---------------------------------------------

# Set when old_copies deleted a Renver Clips of install.sh.
CLIPS_BEFORE=""

check_package() {
  if ((EUID == 0)); then
    die "Run renver-setup as yourself and not as root." "It edits the Hyprland config of the user who runs it, and asks for sudo when it needs it."
  fi
  VERSION=$("$PREFIX/nvr" --version 2>/dev/null | awk '{ print $2 }' || true)
  if [[ -z $VERSION ]]; then die "$PREFIX/nvr does not run." "Run it by hand to see the error: $PREFIX/nvr --version"; fi
  ok "Renver $VERSION"
  if [[ $(getcap "$PREFIX/nvr-kms-helper" 2>/dev/null) == *cap_sys_admin* ]]; then
    ok "nvr-kms-helper may read the screen (cap_sys_admin)"
  else
    die "nvr-kms-helper may not read the screen." "Install the package again: sudo pacman -S renver"
  fi
  check_graphics
  if ((OLD_NVIDIA)); then
    warn "The pacman package cannot record with this NVIDIA driver, because the FFmpeg of Arch needs 610."
    note "Remove the package and use the installer, which takes another build:"
    note "sudo pacman -Rc renver && curl -fsSL https://renver.app/install.sh | bash"
  fi
  old_copies
}

# Offers to delete the programs that install.sh put into /usr/local/bin. The
# shell finds those before the ones of the package.
old_copies() {
  local folder=/usr/local/bin file found=()
  # Without the helper beside it, an nvr there is some other program.
  if [[ ! -e $folder/nvr-kms-helper ]]; then return 0; fi
  for file in "${PROGRAMS[@]/#/$folder/}"; do
    if [[ -e $file ]]; then found+=("$file"); fi
  done
  if ((!INTERACTIVE && !ASSUME_YES)); then
    warn "$folder has an older Renver, which runs in place of this one. Delete it: sudo rm ${found[*]}"
  elif confirm "Delete the older Renver in $folder? It runs in place of this one." y; then
    if [[ -e $folder/renver-clips ]]; then
      CLIPS_BEFORE=1
      remove_clips_entry
    fi
    as_root rm -f "${found[@]}"
    ok "Deleted the older Renver from $folder"
  else
    warn "The older Renver in $folder stays, and 'nvr' runs that one."
  fi
}

key_reader_package() {
  local present=n
  if pacman -Qq "$READER_PACKAGE" >/dev/null 2>&1; then present=y; fi
  ask_for_key_reader "$present" Keep
  if ((KEY_READER)); then
    if [[ $present == n ]]; then
      get_root "Root is needed for pacman."
      if ! quietly "Installing $READER_PACKAGE" as_root pacman -S --needed --noconfirm "$READER_PACKAGE"; then
        die "pacman could not install $READER_PACKAGE." "Run 'sudo pacman -Syu $READER_PACKAGE', then run renver-setup again."
      fi
    fi
    ok "$READER_PACKAGE is installed. Turn the overlay on in the settings panel"
    return 0
  fi
  if [[ $present == y ]]; then
    get_root "Root is needed for pacman."
    if ! quietly "Removing $READER_PACKAGE" as_root pacman -R --noconfirm "$READER_PACKAGE"; then
      die "pacman could not remove $READER_PACKAGE."
    fi
  fi
  ok "The key reader is not installed. To add it later, run renver-setup again"
}

# Sets DETECTED to the config file Hyprland uses, and DETECTED_WHY to how
# the installer knows.
detect_config() {
  local pid args=() i file
  DETECTED=''
  DETECTED_WHY=''
  pid=$(pgrep -u "$(id -u)" -x Hyprland 2>/dev/null | head -n 1 || true)
  if [[ -n $pid && -r /proc/$pid/cmdline ]]; then
    mapfile -d '' -t args <"/proc/$pid/cmdline"
    for ((i = 0; i < ${#args[@]}; i++)); do
      case ${args[i]} in
        -c | --config) file=${args[i + 1]:-} ;;
        --config=*) file=${args[i]#--config=} ;;
        *) continue ;;
      esac
      if [[ -f $file ]]; then
        DETECTED=$file
        DETECTED_WHY='Hyprland is running on this file'
        return 0
      fi
    done
  fi
  for file in "${XDG_CONFIG_HOME:-$HOME/.config}"/hypr/hyprland.{lua,conf}; do
    if [[ -f $file ]]; then
      DETECTED=$file
      DETECTED_WHY='the default location'
      return 0
    fi
  done
}

# Asks for a config file by path. Sets CONFIG, or leaves it empty to skip.
ask_for_config() {
  local reply
  for _ in 1 2 3; do
    printf '    %s?%s Path of the config file, or Enter to skip: ' "$BLUSH$BOLD" "$RESET"
    IFS= read -r reply </dev/tty || reply=''
    if [[ -z $reply ]]; then return 0; fi
    case $reply in "~"/*) reply="$HOME${reply#"~"}" ;; esac
    if [[ -f $reply ]]; then
      CONFIG=$reply
      return 0
    fi
    warn "$reply is not a file."
  done
}

check_config() {
  if [[ ! -f $CONFIG ]]; then die "$CONFIG is not a file." "Give --config the path of your Hyprland config."; fi
}

choose_config() {
  local reply
  if [[ -n $CONFIG ]]; then
    check_config
    return 0
  fi
  detect_config
  if ((!INTERACTIVE)); then
    CONFIG=$DETECTED
    return 0
  fi
  if [[ -z $DETECTED ]]; then
    note "No Hyprland config was found in the default location."
    ask_for_config
    return 0
  fi
  printf '    %s?%s Which Hyprland config should start the daemon?\n' "$BLUSH$BOLD" "$RESET"
  printf '      %s1%s  %s  %s%s%s\n' "$PINK$BOLD" "$RESET" "$(short "$DETECTED")" "$GREY" "$DETECTED_WHY" "$RESET"
  printf '      %s2%s  another file\n' "$PINK$BOLD" "$RESET"
  printf '      %s3%s  none, I add the line myself\n' "$PINK$BOLD" "$RESET"
  printf '      Choice [1]: '
  IFS= read -r reply </dev/tty || reply=''
  case ${reply:-1} in
    1) CONFIG=$DETECTED ;;
    2) ask_for_config ;;
    *) ;;
  esac
}

# Runs grep with the further arguments on the config files in folder $1. A
# config is often split over files in one folder, so every .lua and .conf
# there counts.
grep_configs() {
  local folder=$1
  shift
  find -L "$folder" -maxdepth 2 -type f \( -name '*.lua' -o -name '*.conf' \) -exec grep "$@" {} + 2>/dev/null
}

# Prints the first line that starts the daemon, as file:number:text, from
# the config files in folder $1. Commented lines do not count.
find_start_line() {
  grep_configs "$1" -HnF 'nvr daemon' |
    grep -vE '^[^:]*:[0-9]+:[[:space:]]*(#|--)' | head -n 1 || true
}

# Appends the line that starts the daemon to $CONFIG, unless the config
# starts it already.
add_start_line() {
  local line comment found
  case $CONFIG in
    *.lua)
      comment='--'
      line="hl.on(\"hyprland.start\", function() hl.exec_cmd(\"$NVR daemon\") end)"
      ;;
    *)
      comment='#'
      line="exec-once = $NVR daemon"
      ;;
  esac
  found=$(find_start_line "$(dirname "$CONFIG")")
  if [[ -n $found ]]; then
    ok "$(short "${found%%:*}") starts the daemon already"
    if ((SETUP)) && [[ $found == *"/usr/local/bin/nvr daemon"* ]]; then
      warn "That line names /usr/local/bin/nvr. Change it to: $NVR daemon"
    fi
    return 0
  fi
  if [[ ! -w $CONFIG ]]; then
    warn "$(short "$CONFIG") is not writable. Add this line to it yourself:"
    note "$line"
    return 0
  fi
  cp -p "$CONFIG" "$CONFIG.renver.bak"
  printf '\n%s %s\n%s\n' "$comment" "$MARK" "$line" >>"$CONFIG"
  ok "Added the start line to $(short "$CONFIG")"
  note "$line"
  note "The file as it was: $(short "$CONFIG.renver.bak")"
}

# Matches the command line of the daemon.
DAEMON='(^|/)nvr daemon( |$)'

daemon_running() {
  pgrep -u "$(id -u)" -f "$DAEMON" >/dev/null 2>&1
}

# Asks the daemon to stop and waits up to 5 seconds for it to go. On the
# way out the daemon removes its socket and its Hyprland hotkeys.
stop_daemon() {
  local i
  pkill -u "$(id -u)" -f "$DAEMON" || true
  for i in {1..25}; do
    if ! daemon_running; then return 0; fi
    sleep 0.2
  done
  return 1
}

start_daemon() {
  local i status=''
  STARTED=0
  if ((!START)); then return 0; fi
  if [[ -z ${WAYLAND_DISPLAY:-} ]]; then
    note "This is not a Wayland session, so the daemon is not started now."
    return 0
  fi
  if daemon_running; then
    if ! confirm "A daemon is running. Restart it now? That clears its replay buffer." n; then
      warn "The running daemon keeps its old version until you restart it."
      return 0
    fi
    if ! stop_daemon; then
      warn "The running daemon did not stop. Stop it yourself, then run: $NVR daemon"
      return 0
    fi
  elif ((SETUP)) && ! confirm "Start the daemon now?" y; then
    return 0
  fi
  setsid -f "$PREFIX/nvr" daemon >/dev/null 2>&1 </dev/null
  for i in {1..25}; do
    if status=$("$PREFIX/nvr" status 2>/dev/null); then
      STARTED=1
      break
    fi
    sleep 0.2
  done
  if ((!STARTED)); then
    warn "The daemon did not answer. Run '$NVR daemon' in a terminal to see why."
    return 0
  fi
  ok "The daemon is running"
  while IFS= read -r i; do note "$i"; done <<<"$status"
}

autostart() {
  if ((!AUTOSTART)); then
    note "The Hyprland config is left alone, as asked."
  else
    choose_config
    if [[ -n $CONFIG ]]; then
      add_start_line
    else
      note "No config was edited. Start the daemon with your session: $NVR daemon"
    fi
  fi
  start_daemon
}

summary() {
  local face='' done="Renver $VERSION is installed."
  if ((SETUP)); then
    done="Renver $VERSION is set up."
  elif [[ $BEFORE == "$VERSION" ]]; then
    done="Renver $VERSION is up to date."
  elif updating; then
    done="Renver is updated from $BEFORE to $VERSION."
  elif [[ -n $BEFORE ]]; then
    done="Renver $VERSION is installed in place of $BEFORE."
  fi
  if ((UTF)); then face='  \(^o^)/'; fi
  printf '\n  %s%s%s%s%s%s\n' "$BOLD" "$done" "$RESET" "$PINK" "$face" "$RESET"
  if ((STARTED)); then
    note "Clips go to ~/Videos/clips/<game>/"
  else
    note "Start recording with: $NVR daemon"
  fi
  note "Every setting: https://github.com/$REPO#readme"
  printf '\n'
}

# --- Removal -----------------------------------------------------------------

# Takes the comment and the line the installer wrote out of config file $1,
# with the empty line above them.
remove_start_line() {
  local file=$1
  if [[ ! -w $file ]]; then
    warn "$(short "$file") is not writable. Remove the Renver lines from it yourself."
    return 0
  fi
  awk -v mark="$MARK" '
    function flush() { if (held) print line; held = 0 }
    index($0, mark) { if (held && line == "") held = 0; flush(); after = 1; next }
    after { after = 0; if (index($0, "nvr daemon")) next }
    { flush(); line = $0; held = 1 }
    END { flush() }
  ' "$file" >"$TMP/config"
  cat "$TMP/config" >"$file"
  rm -f "$file.renver.bak"
  ok "Took the start line out of $(short "$file")"
}

# Deletes the programs that this installer put into $PREFIX.
remove_programs() {
  local file found=() left
  for file in "${PROGRAMS[@]/#/$PREFIX/}"; do
    if [[ -e $file ]]; then found+=("$file"); fi
  done
  if ((${#found[@]} == 0)); then
    note "No Renver programs are in $(short "$PREFIX")."
  else
    if [[ -w $PREFIX ]]; then
      rm -f "${found[@]}"
    else
      get_root "Root is needed to delete the programs in $PREFIX."
      as_root rm -f "${found[@]}"
    fi
    left="${found[*]##*/}"
    ok "Deleted ${left// / and } from $(short "$PREFIX")"
  fi
}

uninstall() {
  local file found=() folder left settings="${XDG_CONFIG_HOME:-$HOME/.config}/nvr" face=''
  STEPS=3
  banner
  if ((!ASSUME_YES)); then
    if ((!INTERACTIVE)); then
      die "There is nobody to ask here." "Add --yes to remove Renver without the question."
    fi
    printf '\n'
    if ! confirm "Remove Renver? That stops the daemon and clears its replay buffer." n; then
      note "Nothing was removed."
      exit 0
    fi
  fi

  step 1 STOP
  if ! daemon_running; then
    note "No daemon is running."
  elif stop_daemon; then
    ok "Stopped the daemon"
  else
    die "The daemon did not stop." "Stop it yourself with 'pkill -x nvr', then run this again."
  fi

  step 2 REMOVE
  if ((SETUP)); then
    mapfile -t found < <(pacman -Qq renver "$READER_PACKAGE" "$CLIPS_PACKAGE" 2>/dev/null || true)
    get_root "Root is needed for pacman."
    if ! quietly "Removing ${found[*]}" as_root pacman -R --noconfirm "${found[@]}"; then
      die "pacman could not remove ${found[*]}."
    fi
    left="${found[*]}"
    ok "Removed the packages ${left// / and }"
  else
    remove_programs
    remove_clips_entry
  fi
  if remove_menus; then ok "Took Renver out of the context menu"; fi

  step 3 HYPRLAND
  if [[ -n $CONFIG ]]; then
    check_config
  else
    detect_config
    CONFIG=$DETECTED
  fi
  if ((!AUTOSTART)); then
    note "The Hyprland config is left alone, as asked."
  elif [[ -z $CONFIG ]]; then
    note "No Hyprland config was found. If yours starts the daemon, name it with --config."
  else
    folder=$(dirname "$CONFIG")
    mapfile -t found < <({
      grep -lF -- "$MARK" "$CONFIG" 2>/dev/null || true
      grep_configs "$folder" -lF -- "$MARK" || true
    } | sort -u)
    if ((${#found[@]} == 0)); then
      note "The installer's start line is not in $(short "$folder")."
    fi
    for file in "${found[@]}"; do remove_start_line "$file"; done
    left=$(find_start_line "$folder")
    if [[ -n $left ]]; then
      file=${left%%:*}
      left=${left#*:}
      warn "$(short "$file") still starts the daemon on line ${left%%:*}. The installer did not write that line, so it stays."
    fi
  fi

  if ((UTF)); then face='  (;_;)/'; fi
  printf '\n  %sRenver is removed.%s%s%s%s\n' "$BOLD" "$RESET" "$PINK" "$face" "$RESET"
  if [[ -d $HOME/Videos/clips ]]; then note "Your clips stay in ~/Videos/clips"; fi
  if [[ -d $settings ]]; then note "Your settings stay in $(short "$settings")"; fi
  note "ffmpeg, pipewire and the other packages stay installed."
  printf '\n'
}

cleanup() {
  if [[ -n ${TMP:-} ]]; then rm -rf "$TMP"; fi
  if ((${TTY:-0})); then printf '\033[?25h'; fi
}

main() {
  if [[ ${0##*/} == renver-setup ]]; then
    SETUP=1
    PREFIX=/usr/bin
    NVR=nvr
  fi
  while (($# > 0)); do
    case $1 in
      --config) CONFIG=${2:?--config needs a file} && shift ;;
      --config=*) CONFIG=${1#--config=} ;;
      --version) VERSION=${2:?--version needs a release} && shift ;;
      --version=*) VERSION=${1#--version=} ;;
      --prefix) PREFIX=${2:?--prefix needs a folder} && shift ;;
      --prefix=*) PREFIX=${1#--prefix=} ;;
      --no-autostart) AUTOSTART=0 ;;
      --no-start) START=0 ;;
      --key-reader) KEY_READER=1 ;;
      --no-key-reader) KEY_READER=0 ;;
      --context-menu) CONTEXT_MENU=1 ;;
      --no-context-menu) CONTEXT_MENU=0 ;;
      --clips) CLIPS=1 ;;
      --no-clips) CLIPS=0 ;;
      --yes | -y) ASSUME_YES=1 ;;
      --uninstall) UNINSTALL=1 ;;
      --help | -h)
        usage
        exit 0
        ;;
      *)
        usage >&2
        printf '\nUnknown option: %s\n' "$1" >&2
        exit 2
        ;;
    esac
    shift
  done
  case $CONFIG in "~"/*) CONFIG="$HOME${CONFIG#"~"}" ;; esac

  setup_ui
  TMP=$(mktemp -d)
  LOG="$TMP/log"
  trap cleanup EXIT
  trap 'exit 130' INT TERM

  if ((UNINSTALL)); then
    uninstall
    return 0
  fi

  if ((SETUP)); then
    STEPS=4
    banner
    step 1 CHECK
    check_package
    step 2 "KEYS"
    key_reader_package
    step 3 CLIPS
    clips_package
    step 4 HYPRLAND
    autostart
    summary
    return 0
  fi

  banner
  step 1 CHECK
  check
  step 2 PACKAGES
  packages
  step 3 DOWNLOAD
  download
  if updating; then step 4 UPDATE; else step 4 INSTALL; fi
  install_programs
  step 5 MENU
  context_menu
  step 6 CLIPS
  clips
  step 7 HYPRLAND
  autostart
  summary
}

main "$@"
