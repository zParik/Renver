[Renver](../README.md) / Configuration

# Configuration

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
theme = "normal"          # Linux, "system": the accent color of your desktop, see "Colors from your wallpaper"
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

## Colors from your wallpaper

On Linux, Renver can take its accent color from [Matugen](https://github.com/InioX/matugen)
in place of pink. Make the file `~/.config/matugen/templates/renver.toml` with
this line:

```toml
accent = "{{colors.primary.dark.hex}}"
```

Then add this to the config file of Matugen, which is
`~/.config/matugen/config.toml` unless your setup names another:

```toml
[templates.renver]
input_path = '~/.config/matugen/templates/renver.toml'
output_path = '~/.config/nvr/theme.toml'
```

Run Matugen once, for example by changing your wallpaper. Then press `ALT+Z`,
open "More options" and set "Colors" to "System Theme".

The settings panel, the window for copies and Renver Clips then use that color.
Each reads it when it opens. Black stays black, and a color too dark to see on
it gets lighter. The input overlay keeps its own colors, so your clips look the
same with every wallpaper.

Without Matugen, write the file yourself. `~/.config/nvr/theme.toml` needs one
line:

```toml
accent = "#737bde"
```

## When it does not record

`nvr status` prints one of these:

| Message | Cause and fix |
|---------|---------------|
| `missing CAP_SYS_ADMIN` | The helper lost its capability, usually after an update. Run the `setcap` line again. |
| `not recording, no game is running` | No process carries a Steam, Heroic, Lutris or Prism marker. For a game started another way, press "Capture until it closes" or "Detect next time" in the settings panel, or run `nvr daemon --always`. |
| `cannot open the NVIDIA GPU for encoding` | The NVIDIA driver or its CUDA library is missing or does not match the loaded kernel module. Reboot after a driver update. |
| `cannot start the encoder h264_nvenc: Function not implemented` | FFmpeg was built for a newer NVIDIA driver than yours, or the card lacks the codec. The lines before it in the log of the daemon name the driver it wants. Update the driver, or on Arch run the install script again, which picks a build that fits. |
| `no active output named ...` | The `monitor` setting names a connector that is off or absent. `hyprctl monitors` lists the valid names. |
