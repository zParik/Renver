[Renver](../README.md) / The input overlay

# The input overlay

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

## Your own keys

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

## The key reader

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
[crates/nvr-input-helper](../crates/nvr-input-helper/src):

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
