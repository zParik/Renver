# Renver

```
(-_-)   (O_O)!?   [Alt+F10]   \(^o^)/
```

Renver is an instant-replay recorder for Linux games. While a game runs, it
keeps the last 5 seconds to 5 minutes of video and audio in memory. Press a
key and that stretch becomes an MP4 in `~/Videos/clips/<game>/`.

The command is called `nvr`.

Frames are read from the kernel's display layer (KMS), composited with OpenGL
and encoded by NVENC. All three steps run on the GPU, and only the compressed
video reaches system memory. Nothing is written to disk until you save.

Website: <https://zparik.github.io/Renver/>

## Status

Version 0.1.0-alpha. It has been run on one machine: Arch Linux, Hyprland
0.57, an NVIDIA RTX 50-series laptop GPU, FFmpeg 9.1, PipeWire 1.6.

Works:

- Recording starts when a game launched by Steam, Heroic or Lutris appears,
  and stops about 10 seconds after it exits.
- H.264 video at the monitor's resolution, up to its refresh rate.
- Separate audio tracks for the game, for everything else, and for the
  microphone.
- One folder of clips per game, created on the first save.

Does not work yet:

- AMD and Intel GPUs. Only NVENC is implemented.
- Recording a single window. Renver records one whole monitor.
- HEVC and AV1. The `codec` setting accepts them, but only H.264 has been
  tested.

Not measured or verified yet:

- The frame-rate cost inside a running game.
- A full session with a real game. Detection has been tested against
  processes that carry the launchers' environment variables, not against the
  launchers themselves.

## Install from the release

The release archive is built on Arch Linux and links against Arch's FFmpeg and
PipeWire packages. On another distribution, build from source.

```sh
sudo pacman -S --needed ffmpeg pipewire libglvnd libnotify
tar -xzf renver-0.1.0-alpha-x86_64-archlinux.tar.gz
cd renver-0.1.0-alpha-x86_64-archlinux
sudo install -Dm755 nvr nvr-kms-helper -t /usr/local/bin
sudo setcap cap_sys_admin+ep /usr/local/bin/nvr-kms-helper
```

You also need the proprietary NVIDIA driver (`nvidia-utils` on Arch), which
provides NVENC and CUDA.

## Build from source

Rust and clang are needed on top of the packages above.

```sh
sudo pacman -S --needed rust clang ffmpeg pipewire libglvnd libnotify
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
  every update.
- Any local user who can run `nvr-kms-helper` can read the screen through it.
  On a shared machine, restrict who can execute it.

## Use

```sh
nvr daemon            # record whenever a game is running
nvr daemon --always   # record all the time
nvr save              # write the replay buffer to a clip
nvr status            # show what the daemon is doing
nvr --version
```

`nvr save` prints the path of the new clip and sends a desktop notification.
If the daemon cannot record, `nvr status` gives the reason.

### Where clips go

```
~/Videos/clips/
├── Hollow Knight Silksong/
│   └── Replay_2026-12-22_18-04-59.mp4
└── Desktop/
    └── Replay_2026-12-22_19-30-12.mp4
```

The folder name comes from the game:

| Launcher | Folder name |
|----------|-------------|
| Steam    | The game's title, read from the manifest Steam writes at install time. A shortcut to a non-Steam game has no manifest and gets its numeric id. |
| Lutris   | The game's title, which Lutris exports as `GAME_NAME`. |
| Heroic   | The store's app name, which Heroic exports as `HEROIC_APP_NAME`. |
| none     | `Desktop`, for clips saved under `nvr daemon --always` while no game runs. |

Characters that Windows-formatted drives reject (`/ \ : * ? " < > |`) are
removed, so "Hollow Knight: Silksong" becomes `Hollow Knight Silksong`.

A clip can be up to 2 seconds longer than the configured length, because video
can only be cut at a keyframe and Renver encodes one every 2 seconds.

### Hyprland

Lua config (`hyprland.lua`):

```lua
hl.on("hyprland.start", function() hl.exec_cmd("nvr daemon") end)
hl.bind("ALT + F10", hl.dsp.exec_cmd("nvr save"))
```

Classic config (`hyprland.conf`):

```ini
exec-once = nvr daemon
bind = ALT, F10, exec, nvr save
```

On any other compositor, start `nvr daemon` at login and bind a key to
`nvr save`.

## Audio tracks

A clip carries up to three audio tracks, so a video editor can mute or mix
them one by one.

| Track        | Contents                                            |
|--------------|-----------------------------------------------------|
| `game`       | Sound of the running game only                      |
| `background` | Every other application: voice chat, music, browser |
| `mic`        | The default microphone                              |

The microphone is off unless you add it. Most video players play only the
first track, so list the one you want to hear first.

## Configuration

Settings live in `~/.config/nvr/config.toml`. Every key is optional, and these
are the defaults:

```toml
duration_secs = 300       # replay length, 5 to 300
fps = 60                  # capped at the monitor's refresh rate
bitrate_mbps = 20
codec = "h264"            # h264, hevc or av1
output_dir = "~/Videos/clips"   # each game gets a subfolder here
audio_tracks = ["game", "background"]   # add "mic" to record the microphone
# monitor = "HDMI-A-1"    # default: the largest active monitor
```

The buffer lives in RAM. Its size in megabytes is
`bitrate_mbps × duration_secs / 8`, which is 750 MB for the defaults.

Restart the daemon after changing the file. A misspelled key stops the daemon
with an error that names it.

## When it does not record

`nvr status` prints one of these:

| Message | Cause and fix |
|---------|---------------|
| `missing CAP_SYS_ADMIN` | The helper lost its capability, usually after an update. Run the `setcap` line again. |
| `not recording, no game is running` | No process carries a Steam, Heroic or Lutris marker. Games started another way need `nvr daemon --always`. |
| `cannot open the NVIDIA GPU for encoding` | The NVIDIA driver or its CUDA library is missing or does not match the loaded kernel module. Reboot after a driver update. |
| `no active output named ...` | The `monitor` setting names a connector that is off or absent. `hyprctl monitors` lists the valid names. |

## How it works

1. `nvr-kms-helper` asks the kernel which planes are on screen and passes
   their buffers to the daemon as file descriptors. No pixels are copied.
2. The daemon imports each buffer as an OpenGL texture and draws the planes,
   cursor included, into one image.
3. CUDA copies that image into an NVENC input frame, GPU to GPU.
4. NVENC returns compressed packets, which go into a ring buffer in RAM. Old
   packets fall out once the buffer holds the configured length.
5. PipeWire delivers audio per application. Each track is encoded to AAC and
   kept in the same ring buffer.
6. `nvr save` copies the buffer and writes it to an MP4 on a separate thread.
   Recording continues while the file is written.

## Licence

GPL-3.0-or-later. The full text is in [LICENSE](LICENSE).
