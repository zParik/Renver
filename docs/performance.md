[Renver](../README.md) / Performance

# Performance

What recording costs, measured, and what to know about AMD and Intel graphics.

## What it costs

With the graphics card already flat out, Renver took 2.7% of the frame rate in
the worse of two games. That is 97 FPS where you had 100.

Measured on 1 January 2027 with version 0.2.7-alpha and the benchmarks that
the games bring along, on a laptop with an RTX 5060 and a Core i7-14700HX.
Renver recorded the fullscreen game at 2560x1440 and 60 FPS in H.264, with the
input overlay and three audio tracks, without a clip being saved.

| Game | Score without Renver | Score with Renver | Difference |
|------|------|------|------|
| World War Z, High, a single run each | 12840 | 12780 | -0.5% |
| War Thunder, Movie, average of two runs each | 5994 | 5834 | -2.7% |

In War Thunder the card drew the same power with and without Renver, about
66 W. The runs without Renver began with a cooler card, 67 °C against 76 °C, and
runs that begin cooler score higher, so the real cost is likely below 2.7%.

In World War Z the card had room to spare: it was 78% busy without Renver and
84% with it, at about 60 W both times. With a single run each, a difference of
half a percent may be chance.

All of this was measured on Hyprland, where Renver takes a fullscreen game
[from the screen](using-renver.md#a-fullscreen-game-from-the-screen). A game in
a window is recorded through Hyprland, which draws the window a second time, and
that costs more. Other compositors record the whole monitor, and what that costs
there has not been measured.

### Earlier versions

Version 0.2.2-alpha recorded the game's window through Hyprland. Measured on
25 December 2026 on the same laptop, each number the average of 2 to 4 runs:

| Game | Score without Renver | Score with Renver | Difference |
|------|------|------|------|
| Age of Empires II, limited by the processor | 1312 | 1308 | -0.3% |
| World War Z, High | 12104 | 11676 | -3.5% |
| War Thunder, Movie | 5813 | 5475 | -5.8% |

The two runs of Age of Empires II differ from each other by more than that, and
it has not been measured again. Scores of different days do not compare, because
the games and the driver changed in between. The differences do.

Two changes brought the cost down. Since 0.2.3-alpha a fullscreen game comes
from the screen: on 26 December 2026 War Thunder lost 5.4% with its window
recorded and 3.1% with the whole screen recorded. Since 0.2.7-alpha Renver no
longer waits for the graphics card in every frame: on 1 January 2027 War Thunder
lost 3.9% with 0.2.6-alpha and 2.7% with 0.2.7-alpha.

If you use KDE Plasma, GNOME, another desktop or Windows, your numbers would
help. Run the benchmark of a game at least twice with Renver recording and twice
with it closed, at the same settings, and add the scores to the pinned issue
[Benchmarking Renver](https://github.com/zParik/Renver/issues/4). It
lists what to write down.

## AMD and Intel graphics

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
