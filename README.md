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

Version 0.1.1-alpha. It has been run on one machine: Arch Linux, Hyprland
0.57, an NVIDIA RTX 50-series laptop GPU, FFmpeg 9.1, PipeWire 1.6.

Works:

- Recording starts when a game launched by Steam, Heroic or Lutris appears,
  and stops about 10 seconds after it exits.
- H.264 video at the monitor's resolution, up to its refresh rate.
- Separate audio tracks for the game, for everything else, and for the
  microphone.
- One folder of clips per game, created on the first save.
- A settings panel that opens with `nvr overlay`, and settings that the
  running daemon applies without a restart.
- On Hyprland, the daemon registers the save key and the panel key itself.

Does not work yet:

- AMD and Intel GPUs. Only NVENC is implemented.
- Recording a single window. Renver records one whole monitor.
- HEVC and AV1. The `codec` setting accepts them, but only H.264 has been
  tested.
- The settings panel on GNOME and on X11. It needs the `wlr-layer-shell`
  protocol.
- Registering hotkeys on any compositor other than Hyprland. `nvr status`
  prints the line to add to the compositor's config.

Not measured or verified yet:

- The frame-rate cost inside a running game.
- A full session with a real game. Detection has been tested against
  processes that carry the launchers' environment variables, not against the
  launchers themselves.
- The settings panel on top of a fullscreen game. Its mouse and key handling
  has been run in unit tests and by hand on a Hyprland desktop, not inside a
  game.
- Hotkeys with a classic `hyprland.conf`. Registration has been run against
  a Lua config only.
- Registering the hotkeys again after `hyprctl reload`.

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

| Option | What it does |
|--------|--------------|
| `--config FILE`  | Write the start line to this Hyprland config, without asking. |
| `--no-autostart` | Leave the Hyprland config alone. |
| `--no-start`     | Do not start the daemon now. |
| `--version X`    | Install release X instead of the newest. |
| `--prefix DIR`   | Put the programs in DIR instead of `/usr/local/bin`. |
| `--yes`          | Ask nothing and take the default answers. |

Options go after `bash -s --`, for example
`curl -fsSL https://zparik.github.io/Renver/install.sh | bash -s -- --no-start`.

To remove Renver again:

```sh
curl -fsSL https://zparik.github.io/Renver/uninstall.sh | bash
```

That stops the daemon, deletes the two programs and takes the start line back
out of the Hyprland config. It removes that line only where the installer
wrote it. Your clips, the settings in `~/.config/nvr` and the packages stay.
If the start line is in a config outside Hyprland's own folder, name the file
with `--config FILE`.

The same steps by hand:

```sh
sudo pacman -S --needed ffmpeg pipewire libglvnd libxkbcommon libnotify
tar -xzf renver-0.1.1-alpha-x86_64-archlinux.tar.gz
cd renver-0.1.1-alpha-x86_64-archlinux
sudo install -Dm755 nvr nvr-kms-helper -t /usr/local/bin
sudo setcap cap_sys_admin+ep /usr/local/bin/nvr-kms-helper
```

You also need the proprietary NVIDIA driver (`nvidia-utils` on Arch), which
provides NVENC and CUDA.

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
  every update.
- Any local user who can run `nvr-kms-helper` can read the screen through it.
  On a shared machine, restrict who can execute it.

## Use

```sh
nvr daemon            # record whenever a game is running
nvr daemon --always   # record all the time
nvr save              # write the replay buffer to a clip
nvr status            # show what the daemon is doing
nvr overlay           # open the settings panel, or close it when it is open
nvr reload            # apply an edited config file to the running daemon
nvr --version
```

`nvr save` prints the path of the new clip and sends a desktop notification.
If the daemon cannot record, `nvr status` gives the reason. It also prints
one line per hotkey.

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

### The settings panel

`nvr overlay` shows a panel on top of the game. Running `nvr overlay` again
closes it, and so does Esc.

