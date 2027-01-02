[Renver](../README.md) / Using Renver

# Using Renver

What a clip shows, recordings, small copies, the settings panel, hotkeys and audio tracks. The commands and paths are those of Linux; [Windows](install.md#windows-early-test) has its own keys.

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

## What a clip shows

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

## A fullscreen game, from the screen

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

## Recording from start to stop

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

## After a clip

A clip empties the buffer, so the next one starts where it ended and the two do
not show the same seconds twice. They can share up to 2 seconds, because video
can only be cut at a keyframe. The buffer is emptied once the clip is on the
disk. If saving fails, it stays as it was.

"After a clip" in the settings panel turns this off with "Keep buffer", and so
does `clip_clears_buffer = false`. Every clip then holds the whole buffer, as
before 0.2.4.

## Shorter clips

Two more keys save only the end of the buffer: a short clip of 30 seconds and a
medium one of a minute. Both lengths can be set from 5 seconds to 5 minutes.
The keys are not set at first. Choose them in the settings panel, or use
`nvr save-short` and `nvr save-medium`.

A shorter clip never empties the buffer, so the whole clip can still be saved
after it.

## Screenshots

`ALT+F8` or `nvr screenshot` saves what is being recorded at that moment as
`Screenshot_DATE_TIME.png`, in the folder of the game, without the input
overlay. On Linux the picture is as large as in the video, without the black
bars beside a window. On Windows it has the size of the window or the display.
This works only while Renver records. Otherwise a notification says why there is
no picture.

## Where clips go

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

## Small copies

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

## Edit any video from the file manager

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

## Pick the audio tracks of a copy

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

## The settings panel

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

On Linux, "Colors" under "More options" switches Renver from pink to the color
that Matugen takes from your wallpaper, see
[Colors from your wallpaper](configuration.md#colors-from-your-wallpaper).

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

## Languages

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

Each language is one file in [crates/nvr-core/lang](../crates/nvr-core/lang), named
after its code. Corrections are welcome, as an issue or a pull request. The top
of [en.toml](../crates/nvr-core/lang/en.toml) says how the files work.

## Hotkeys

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

### Hyprland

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

### Other compositors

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

## Saving a clip with your voice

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
