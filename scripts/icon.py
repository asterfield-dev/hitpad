#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Draws the icon of the program: the tiles of the window, and the one that plays
is a speech bubble. Needs numpy.

    scripts/icon.py    writes assets/icon.png, icon.ico, icon.icns (on macOS)
                       and the icons of the tray in crates/app/ui

Up to 64 pixels every size has a grid of its own, so that each edge falls on a
pixel. A small picture made from the large one would be a blur.
"""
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

    def png(self):
        pixels = np.dstack([self.color, self.alpha * 255]).round().astype(np.uint8)
        rows = b"".join(b"\0" + row.tobytes() for row in pixels)

        def chunk(kind, data):
            return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

        head = struct.pack(">IIBBBBB", self.size, self.size, 8, 6, 0, 0, 0)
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
    if sys.platform == "darwin":
        with tempfile.TemporaryDirectory() as tmp:
            folder = os.path.join(tmp, "app.iconset")
            os.mkdir(folder)
            for size in (16, 32, 128, 256, 512):
                save(f"{folder}/icon_{size}x{size}.png", images[size])
                save(f"{folder}/icon_{size}x{size}@2x.png", images[size * 2])
            subprocess.run(["iconutil", "-c", "icns", folder, "-o", os.path.join(tmp, "icon.icns")], check=True)
            shutil.copy(os.path.join(tmp, "icon.icns"), os.path.join(ROOT, "assets/icon.icns"))


if __name__ == "__main__":
    main()
