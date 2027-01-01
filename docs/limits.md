# Known limits

Renver is an early version. This page lists what has not been tried yet and
what it cannot do. Each release page names only what is new.

## Where it has been tried

- The Linux version has recorded games on one machine so far: Arch Linux, Hyprland 0.57, an RTX 50-series laptop GPU.
- On GNOME and KDE Plasma only the panel and the hotkeys have been tried, not recording.
- AMD and Intel graphics were only tried with a test picture on Linux: a Radeon RX 6950 XT, a Radeon 610M and the graphics of a Core i7-14700HX.
- The fix for older NVIDIA drivers was tried on an RTX 5060 that was made to report an older driver, not on a Quadro or GTX card.
- Renver's own encoder for NVIDIA, a clip and a screenshot were tried in one short session of one game, on an RTX 5060 laptop. The shorter clips were tried with test pictures only. On Windows, the keys for them were tried in a virtual machine without a graphics card.
- Recording from start to stop was tried with test windows and displays, not in a real game yet.
- Recording a fullscreen game from the screen was tried in one game, War Thunder at 2560x1440.
- Recording costs frame rate when the graphics card is the limit. It was measured on one machine, an RTX 5060 laptop: 2.7% in War Thunder as the average of two runs, and 0.5% in World War Z in a single run.

## Windows

- It is tested with NVIDIA, and briefly with Intel graphics. AMD graphics and Windows 10 are not tested yet.
- On Windows, the list of games grows only with a new version of Renver. For a game that is missing, open the panel while the game is in front and choose "Detect next time". An issue that names the game gets it onto the list.
- On Windows, the panel was opened in English, German, Chinese and Arabic in a virtual machine without a graphics card, with the language set in `config.toml`. Following the language of the system was tried there with English only.

## Recordings and clips

- Changing the display, frame rate, bitrate, codec or audio tracks ends a recording.
- If the computer crashes, a recording can be played up to about its last 2 seconds.
- A recording needs about 50 MB of memory an hour for the list of its frames.
- A drive formatted as FAT32 holds no file over 4 GB. That is about 27 minutes.
- A clip saved while the picture stands still can end up to 0.75 seconds early.
- On Linux, a small window is enlarged in a screenshot, as in a clip.
- On Intel chips up to the 10th generation, keep the codec H.264. Most of them do HEVC with the units that draw the game.

## Single windows

- Single-window recording works on Hyprland only.
- "Detect next time" knows a program by its window class. A program that changes its class, as Minecraft does with each version, has to be added again.
- The sound of a captured window is that of its whole program. With one browser window captured, sound from the other windows of that browser is in the `game` track too.
- The recording is black for a moment when it changes from one window to another.
- A message of Hyprland itself that is shown for less than a tenth of a second (`hyprctl notify`) can get into a frame of a fullscreen game.

## Input overlay

- The input overlay is part of the picture, unless you put it in a file of its own.
- A layout file with all keys of a keyboard shows what you type, passwords too, while a recording runs. NohBoard keyboards are read as US keyboards.
- The key reader does not know which window you type in. Letters of the overlay light up also when you type them into another window during a recording.
- With "A file of its own" for the input overlay, only clips get that file. A recording then shows no keys.

## Clips by voice

- Clips by voice were tried with one real voice and one microphone, and on Windows only under Wine. Renver compares sounds and does not know words, so a similar sound can save a clip too. Record the phrase where you play: with a noise that was not there before, it can be missed.

## Languages

- No native speaker has read the translations yet. If a text is wrong or reads oddly, an issue that names the language and the text is enough.
- The Arabic panel was checked on pictures, and with a mouse that a test program moved. Nobody who reads Arabic has used it yet.
- In German, Turkish, Japanese and Russian, the row of the audio tracks is up to 15 pixels wider than its column.
- In Chinese, the panel opened 23 ms later than in English on one machine: after 68 ms and not after 45 ms.

## Renver Clips

- Renver Clips is new. It was tried on one computer with Arch Linux and Hyprland. On Windows 11 it was tried in a virtual machine without a graphics card, so not with real graphics yet. It needs a graphics driver with OpenGL 2.0.
- The smoother Renver Clips was measured on Linux. On Windows it was not tried with a real graphics card.
- Renver Clips is in English only.

## Packages and file managers

- The `archlinux` archive needs Arch's FFmpeg. On Debian and Ubuntu use the `.deb`, elsewhere the `linux` archive.
- The entries for Nautilus, Nemo and Thunar have not been tried in those programs.
- The programs were started on Fedora and openSUSE Tumbleweed. Recording has not been tried there. Small copies need `ffmpeg` with x264, from RPM Fusion or Packman.

## Going back to an older version

If you go back to an older version, first delete the lines from `~/.config/nvr/config.toml` that it does not know, or it does not start. For 0.2.4-alpha that is `language`. For 0.2.3-alpha.1, `clip_clears_buffer`, `screenshot_key` and all that start with `short_clip` or `medium_clip` have to go too. For 0.2.2-alpha, `fullscreen_from_screen` and `notifications_in_clips` have to go too. For 0.2.1-alpha, `record_key`, `voice_clip` and `voice_clip_strictness` have to go too. For 0.1.9-alpha, `input_overlay_own_track`, `input_overlay_layout` and all that start with `input_overlay_color` have to go too. For 0.1.4-alpha or older, `compress`, `compress_size_mb`, `compress_encoder` and `keep_original` as well.
