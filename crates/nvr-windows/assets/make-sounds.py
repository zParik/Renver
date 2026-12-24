#!/usr/bin/env python3
"""Makes saved.wav and failed.wav beside this file. They are committed, so this
is only needed to change them."""

import math
import struct
import wave
from pathlib import Path

RATE = 44_100
# Quiet, because it plays over a game.
VOLUME = 0.16


def note(frequency, seconds):
    """A tone that fades in fast and dies away, so that it does not click."""
    count = int(RATE * seconds)
    for index in range(count):
        at = index / RATE
        fade = min(1, at / 0.006) * math.exp(-at * 14) * min(1, (count - index) / (RATE * 0.02))
        # The octave above makes it heard on small speakers.
        yield fade * (math.sin(math.tau * frequency * at) + 0.25 * math.sin(math.tau * 2 * frequency * at)) / 1.25


def write(name, notes):
    samples = [sample for frequency, seconds in notes for sample in note(frequency, seconds)]
    with wave.open(str(Path(__file__).with_name(name)), "wb") as file:
        file.setnchannels(1)
        file.setsampwidth(2)
        file.setframerate(RATE)
        file.writeframes(b"".join(struct.pack("<h", round(sample * VOLUME * 32767)) for sample in samples))


# A rising fourth for saved, a falling one for failed.
write("saved.wav", [(660, 0.11), (880, 0.22)])
write("failed.wav", [(440, 0.13), (330, 0.24)])
