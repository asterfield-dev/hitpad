#!/usr/bin/env -S uv run --script
# SPDX-License-Identifier: Apache-2.0
# /// script
# requires-python = ">=3.10"
# dependencies = ["ds-store==1.3.1", "mac-alias==2.2.2", "numpy>=2"]
# ///
"""Draws the window of the macOS disk image: the mark again, as in ui/install.slint. The program
sits in the bubble and the Applications folder in a tile.

    scripts/dmg.py    writes assets/macos/dmg: the picture behind the icons and
                      the .DS_Store that tells the Finder where things are

bundle-macos.sh copies both, so a build needs neither this script nor the Finder. Needs macOS:
the place of the picture is written down as an alias to a file on a mounted volume, and the
name of the volume is a part of it.

There are no words in the picture: it is the same for every language. The Finder writes the
names of the icons in black or in white, as the system looks, so they stand on a violet on which
both can be read.
"""
import os
import plistlib
import shutil
import subprocess
import tempfile

import ds_store
import mac_alias
import numpy as np

from icon import Picture

NAME = "hitpad"
OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "assets", "macos", "dmg")
WIDTH, HEIGHT, ICON, LINE = 640, 400, 128, 142
APP, FOLDER = 180, 480
FIELD, TILE, NAMES, VOICE = (0x44, 0x3C, 0xB0), (0xA2, 0x9E, 0xDA), (0x6E, 0x66, 0xE0), (0xFF, 0xFF, 0xFF)
# From the middle of the icon to the sides of what it sits in, and how long the tail is.
HALF, ABOVE, BELOW, TAIL = 104, 84, 106, 92


def picture(scale):
    canvas = Picture(WIDTH * scale)
    canvas.fill(canvas.x > 0, FIELD)
    x, y = canvas.x / scale, canvas.y / scale

    # The dots, with rings that run from the bubble.
    step = 12
    middle = [(np.floor(axis / step) + 0.5) * step for axis in (x, y)]
    away = np.hypot(middle[0] - APP, middle[1] - LINE)
    wave = (np.cos((away - 60) / 130 * 2 * np.pi) * 0.5 + 0.5) ** 2 * np.clip(1 - away / 520, 0, 1)
    canvas.fill(np.hypot(x - middle[0], y - middle[1]) < 0.9 + 3.4 * wave, TILE)

    def box(left, top, right, bottom):
        return (x > left) & (x < right) & (y > top) & (y < bottom)

    for at, color in ((APP, VOICE), (FOLDER, TILE)):
        canvas.fill(box(at - HALF, LINE - ABOVE, at + HALF, LINE + BELOW), color)
    left, low = APP - HALF, LINE + BELOW
    canvas.fill((x > left) & (y >= low) & (x - left + y - low < TAIL), VOICE)
    for at in (APP, FOLDER):
        # The Finder decides where the name is, so there is room around it.
        canvas.fill(box(at - HALF + 12, LINE + 62, at + HALF - 12, LINE + 94), NAMES)

    # The head of an arrow from one to the other.
    start = (APP + FOLDER) / 2 - 11
    canvas.fill((x > start) & (x - start + np.abs(y - LINE) < 22), VOICE)

    canvas.color, canvas.alpha = canvas.color[: HEIGHT * scale], canvas.alpha[: HEIGHT * scale]
    return canvas.png((WIDTH * scale, HEIGHT * scale))


def run(*command):
    return subprocess.run(command, check=True, capture_output=True).stdout


def background(path, tmp):
    files = []
    for scale in (1, 2):
        files.append(os.path.join(tmp, f"{scale}.png"))
        with open(files[-1], "wb") as f:
            f.write(picture(scale))
        run("sips", "-s", "dpiWidth", str(72 * scale), "-s", "dpiHeight", str(72 * scale), files[-1])
    run("tiffutil", "-cathidpicheck", *files, "-out", path)


def layout(volume):
    behind = os.path.join(volume, ".background", "background.tiff")
    window = {
        "WindowBounds": f"{{{{200, 200}}, {{{WIDTH}, {HEIGHT + 28}}}}}",
        "ShowSidebar": False,
        "ShowStatusBar": False,
        "ShowTabView": False,
        "ShowToolbar": False,
        "ShowPathbar": False,
        "SidebarWidth": 0,
    }
    icons = {
        "viewOptionsVersion": 1,
        "arrangeBy": "none",
        "backgroundType": 2,
        "backgroundImageAlias": mac_alias.Alias.for_file(behind).to_bytes(),
        "backgroundColorRed": 1.0,
        "backgroundColorGreen": 1.0,
        "backgroundColorBlue": 1.0,
        "gridOffsetX": 0.0,
        "gridOffsetY": 0.0,
        "gridSpacing": 100.0,
        "iconSize": float(ICON),
        "textSize": 13.0,
        "labelOnBottom": True,
        "showIconPreview": True,
        "showItemInfo": False,
    }
    with ds_store.DSStore.open(os.path.join(volume, ".DS_Store"), "w+") as store:
        store["."]["vSrn"] = ("long", 1)
        store["."]["bwsp"] = window
        store["."]["icvp"] = icons
        store["."]["pBBk"] = mac_alias.Bookmark.for_file(behind)
        store[f"{NAME}.app"]["Iloc"] = (APP, LINE)
        store["Applications"]["Iloc"] = (FOLDER, LINE)
        # For who shows hidden files: out of the window.
        store[".background"]["Iloc"] = (APP, HEIGHT * 2)
        store[".DS_Store"]["Iloc"] = (FOLDER, HEIGHT * 2)


def main():
    os.makedirs(OUT, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        image = os.path.join(tmp, "a.dmg")
        run("hdiutil", "create", "-size", "8m", "-fs", "HFS+", "-volname", NAME, image)
        mounted = plistlib.loads(run("hdiutil", "attach", "-nobrowse", "-noautoopen", "-plist", image))
        volume = next(e["mount-point"] for e in mounted["system-entities"] if "mount-point" in e)
        try:
            if os.path.basename(volume) != NAME:
                raise SystemExit(f"another volume named {NAME} is open: eject it first")
            os.mkdir(os.path.join(volume, ".background"))
            background(os.path.join(volume, ".background", "background.tiff"), tmp)
            layout(volume)
            shutil.copy(os.path.join(volume, ".background", "background.tiff"), OUT)
            shutil.copy(os.path.join(volume, ".DS_Store"), os.path.join(OUT, "DS_Store"))
        finally:
            run("hdiutil", "detach", volume)


if __name__ == "__main__":
    main()
