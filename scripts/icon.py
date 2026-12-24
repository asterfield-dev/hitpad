#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Draws the icon of the program: the tiles of the window, and the one that plays
is a speech bubble. Needs numpy.

    scripts/icon.py    writes assets/icon.png, icon.ico, assets/macos/hitpad.icon,
                       the icons of the tray in crates/app/ui and, on macOS with
                       Xcode 26 or later, assets/icon.icns

Up to 64 pixels every size has a grid of its own, so that each edge falls on a
pixel. A small picture made from the large one would be a blur.

hitpad.icon is for Icon Composer: flat layers to which macOS 26 adds the glass, the
light and the shadow, and which it repaints for its dark and tinted looks.
bundle-macos.sh compiles it. The large sizes of icon.icns are pictures of it for
the systems before that.
"""
import json
import math
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib

import numpy as np

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
FIELD, TILE, VOICE = (0x44, 0x3C, 0xB0), (0xA2, 0x9E, 0xDA), (0xFF, 0xFF, 0xFF)

# size: margin, corner, left and top of the grid, a tile, a gap.
APP = {
    24: (1, 5, 5, 5, 4, 1),
    32: (2, 6, 6, 7, 6, 1),
    48: (4, 9, 10, 12, 8, 2),
    64: (6, 12, 15, 18, 10, 2),
    1024: (100, 185, 240, 288, 160, 32),
}
# One colour on nothing, so there is no margin and no corner.
TRAY = {44: (2, 4, 12, 2)}
FINE = 8

# The layers of hitpad.icon: the system cuts the corners of the square itself, so there is no
# margin. The field is lit from above.
LAYERS, ROUND, TIP = (172, 232, 200, 40), 36, 14
LIGHT, DEEP, SHADE = (0x72, 0x68, 0xF0), (0x3A, 0x32, 0xA0), (0xD6, 0xD2, 0xFF)


def tiles(left, top, tile, gap):
    """The four quiet tiles and the bubble, as corners in pixels."""
    at = [left + i * (tile + gap) for i in range(3)]
    low = top + tile + gap
    quiet = [(x, top, x + tile, top + tile) for x in at] + [(at[2], low, at[2] + tile, low + tile)]
    return quiet, (left, low, at[1] + tile, low + tile), tile


class Picture:
    def __init__(self, size):
        self.size = size
        axis = (np.arange(size * FINE) + 0.5) / FINE
        self.y, self.x = np.meshgrid(axis, axis, indexing="ij")
        self.color = np.zeros((size, size, 3))
        self.alpha = np.zeros((size, size))

    def fill(self, inside, color):
        cover = inside.reshape(self.size, FINE, self.size, FINE).mean(axis=(1, 3))
        total = cover + self.alpha * (1 - cover)
        part = np.divide(cover, total, out=np.zeros_like(cover), where=total > 0)[..., None]
        self.color += (np.array(color) - self.color) * part
        self.alpha = total

    def box(self, left, top, right, bottom):
        return (self.x > left) & (self.x < right) & (self.y > top) & (self.y < bottom)

    def rounded(self, margin, corner):
        half = self.size / 2
        near = np.maximum(np.abs(self.x - half), np.abs(self.y - half)) < half - margin
        dx = np.maximum(np.abs(self.x - half) - (half - margin - corner), 0)
        dy = np.maximum(np.abs(self.y - half) - (half - margin - corner), 0)
        return near & (dx * dx + dy * dy < corner * corner)

    def bubble(self, box, tail):
        left, _, _, bottom = box
        x, y = self.x - left, self.y - bottom
        return self.box(*box) | ((x > 0) & (y >= 0) & (x + y < tail))

    def grid(self, quiet, voice, tile, dim, bright):
        for box in quiet:
            self.fill(self.box(*box), dim)
        self.fill(self.bubble(voice, tile), bright)

    def png(self, shape=None):
        width, height = shape or (self.size, self.size)
        pixels = np.dstack([self.color, self.alpha * 255]).round().astype(np.uint8)
        rows = b"".join(b"\0" + row.tobytes() for row in pixels)

        def chunk(kind, data):
            return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

        head = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
        return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")


def app(size):
    picture = Picture(size)
    if size == 16:
        # Three tiles of one width do not fit here.
        picture.fill(picture.rounded(1, 3), FIELD)
        quiet = [(3, 3, 6, 6), (7, 3, 9, 6), (10, 3, 13, 6), (10, 7, 13, 10)]
        picture.grid(quiet, (3, 7, 9, 10), 3, TILE, VOICE)
        return picture.png()
    of = size if size in APP else 1024
    margin, corner, *grid = (value * size / of for value in APP[of])
    picture.fill(picture.rounded(margin, corner), FIELD)
    picture.grid(*tiles(*grid), TILE, VOICE)
    return picture.png()


def tray(size, color):
    picture = Picture(size)
    picture.grid(*tiles(*TRAY[size]), color, color)
    return picture.png()


def outline(corners):
    """The path of a shape with rounded corners: (x, y, radius) each, clockwise."""
    path = []
    for i, (x, y, radius) in enumerate(corners):
        (ax, ay, _), (bx, by, _) = corners[i - 1], corners[(i + 1) % len(corners)]
        a, b = math.atan2(ay - y, ax - x), math.atan2(by - y, bx - x)
        turn = (a - b) % math.tau
        far = radius / abs(math.tan(turn / 2))
        ends = [f"{x + far * math.cos(t):.1f} {y + far * math.sin(t):.1f}" for t in (a, b)]
        path.append(f"{'L' if path else 'M'}{ends[0]}A{radius} {radius} 0 0 {int(turn < math.pi)} {ends[1]}")
    return "".join(path) + "Z"


def layer(paths):
    return (
        '<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 1024 1024">\n'
        f'  <path fill="#fff" d="{"".join(paths)}"/>\n</svg>\n'
    )


def composer(folder):
    quiet, (left, top, right, bottom), tail = tiles(*LAYERS)
    square = [outline([(l, t, ROUND), (r, t, ROUND), (r, b, ROUND), (l, b, ROUND)]) for l, t, r, b in quiet]
    bubble = [(left, top, ROUND), (right, top, ROUND), (right, bottom, ROUND)]
    bubble += [(left + tail, bottom, ROUND), (left, bottom + tail, TIP)]

    def gradient(first, last, start, stop):
        colors = ["srgb:" + ",".join(f"{part / 255:.5f}" for part in color) + ",1.00000" for color in (first, last)]
        return {
            "linear-gradient": colors,
            "orientation": {"start": {"x": 0.5, "y": start}, "stop": {"x": 0.5, "y": stop}},
        }

    def group(name, shadow, through, **look):
        return {
            "layers": [{"glass": True, "image-name": f"{name}.svg", "name": name, **look}],
            "shadow": {"kind": "neutral", "opacity": shadow},
            "specular": True,
            "translucency": {"enabled": through > 0, "value": through},
        }

    document = {
        "fill": gradient(LIGHT, DEEP, 0, 1),
        "groups": [
            group("voice", 0.8, 0, fill=gradient(VOICE, SHADE, 0.45, 0.85)),
            group("tiles", 0.5, 0.5, opacity=0.35),
        ],
        "supported-platforms": {"squares": ["macOS"]},
    }
    os.makedirs(os.path.join(ROOT, folder, "Assets"), exist_ok=True)
    save(f"{folder}/Assets/tiles.svg", layer(square).encode())
    save(f"{folder}/Assets/voice.svg", layer([outline(bubble)]).encode())
    save(f"{folder}/icon.json", (json.dumps(document, indent=2) + "\n").encode())


def icns(images, folder):
    xcode = subprocess.run(["xcode-select", "-p"], capture_output=True, text=True, check=True).stdout.strip()
    tool = os.path.join(xcode, "../Applications/Icon Composer.app/Contents/Executables/ictool")
    if not os.path.exists(tool):
        sys.exit("icon.icns stays as it was: Xcode 26 or later is needed for it")
    with tempfile.TemporaryDirectory() as tmp:
        for size in (128, 256, 512, 1024):
            picture = os.path.join(tmp, f"{size}.png")
            inner = str(size - 2 * round(size * APP[1024][0] / 1024))
            shape = ["--platform", "macOS", "--rendition", "Default", "--width", inner, "--height", inner, "--scale", "1"]
            made = [tool, os.path.join(ROOT, folder), "--export-image", "--output-file", picture, *shape]
            subprocess.run(made, check=True, stdout=subprocess.DEVNULL)
            pad = ["sips", "-s", "format", "png", "--padToHeightWidth", str(size), str(size), picture]
            subprocess.run(pad, check=True, stdout=subprocess.DEVNULL)
            with open(picture, "rb") as f:
                images[size] = f.read()
        iconset = os.path.join(tmp, "app.iconset")
        os.mkdir(iconset)
        for size in (16, 32, 128, 256, 512):
            save(f"{iconset}/icon_{size}x{size}.png", images[size])
            save(f"{iconset}/icon_{size}x{size}@2x.png", images[size * 2])
        subprocess.run(["iconutil", "-c", "icns", iconset, "-o", os.path.join(tmp, "icon.icns")], check=True)
        shutil.copy(os.path.join(tmp, "icon.icns"), os.path.join(ROOT, "assets/icon.icns"))


def ico(images):
    head, body, at = struct.pack("<HHH", 0, 1, len(images)), b"", 6 + 16 * len(images)
    for size, data in images:
        head += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), at + len(body))
        body += data
    return head + body


def save(path, data):
    with open(os.path.join(ROOT, path), "wb") as f:
        f.write(data)


def main():
    images = {size: app(size) for size in (16, 24, 32, 48, 64, 128, 256, 512, 1024)}
    save("assets/icon.png", images[512])
    save("assets/icon.ico", ico([(s, images[s]) for s in (16, 24, 32, 48, 64, 256)]))
    # On a light panel and on a dark one.
    save("crates/app/ui/tray-dark.png", tray(44, (0, 0, 0)))
    save("crates/app/ui/tray-light.png", tray(44, (255, 255, 255)))
    composer("assets/macos/hitpad.icon")
    if sys.platform == "darwin":
        icns(images, "assets/macos/hitpad.icon")


if __name__ == "__main__":
    main()
