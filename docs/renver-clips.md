[Renver](../README.md) / Renver Clips

# Renver Clips

An optional app to look through your clips and cut them. It is new, and it works
without Renver as well.

## Install

The installers that run from a terminal, on Arch Linux and in PowerShell, ask
whether you want it. By itself:

- **Windows 10 and 11:** download the `setup.exe` of `renver-clips` from the
  [latest release](https://github.com/zParik/Renver/releases/latest).
- **Arch Linux:** `sudo pacman -S renver-clips`, with the
  [pacman repository](install.md#install-with-pacman) of Renver.
- **Debian, Ubuntu and Linux Mint:** download `renver-clips_..._amd64.deb` from
  the [latest release](https://github.com/zParik/Renver/releases/latest) and
  install it with `sudo apt install ./renver-clips_*_amd64.deb`.
- **Other distributions:** the release has
  `renver-clips-...-x86_64-linux.tar.gz`. The program in it needs the packages of
  `mpv`, `ffmpeg` and `fontconfig`.

## What it does

It opens the folder that Renver saves to and shows the clips by game and by day.
Move the mouse over a picture to look through the clip.

Open a clip and all of its audio tracks play at once, each with a volume of its
own. The last 30 seconds are picked at first, because you press the key after the
moment. Drag the box or its edges to pick another part, then:

- **Clip** saves the part as a new file next to the original. With "Replace
  original" the old file goes.
- **Copy for Discord** makes a copy under 10 MB that you can paste into a chat.
- **Crop** keeps a part of the picture, also in the upright shape for phones.
- **Add blur** hides a name or a chat. The original keeps it.
- **Mute a part** shows the sound of each track by itself. Drag over a word to
  silence it in that track only, for example a name in voice chat.
- **Delete** moves the clip to the trash.

Without crop, blur or watermark the picture is not encoded again, so it is quick.
The watermark is off until you turn it on.

| Key             | What it does        |
|-----------------|---------------------|
| `Space`         | Play and pause      |
| `Left`, `Right` | One second back, on |
| `I`, `O`        | Start, end here     |
| `C`             | Clip                |
| `Esc`           | Back                |
