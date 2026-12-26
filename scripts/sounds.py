#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""hitpad starter sounds, cut from CC0 recordings.

    python3 scripts/sounds.py --originals DIR                 # all six into assets/starter/*.opus
    python3 scripts/sounds.py --originals DIR croak airhorn   # only the named ones
    python3 scripts/sounds.py --originals DIR --wav OUT       # also uncompressed WAV for analysis

Needs numpy and ffmpeg with libopus. The recordings are not in the repository: RECORDINGS says
where each one comes from. Freesound gives an original only to people who are signed in. Put the
files into DIR under the names given there, and their checksums are compared before use. The
dither comes from a generator with a fixed seed, so another run gives the same files.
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
    "airhorn-freesound-131930.wav": (
        "https://freesound.org/people/mcpable/sounds/131930/",
        "af685675100693666b8e55c45111d6a69dd3f81b692dcf6e54eb055b3db8a899"),
    "croak-freesound-361117.mp3": (
        "https://freesound.org/people/katzlbt/sounds/361117/",
        "64175754d2bd3c6af76bbc1f74cae04f99fb88f314167147e49bb81f4228f051"),
    "right-freesound-611113.wav": (
        "https://freesound.org/people/5ro4/sounds/611113/",
        "5e1ee66d7ee59b5100fa4031758a65d99b75dd25cb00299e6fef1c56a9a29637"),
    "trombone-freesound-175409.wav": (
        "https://freesound.org/people/kirbydx/sounds/175409/",
        "8e97ee363d6b88137a2dea96e56a513440c46b3ddc52a5081bea06977595e705"),
    "wrong-bigsoundbank-1686.wav": (
        "https://bigsoundbank.com/operation-game-5-s1686.html",
        "2188396227b7029fca73dac1f9157de74c74046b9492750a6ff6699f93baaddd"),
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


def db(x):
    return 10.0 ** (x / 20.0)


def place(out, x, at, gain=1.0):
    i = int(round(at * SR))
    n = min(len(x), len(out) - i)
    out[i:i + n] += gain * x[:n]


def highpass(x, freq, q=0.707):
    """A high-pass filter from the RBJ Cookbook."""
    w = 2 * np.pi * freq / SR
    cw, alpha = float(np.cos(w)), float(np.sin(w) / (2 * q))
    b0, b1, b2 = ((1 + cw) / 2 / (1 + alpha), -(1 + cw) / (1 + alpha), (1 + cw) / 2 / (1 + alpha))
    a1, a2 = -2 * cw / (1 + alpha), (1 - alpha) / (1 + alpha)
    y = [0.0] * len(x)
    x1 = x2 = y1 = y2 = 0.0
    for i, s in enumerate(x.tolist()):
        v = b0 * s + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2
        x2, x1, y2, y1 = x1, s, y1, v
        y[i] = v
    return np.array(y)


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


def cut(x, seconds, fade_in, fade_out, start=0.0):
    """The seconds after start with a straight fade in and a round fade out."""
    x = x[int(start * SR):int((start + seconds) * SR)].copy()
    n_in, n_out = int(fade_in * SR), int(fade_out * SR)
    window = np.ones(len(x))
    window[:n_in] = np.linspace(0, 1, n_in)
    window[-n_out:] *= np.cos(np.linspace(0, np.pi / 2, n_out)) ** 2
    return x * (window[:, None] if x.ndim == 2 else window)


# --- sounds ------------------------------------------------------------------

def airhorn():
    """One long blast of an industrial air horn."""
    return cut(recording("airhorn-freesound-131930.wav", 2), 1.95, 0.003, 0.08, start=0.372)


def croak():
    """A frog croaks twice."""
    return cut(recording("croak-freesound-361117.mp3", 1), 0.71, 0.005, 0.11, start=0.035)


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
            x = np.stack([highpass(c, 350) for c in x.T], 1)
        place(out, cut(from_hit(x), seconds, 0.001, fade), at, level)
    return out


def right():
    """“Right”: one ding of a bell."""
    return cut(recording("right-freesound-611113.wav", 1), 1.5, 0.001, 0.6, start=0.056)


def trombone():
    """A sad trombone."""
    return cut(recording("trombone-freesound-175409.wav", 1), 4.75, 0.01, 0.15, start=0.2365)


def wrong():
    """“Wrong”: the buzzer of a game, one long buzz cut into a short and a long one."""
    x = recording("wrong-bigsoundbank-1686.wav", 1)
    out = np.zeros(int(0.95 * SR))
    place(out, cut(x, 0.25, 0.004, 0.02, start=0.02), 0.0)
    place(out, cut(x, 0.58, 0.004, 0.03, start=0.30), 0.33)
    return out


SOUNDS = {"croak": croak, "airhorn": airhorn, "drums": drums,
          "wrong": wrong, "right": right, "trombone": trombone}


# --- level and writing -------------------------------------------------------

def loudness(x):
    """Integrated loudness by BS.1770, x is (frames, channels).

    Mono plays in both ears and counts as two equal channels, so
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
    x = np.stack([highpass(c, 28) for c in x.T], 1)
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