| Setting       | What the panel offers                              |
|---------------|----------------------------------------------------|
| Buffer length | 5 seconds to 5 minutes, in steps of 5 seconds      |
| Frame rate    | 30, 60, 120, 144 or 240                            |
| Bitrate       | 1 Mbit/s, then 5 to 300 Mbit/s in steps of 5       |
| Codec         | H.264, HEVC or AV1                                 |
| Audio tracks  | `game`, `background` and `mic`, each on or off     |
| Save clip key | Click it, then press the new combination           |
| Panel key     | Click it, then press the new combination           |

The panel also shows whether the daemon is recording and for which game, and
has a "Save clip" button that does what `nvr save` does.

With the keyboard: Tab and Shift+Tab move between the settings and the
buttons, the left and right arrows change the selected setting, and Enter or
Space presses the selected button.
While a hotkey waits for its new combination, Esc cancels and Backspace
removes the hotkey.

The settings fall into two groups.

Buffer length and the two hotkeys apply at once. A change is written to
`~/.config/nvr/config.toml` 0.3 seconds after the last adjustment, and
recording goes on. A shorter buffer drops its oldest part.

Frame rate, bitrate, codec and audio tracks need a new recording, and a new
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

Comments in `config.toml`, and the keys the panel does not edit
(`output_dir` and `monitor`), stay as they are.

If the panel cannot open, `nvr overlay` sends the reason as a desktop
notification.

### Hotkeys

Wayland gives applications no global hotkeys, so the compositor has to run
`nvr save` and `nvr overlay` when the keys are pressed.

| Hotkey    | Config key    | Default   | Runs          |
|-----------|---------------|-----------|---------------|
| Save clip | `save_key`    | `ALT+F10` | `nvr save`    |
| Panel     | `overlay_key` | `ALT+Z`   | `nvr overlay` |

A combination is any of `CTRL`, `ALT`, `SHIFT` and `SUPER`, then one key
name such as `F10`, `Z` or `space`, joined by `+`. An empty string turns the
hotkey off.

#### Hyprland

The daemon registers both hotkeys through Hyprland's control socket when it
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

`hyprctl binds` lists the two binds with the descriptions
`Renver: save clip` and `Renver: open settings`.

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

Renver registers nothing. Start `nvr daemon` at login, then run `nvr status`
and add the line it prints for each hotkey. On Sway it prints:

```
save key ALT+F10: not registered, add to your Sway config: bindsym Mod1+F10 exec nvr save
overlay key ALT+Z: not registered, add to your Sway config: bindsym Mod1+z exec nvr overlay
```

The panel shows the same lines under the two hotkeys.

| Compositor                         | Settings panel                                           | Hotkeys                                     |
|------------------------------------|----------------------------------------------------------|---------------------------------------------|
| Hyprland                           | Run on 0.57                                              | Registered by the daemon                    |
| Sway, other wlroots compositors    | Not run. They implement `wlr-layer-shell`.               | Add the `bindsym` lines from `nvr status`   |
| KDE Plasma                         | Not run. KWin implements `wlr-layer-shell`.              | Bind the two commands in System Settings    |
| GNOME                              | No. Mutter does not implement `wlr-layer-shell`.         | Bind `nvr save` as a custom shortcut        |
| X11                                | No. `nvr overlay` needs a Wayland session.               | Bind `nvr save` in your window manager      |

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
save_key = "ALT+F10"      # hotkey for nvr save, "" for none
overlay_key = "ALT+Z"     # hotkey for the settings panel, "" for none
# monitor = "HDMI-A-1"    # default: the largest active monitor
```

The buffer lives in RAM. Its size in megabytes is
`bitrate_mbps × duration_secs / 8`, which is 750 MB for the defaults.

After editing the file by hand, run `nvr reload`. The daemon reads the file
again and starts a new recording only if `fps`, `bitrate_mbps`, `codec`,
`monitor` or `audio_tracks` changed. The settings panel does the same after
each change.

A misspelled key stops the daemon at start with an error that names it.
`nvr reload` prints the same error, and the daemon keeps its previous
settings.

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

The settings panel is set in Archivo, which is built into the `nvr` program
under the SIL Open Font License 1.1. That licence is in
[crates/nvr/assets/Archivo-OFL.txt](crates/nvr/assets/Archivo-OFL.txt).
