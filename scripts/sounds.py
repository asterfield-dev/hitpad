#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""hitpad starter sounds: cut from CC0 recordings or synthesized here.

    python3 scripts/sounds.py --originals DIR   # all six into assets/starter/*.opus
    python3 scripts/sounds.py croak airhorn     # only the named ones
    python3 scripts/sounds.py --wav DIR         # also uncompressed WAV for analysis

Needs numpy and ffmpeg with libopus. The recordings are not in the repository: RECORDINGS says
where each one comes from. Put them into DIR under the names given there, and their checksums are
compared before use. The noise comes from a generator with a fixed seed, so another run gives the
same files.
"""

import argparse
import hashlib
import subprocess
import sys
import tempfile
import wave
import zlib
from pathlib import Path

import numpy as np

SR = 48_000
TARGET_LUFS = -18.0
# Headroom under −1 dBFS: Opus compression raises the peaks.
PEAK_CEILING_DB = -2.0
OUT = Path(__file__).resolve().parent.parent / "assets" / "starter"

VCSL = "https://raw.githubusercontent.com/sgossner/VCSL/c1ea7bcc3c7309650ab0da9d15c9cd1fbc4a4c7e/"
# Name of the file in --originals: (where it is, SHA-256). All of them are CC0 1.0, see NOTICE.
RECORDINGS = {
    "Snare2_HitSN_v9_rr1_Mid.wav": (
        VCSL + "Membranophones/Struck%20Membranophones/Snare%20Drum%2C%20Modern%201/Snare2_HitSN_v9_rr1_Mid.wav",
        "ea0adea05227c09002fb7305613cb2877003dc3ba3467d3b2d60c20f5664d59a"),
    "TomL_HitS_v4_rr1_Mid.wav": (
        VCSL + "Membranophones/Struck%20Membranophones/Tom%202/Stick/TomL_HitS_v4_rr1_Mid.wav",
        "d1cb91ccf2817e4c6f2e839530980554f63c232a3fa98f84a383a6cb1c4a98bd"),
    "BDrumNew_hit_v7_rr1_Sum.wav": (
        VCSL + "Membranophones/Struck%20Membranophones/Bass%20Drum%201/BDrumNew_hit_v7_rr1_Sum.wav",
        "7024054e68261d2cca0ee58fdf9d6f23b54370792d04aa2c1ccf41acc090bd2b"),
    "susCymb1_hit_fff1.wav": (
        VCSL + "Idiophones/Struck%20Idiophones/Suspended%20Cymbal%201/susCymb1_hit_fff1.wav",
        "993ceb041adaad19c88042e9d6e66707c30eda6e44a5a263d68bb4a3cdb2ca02"),
}
originals = None  # --originals


# --- building blocks ---------------------------------------------------------

def rng(name):
    return np.random.default_rng(zlib.crc32(name.encode()))


def times(seconds, rate=SR):
    return np.arange(int(round(seconds * rate))) / rate


def db(x):
    return 10.0 ** (x / 20.0)


def curve(t, points):
    """A broken line through (time, value) points."""
    x, y = zip(*points)
    return np.interp(t, x, y)


def place(out, x, at, gain=1.0):
    i = int(round(at * SR))
    n = min(len(x), len(out) - i)
    out[i:i + n] += gain * x[:n]


def biquad(x, kind, freq, q=0.707, gain_db=0.0, rate=SR):
    """A filter from the RBJ Cookbook. freq may change from sample to sample."""
    n = len(x)
    w = 2 * np.pi * np.broadcast_to(freq, n) / rate
    cw, alpha = np.cos(w), np.sin(w) / (2 * q)
    a = db(gain_db / 2)
    one = np.ones(n)
    if kind == "lp":
        b = ((1 - cw) / 2, 1 - cw, (1 - cw) / 2)
        den = (1 + alpha, -2 * cw, 1 - alpha)
    elif kind == "hp":
        b = ((1 + cw) / 2, -(1 + cw), (1 + cw) / 2)
        den = (1 + alpha, -2 * cw, 1 - alpha)
    elif kind == "bp":
        b = (alpha, 0 * one, -alpha)
        den = (1 + alpha, -2 * cw, 1 - alpha)
    elif kind == "peak":
        b = (1 + alpha * a, -2 * cw, 1 - alpha * a)
        den = (1 + alpha / a, -2 * cw, 1 - alpha / a)
    else:
        raise ValueError(kind)
    b0, b1, b2 = (np.asarray(v / den[0]).tolist() for v in b)
    a1, a2 = (np.asarray(v / den[0]).tolist() for v in den[1:])
    y = [0.0] * n
    x1 = x2 = y1 = y2 = 0.0
    for i, s in enumerate(x.tolist()):
        v = b0[i] * s + b1[i] * x1 + b2[i] * x2 - a1[i] * y1 - a2[i] * y2
        x2, x1, y2, y1 = x1, s, y1, v
        y[i] = v
    return np.array(y)


def fft_convolve(x, h):
    n = len(x) + len(h) - 1
    size = 1 << n.bit_length()
    return np.fft.irfft(np.fft.rfft(x, size) * np.fft.rfft(h, size), size)[:n]


def room(x, name, wet_db, rt60, tail):
    """A small room: early reflections and decaying noise.

    x is (frames,) or (frames, 2); each channel has its own response.
    """
    r = rng("room " + name)
    stereo = x.ndim == 2
    x = np.pad(x, ((0, int(tail * SR)),) + (((0, 0),) if stereo else ()))
    t = times(rt60)
    out = x.copy()
    for ch, column in enumerate(x.T if stereo else [x]):
        h = r.standard_normal(len(t)) * 10 ** (-3 * t / rt60)
        h *= np.clip((t - 0.008) / 0.012, 0, 1)
        h = biquad(biquad(h, "lp", 5500), "hp", 220)
        h /= np.sqrt(np.sum(h * h))
        for delay, level in ((0.0071, 0.5), (0.0113, -0.4), (0.0172, 0.33), (0.0239, -0.25)):
            h[int((delay + 0.0013 * ch) * SR)] += level
        h /= np.sqrt(np.sum(h * h))
        wet = db(wet_db) * fft_convolve(column, h)[:len(column)]
        if stereo:
            out[:, ch] += wet
        else:
            out += wet
    return out


def recording(name, channels):
    """An original at 48 kHz, (frames,) or (frames, 2), after a look at its checksum."""
    where, digest = RECORDINGS[name]
    path = originals / name if originals else None
    if path is None or not path.is_file():
        sys.exit(f"sounds.py: put {name} into the folder of --originals, it is at {where}")
    if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
        sys.exit(f"sounds.py: {path} is not the file this sound was made from")
    raw = subprocess.run(["ffmpeg", "-v", "error", "-i", str(path), "-ac", str(channels), "-ar", str(SR),
                          "-f", "f32le", "-"], capture_output=True, check=True).stdout
    x = np.frombuffer(raw, "<f4").astype(float)
    return x.reshape(-1, channels) if channels > 1 else x


def from_hit(x, below_peak_db=-20):
    """The sound from its first hit on, with the peak at 1."""
    level = np.abs(x if x.ndim == 1 else x.max(1))
    first = np.nonzero(level > level.max() * db(below_peak_db))[0][0]
    x = x[max(0, first - int(0.002 * SR)):]
    return x / np.abs(x).max()


def cut(x, seconds, fade_in, fade_out):
    """The first seconds with a straight fade in and a round fade out."""
    x = x[:int(seconds * SR)].copy()
    n_in, n_out = int(fade_in * SR), int(fade_out * SR)
    window = np.ones(len(x))
    window[:n_in] = np.linspace(0, 1, n_in)
    window[-n_out:] *= np.cos(np.linspace(0, np.pi / 2, n_out)) ** 2
    return x * (window[:, None] if x.ndim == 2 else window)


def resample_down(x, factor):
    """Lower the rate factor times through the spectrum: it fades from 22 kHz and ends at 23.5."""
    pad = 256 * factor
    n = (len(x) + 2 * pad + factor - 1) // factor * factor
    y = np.zeros(n)
    y[pad:pad + len(x)] = x
    spec = np.fft.rfft(y)[:n // factor // 2 + 1]
    f = np.fft.rfftfreq(n // factor, 1 / SR)
    spec *= np.clip((23_500 - f) / 1500, 0, 1)
    z = np.fft.irfft(spec, n // factor) / factor
    return z[pad // factor:(pad + len(x)) // factor]


def saw(freq, phase=0.0, rate=SR, top=16_000, rolloff=1.0):
    """A saw as a sum of harmonics: no aliasing."""
    ph = 2 * np.pi * np.cumsum(freq) / rate + phase
    out = np.zeros(len(ph))
    for k in range(1, int(top / np.min(freq)) + 1):
        # Harmonics that go past top fade out smoothly.
        level = np.clip((top - k * freq) / 1000, 0, 1) / k ** rolloff
        out += level * np.sin(k * ph)
    return out


# --- sounds ------------------------------------------------------------------

def croak():
    """A frog: pulses through moving resonances, “kva” + “a-ak”."""
    r = rng("croak")
    length = 0.64
    t = times(length)
    excite = np.zeros(len(t))
    # Two syllables: (start, end, pulse rate, force) by points inside the syllable.
    syllables = [
        (0.012, 0.200, [(0, 34), (0.5, 50), (1, 46)], [(0, 0.55), (0.3, 1.0), (0.8, 0.85), (1, 0.4)]),
        (0.218, 0.560, [(0, 40), (0.6, 48), (1, 60)], [(0, 0.45), (0.25, 0.95), (0.75, 1.0), (1, 0.4)]),
    ]
    for start, end, rate, force in syllables:
        at, k = start, 0
        while at < end:
            u = (at - start) / (end - start)
            # A pulse: a 1.6 ms half wave with a rustle, even ones a bit weaker.
            m = int(0.0009 * SR)
            grain = np.sin(np.pi * np.arange(m) / m) ** 2
            grain *= 1 + 0.45 * r.standard_normal(m)
            amp = float(curve(u, force)) * (1 - 0.14 * (k % 2)) * r.uniform(0.9, 1.08)
            place(excite, grain, at, amp)
            at += r.uniform(0.97, 1.03) / float(curve(u, rate))
            k += 1

    # Resonances: the mouth opens (“va”), at the end the pitch goes up.
    f1 = curve(t, [(0, 360), (0.06, 720), (0.17, 690), (0.23, 560), (0.30, 700), (0.45, 730), (0.58, 960)])
    f2 = curve(t, [(0, 800), (0.07, 1380), (0.17, 1300), (0.23, 1150), (0.30, 1330), (0.45, 1420), (0.58, 1850)])
    f3 = curve(t, [(0, 2300), (0.07, 2700), (0.45, 2700), (0.58, 3300)])
    body = (1.0 * biquad(excite, "bp", f1, q=11)
            + 1.25 * biquad(excite, "bp", f2, q=13)
            + 0.4 * biquad(excite, "bp", f3, q=14)
            + 0.35 * biquad(excite, "bp", f1 * 0.36, q=6))

    # “K”: a short click at the very start.
    k = r.standard_normal(int(0.014 * SR))
    k = biquad(k, "bp", 1700, q=1.4) * np.exp(-times(0.014) / 0.0035) * np.clip(times(0.014) / 0.0006, 0, 1)
    place(body, k, 0.001, 0.22 * np.max(np.abs(body)) / np.max(np.abs(k)))

    # The final “k”: after a short stop, a quiet lower click.
    k = biquad(r.standard_normal(int(0.03 * SR)), "bp", 1400, q=2.2)
    k *= np.exp(-times(0.03) / 0.006) * np.clip(times(0.03) / 0.0008, 0, 1)
    place(body, k, 0.598, 0.2 * np.max(np.abs(body)) / np.max(np.abs(k)))

    body /= np.max(np.abs(body))
    body = np.tanh(1.8 * body) / np.tanh(1.8)
    body = biquad(body, "hp", 130)
    return room(body, "croak", wet_db=-17, rt60=0.22, tail=0.06)


def airhorn():
    """A stadium air horn: three short blasts and a long one."""
    r = rng("airhorn")
    over = 4
    rate = SR * over
    blasts = [(0.000, 0.115), (0.180, 0.115), (0.360, 0.115), (0.550, 0.950)]
    total = 1.52
    channels = [np.zeros(int(total * SR)), np.zeros(int(total * SR))]
    for start, dur in blasts:
        t = times(dur, rate)
        # A slide up from below on the attack and a sag when the air runs out.
        bend = 1 - 0.035 * np.exp(-t / 0.014)
        bend *= curve(t, [(0, 1), (dur - min(0.16, dur * 0.35), 1), (dur, 0.945 if dur > 0.5 else 0.975)])
        wobble = 1 + 0.0025 * np.sin(2 * np.pi * 6.3 * t) + 0.0015 * np.sin(2 * np.pi * 11.7 * t + 1)
        env = curve(t, [(0, 0), (0.005, 1), (0.04, 0.9), (dur - 0.03, 0.85), (dur, 0)])
        voices = [(440.0, 1.0, 0.5), (443.1, 0.6, 0.15), (466.2, 0.8, 0.85), (497.3, 0.75, 0.3), (494.0, 0.5, 0.75)]
        mix = [np.zeros(len(t)), np.zeros(len(t))]
        for freq, level, pan in voices:
            v = level * saw(freq * bend * wobble, r.uniform(0, 2 * np.pi), rate, top=14_000, rolloff=0.85)
            mix[0] += np.cos(pan * np.pi / 2) * v
            mix[1] += np.sin(pan * np.pi / 2) * v
        # The hiss of air.
        for ch in range(2):
            x = np.tanh(1.9 * mix[ch] / 2.6) + 0.035 * r.standard_normal(len(t))
            place(channels[ch], resample_down(x * env, over), start)
    out = []
    for x in channels:
        x = biquad(x, "hp", 520)
        x = biquad(x, "peak", 950, q=1.0, gain_db=3)
        x = biquad(x, "peak", 2300, q=0.9, gain_db=9)
        x = biquad(x, "lp", 6500)
        out.append(x)
    return room(np.stack(out, 1), "airhorn", wet_db=-11, rt60=0.42, tail=0.32)


def drums():
    """“Ba-dum-tss”: four hits of a real kit put together."""
    out = np.zeros((int(1.75 * SR), 2))
    hit = 0.46
    # (file, start, length, fade at the end, level)
    for name, at, seconds, fade, level in (("Snare2_HitSN_v9_rr1_Mid.wav", 0.0, 0.35, 0.10, 0.85),
                                           ("TomL_HitS_v4_rr1_Mid.wav", 0.19, 0.40, 0.12, 0.95),
                                           ("BDrumNew_hit_v7_rr1_Sum.wav", hit, 0.50, 0.20, 0.60),
                                           ("susCymb1_hit_fff1.wav", hit, 1.28, 0.90, 0.80)):
        x = recording(name, 2)
        if name.startswith("susCymb"):
            # The rumble of the room under the cymbal.
            x = np.stack([biquad(c, "hp", 350) for c in x.T], 1)
        place(out, cut(from_hit(x), seconds, 0.001, fade), at, level)
    return out


def wrong():
    """“Wrong”: two low buzzer honks, no room."""
    total = 0.80
    out = np.zeros(int(total * SR))
    for start, dur in ((0.0, 0.27), (0.36, 0.43)):
        t = times(dur)
        x = np.zeros(len(t))
        for f, level in ((116.0, 1.0), (123.5, 0.8), (233.0, 0.35)):
            ph = f * np.ones(len(t))
            # A square wave: a saw minus the same one shifted by half a period.
            x += level * (saw(ph, top=9000) - saw(ph, np.pi, top=9000))
        x = biquad(np.tanh(1.1 * x), "lp", 2600)
        x = biquad(x, "peak", 800, q=0.9, gain_db=4)
        place(out, x * curve(t, [(0, 0), (0.006, 1), (dur - 0.02, 1), (dur, 0)]), start)
    return biquad(out, "hp", 70)


def bell(f0, seconds):
    t = times(seconds)
    x = np.zeros(len(t))
    for ratio, level, decay in ((1.0, 1.0, 0.24), (1.0017, 0.35, 0.24), (2.0, 0.28, 0.13),
                                (2.76, 0.22, 0.07), (5.40, 0.09, 0.025)):
        x += level * np.sin(2 * np.pi * f0 * ratio * t) * np.exp(-t / decay)
    return x * np.clip(t / 0.0025, 0, 1) * curve(t, [(0, 1), (seconds - 0.12, 1), (seconds, 0)])


def right():
    """“Right”: two small bells going up, a fifth from C to G."""
    out = np.zeros(int(0.86 * SR))
    place(out, bell(1046.5, 0.60), 0.0, 0.8)
    place(out, bell(1568.0, 0.70), 0.16, 1.0)
    return room(out, "right", wet_db=-15, rt60=0.35, tail=0.08)


def trombone():
    """A sad trombone: D, C sharp, C and a long B that slides down."""
    r = rng("trombone")
    total = 2.78
    pitch_all = np.zeros(int(total * SR))
    out = np.zeros(len(pitch_all))
    # (start, length, frequency)
    notes = [(0.00, 0.40, 293.66), (0.47, 0.40, 277.18), (0.94, 0.40, 261.63), (1.41, 1.33, 246.94)]
    for i, (start, dur, f0) in enumerate(notes):
        t = times(dur)
        last = i == 3
        # The slide comes up to the note from below.
        semis = -0.7 * np.exp(-t / 0.035)
        if last:
            semis += curve(t, [(0, 0), (0.50, 0), (0.75, -0.4), (1.00, -1.7), (1.22, -3.8), (dur, -4.4)])
            depth = curve(t, [(0, 0), (0.18, 0), (0.45, 0.38), (1.0, 0.5), (dur, 0.3)])
            vib = np.sin(2 * np.pi * 5.6 * t)
            semis += depth * vib
            env = curve(t, [(0, 0), (0.035, 0.8), (0.16, 1.0), (0.75, 0.95), (1.15, 0.75), (dur, 0)])
            env *= 1 + 0.16 * vib * np.clip((t - 0.25) / 0.2, 0, 1)
            # “Wah”: the mute opens and then swings with the vibrato.
            mute = curve(t, [(0, 330), (0.24, 1600), (0.55, 1100), (1.0, 850), (dur, 450)])
            mute = mute * (1 + 0.28 * vib * np.clip((t - 0.25) / 0.25, 0, 1))
        else:
            env = curve(t, [(0, 0), (0.04, 0.85), (0.14, 1.0), (dur - 0.07, 0.6), (dur, 0)])
            mute = curve(t, [(0, 300), (0.17, 1550), (0.25, 1250), (dur, 420)])
        freq = f0 * 2 ** (semis / 12) * (1 + 0.002 * biquad(r.standard_normal(len(t)), "lp", 12) * 8)
        src = saw(freq, r.uniform(0, 2 * np.pi), top=9000, rolloff=0.9)
        breath = biquad(r.standard_normal(len(t)), "bp", 1200, q=0.7)
        src = src + 0.06 * breath
        x = biquad(biquad(src, "lp", mute * 1.3), "lp", mute, q=2.6)
        x = 0.7 * x + 0.9 * biquad(src, "bp", mute, q=3.5)
        x = np.tanh(0.8 * x * env)
        place(out, x, start, 1.0 if last else 0.92)
    out = biquad(out, "hp", 120)
    out = biquad(out, "peak", 520, q=1.0, gain_db=3)
    out = biquad(out, "lp", 4200)
    return room(out, "trombone", wet_db=-15, rt60=0.45, tail=0.2)


SOUNDS = {"croak": croak, "airhorn": airhorn, "drums": drums,
          "wrong": wrong, "right": right, "trombone": trombone}


# --- level and writing -------------------------------------------------------

def loudness(x):
    """Integrated loudness by BS.1770, x is (frames, channels).

    As in croak: mono plays in both ears and counts as two equal channels, so
    ffmpeg ebur128 shows 3 LU less on mono files.
    """
    stages = (((1.53512485958697, -2.69169618940638, 1.19839281085285), (-1.69065929318241, 0.73248077421585)),
              ((1.0, -2.0, 1.0), (-1.99004745483398, 0.99007225036621)))
    power = 0.0
    for column in x.T:
        y = column.tolist()
        for (b0, b1, b2), (a1, a2) in stages:
            x1 = x2 = y1 = y2 = 0.0
            for i, s in enumerate(y):
                v = b0 * s + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2
                x2, x1, y2, y1 = x1, s, y1, v
                y[i] = v
        power = power + np.square(y)
    if x.shape[1] == 1:
        power = 2 * power
    block, hop = int(0.4 * SR), int(0.1 * SR)
    z = np.array([np.mean(power[i:i + block]) for i in range(0, len(power) - block + 1, hop)])
    level = -0.691 + 10 * np.log10(z + 1e-20)
    z, level = z[level > -70], level[level > -70]
    gate = -0.691 + 10 * np.log10(np.mean(z)) - 10
    return -0.691 + 10 * np.log10(np.mean(z[level > gate]))


def oversampled_peaks(x):
    """The size of the signal per frame, with the peaks between samples (×4)."""
    n = len(x) + 256
    peak = np.zeros(len(x))
    for column in x.T:
        spec = np.fft.rfft(column, n)
        up = np.fft.irfft(spec, 4 * n) * 4
        peak = np.maximum(peak, np.abs(up[:4 * len(x)]).reshape(-1, 4).max(1))
    return peak


def limit(x, ceiling):
    """A look-ahead limiter: peaks above the ceiling are pressed down smoothly."""
    need = np.minimum(1.0, ceiling / (oversampled_peaks(x) + 1e-12))
    if need.min() >= 1.0:
        return x
    look = int(0.0015 * SR)
    padded = np.pad(need, look, constant_values=1.0)
    held = np.lib.stride_tricks.sliding_window_view(padded, 2 * look + 1).min(1)
    release = np.exp(-1 / (0.05 * SR))
    gain = held.tolist()
    for i in range(1, len(gain)):
        gain[i] = min(gain[i], 1 - (1 - gain[i - 1]) * release)
    window = np.hanning(look + 2)[1:-1]
    smooth = np.convolve(np.pad(gain, look, mode="edge"), window / window.sum(), "same")[look:-look]
    return x * np.minimum(smooth, held)[:, None]


def master(x):
    """No DC offset and no clicks, −18 LUFS under the peak ceiling."""
    x = x[:, None] if x.ndim == 1 else x
    x = np.stack([biquad(c, "hp", 28) for c in x.T], 1)
    # A tail quieter than −60 dB from the peak is not needed.
    loud = np.nonzero(np.max(np.abs(x), 1) > db(-60) * np.max(np.abs(x)))[0]
    x = x[:min(len(x), loud[-1] + int(0.02 * SR))]
    n_in, n_out = int(0.001 * SR), int(0.03 * SR)
    window = np.ones(len(x))
    window[:n_in] = np.sin(np.pi / 2 * np.arange(n_in) / n_in) ** 2
    window[-n_out:] = np.cos(np.pi / 2 * np.arange(1, n_out + 1) / n_out) ** 2
    # 3 ms of silence in front: without it the codec smears a sharp hit back to the first sample.
    lead = int(0.003 * SR)
    x = np.pad(x * window[:, None], ((lead, 0), (0, 0)))
    window = np.pad(window, (lead, 0))
    # The rest of the DC offset is taken off with the same window shape.
    x -= window[:, None] * (x.sum(0) / window.sum())
    ceiling = db(PEAK_CEILING_DB)
    gain = db(TARGET_LUFS - loudness(x))
    for _ in range(4):
        y = limit(x * gain, ceiling)
        error = TARGET_LUFS - loudness(y)
        if abs(error) < 0.1:
            break
        # No more than 8 dB into the limiter: more would flatten the hits.
        gain = min(gain * db(error), ceiling * db(8) / oversampled_peaks(x).max())
    return limit(x * gain, ceiling)


def write_wav(path, x, seed):
    dither = rng(seed)
    noise = dither.random(x.shape) - dither.random(x.shape)
    noise[0] = noise[-1] = 0
    pcm = np.clip(np.round(x * 32767 + noise), -32768, 32767).astype("<i2")
    with wave.open(str(path), "wb") as f:
        f.setnchannels(x.shape[1])
        f.setsampwidth(2)
        f.setframerate(SR)
        f.writeframes(pcm.tobytes())


def encode(wav, opus, channels):
    subprocess.run(
        ["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", "-i", str(wav),
         "-c:a", "libopus", "-b:a", "64k" if channels == 2 else "48k", "-application", "audio",
         # No metadata and no random stream number: the file repeats byte for byte.
         "-map_metadata", "-1", "-fflags", "+bitexact", "-flags:a", "+bitexact", str(opus)],
        check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("names", nargs="*", help="which sounds to make: " + ", ".join(SOUNDS))
    parser.add_argument("--wav", type=Path, help="save uncompressed WAV here too")
    parser.add_argument("--originals", type=Path, help="the folder with the recordings")
    args = parser.parse_args()
    global originals
    originals = args.originals
    unknown = set(args.names) - set(SOUNDS)
    if unknown:
        parser.error("no such sound: " + ", ".join(sorted(unknown)))
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        wav_dir = args.wav or Path(tmp)
        wav_dir.mkdir(parents=True, exist_ok=True)
        for name in args.names or SOUNDS:
            x = master(SOUNDS[name]())
            wav = wav_dir / f"{name}.wav"
            write_wav(wav, x, "dither " + name)
            opus = OUT / f"{name}.opus"
            encode(wav, opus, x.shape[1])
            print(f"{name:9} {len(x) / SR:5.2f} s  {x.shape[1]} ch  {loudness(x):6.1f} LUFS  "
                  f"{20 * np.log10(oversampled_peaks(x).max()):5.1f} dBTP  {opus.stat().st_size / 1024:5.1f} KB")


if __name__ == "__main__":
    main()
