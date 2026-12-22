# nvr

An always-on replay buffer for games on Linux, in the style of NVIDIA
ShadowPlay Instant Replay. It records while a game runs, keeps the last
5 seconds to 5 minutes in memory, and writes them to an MP4 when you ask.

The screen is read straight from the kernel (KMS) and encoded on the GPU with
NVENC, so frames never pass through the CPU and the compositor does no extra
work.

**Status:** NVIDIA only. AMD and Intel support is planned.

## Requirements

- An NVIDIA GPU with the proprietary driver
- FFmpeg built with NVENC, PipeWire, libglvnd
- To build: Rust and clang

On Arch: `sudo pacman -S --needed rust clang ffmpeg pipewire libglvnd libnotify`

## Install

```sh
cargo build --release
sudo install -Dm755 target/release/nvr target/release/nvr-kms-helper -t /usr/local/bin
sudo setcap cap_sys_admin+ep /usr/local/bin/nvr-kms-helper
```

The last line is required. Reading another program's screen contents from the
kernel needs the `CAP_SYS_ADMIN` capability. Only the small `nvr-kms-helper`
binary gets it, and the daemon itself runs unprivileged. Run `setcap` again
after every reinstall, because replacing the file removes the capability.

Note that any local user who can run `nvr-kms-helper` can read the screen
through it.

## Use

```sh
nvr daemon            # record whenever a game is running
nvr daemon --always   # record all the time
nvr save              # write the replay buffer to a clip
nvr status            # show what the daemon is doing
```

Games are detected by the environment variables that Steam (including
Proton), Heroic and Lutris set for the games they start.

Clips go to `~/Videos/nvr`. A clip can be up to 2 seconds longer than the
configured length, because video can only be cut at a keyframe.

### Hyprland

With a Lua config (`hyprland.lua`):

```lua
hl.on("hyprland.start", function() hl.exec_cmd("nvr daemon") end)
hl.bind("ALT + F10", hl.dsp.exec_cmd("nvr save"))
```

With a classic config (`hyprland.conf`):

```ini
exec-once = nvr daemon
bind = ALT, F10, exec, nvr save
```

## Audio tracks

Each clip can carry up to three separate audio tracks, so they can be mixed
or muted individually in a video editor:

| Track        | Contents                                              |
|--------------|-------------------------------------------------------|
| `game`       | Sound of the running game only                        |
| `background` | Every other application: voice chat, music, browser   |
| `mic`        | The default microphone                                |

The microphone is off by default. Most video players play only the first
track, so put the one you want to hear by default first.

## Configuration

`~/.config/nvr/config.toml`. Every key is optional. These are the defaults:

```toml
duration_secs = 300       # replay length, 5 to 300
fps = 60                  # capped at the monitor's refresh rate
bitrate_mbps = 20
codec = "h264"            # h264, hevc or av1
output_dir = "~/Videos/nvr"
audio_tracks = ["game", "background"]   # add "mic" to record the microphone
# monitor = "HDMI-A-1"    # default: the largest active monitor
```

The buffer lives in RAM. Its size is about `bitrate_mbps × duration_secs / 8`
megabytes: roughly 750 MB for the defaults.

Restart the daemon after changing the configuration.
