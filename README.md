<h1 align="center">Renver</h1>

<p align="center"><img src="site/icon.svg" width="128" height="128" alt="Renver's mark, the head of a horse"></p>

<div align="center">

[![Newest release](https://img.shields.io/github/v/release/zParik/Renver?include_prereleases&label=release&labelColor=0b0b0d&color=ff2e88)](https://github.com/zParik/Renver/releases)
[![Downloads](https://img.shields.io/github/downloads/zParik/Renver/total?label=downloads&labelColor=0b0b0d&color=ff2e88)](https://github.com/zParik/Renver/releases)
[![Build](https://img.shields.io/github/actions/workflow/status/zParik/Renver/ci.yml?branch=main&label=build&labelColor=0b0b0d&color=ff2e88)](https://github.com/zParik/Renver/actions/workflows/ci.yml)
[![Runs on Linux and Windows](https://img.shields.io/badge/runs%20on-Linux%20%7C%20Windows-ff2e88?labelColor=0b0b0d)](https://zparik.github.io/Renver/)
[![Written in Rust](https://img.shields.io/badge/written%20in-Rust-ff2e88?labelColor=0b0b0d&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![License](https://img.shields.io/github/license/zParik/Renver?label=license&labelColor=0b0b0d&color=ff2e88)](LICENSE)
[![Listed on Rustyard](https://rustyard.store/badge.svg)](https://rustyard.store/apps/renver/)

</div>

```
(-_-)   (O_O)!?   [Alt+F10]   \(^o^)/
```

Renver is an instant-replay recorder for Linux gamers. While a game runs, it
keeps the last 5 seconds to 5 minutes of video and audio in memory. Press a
key and that stretch becomes an MP4 in `~/Videos/clips/<game>/`.

The command is called `nvr`.

Frames are read from the kernel's display layer (KMS), composited with OpenGL
and encoded by NVENC, or by VA-API on AMD and Intel graphics. All three steps
run on the GPU, and only the compressed video reaches system memory.
Nothing is written to disk until you save a clip or start a recording.

Website: <https://zparik.github.io/Renver/>

## Status

Version 0.2.5-alpha. It has been run on one machine: Arch Linux, Hyprland
0.57, an NVIDIA RTX 50-series laptop GPU, FFmpeg 9.1, PipeWire 1.6.

Works:

- Recording starts when a game launched by Steam, Heroic, Lutris or Prism
  Launcher (Minecraft) appears, and stops about 10 seconds after it exits. Games it has picked up so far:
  War Thunder, Age of Empires, Death's Gambit, Star Wars Battlefront 2 and
  World War Z.
  Tools that Steam lists as games are left alone: Wallpaper Engine, SteamVR,
  Lossless Scaling, OBS Studio, Blender and 15 others.
- H.264, HEVC and AV1 video at the monitor's resolution, up to its refresh
  rate.
- On Hyprland, `record = "games"` records the game's window and not the
  rest of the monitor. See [What a clip shows](#what-a-clip-shows).
- Separate audio tracks for the game, for everything else, for the
  microphone and for Discord. See [Audio tracks](#audio-tracks).
- An optional overlay that draws your keys and mouse into the clips. See
  [The input overlay](#the-input-overlay).
- An optional small copy of every clip that fits Discord's upload limit. See
  [Small copies](#small-copies).
- A copy of any clip with only the audio tracks you pick, from the right-click
  menu. See [Pick the audio tracks of a copy](#pick-the-audio-tracks-of-a-copy).
- Recording from start to stop, to a file on the disk, with a key of its own. See
  [Recording from start to stop](#recording-from-start-to-stop).
- An optional phrase that you say to save a clip, with no key pressed. It is
  experimental. See
  [Saving a clip with your voice](#saving-a-clip-with-your-voice).
- Keys for two shorter clips and for a screenshot. See
  [Shorter clips](#shorter-clips) and [Screenshots](#screenshots).
- One folder of clips per game, created on the first save.
- A settings panel that opens with `nvr overlay`, and settings that the
  running daemon applies without a restart.
- The settings panel in 13 languages. See [Languages](#languages).
- On Hyprland, KDE Plasma and GNOME, the daemon registers the hotkeys itself.

Renver costs a few percent of the frame rate when the graphics card is the limit,
and next to nothing when the processor is. See
[What it costs](#what-it-costs). For graphics that are part of the processor see
[AMD and Intel graphics](#amd-and-intel-graphics).

Does not work yet:

- AMD and Intel graphics are new. On Linux they were tried with a test picture:
  a Radeon RX 6950 XT, a Radeon 610M and the graphics of a Core i7-14700HX. AMD
  on Windows is not tested. See
  [AMD and Intel graphics](#amd-and-intel-graphics).
- Recording a single window on a compositor other than Hyprland. There
  `record = "games"` records the whole monitor, and `nvr status` says so.
- The settings panel on X11.
- Registering hotkeys on Sway and other compositors that are not named above.
  `nvr status` prints the line to add to the compositor's config.

Not tried yet:

- Recording on any compositor other than Hyprland. On GNOME and KDE Plasma only
  the panel and the hotkeys have been tried.
- Games with a native Wayland window.
- Discord clients other than the official one.
- Hotkeys with a classic `hyprland.conf`, and after `hyprctl reload`.
- The spoken phrase with more than one voice and one microphone. On Windows it
  has run under Wine only.

Experimental, and not promised as a feature:

- Automatic clips: the last seconds are saved when something happens in a
  game, such as a kill, a death or a win. Nothing is written yet, and every
  game needs its own code for it.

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
[the script](packaging/windows/install.ps1).

Renver records the game's window. With "All the time" in the settings it
records a whole display, also while no game runs, and "Display" chooses which
one. Clips without a game go to the folder `Desktop`. Keys are drawn into the
clip only while a game is in front.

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
[the key reader](#the-key-reader).

On GNOME, the default desktop of Ubuntu and Debian, `CTRL+F10` saves a clip,
because GNOME uses `ALT+F10` itself to maximize a window. `ALT+Z` opens the
settings panel. Recording has not been tried on GNOME yet.

`sudo apt remove renver` uninstalls it. Your clips and settings stay.

## Install with pacman

On Arch Linux, add Renver's package repository once. The first three commands
fetch the key that signs the packages and tell pacman to trust it:

```sh
curl -fsSLO https://zparik.github.io/Renver/renver.asc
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
the [input overlay](#the-input-overlay), which Hyprland config should start the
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

## Install from the release

The release archive is built on Arch Linux and links against Arch's FFmpeg and
PipeWire packages. On another distribution, build from source.

On Arch Linux with Hyprland, the installer does every step of this section
and the next:

```sh
curl -fsSL https://zparik.github.io/Renver/install.sh | bash
```

It installs the packages, downloads the newest release and checks its SHA-256,
copies the programs to `/usr/local/bin`, runs `setcap`, adds the line that
starts the daemon to your Hyprland config, and starts the daemon. It finds the
config file Hyprland is running on and asks before it writes. The file as it
was is kept beside it as `<name>.renver.bak`.

It also asks whether to install the key reader for the
[input overlay](#the-input-overlay). The default answer is no.

| Option | What it does |
|--------|--------------|
| `--config FILE`  | Write the start line to this Hyprland config, without asking. |
| `--no-autostart` | Leave the Hyprland config alone. |
| `--no-start`     | Do not start the daemon now. |
| `--key-reader`   | Also install the key reader for the [input overlay](#the-input-overlay), without asking. |
| `--no-key-reader` | Leave the key reader out without asking, and delete it if it is there. |
| `--context-menu` | Add [Renver to the right-click menu](#edit-any-video-from-the-file-manager) of file managers, without asking. |
| `--no-context-menu` | Leave the right-click menu alone without asking, and delete the entries if they are there. |
| `--version X`    | Install release X instead of the newest. |
| `--prefix DIR`   | Put the programs in DIR instead of `/usr/local/bin`. |
| `--yes`          | Ask nothing and take the default answers. |

Options go after `bash -s --`, for example
`curl -fsSL https://zparik.github.io/Renver/install.sh | bash -s -- --no-start`.

To remove Renver again:

```sh
curl -fsSL https://zparik.github.io/Renver/uninstall.sh | bash
```

That stops the daemon, deletes the programs and takes the start line back
out of the Hyprland config. It removes that line only where the installer
wrote it. Your clips, the settings in `~/.config/nvr` and the packages stay.
If the start line is in a config outside Hyprland's own folder, name the file
with `--config FILE`.

The same steps by hand:

```sh
sudo pacman -S --needed ffmpeg pipewire libglvnd libxkbcommon libnotify
tar -xzf renver-0.2.5-alpha-x86_64-archlinux.tar.gz
cd renver-0.2.5-alpha-x86_64-archlinux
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

### What it costs

Measured on 25 December 2026 with version 0.2.2-alpha and the benchmarks that
the games bring along, on a laptop with an RTX 5060 and a Core i7-14700HX.
Renver recorded the game's window at 2560x1440 and 60 FPS in H.264, without a
clip being saved. Each number is the average of 2 to 4 runs.

| Game | Score without Renver | Score with Renver | Difference |
|------|------|------|------|
| Age of Empires II, limited by the processor | 1312 | 1308 | -0.3% |
| World War Z, High | 12104 | 11676 | -3.5% |
| War Thunder, Movie | 5813 | 5475 | -5.8% |

The two runs of Age of Empires II differ from each other by more than that. In
the other two games the card drew the same power with and without Renver, about
62 and 68 W, and its clock was about 5% lower with it. A card with power to spare
may lose less; that has not been measured. In Age of Empires II the card drew 9 W
more with Renver.

All of this was measured on Hyprland, which draws a window a second time when it
is recorded. That is part of the cost: on 26 December 2026 War Thunder lost 5.4%
with its window recorded and 3.1% with the whole screen recorded. Since
0.2.3-alpha Renver takes a fullscreen game
[from the screen](#a-fullscreen-game-from-the-screen); the table is older than
that. Other compositors record the whole monitor, and what that costs there has
not been measured.

If you use KDE Plasma, GNOME, another desktop or Windows, your numbers would
help. Run the benchmark of a game at least twice with Renver recording and twice
with it closed, at the same settings, and add the scores to the pinned issue
[Benchmarking Renver](https://github.com/zParik/Renver/issues/4). It
lists what to write down.

### AMD and Intel graphics

These are encoded through VA-API. AMD's driver for it is part of `mesa` on
Arch, and Intel's is `intel-media-driver`. `vainfo --display drm` from
`libva-utils` lists what your card can encode: lines that end in
`VAEntrypointEncSlice` or `VAEntrypointEncSliceLP`. Renver records with the card
that your monitor is connected to. If that cannot encode the codec you chose,
nothing is recorded, and `nvr status` says why.

Graphics that are part of the processor share its power with the game. There
Renver scales the video down to 1080p at most. On Intel it uses the small
encoder that leaves the 3D part of the chip to the game, where there is one.

What it costs was measured with a program that keeps the graphics as busy as a
heavy game does, at about 60 FPS, and a drawn test picture in place of the
screen. Recording 1080p at 60 FPS took 3% of its frame rate on a Radeon 610M, and
3 to 6% on the graphics of a Core i7-14700HX.

## Other distributions

`renver-<version>-x86_64-linux.tar.gz` holds the same programs as the Debian
package, with FFmpeg's libraries inside `nvr`. It needs glibc 2.36 or newer and
PipeWire 0.3.65 or newer. The programs were started on Arch Linux, Debian 12,
Ubuntu 24.04, Fedora and openSUSE Tumbleweed; recording has only been done on
Arch Linux.

Install `ffmpeg` for the [small copies](#small-copies). The one that Fedora and
openSUSE ship has no x264, so there take `ffmpeg` from RPM Fusion or Packman.
Then:

```sh
tar -xzf renver-0.2.5-alpha-x86_64-linux.tar.gz
cd renver-0.2.5-alpha-x86_64-linux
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

## Use

```sh
nvr daemon            # record whenever a game is running
nvr daemon --always   # record all the time, for this run
nvr save              # write the replay buffer to a clip
nvr save-short        # write only the last 30 seconds, or what you set
nvr save-medium       # write only the last minute, or what you set
nvr screenshot        # save a picture of what is recorded
nvr record            # start a recording to a file, or end the one that runs
nvr status            # show what the daemon is doing
nvr overlay           # open the settings panel, or close it when it is open
nvr reload            # apply an edited config file to the running daemon
nvr --version
```

`nvr daemon` records while a game runs, or all the time when `config.toml`
has `record = "always"`. `nvr daemon --always` records all the time until
that daemon exits, whatever `record` says.

`nvr save` prints the path of the new clip and sends a desktop notification.
If the daemon cannot record, `nvr status` gives the reason. While it
records, a `source:` line says what the recording holds. It also prints one
line per hotkey.

### What a clip shows

| Mode | Picture |
|------|---------|
| `record = "games"` | On Hyprland, the game's window and nothing else. On other compositors, the whole monitor. |
| `record = "always"`, or `nvr daemon --always` | One whole monitor: every window, bar and notification on it. |

In "games" mode the daemon asks Hyprland for its window list and takes the
window of a process that a game launcher started. Among several such
windows it takes a fullscreen one first, then the focused one, then the
largest. A window of any other program is never taken, also not when it
covers the screen.

Where a whole monitor is recorded, it is the one set as `monitor`, else the
largest. "Display" in the settings panel sets it. While that monitor is off
or unplugged, the daemon does not record another one in its place: it says so
in `nvr status` and starts again when the monitor is back.

Where only the game's window is recorded, the frame has the resolution of the
monitor that holds the window when recording starts. A fullscreen game fills the frame. A window of another size is
scaled to fit and centred on black. The pointer is in the picture while it
is over the window.

Until the game has a window, the clip is black. After 30 seconds without a
window the daemon records the whole monitor, sends one desktop notification,
and moves to the window when it opens. None of these changes restarts the
recording, so the buffer keeps what it held.

The whole monitor is also recorded when one window cannot be recorded: on a
compositor other than Hyprland, on a compositor without the
`ext-image-copy-capture-v1` protocol, or when `libgbm` gives no buffer.
`libgbm.so.1` is part of `mesa`, which Hyprland depends on. `nvr status`
then gives the reason on its `source:` line, for example:

```
source: the whole screen, because this desktop cannot record one window: only Hyprland can be asked which window is the game's
```

### A fullscreen game, from the screen

To capture a window, Hyprland draws it a second time, and the game pays for
that with some of its frame rate. A fullscreen game is spared this: while
Hyprland draws the game and nothing else on the monitor, the daemon takes the
picture from the screen. Hyprland says when that is so, and the daemon asks
it for every frame. On Hyprland a game in a window costs more frame rate than
a fullscreen one, because Hyprland draws the window a second time for the
recording.

As soon as Hyprland draws anything else (a notification, a panel, another
window, a popup of the game, a change of workspace), or does not answer in
time, the picture comes from the window again. The video stands still for a
few frames at each such change. With a screen shader or a zoom set in
Hyprland, on a monitor that is turned, or on one with other colors than plain
sRGB (an HDR or wide preset, SDR brightness or saturation changed), the
window is captured all the time.

To blur a notification later and keep the video running, let notifications
in: "Notifications" under "More options" in the panel, or
`notifications_in_clips = true`. The picture then stays on the screen while a
notification or a panel is shown over the fullscreen game, and that is in the
clip, the settings panel of Renver too. A game in a window is still captured
without them.

Two things are not covered: a message of Hyprland itself that is shown for
less than a tenth of a second (`hyprctl notify` with a very short time),
and a plugin that draws on its own. Either can get into a frame.
`fullscreen_from_screen = false` in the config file captures the window all
the time, as before.

### Recording from start to stop

`ALT+F9`, "Record" in the settings panel or `nvr record` starts a recording, and
the same again ends it. It goes to `Recording_DATE_TIME.mp4` in the folder of the
game, however long it gets. Clips can still be saved meanwhile.

It holds what clips hold: the game's window during a game. With "All the time",
or when no game runs, it holds the whole display. A recording of a game ends
about 10 seconds after the game closes.

Renver writes the video that it encodes for the buffer anyway, so a recording
needs no second encoder. It takes disk space: about 150 MB a minute at the usual
20 Mbit/s. If the computer crashes, the file can be played up to about the last
2 seconds. Changing the display, frame rate, bitrate, codec or audio tracks ends
a recording. Auto-compress leaves recordings alone.

The video goes to the disk as it comes and does not pile up in memory. Only the
list of its frames does, with about 50 MB an hour. A drive formatted as FAT32
holds no file over 4 GB, which is about 27 minutes.

A recording leaves 10 GB free on the drive it goes to. With less than that it
does not start, and one that runs is completed and ends. Clips can still be saved.

The input overlay is in a recording if it goes into the picture. With "A file of
its own" only clips get that file, and a recording shows no keys.

### After a clip

A clip empties the buffer, so the next one starts where it ended and the two do
not show the same seconds twice. They can share up to 2 seconds, because video
can only be cut at a keyframe. The buffer is emptied once the clip is on the
disk. If saving fails, it stays as it was.

"After a clip" in the settings panel turns this off with "Keep buffer", and so
does `clip_clears_buffer = false`. Every clip then holds the whole buffer, as
before 0.2.4.

### Shorter clips

Two more keys save only the end of the buffer: a short clip of 30 seconds and a
medium one of a minute. Both lengths can be set from 5 seconds to 5 minutes.
The keys are not set at first. Choose them in the settings panel, or use
`nvr save-short` and `nvr save-medium`.

A shorter clip never empties the buffer, so the whole clip can still be saved
after it.

### Screenshots

`ALT+F8` or `nvr screenshot` saves what is being recorded at that moment as
`Screenshot_DATE_TIME.png`, in the folder of the game, without the input
overlay. On Linux the picture is as large as in the video, without the black
bars beside a window. On Windows it has the size of the window or the display.
This works only while Renver records. Otherwise a notification says why there is
no picture.

### Where clips go

```
~/Videos/clips/
├── Hollow Knight Silksong/
│   ├── Replay_2026-12-22_18-04-59.mp4
│   └── Screenshot_2026-12-22_18-10-21.png
└── Desktop/
    └── Replay_2026-12-22_19-30-12.mp4
```

The folder name comes from the game:

| Launcher | Folder name |
|----------|-------------|
| Steam    | The game's title, read from the manifest Steam writes at install time. A shortcut to a non-Steam game has no manifest and gets its numeric id. |
| Lutris   | The game's title, which Lutris exports as `GAME_NAME`. |
| Heroic   | The game's title, looked up in Heroic's own library files by the app name that Heroic exports as `HEROIC_APP_NAME`. Run with one Epic game. For GOG, Amazon and hand-added games the files are read the same way, and that has not been run. A game those files do not list gets the app name. |
| Prism    | The name of the Minecraft instance, which Prism exports as `INST_NAME`. |
| none     | `Desktop`, for clips saved while no game runs, when the daemon records all the time. |

Characters that Windows-formatted drives reject (`/ \ : * ? " < > |`) are
removed, so "Hollow Knight: Silksong" becomes `Hollow Knight Silksong`.

A clip can be up to 2 seconds longer than the configured length, because video
can only be cut at a keyframe and Renver encodes one every 2 seconds.

### Small copies

With "Auto-compress" on in the settings panel, every saved clip gets a copy
that fits into 10, 50 or 500 MB. It appears next to the clip as
`Replay_<time>_10MB.mp4`, and a second notification says when it is ready. A
clip that is already small enough gets no copy.

Copies are made after you close the game. To get one at once, right-click the
clip in [the file manager](#edit-any-video-from-the-file-manager).

While copies are made or wait, the settings panel has a "Cancel compressing"
button beside the status. It drops all of them and keeps the clips.

- The longer the clip, the worse the copy looks. The limits are about 30
  seconds for 10 MB and 150 seconds for 50 MB. Long clips are also scaled
  down, to 480p at the lowest.
- The copy is H.264 with at most 1080p and 60 fps. All audio tracks of the
  clip are mixed into one, because Discord plays only the first.
- "CPU" looks better. It uses at most half of the processor, and only the
  time that no other program wants. A copy you ask for during a game uses at most
  4 threads, on efficiency cores where there are some.
- "GPU" uses NVENC. The same clip took 7 seconds for one try, and a copy that
  comes out too large is made a second time. If that does not fit either, or
  the GPU cannot read the video, the CPU makes the copy. On AMD
  and Intel graphics it always does.
- "Discard" deletes the clip once its copy is finished and checked. The
  separate audio tracks go with it. If the copy fails, or parts of the clip
  could not be read, the clip stays.

Copies are made one at a time, because two at once take as long as one after
the other. The list of waiting clips holds only file names, and a copy uses
fewer threads and less memory when less than 3 GB are free. If a game starts or the daemon stops during
one, the unfinished copy is removed and made again later. Clips that wait are
listed in `~/.local/state/nvr/small-copies`, so they survive a restart. After
a crash, the next start of the daemon removes what was left in the clip folders.

### Edit any video from the file manager

Right-click one or more videos and open "Edit with Renver":

- **Choose tracks and size...** opens [a window](#pick-the-audio-tracks-of-a-copy)
  with every choice. It takes one video at a time.
- **Compress** makes a copy that fits into 10, 50 or 500 MB. "Encode on" in the
  settings panel applies here too. Of a video that is not a Renver clip, the copy
  holds only the first audio track, because the others may be languages.
- **Split track** makes a copy with one audio track alone: Game, Background,
  Microphone or Discord. The picture stays as it is. A notification says so when
  the video has no such track, or when that track is silent.

The copy appears next to the video, and the original always stays. The daemon
does not have to run.

| File manager                                        | Where                                                                                                   |
|-----------------------------------------------------|---------------------------------------------------------------------------------------------------------|
| Windows Explorer                                    | "Edit with Renver". On Windows 11 under "Show more options".                                            |
| Dolphin                                             | "Edit with Renver", with all entries in one list                                                        |
| [Kern](https://github.com/verycareful/kern-desktop) | "Actions", with all entries in one list. Turn on "Actions of installed programs" in its settings first. |
| Nautilus                                            | "Edit with Renver". Needs `nautilus-python`.                                                            |
| Nemo                                                | "Edit with Renver..." for the window, and the three sizes                                               |
| Thunar                                              | "Send To", with the window and the three sizes                                                          |

The installer asks whether to add these entries, and puts them into
`~/.local/share`. The pacman package always has them. With a build from source
or the release archive, copy them yourself, from `packaging/share` or `share`:

```sh
sudo cp -r packaging/share/. /usr/share/
```

Restart the file manager afterwards. In a terminal, the same is
`nvr compress --size 10 video.mp4` or `nvr copy --track game video.mp4`.

### Pick the audio tracks of a copy

Right-click one video and pick "Edit with Renver", then "Choose tracks and
size...". A window opens with three choices:

- **Audio tracks:** which of them the copy has. A track in which nothing can be
  heard is marked "silent". All tracks of a clip are on at first. Of a video that
  is not a Renver clip only the first one is, because the others may be
  languages.
- **Save as:** "One track" mixes them, so that every video player plays all of
  it. "Separate" keeps them apart for a video editor.
- **Size:** "Original" leaves the picture as it is. A 60-second test clip of 229
  MB took under a second. A size in MB makes a [small copy](#small-copies),
  which takes longer.

The icon with 文 and A changes the language of this window and of the settings
panel.

The copy appears next to the video, for example as `Replay_<time>_Game.mp4`, and
the original always stays. In a terminal, the same is `nvr copy video.mp4`. The
window needs Wayland or Windows.

### The settings panel

`nvr overlay` shows a panel on top of the game. Running `nvr overlay` again
closes it, and so does Esc.

| Setting       | What the panel offers                                     |
|---------------|-----------------------------------------------------------|
| Record        | During games, or all the time                             |
| Display       | Which display is recorded: click its name for the list    |
| This window   | Capture the window below the panel, now or the next time  |
| Buffer length | 5 seconds to 5 minutes, in steps of 5 seconds             |
| Frame rate    | 30, 60, 120, 144 or 240                                   |
| Bitrate       | 1 Mbit/s, then 5 to 300 Mbit/s in steps of 5              |
| Codec         | H.264, HEVC or AV1                                        |
| Audio tracks  | `game`, `background`, `mic` and `discord`, each on or off |
| Input overlay | Off or on, its place on a small screen, and its theme     |
| Auto-compress | Off or on, the size, CPU or GPU, and keep or discard the original |
| Clip by voice | Off or on, the phrase to say, and how strict it is         |
| Save clip key | Click it, then press the new combination                  |
| Panel key     | Click it, then press the new combination                  |
| Record key    | Click it, then press the new combination                  |
| Short clip, Medium clip, Screenshot | The keys for these, set the same way |
| Short / medium | How long the two shorter clips are, 5 seconds to 5 minutes |
| After a clip  | Start fresh, or keep the buffer                           |

"More options" holds the colors of the input overlay: held keys, the other keys,
their letters and the mouse. Picking one turns on the custom theme. "Clip by
voice" is on that page too, see
[Saving a clip with your voice](#saving-a-clip-with-your-voice).

The panel also shows whether the daemon is recording and for which game, and
has a "Save clip" button that does what `nvr save` does and a "Record" button
for `nvr record`. "Report a bug" opens the issue page on GitHub in your browser.

"Display" is there when a whole display is recorded and the computer has more
than one: with "All the time", and on desktops where Renver cannot record a
single window. It lists the displays by the names their makers gave them.

"Capture until it closes" is for a game that Renver does not detect, and works
for any other window too, such as a browser. Open the panel while you are in
that window and press it. The clips then hold that window only, and the sound
of its program goes to the `game` track. Clips go to a folder named after the
program. It ends when the window closes or when you press "Stop capturing".
This needs Hyprland.

"Detect next time" makes Renver capture that program's window by itself
whenever it opens, starting with the next time. "Stop detecting" ends that. A
game that Renver detects goes before such a window. Windows are known by the
class that `hyprctl clients` shows, so a program that changes its class, as
Minecraft does with each version, has to be added again. The list is in
`~/.local/state/nvr/detected-windows`, one class on each line, and the daemon
reads it when it starts.

With the keyboard: Tab and Shift+Tab move between the settings and the
buttons, the left and right arrows change the selected setting, and Enter or
Space presses the selected button.
While a hotkey waits for its new combination, Esc cancels and Backspace
removes the hotkey.

The settings fall into two groups.

Buffer length, the input overlay, the small copies, the spoken phrase and the
hotkeys apply at once. A change is written to `~/.config/nvr/config.toml` 0.3 seconds after the last
adjustment, and recording goes on. A shorter buffer drops its oldest part.

Display, frame rate, bitrate, codec and audio tracks need a new recording, and a new
recording starts with an empty buffer. While a recording runs, changing one
of them writes nothing. The panel marks the new choice with a pink outline,
keeps the running one filled in deep pink, and shows a warning with two
buttons:

```
Applying restarts recording and clears the 42 s in the buffer. Save a clip first to keep it.
[Apply and clear buffer]  [Discard changes]
```

- "Apply and clear buffer" writes the settings, and the daemon starts the
  new recording. The panel then reports "recording restarted with an empty
  buffer".
- "Discard changes" sets the controls back to what the daemon records with.
- "Save clip" keeps working while the warning is shown.
- Closing the panel, with Close, Esc, the panel key or a second
  `nvr overlay`, drops the changes. Nothing is applied on close.
- A buffer length or hotkey changed in the meantime is written by itself.
  The waiting settings do not reach `config.toml` with it.

When no recording runs, or the daemon is not running, there is no buffer to
lose, and these four settings are written at once like the others.

Record is the `record` key of `config.toml`. It applies at once, and only
that key is written. "All the time" starts recording if nothing was
recording. "During games" leaves a recording alone while a game runs.

While the daemon records, one line under Record says what the recording
holds: "Records the game's window only", "Records the whole screen", or the
whole screen with the reason, for example "Whole screen: this desktop
cannot record one window".

One change to Record waits for a button instead: "During games" while the
daemon records and no game runs. That stops the recording and empties the
buffer, so the panel shows the two buttons with this warning:

```
Applying stops recording until a game starts and clears the 42 s in the buffer. Save a clip first to keep it.
[Apply and clear buffer]  [Discard changes]
```

A daemon started with `--always` records all the time whatever `record`
says. The row then shows "All the time" next to "Set by --always" and
cannot be changed. A daemon from a version without this setting does not
report its mode, and the row then reads "Restart the daemon to change this".

The Discord chip is there when the running daemon lists `discord` among the
tracks it knows. A daemon from a version without the track does not list
it, and rejects a config file that names it. This is the case after an
update until the daemon is started again. The row then shows the other three
chips with the line "Restart the daemon to record Discord on its own track"
under them, and the panel writes no `discord` to `config.toml`. While no
daemon runs, the chip is there.

Comments in `config.toml`, and `output_dir`, which the panel does not edit,
stay as they are.

If the panel cannot open, `nvr overlay` sends the reason as a desktop
notification.

### Languages

The settings panel is in 13 languages: English (`en`), Spanish (`es`), German
(`de`), French (`fr`), Brazilian Portuguese (`pt-BR`), Italian (`it`), Polish
(`pl`), Turkish (`tr`), Russian (`ru`), Simplified Chinese (`zh-Hans`), Japanese
(`ja`), Korean (`ko`) and Arabic (`ar`). In Arabic the panel runs from right to
left.

It follows the language of the system: the display language on Windows, and on
Linux the first of `LC_ALL`, `LC_MESSAGES` and `LANG` that is set. If that
language is not in the list, the panel is in English. To choose another, click
the icon with 文 and A in the top row, or set `language` in `config.toml` to one
of the codes above. After an update from a version before 0.2.5 the list reads
"Restart the daemon to use this" until the daemon is started again.

Only the panel is translated. Notifications, the tray menu on Windows, the
command line, the log and the config file are in English, and so is the reason
that the panel gives when Renver cannot record.

Each language is one file in [crates/nvr-core/lang](crates/nvr-core/lang), named
after its code. Corrections are welcome, as an issue or a pull request. The top
of [en.toml](crates/nvr-core/lang/en.toml) says how the files work.

### Hotkeys

Wayland gives applications no global hotkeys, so the compositor has to run
`nvr save`, `nvr record` and the others when the keys are pressed.

| Hotkey      | Config key        | Default   | Runs              |
|-------------|-------------------|-----------|-------------------|
| Save clip   | `save_key`        | `ALT+F10` | `nvr save`        |
| Record      | `record_key`      | `ALT+F9`  | `nvr record`      |
| Panel       | `overlay_key`     | `ALT+Z`   | `nvr overlay`     |
| Screenshot  | `screenshot_key`  | `ALT+F8`  | `nvr screenshot`  |
| Short clip  | `short_clip_key`  | none      | `nvr save-short`  |
| Medium clip | `medium_clip_key` | none      | `nvr save-medium` |

A combination is any of `CTRL`, `ALT`, `SHIFT` and `SUPER`, then one key
name such as `F10`, `Z` or `space`, joined by `+`. An empty string turns the
hotkey off.

GNOME, Cinnamon, MATE, XFCE and Unity use `ALT+F10` to maximize a window. There
the save key is `CTRL+F10`, the record key `CTRL+F9` and the screenshot key
`CTRL+F8` until you choose others.

Renver does not replace a shortcut of yours or of the desktop. If one of the
combinations is in use, the daemon registers nothing for that hotkey and
`nvr status` says so.

#### Hyprland

The daemon registers the hotkeys through Hyprland's control socket when it
starts and removes them when it exits. Your Hyprland config needs one line,
the one that starts the daemon.

Lua config (`hyprland.lua`):

```lua
hl.on("hyprland.start", function() hl.exec_cmd("nvr daemon") end)
```

Classic config (`hyprland.conf`):

```ini
exec-once = nvr daemon
```

`hyprctl binds` lists the binds with the descriptions `Renver: save clip`,
`Renver: start or stop recording` and `Renver: open settings`.

Renver does not replace a bind of yours. If your config already uses one of
the combinations, the daemon registers nothing for that hotkey and
`nvr status` prints:

```
overlay key ALT+Z: not registered, your Hyprland config already binds ALT+Z
```

Choose another combination in the panel or in `config.toml`. A line of your
own such as `hl.bind("ALT + F10", hl.dsp.exec_cmd("nvr save"))` keeps
working and is reported the same way.

A daemon that is stopped with `SIGKILL` cannot remove its binds. The next
`nvr daemon` takes them over, so `hyprctl binds` never lists one twice.

#### Other compositors

On KDE Plasma and GNOME the daemon registers the hotkeys when it starts and
removes them when it exits. They are listed in the shortcut settings of the
desktop as `Renver: save clip`, `Renver: start or stop recording` and
`Renver: open settings`. KDE cannot use
`SHIFT` together with a digit or a punctuation mark, and `nvr status` says so.

Elsewhere Renver registers nothing. Start `nvr daemon` at login, then run `nvr status`
and add the line it prints for each hotkey. On Sway it prints:

```
save key ALT+F10: not registered, add to your Sway config: bindsym Mod1+F10 exec nvr save
overlay key ALT+Z: not registered, add to your Sway config: bindsym Mod1+z exec nvr overlay
record key ALT+F9: not registered, add to your Sway config: bindsym Mod1+F9 exec nvr record
```

The panel shows the same lines under the hotkeys.

| Compositor                         | Settings panel                                           | Hotkeys                                     |
|------------------------------------|----------------------------------------------------------|---------------------------------------------|
| Hyprland                           | Run on 0.57                                              | Registered by the daemon                    |
| Sway, other wlroots compositors    | Not run. They implement `wlr-layer-shell`.               | Add the `bindsym` lines from `nvr status`   |
| KDE Plasma                         | Run on 5.27 and 6.8                                      | Registered by the daemon                    |
| GNOME                              | Run on 46, as a window over the game                     | Registered by the daemon                    |
| Cinnamon                           | Not run                                                  | Registered by the daemon, not tried         |
| X11                                | No. `nvr overlay` needs a Wayland session.               | Bind `nvr save` in your window manager      |

### Saving a clip with your voice

"Clip by voice" on the "More options" page of the settings panel saves a clip
when you say a phrase, the way the save key does. It is off by default.

The panel marks it "Experimental". It has been measured with a synthetic voice
and tried with one real voice and one microphone, and it can save a clip that
nobody asked for.

Turn it on and press "Record phrase". The panel takes the phrase three times.
Each take gives you 1.5 seconds to get ready and 3 seconds to speak, and a dot
lights up while you speak. Say the phrase the same way each time. A take is
asked for again when nothing in it was louder than the room, when the phrase
lasted less than 0.3 or more than 2 seconds, or when it was more than 1.4
times as long or as short as the first take. "Record again" replaces the
phrase.

Renver does not know words. It compares the sound of the microphone with the
three takes, so a sound that is close to the phrase saves a clip too. A phrase
of three or four syllables, such as "clip it now", does that less often than
one of two. "Strictness" moves the limit: "Strict" saves fewer clips by
mistake, and "Loose" misses the phrase less often.

After a clip, the phrase saves the next one once 5 seconds have passed without
it. Said several times in a row, it saves one clip.

It was measured with a speech synthesizer (espeak-ng), pink noise behind the
voice and the "Normal" strictness. "Clip it now" was said 42 times at 7 speeds
and 3 pitches, half of them inside a sentence, and saved a clip 42 times. Ten
minutes of other speech saved no clip with the noise at -48 dB, and 1 with the
noise at -34 dB. The shorter "clip it" saved 3 there. With takes in the quiet
and noise at -34 dB afterwards, 2 of the 42 were heard, so record the phrase
where you play.

The microphone is open while "Clip by voice" is on and a recording runs, and
while the panel records the phrase. Renver does not open it for the phrase at
any other time. The sound is compared in memory and sent nowhere. The three
takes are the only sound that is stored, in the file `voice-phrase` beside
`config.toml`.

When the microphone cannot be used, the row says why. After an update the row
reads "Restart the daemon to use this" until the daemon is started again.

## Audio tracks

A clip carries up to four audio tracks, so a video editor can mute or mix
them one by one.

| Track        | Contents                                            |
|--------------|-----------------------------------------------------|
| `game`       | Sound of the running game only                      |
| `background` | Every other application except Discord: music, browser |
| `mic`        | The default microphone                              |
| `discord`    | Sound that a Discord client plays                   |

The microphone and the Discord track are off unless you add them. Most video
players play only the first track, so list the one you want to hear first. If a
clip seems to have no sound, that track may be silent:
[save a copy](#pick-the-audio-tracks-of-a-copy) with all tracks in one.

### The Discord track

`discord` holds what a Discord client plays: the voices of the other people
in a call, and Discord's own sounds. Your own voice is not in it. The `mic`
track records that. In the clip the track is named `Discord`.

The sound of a Discord client is never in `background`. While `discord` is
off, it is not in the clip at all.

A stream is Discord's when the process that plays it runs a program file
with one of these names. Upper and lower case do not matter.

| Client                      | Program file              |
|-----------------------------|---------------------------|
| Discord, also as a Flatpak  | `Discord`                 |
| Discord Canary              | `DiscordCanary`           |
| Discord PTB                 | `DiscordPTB`              |
| Discord development build   | `DiscordDevelopment`      |
| Vesktop, also as a Flatpak  | `vesktop`, `vesktop.bin`  |
| Equibop                     | `equibop`                 |
| Legcord                     | `legcord`                 |
| WebCord                     | `webcord`                 |

What the track does not hold:

- Discord in a browser tab. The browser plays it, and nothing tells it
  apart from the browser's other sound, so it stays in `background`.
- A client that a package starts with the system's Electron. Its program
  file is named `electron`, and its sound stays in `background`.
- A Discord client that a game launcher started. The game rule comes first,
  and that sound is in the `game` track.

## The input overlay

The input overlay draws the keys and mouse buttons you hold into the
recorded video. Your screen does not show it. It has the keys 1 to 4, Tab,
Q W E R T, A S D F G, Z X C V, the left Shift, Ctrl and Alt, and Space, and a
mouse with five buttons and a wheel. The labels are those of a US keyboard.

A line from the middle of the mouse shows which way you move it. It gets
longer the faster you move. Movement on a touchpad is not shown.

It is part of the picture, so it cannot be taken out of a saved clip. A file
of its own, described below, avoids that.

It is off by default. Turn it on in the settings panel, and drag it to its
place on the small screen there. The theme is Standard, which is black and
white, or Custom, whose colors you choose. None of this clears the buffer. With the
keyboard, Enter on the small screen moves it from corner to corner.

"Goes into" under "More options" can put the overlay in a video file of its own,
for editing. The picture of the game then stays clean, and a clip such as
`Replay_2026-12-24_22-02-30.mp4` gets `Replay_2026-12-24_22-02-30_keys.mp4`
beside it. That file has the same length, no sound, and the keys on green
(`#00ff00`). In an editor, put it on the track above the clip, start both at the
same time and remove the green, in Kdenlive with "Chroma Key: Basic". While you
play, Renver only notes which keys change. It makes the file when you save, which
takes a few seconds for a clip of 5 minutes.

Version 0.2.0 put the keys on a second video track inside the clip. This takes
them out of such a clip:

```sh
ffmpeg -i CLIP.mp4 -map 0:v:1 -c copy CLIP_keys.mp4
```

### Your own keys

`input_overlay_layout` in the config file names a file with other keys, places
and labels. Without a folder in its name, it is looked for beside the config
file. The settings panel has no control for this, because the file also decides
which keys Renver reads.

```toml
[colors]            # optional, for the theme Standard
held = "#38d6ff"    # also: held_letter, idle, letter, mouse

[mouse]             # optional, the drawn mouse: 100 by 170 units
x = 330
y = 0
scale = 1.0

[[key]]
key = "W"
text = "Forward"    # optional, usually the label on a US keyboard
x = 0
y = 45
width = 130         # 40 if left out
height = 40         # 40 if left out
```

One unit is one pixel of a video that is 1080 pixels high, and `x` and `y`
count from the top left corner of the overlay. The names of the keys follow
their places on a US keyboard: `Q` is the key to the right of Tab, whatever is
printed on it. They are:

- `Escape`, `F1` to `F12`, `Print`, `ScrollLock`
- `Grave`, `1` to `0`, `Minus`, `Equal`, `Backspace`
- `Tab`, `A` to `Z`, `LeftBracket`, `RightBracket`, `Backslash`, `CapsLock`,
  `Semicolon`, `Apostrophe`, `Enter`, `Comma`, `Period`, `Slash`, and `Less`
  for the key beside the left Shift that US keyboards lack
- `Shift`, `RightShift`, `Ctrl`, `RightCtrl`, `Alt`, `RightAlt`, `Win`,
  `RightWin`, `Menu`, `Space`
- `Insert`, `Delete`, `Home`, `End`, `PageUp`, `PageDown`, `Up`, `Down`,
  `Left`, `Right`
- `NumLock`, `Num0` to `Num9`, `NumPeriod`, `NumEnter`, `NumPlus`, `NumMinus`,
  `NumMultiply`, `NumSlash`
- `MouseLeft`, `MouseRight`, `MouseMiddle`, `MouseBack`, `MouseForward`,
  `WheelUp`, `WheelDown`

On Linux, `nvr layout > ~/.config/nvr/keys.toml` writes the usual keys into a
file to start from. After a change, run `nvr reload`. With a file that Renver
cannot use, clips are recorded without the overlay, and `nvr status` and the
settings panel say what is wrong with it.

A `keyboard.json` of NohBoard works as well: set `input_overlay_layout` to its
path. Renver takes the places, the labels, and the colors of the `.style` file
in the same folder if there is only one. It leaves out pictures, fonts, the
circle that shows the speed of the mouse, and keys that light up for more than
one key. The file is read as made for a US keyboard, so on another one some
keys can be swapped. `nvr layout keyboard.json > keys.toml` turns it into a file
of the kind above, where you can correct that.

### The key reader

Wayland shows key presses only to the window that has the focus. The overlay
therefore needs a program that reads the keyboard and the mouse from
`/dev/input`: `nvr-input-helper`. It is optional. Without it Renver cannot
read your keys, and everything except the overlay works.

With the pacman package, run `renver-setup --key-reader`, or
`renver-setup --no-key-reader` to remove it. To install it by hand, next to
`nvr`:

```sh
sudo install -m 2755 -g input nvr-input-helper -t /usr/local/bin
```

To remove that one, delete `/usr/local/bin/nvr-input-helper`.

What it does, all of it in
[crates/nvr-input-helper](crates/nvr-input-helper/src):

- It reports the keys and mouse buttons that the overlay shows, the wheel, and
  how far and in which direction the mouse moves. It drops every other key.
  Those are the ones listed above, unless you set `input_overlay_layout`.
- It writes nothing to disk and opens no network connection.
- The daemon starts it when a recording runs with the overlay on, and it
  exits when either ends.
- It has the rights of the group `input` and not those of root.
- It exits at once unless the `nvr` in its own folder started it.

What to know before you install it:

- It does not know which window you type in. While a recording runs with the
  overlay on, the keys that the overlay shows light up in the video also when
  you type them into another window. With a layout that has the whole keyboard,
  a clip can then show a password that you typed.
- The check for `nvr` keeps other programs from starting it as they please.
  It does not stop malware that runs as your user and is written to get
  around it, for example by loading its own code into `nvr`.

## Configuration

Settings live in `~/.config/nvr/config.toml`. Every key is optional, and these
are the defaults:

```toml
record = "games"          # "games": while a game runs, "always": all the time
duration_secs = 300       # replay length, 5 to 300
fps = 60                  # capped at the monitor's refresh rate
bitrate_mbps = 20
codec = "h264"            # h264, hevc or av1
output_dir = "~/Videos/clips"   # each game gets a subfolder here
audio_tracks = ["game", "background"]   # "mic" and "discord" can be added
save_key = "ALT+F10"      # hotkey for nvr save, "" for none; CTRL+F10 on GNOME
overlay_key = "ALT+Z"     # hotkey for the settings panel, "" for none
record_key = "ALT+F9"     # hotkey that starts and stops a recording, "" for none
clip_clears_buffer = true # false: the next clip can show the same seconds again
short_clip_key = ""       # hotkey for nvr save-short
short_clip_secs = 30      # how long that clip is, 5 to 300
medium_clip_key = ""      # hotkey for nvr save-medium
medium_clip_secs = 60
screenshot_key = "ALT+F8" # hotkey for nvr screenshot; CTRL+F8 on GNOME
input_overlay = false     # draw held keys and mouse buttons into the video
input_overlay_position = [2, 97]   # across and down, 0 to 100
input_overlay_own_track = false    # true: a separate video file beside the clip
input_overlay_layout = ""          # a file with other keys, see "Your own keys"
input_overlay_theme = "standard"   # standard: black and white, custom: the colors below
input_overlay_color_held = "#ff2e88"         # a key you hold
input_overlay_color_held_letter = "#050505"  # its letter
input_overlay_color_idle = "#a0a0a8"         # outline of the other keys
input_overlay_color_letter = "#f7f7f8"       # their letters
input_overlay_color_mouse = "#ff2e88"        # held mouse buttons, wheel and movement
compress = false          # make a small copy of every clip
compress_size_mb = 10     # largest size of that copy: 10, 50 or 500
compress_encoder = "cpu"  # cpu looks better, gpu is faster
keep_original = true      # false deletes the clip once its copy is ready
voice_clip = false        # save a clip when you say your phrase
voice_clip_strictness = "normal"   # strict, normal or loose
# monitor = "HDMI-A-1"    # the display to record; default: the largest active one
fullscreen_from_screen = true    # Hyprland: see "A fullscreen game, from the screen"
notifications_in_clips = false   # Hyprland: let those over a fullscreen game into clips
language = "system"       # of the settings panel: "system", or a code such as "de", see "Languages"
```

The buffer lives in RAM. Its size in megabytes is
`bitrate_mbps × duration_secs / 8`, which is 750 MB for the defaults.

After editing the file by hand, run `nvr reload`. The daemon reads the file
again and starts a new recording only if `fps`, `bitrate_mbps`, `codec`,
`monitor`, `audio_tracks` or `fullscreen_from_screen` changed. The settings panel does the same after
each change.

`record = "always"` takes effect on `nvr reload` without touching a running
recording, and starts one if none runs. `record = "games"` stops the
recording on `nvr reload` if no game runs, and the buffer is lost:
`nvr reload` then prints `settings applied, recording stopped until a game
starts`. `nvr daemon --always` ignores `record` for as long as it runs.

A misspelled key stops the daemon at start with an error that names it.
`nvr reload` prints the same error, and the daemon keeps its previous
settings.

## When it does not record

`nvr status` prints one of these:

| Message | Cause and fix |
|---------|---------------|
| `missing CAP_SYS_ADMIN` | The helper lost its capability, usually after an update. Run the `setcap` line again. |
| `not recording, no game is running` | No process carries a Steam, Heroic, Lutris or Prism marker. For a game started another way, press "Capture until it closes" or "Detect next time" in the settings panel, or run `nvr daemon --always`. |
| `cannot open the NVIDIA GPU for encoding` | The NVIDIA driver or its CUDA library is missing or does not match the loaded kernel module. Reboot after a driver update. |
| `cannot start the encoder h264_nvenc: Function not implemented` | FFmpeg was built for a newer NVIDIA driver than yours, or the card lacks the codec. The lines before it in the log of the daemon name the driver it wants. Update the driver, or on Arch run the install script again, which picks a build that fits. |
| `no active output named ...` | The `monitor` setting names a connector that is off or absent. `hyprctl monitors` lists the valid names. |

## How it works

1. `nvr-kms-helper` asks the kernel which planes are on screen and passes
   their buffers to the daemon as file descriptors. No pixels are copied.
   For one window, the compositor copies the window into a GPU buffer that
   the daemon made with `libgbm`, over `ext-image-copy-capture-v1`. That
   buffer reaches the daemon as a file descriptor too.
2. The daemon imports each buffer as an OpenGL texture and draws the planes,
   cursor included, into one image.
3. CUDA copies that image into an NVENC input frame, GPU to GPU. On AMD and
   Intel, OpenGL draws it into the frame of the encoder.
4. The encoder returns compressed packets, which go into a ring buffer in RAM. Old
   packets fall out once the buffer holds the configured length.
5. PipeWire delivers audio per application. Each track is encoded to AAC and
   kept in the same ring buffer.
6. With the input overlay on, `nvr-input-helper` reports the held keys and
   the daemon draws them over the image from step 2, before step 3.
7. `nvr save` copies the buffer and writes it to an MP4 on a separate thread.
   Recording continues while the file is written.

## Licence

GPL-3.0-or-later. The full text is in [LICENSE](LICENSE).

The fonts of the settings panel are built into the program, all of them under
the SIL Open Font License 1.1:

| Font | Used for | Licence |
|------|----------|---------|
| Archivo | Latin letters, digits | [Archivo-OFL.txt](crates/nvr-core/assets/Archivo-OFL.txt) |
| Noto Sans | Cyrillic letters | [NotoSans-OFL.txt](crates/nvr-core/assets/NotoSans-OFL.txt) |
| Noto Sans Arabic | Arabic letters | [NotoSansArabic-OFL.txt](crates/nvr-core/assets/NotoSansArabic-OFL.txt) |
| Noto Sans CJK SC, JP and KR | Chinese, Japanese and Korean characters | [NotoSansCJK-OFL.txt](crates/nvr-core/assets/NotoSansCJK-OFL.txt) |
