[Renver](../README.md) / Performance

# Performance

What recording costs, measured, and what to know about AMD and Intel graphics.

## What it costs

With the graphics card already flat out, Renver took 5.8% of the frame rate in
the worst of three games. That is 94 FPS where you had 100.

Measured on 25 December 2026 with version 0.2.2-alpha and the benchmarks that
the games bring along, on a laptop with an RTX 5060 and a Core i7-14700HX.
Renver recorded the game's window at 2560x1440 and 60 FPS in H.264, without a
clip being saved. Each number is the average of 2 to 4 runs.

| Game | Score without Renver | Score with Renver | Difference |
|------|------|------|------|
| Age of Empires II, limited by the processor | 1312 | 1308 | -0.3% |
| World War Z, High | 12104 | 11676 | -3.5% |
| War Thunder, Movie | 5813 | 5475 | -5.8% |

The two runs of Age of Empires II differ from each other by more than that. In
the other two games the card drew the same power with and without Renver, about
62 and 68 W, and its clock was about 5% lower with it. A card with power to spare
may lose less; that has not been measured. In Age of Empires II the card drew 9 W
more with Renver.

All of this was measured on Hyprland, which draws a window a second time when it
is recorded. That is part of the cost: on 26 December 2026 War Thunder lost 5.4%
with its window recorded and 3.1% with the whole screen recorded. Since
0.2.3-alpha Renver takes a fullscreen game
[from the screen](using-renver.md#a-fullscreen-game-from-the-screen); the table is older than
that. Other compositors record the whole monitor, and what that costs there has
not been measured.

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
