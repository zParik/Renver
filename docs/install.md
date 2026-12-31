[Renver](../README.md) / Installing Renver

# Installing Renver

How to install, update and remove Renver on Windows and Linux, and how to build it.

## Windows (early test)

Renver for Windows 10 (version 2004 or newer) and Windows 11 is new. It is
tested on Windows 11 with an NVIDIA card, and briefly with Intel graphics. AMD
graphics and Windows 10 are not tested yet. Graphics that are part of the
processor record 1080p at most, and no picture twice: a clip of a game at 43 FPS
had about 38 frames a second. That cost the game 7 to 8% of its frame rate on a
10th generation Intel laptop, and 10 to 11% at 130 FPS. Keep `codec = "h264"` on
Intel chips up to that generation: most of them do HEVC with the same units that
draw the game. An NVIDIA card needs driver 531.61 or newer. In PowerShell,
without administrator rights:

```powershell
irm https://raw.githubusercontent.com/zParik/Renver/main/packaging/windows/install.ps1 | iex
```

The same line updates it. Or download `renver-<version>-windows-x86_64-setup.exe`
from the [releases](https://github.com/zParik/Renver/releases/latest). It is not
signed, so Windows may say that it protected your PC: choose "More info", then
"Run anyway". Both install the same, and either one updates what the other
installed.

`CTRL+F10` saves a clip, `CTRL+F11` starts and stops a recording, `CTRL+F8` takes
a screenshot, and `CTRL+F9` opens the settings over the game. Uninstall it under
Settings > Apps. Your clips and
settings stay. The options are at the top of
[the script](../packaging/windows/install.ps1).

Renver records the game's window. With "All the time" in the settings it
records a whole display, also while no game runs, and "Display" chooses which
one. Clips without a game go to the folder `Desktop`. Keys are drawn into the
clip only while a game is in front.

## Install with pacman

On Arch Linux, add Renver's package repository once. The first three commands
fetch the key that signs the packages and tell pacman to trust it:

```sh
curl -fsSLO https://renver.app/renver.asc
sudo pacman-key --add renver.asc
sudo pacman-key --lsign-key 96CA9A77D45C2E8E6D098010FFDD690AB9A1625F
printf '\n[renver]\nServer = https://github.com/zParik/Renver/releases/latest/download\n' | sudo tee -a /etc/pacman.conf
```

Then install Renver and set it up:

```sh
sudo pacman -Syu renver
renver-setup
```

`renver-setup` asks before each change: whether to install the key reader for
the [input overlay](input-overlay.md#the-input-overlay), which Hyprland config should start the
daemon, and whether to start it now. If the installer below put an older Renver
into `/usr/local/bin`, it offers to delete that. Run it again to change an
answer.

New versions come with `sudo pacman -Syu`. The packages are built against
Arch's current FFmpeg, and a daily job builds them again when Arch moves to a
new one. Until that is done, pacman can refuse a system update that brings the
new FFmpeg.

The package cannot be installed next to `neovim-remote`, because both have a
program named `nvr`.

`renver-setup --uninstall` removes the packages and the start line, and keeps
your clips and settings.

## Debian, Ubuntu and Linux Mint (early test)

One package is for Debian 12 and 13, Ubuntu 23.04 and newer, Linux Mint 22 and
what is based on them. It needs an NVIDIA card with NVIDIA's own driver, version
530.41.03 or newer, or AMD or Intel graphics that can encode video.
Download `renver_<version>_amd64.deb` from the
[releases](https://github.com/zParik/Renver/releases/latest) and install it:

```sh
sudo apt install ./renver_*_amd64.deb
```

Renver starts when you log in the next time, or at once with `nvr daemon`. To
draw your keys and mouse into the clips, also install
`renver-input-helper_<version>_amd64.deb`, which holds
[the key reader](input-overlay.md#the-key-reader).

On GNOME, the default desktop of Ubuntu and Debian, `CTRL+F10` saves a clip,
because GNOME uses `ALT+F10` itself to maximize a window. `ALT+Z` opens the
settings panel. Recording has not been tried on GNOME yet.

`sudo apt remove renver` uninstalls it. Your clips and settings stay.

## Install from the release

The release archive is built on Arch Linux and links against Arch's FFmpeg and
PipeWire packages. On another distribution, build from source.

On Arch Linux with Hyprland, the installer does every step of this section
and the next:

```sh
curl -fsSL https://renver.app/install.sh | bash
```

It installs the packages, downloads the newest release and checks its SHA-256,
copies the programs to `/usr/local/bin`, runs `setcap`, adds the line that
starts the daemon to your Hyprland config, and starts the daemon. It finds the
config file Hyprland is running on and asks before it writes. The file as it
was is kept beside it as `<name>.renver.bak`.

It also asks whether to install the key reader for the
[input overlay](input-overlay.md#the-input-overlay). The default answer is no.
The same goes for [Renver Clips](renver-clips.md), the app to look through your
clips.

| Option | What it does |
|--------|--------------|
| `--config FILE`  | Write the start line to this Hyprland config, without asking. |
| `--no-autostart` | Leave the Hyprland config alone. |
| `--no-start`     | Do not start the daemon now. |
| `--key-reader`   | Also install the key reader for the [input overlay](input-overlay.md#the-input-overlay), without asking. |
| `--no-key-reader` | Leave the key reader out without asking, and delete it if it is there. |
| `--context-menu` | Add [Renver to the right-click menu](using-renver.md#edit-any-video-from-the-file-manager) of file managers, without asking. |
| `--no-context-menu` | Leave the right-click menu alone without asking, and delete the entries if they are there. |
| `--clips` | Also install [Renver Clips](renver-clips.md), without asking. |
| `--no-clips` | Leave Renver Clips out without asking, and delete it if it is there. |
| `--version X`    | Install release X instead of the newest. |
| `--prefix DIR`   | Put the programs in DIR instead of `/usr/local/bin`. |
| `--yes`          | Ask nothing and take the default answers. |

Options go after `bash -s --`, for example
`curl -fsSL https://renver.app/install.sh | bash -s -- --no-start`.

To remove Renver again:

```sh
curl -fsSL https://renver.app/uninstall.sh | bash
```

That stops the daemon, deletes the programs and takes the start line back
out of the Hyprland config. It removes that line only where the installer
wrote it. Your clips, the settings in `~/.config/nvr` and the packages stay.
If the start line is in a config outside Hyprland's own folder, name the file
with `--config FILE`.

The same steps by hand:

```sh
sudo pacman -S --needed ffmpeg pipewire libglvnd libxkbcommon libnotify
tar -xzf renver-0.2.6-alpha-x86_64-archlinux.tar.gz
cd renver-0.2.6-alpha-x86_64-archlinux
sudo install -Dm755 nvr nvr-kms-helper -t /usr/local/bin
sudo setcap cap_sys_admin+ep /usr/local/bin/nvr-kms-helper
```

With an NVIDIA card you also need the proprietary driver (`nvidia-utils` on
Arch), which provides NVENC and CUDA. The FFmpeg of Arch only works with driver
610 or newer. For an older one, such as the 580 series that GTX 900 and 1000 and
Quadro M and P cards stay on, take the
`renver-<version>-x86_64-linux.tar.gz` archive instead. It brings its own FFmpeg
and works with driver 530.41.03 or newer. The install script does this by itself;
the pacman package cannot.

On an NVIDIA card Renver encodes with code of its own, through NVIDIA's encoder
library. If that cannot start, it uses FFmpeg. `NVR_ENCODER=ffmpeg nvr daemon`
always uses FFmpeg, for example to find out whether a fault is in Renver's own
encoder.

## Other distributions

`renver-<version>-x86_64-linux.tar.gz` holds the same programs as the Debian
package, with FFmpeg's libraries inside `nvr`. It needs glibc 2.36 or newer and
PipeWire 0.3.65 or newer. The programs were started on Arch Linux, Debian 12,
Ubuntu 24.04, Fedora and openSUSE Tumbleweed; recording has only been done on
Arch Linux.

Install `ffmpeg` for the [small copies](using-renver.md#small-copies). The one that Fedora and
openSUSE ship has no x264, so there take `ffmpeg` from RPM Fusion or Packman.
Then:

```sh
tar -xzf renver-0.2.6-alpha-x86_64-linux.tar.gz
cd renver-0.2.6-alpha-x86_64-linux
sudo install -Dm755 nvr nvr-kms-helper -t /usr/local/bin
sudo setcap cap_sys_admin+ep /usr/local/bin/nvr-kms-helper
```

## Build from source

Rust and clang are needed on top of the packages above.

```sh
sudo pacman -S --needed rust clang ffmpeg pipewire libglvnd libxkbcommon libnotify
git clone https://github.com/zParik/Renver.git
cd Renver
cargo build --release
sudo install -Dm755 target/release/nvr target/release/nvr-kms-helper -t /usr/local/bin
sudo setcap cap_sys_admin+ep /usr/local/bin/nvr-kms-helper
```

The build generates its FFmpeg bindings from the headers installed on your
system. Versions older than FFmpeg 9.1 are untested.

## The setcap step

Linux lets a program read another program's screen buffers from KMS only if it
holds the `CAP_SYS_ADMIN` capability. Renver gives that capability to one small
program, `nvr-kms-helper`, which does nothing except hand screen buffers to the
daemon. The daemon runs as your normal user.

Two things follow from this:

- Replacing the helper file removes the capability. Run `setcap` again after
  every update. The installer and the pacman package do that themselves.
- Any local user who can run `nvr-kms-helper` can read the screen through it.
  On a shared machine, restrict who can execute it.
