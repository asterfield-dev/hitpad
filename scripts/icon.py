#!/usr/bin/env python3
"""Рисует иконку приложения: лягушка в зелёном, как значок в трее. Нужен numpy.

    scripts/icon.py    обновляет assets/icon.png, icon.ico и icon.icns (на macOS)
"""
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib

import numpy as np

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets")
TOP, BOTTOM, GREEN, DARK = (43, 48, 50), (21, 23, 24), (91, 187, 123), (21, 23, 24)


def box(x, y, cx, cy, w, h, r):
    """Расстояние до скруглённого прямоугольника, меньше нуля внутри."""
    dx, dy = np.abs(x - cx) - w + r, np.abs(y - cy) - h + r
    return np.hypot(np.maximum(dx, 0), np.maximum(dy, 0)) + np.minimum(np.maximum(dx, dy), 0) - r


def circle(x, y, cx, cy, r):
    return np.hypot(x - cx, y - cy) - r


def smile(x, y):
    """Дуга с круглыми концами."""
    cx, cy, r, width = 0.5, 0.485, 0.135, 0.019
    dx, dy = x - cx, y - cy
    angle = np.arctan2(dy, np.abs(dx))
    limit = 0.42
    arc = np.abs(np.hypot(dx, dy) - r) - width
    end = np.hypot(np.abs(dx) - r * np.cos(limit), dy - r * np.sin(limit)) - width
    return np.where(angle >= limit, arc, end)


def render(size):
    px = 1.0 / size
    y, x = np.mgrid[0:size, 0:size] * px + px / 2
    cover = lambda d: np.clip(0.5 - d / px, 0, 1)[..., None]
    t = np.clip((y - 0.1) / 0.8, 0, 1)[..., None]
    color = np.array(TOP) + (np.array(BOTTOM) - np.array(TOP)) * t

    head = box(x, y, 0.5, 0.565, 0.245, 0.17, 0.165)
    eyes = np.minimum(circle(x, y, 0.362, 0.39, 0.088), circle(x, y, 0.638, 0.39, 0.088))
    pupils = np.minimum(circle(x, y, 0.362, 0.39, 0.036), circle(x, y, 0.638, 0.39, 0.036))
    for shape, tone in ((np.minimum(head, eyes), GREEN), (pupils, DARK), (smile(x, y), DARK)):
        color = color + (np.array(tone) - color) * cover(shape)

    # Поля вокруг фигуры как в сетке иконок macOS: 100 из 1024.
    alpha = cover(box(x, y, 0.5, 0.5, 0.402, 0.402, 0.181)) * 255
    pixels = np.concatenate([color, alpha], axis=2).round().astype(np.uint8)
    rows = b"".join(b"\0" + row.tobytes() for row in pixels)

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    head = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")


def ico(images):
    head, body, at = struct.pack("<HHH", 0, 1, len(images)), b"", 6 + 16 * len(images)
    for size, data in images:
        head += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), at + len(body))
        body += data
    return head + body


def save(path, data):
    with open(path, "wb") as f:
        f.write(data)


def main():
    images = {size: render(size) for size in (16, 24, 32, 48, 64, 128, 256, 512, 1024)}
    save(os.path.join(ROOT, "icon.png"), images[512])
    save(os.path.join(ROOT, "icon.ico"), ico([(s, images[s]) for s in (16, 24, 32, 48, 64, 256)]))
    if sys.platform == "darwin":
        with tempfile.TemporaryDirectory() as tmp:
            folder = os.path.join(tmp, "kvak.iconset")
            os.mkdir(folder)
            for size in (16, 32, 128, 256, 512):
                save(f"{folder}/icon_{size}x{size}.png", images[size])
                save(f"{folder}/icon_{size}x{size}@2x.png", images[size * 2])
            subprocess.run(["iconutil", "-c", "icns", folder, "-o", os.path.join(tmp, "icon.icns")], check=True)
            shutil.copy(os.path.join(tmp, "icon.icns"), os.path.join(ROOT, "icon.icns"))


main()
