<h1 align="center">Renver</h1>

<p align="center"><img src="site/icon.svg" width="128" height="128" alt="Renver's mark, the head of a horse"></p>

<div align="center">

[![Newest release](https://img.shields.io/github/v/release/zParik/Renver?include_prereleases&label=release&labelColor=0b0b0d&color=ff2e88)](https://github.com/zParik/Renver/releases)
[![Downloads](https://img.shields.io/github/downloads/zParik/Renver/total?label=downloads&labelColor=0b0b0d&color=ff2e88)](https://github.com/zParik/Renver/releases)
[![Build](https://img.shields.io/github/actions/workflow/status/zParik/Renver/ci.yml?branch=main&label=build&labelColor=0b0b0d&color=ff2e88)](https://github.com/zParik/Renver/actions/workflows/ci.yml)
[![Runs on Linux and Windows](https://img.shields.io/badge/runs%20on-Linux%20%7C%20Windows-ff2e88?labelColor=0b0b0d)](https://renver.app/)
[![Written in Rust](https://img.shields.io/badge/written%20in-Rust-ff2e88?labelColor=0b0b0d&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![License](https://img.shields.io/github/license/zParik/Renver?label=license&labelColor=0b0b0d&color=ff2e88)](LICENSE)
[![Listed on Rustyard](https://rustyard.store/badge.svg)](https://rustyard.store/apps/renver/)

</div>

**Renver is a free, open-source game clip recorder for Windows and Linux.** It
keeps the last 5 seconds to 5 minutes of your game in memory. When something
good happens, press a key and that stretch is saved as an MP4. It is an
alternative to NVIDIA ShadowPlay and Medal, with no account and no ads. It had
over 500 downloads in its first ten days.

```
(-_-)   (O_O)!?   [Alt+F10]   \(^o^)/
```

<p align="center"><img src="docs/media/demo.webp" width="720" alt="Game clips saved with Renver: War Thunder, Star Wars Battlefront 2, Hollow Knight, Black Ops 3 and Hollow Knight Silksong"></p>

<p align="center">
<b><a href="https://github.com/zParik/Renver/releases/latest">Download</a></b> &nbsp;·&nbsp;
<a href="https://renver.app/">Website</a> &nbsp;·&nbsp;
<a href="docs/install.md">Install guide</a> &nbsp;·&nbsp;
<a href="docs/using-renver.md">How to use it</a>
</p>

## What it does

- **Instant replay.** The buffer stays in memory, and nothing is written to disk
  until you save. A clip can be the whole buffer or only its last seconds.
- **Starts with your game.** Recording begins when a game opens and stops about
  10 seconds after it closes. Every game gets its own folder of clips.
- **Separate audio tracks.** Game, Discord, microphone and everything else are
  kept apart, so you can turn a loud friend down later.
- **Clips that fit on Discord.** Renver can make a copy of each clip that stays
  under 10, 50 or 500 MB.
- **Edit from the right-click menu.** Make a small copy of any video, or one with
  only the audio tracks you pick.
- **[Renver Clips](docs/renver-clips.md)**, an optional app of its own: look through
  your clips, cut out the good part, crop, blur or mute a name, and copy it for Discord.
- **Encodes on the graphics card.** H.264, HEVC and AV1, at up to 240 FPS, on
  NVIDIA, AMD and Intel.
- **Keys and mouse in the video.** An optional overlay shows what you pressed.
  It is only in the clip and not on your screen.
- **Clip by voice.** Record a phrase of your own and say it to save a clip.
  Experimental, and off until you turn it on.
- **Long recordings and screenshots** have keys of their own.

The settings open on top of the game, in 13 languages:

<p align="center"><img src="site/media/panel.png" width="760" alt="The settings panel of Renver over a game, with buffer length, frame rate, bitrate, codec, audio tracks, hotkeys and Auto-compress"></p>

## Install

**Windows 10 and 11.** Download the `setup.exe` from the
[latest release](https://github.com/zParik/Renver/releases/latest), or run this in
PowerShell:

```powershell
irm https://raw.githubusercontent.com/zParik/Renver/main/packaging/windows/install.ps1 | iex
```

The setup is not signed, so Windows may say that it protected your PC. Choose
"More info", then "Run anyway".

**Arch Linux with Hyprland.** One command, which asks before it changes your
config:

```sh
curl -fsSL https://renver.app/install.sh | bash
```

There is also a [pacman repository](docs/install.md#install-with-pacman).

**Debian, Ubuntu and Linux Mint.** Download the `renver_..._amd64.deb` from the
[latest release](https://github.com/zParik/Renver/releases/latest), then:

```sh
sudo apt install ./renver_*_amd64.deb
```

**Fedora, openSUSE and others.** There is
[one archive for all of them](docs/install.md#other-distributions), or
[build it from source](docs/install.md#build-from-source).

## Keys

|                          | Windows    | Linux     | GNOME      |
|--------------------------|------------|-----------|------------|
| Save a clip              | `Ctrl+F10` | `Alt+F10` | `Ctrl+F10` |
| Start or stop recording  | `Ctrl+F11` | `Alt+F9`  | `Ctrl+F9`  |
| Take a screenshot        | `Ctrl+F8`  | `Alt+F8`  | `Ctrl+F8`  |
| Open the settings        | `Ctrl+F9`  | `Alt+Z`   | `Alt+Z`    |

All of them can be changed in the settings. On Hyprland, KDE Plasma and GNOME
Renver registers them itself. On Sway and other compositors `nvr status` prints
the lines to add to your config.

## Before you install

Renver is an alpha, made by one person. This is how far it has been tested:

- **Linux:** it has recorded games on one computer, with Arch Linux, Hyprland
  and an NVIDIA RTX 50 laptop card. On KDE Plasma and GNOME the settings and the
  hotkeys have been tried, and recording has not.
- **Windows:** tested on Windows 11 with an NVIDIA card, and briefly with Intel
  graphics. Windows 10 and AMD cards are not tested yet.
- **AMD and Intel on Linux** have only recorded a test picture so far.
- On Linux only Hyprland can record the game's window alone. Other desktops
  record the whole monitor.
- The settings do not open on X11, only on Wayland.

If it works on your computer, or if it doesn't,
[an issue](https://github.com/zParik/Renver/issues) with your graphics card and
desktop helps a lot.

## Questions

**My clip has no sound.** It is probably on another audio track. Most video
players play only the first one. We recommend
[Renver Clips](docs/renver-clips.md), our optional app for watching and trimming
clips, which plays all tracks at once. In VLC, right-click the video and look
under Audio > Audio Track.

**Does it cost frames?** Under 3% in our worst case, with the graphics card
already flat out. That was War Thunder on Movie settings, on a laptop with an
RTX 5060, recorded at 1440p and 60 FPS: it lost 2.7%, so 97 FPS where you had
100. World War Z lost 0.5%.
[The measurements](docs/performance.md) are explained in full, and
[yours are welcome](https://github.com/zParik/Renver/issues/4).

**Does it upload anything?** No. Clips stay on your computer, and Renver does
not use the network. Up to version 0.2.6 the Windows version downloaded
Discord's public list of games about once a week. Now a list of games comes
with Renver.
[Privacy policy](https://renver.app/privacy.html)

**How much memory does it take?** The buffer takes 750 MB for 5 minutes at the
usual 20 Mbit/s. One minute takes 150 MB.

**My game is not detected.** Set Record to "All the time" in the settings. On
Hyprland you can also open the settings over the game and press "Capture until
it closes".

## Planned

Share links with clips hosted in the cloud, the way Medal has them, are planned
for the far future.

## Guides

| Guide | What is in it |
|-------|---------------|
| [Installing](docs/install.md) | Every system, updating, removing, building from source |
| [Using Renver](docs/using-renver.md) | Clips, recordings, small copies, settings, hotkeys, audio tracks |
| [Renver Clips](docs/renver-clips.md) | Installing the app, trimming, cropping, blurring, muting, its keys |
| [Known limits](docs/limits.md) | What has not been tried yet, and what Renver cannot do |
| [Input overlay](docs/input-overlay.md) | Your own keys and layouts, NohBoard files, the key reader and its command |
| [Configuration](docs/configuration.md) | The config file, and what to do when Renver does not record |
| [Performance](docs/performance.md) | What it costs, AMD and Intel graphics |
| [How it works](docs/how-it-works.md) | From the screen to the MP4 |

## Helping out

Bug reports, measurements and corrected translations are all useful.
[CONTRIBUTING.md](CONTRIBUTING.md) says how to build and test Renver. If you like
it, a star helps other people find it.

## How it is made

I used [Claude Code](https://claude.com/claude-code) to help write and optimize the
code.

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
