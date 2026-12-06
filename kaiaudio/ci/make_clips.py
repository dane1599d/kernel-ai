#!/usr/bin/env python3
"""Makes kaiaudio's gate clips: WAVs for the encoders and their exact PCM.

Usage: make_clips.py OUTDIR

Per clip NAME it writes NAME.wav (for flac and oggenc) and NAME.pcm (the same
samples, interleaved, as little-endian i32: what a lossless decode must equal).
Standard library only; nothing is committed, the clips are made on the runner.
"""
import math
import random
import struct
import sys
import wave
from pathlib import Path


def tones(frames, channels, rate, bits, kind, seed):
    rng = random.Random(seed)
    peak = (1 << (bits - 1)) - 1
    out = []
    for i in range(frames):
        t = i / rate
        for c in range(channels):
            f0 = 220.0 * (1 + c * 0.5)
            if kind == "mix":
                v = 0.45 * math.sin(2 * math.pi * f0 * t)
                v += 0.25 * math.sin(2 * math.pi * f0 * 2.01 * t)
                v += 0.10 * math.sin(2 * math.pi * 3150.0 * t) * (0.5 + 0.5 * math.sin(t * 3))
                v += 0.04 * (rng.random() * 2 - 1)
            elif kind == "chirp":
                v = 0.7 * math.sin(2 * math.pi * (50 * t + 900 * t * t))
                v += 0.02 * (rng.random() * 2 - 1)
            else:  # "hot": hard clipped and with clicks, to reach the clamps
                v = 1.6 * math.sin(2 * math.pi * f0 * t)
                if i % 4410 < 3:
                    v = 1.0 if c == 0 else -1.0
            out.append(max(-peak - 1, min(peak, int(round(v * peak)))))
    return out


def write_wav(path, samples, channels, rate, bits):
    if bits == 16:
        with wave.open(str(path), "wb") as w:
            w.setnchannels(channels)
            w.setsampwidth(2)
            w.setframerate(rate)
            w.writeframes(struct.pack("<%dh" % len(samples), *samples))
    else:  # 24-bit, packed
        data = b"".join(struct.pack("<i", s)[:3] for s in samples)
        hdr = b"RIFF" + struct.pack("<I", 36 + len(data)) + b"WAVEfmt "
        hdr += struct.pack("<IHHIIHH", 16, 1, channels, rate, rate * channels * 3, channels * 3, 24)
        Path(path).write_bytes(hdr + b"data" + struct.pack("<I", len(data)) + data)


CLIPS = [
    # name, channels, rate, bits, seconds, kind
    ("stereo44", 2, 44100, 16, 6, "mix"),
    ("mono22", 1, 22050, 16, 4, "chirp"),
    ("stereo48", 2, 48000, 16, 3, "mix"),
    ("hot44", 2, 44100, 16, 3, "hot"),
    ("deep48", 2, 48000, 24, 3, "mix"),
    # Short enough that all its audio is on the stream's one last page.
    ("tiny22", 1, 22050, 16, 0.1, "mix"),
]

out = Path(sys.argv[1])
out.mkdir(parents=True, exist_ok=True)
for n, (name, ch, rate, bits, secs, kind) in enumerate(CLIPS):
    s = tones(int(secs * rate), ch, rate, bits, kind, 1000 + n)
    write_wav(out / (name + ".wav"), s, ch, rate, bits)
    (out / (name + ".pcm")).write_bytes(struct.pack("<%di" % len(s), *s))
    print(name, ch, rate, bits, len(s) // ch, "frames")
