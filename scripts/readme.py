#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Draws the moving pictures of README.md: tiles as in the window, in the colours of the theme
"Color". Needs fontTools.

    scripts/readme.py    writes docs/img/*.svg

A picture in a README loads no font and runs no script, so the letters are outlines and the motion
is CSS. Whoever asks the system for less motion sees one still frame.
"""
import os

from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
FIELD, DEEP, LIFT, LINE = "#443CB0", "#312B7F", "#3A3497", "#5C5EBF"
INK, MUTED = "#FFFFFF", "#CCD0EF"
GAP = 4

# simple-icons, CC0. Windows is four squares.
APPLE = "M12.152 6.896c-.948 0-2.415-1.078-3.96-1.04-2.04.027-3.91 1.183-4.961 3.014-2.117 3.675-.546 9.103 1.519 12.09 1.013 1.454 2.208 3.09 3.792 3.039 1.52-.065 2.09-.987 3.935-.987 1.831 0 2.35.987 3.96.948 1.637-.026 2.676-1.48 3.676-2.948 1.156-1.688 1.636-3.325 1.662-3.415-.039-.013-3.182-1.221-3.22-4.857-.026-3.04 2.48-4.494 2.597-4.559-1.429-2.09-3.623-2.324-4.39-2.376-2-.156-3.675 1.09-4.61 1.09zM15.53 3.83c.843-1.012 1.4-2.427 1.245-3.83-1.207.052-2.662.805-3.532 1.818-.78.896-1.454 2.338-1.273 3.714 1.338.104 2.715-.688 3.559-1.701"
WINDOWS = "M1 1h10.4v10.4H1zM12.6 1H23v10.4H12.6zM1 12.6h10.4V23H1zM12.6 12.6H23V23H12.6z"


class Face:
    def __init__(self, name):
        self.font = TTFont(os.path.join(ROOT, "crates/app/ui/fonts", name + ".ttf"))
        self.glyphs, self.cmap = self.font.getGlyphSet(), self.font.getBestCmap()

    def width(self, text, size):
        return sum(self.glyphs[self.cmap[ord(c)]].width for c in text) * size / 1000

    def path(self, text, x, y, size, anchor="start"):
        """The outlines of `text` with its base line at `y`."""
        x -= {"start": 0, "middle": 0.5, "end": 1}[anchor] * self.width(text, size)
        scale, pen = size / 1000, SVGPathPen(self.glyphs, lambda n: f"{n:.1f}".rstrip("0").rstrip("."))
        for c in text:
            glyph = self.glyphs[self.cmap[ord(c)]]
            glyph.draw(TransformPen(pen, (scale, 0, 0, -scale, x, y)))
            x += glyph.width * scale
        return pen.getCommands()


DISPLAY, TEXT = Face("SofiaSansExtraCondensed-700"), Face("SofiaSans-500")


class Picture:
    def __init__(self, name, width, height, title, loop):
        self.name, self.size, self.title, self.loop = name, (width, height), title, loop
        self.defs, self.css, self.body, self.count = [], [], [], 0

    def id(self):
        self.count += 1
        return f"a{self.count}"

    def add(self, *what):
        self.body.extend(what)

    def moves(self, frames, still=None, curve="linear"):
        """A class whose style goes through `frames`: (second, css). `still`: without motion."""
        name = self.id()
        steps = "".join(f"{max(0, min(100, t / self.loop * 100)):.2f}%{{{css}}}" for t, css in frames)
        self.css.append(f"@keyframes {name}{{{steps}}}")
        self.css.append(f".{name}{{{still or frames[0][1]};animation:{name} {self.loop}s {curve} infinite}}")
        return name

    def tile(self, x, y, w, h, words, plays=(), still=0.0, tail=0):
        """`words`: (outline, faint). `plays`: from and to in seconds. The solid block moves in with
        its words standing still, so a letter changes colour exactly at the edge."""
        box, ids = f'<rect x="{x}" y="{y}" width="{w}" height="{h}"/>', []
        for outline, faint in words:
            ids.append((self.id(), faint))
            self.defs.append(f'<path id="{ids[-1][0]}" d="{outline}"/>')
        self.add(box.replace("/>", f' fill="{DEEP}"/>'))
        self.add(*(f'<use href="#{i}" fill="{MUTED if faint else INK}"/>' for i, faint in ids))
        if not plays and not still:
            return
        clip = self.id()
        self.defs.append(f'<clipPath id="{clip}">{box}</clipPath>')
        shift, back, seen = [(0, -w)], [(0, w)], [(0, 0)]
        for start, end in plays:
            shift += [(start, -w), (end, 0), (end + 0.1, 0), (end + 0.11, -w)]
            back += [(start, w), (end, 0), (end + 0.1, 0), (end + 0.11, w)]
            seen += [(start - 0.01, 0), (start, 1), (end, 1), (end + 0.1, 0)]
        for frames in (shift, back, seen):
            frames.append((self.loop, frames[0][1]))
        move = lambda frames: [(t, f"transform:translateX({v}px)") for t, v in frames]
        off = round(w * (1 - still), 1)
        a = self.moves(move(shift), f"transform:translateX({-off}px)")
        b = self.moves(move(back), f"transform:translateX({off}px)")
        c = self.moves([(t, f"opacity:{v}") for t, v in seen], f"opacity:{1 if still else 0}")
        words = "".join(f'<use href="#{i}"/>' for i, _ in ids)
        corner = f'<path d="M{x} {y + h - 1}h{tail * 1.25:g}L{x} {y + h + tail}z" fill="{INK}"/>' if tail else ""
        self.add(f'<g class="{c}">{corner}<g clip-path="url(#{clip})"><g class="{a}" clip-path="url(#{clip})">'
                 f'{box.replace("/>", f""" fill="{INK}"/>""")}<g class="{b}" fill="{FIELD}">{words}</g></g></g></g>')

    def sound(self, x, y, w, h, name, seconds, key, plays=(), still=0.0, size=34):
        self.tile(x, y, w, h, [(DISPLAY.path(name, x + 16, y + 40, size), False),
                               (TEXT.path(seconds, x + 16, y + h - 16, 18), True)], plays, still)
        wide = round(TEXT.width(key, 16) + 20)
        self.add(f'<rect x="{x + w - wide}" y="{y + h - 30}" width="{wide}" height="30" fill="{LIFT}"/>',
                 f'<path d="{TEXT.path(key, x + w - wide / 2, y + h - 9, 16, "middle")}" fill="{INK}"/>')

    def save(self):
        w, h = self.size
        less = "@media(prefers-reduced-motion:reduce){*{animation:none!important}}"
        text = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" role="img" '
                f'aria-label="{self.title}"><title>{self.title}</title>'
                f'<style>{"".join(self.css)}{less}</style><defs>{"".join(self.defs)}</defs>'
                f'{"".join(self.body)}</svg>\n')
        path = os.path.join(ROOT, "docs/img", self.name + ".svg")
        with open(path, "w", encoding="utf-8") as file:
            file.write(text)
        print(f"{os.path.relpath(path, ROOT)}: {len(text) / 1024:.1f} KB")


def hero():
    edge, letter, high = 28, 120, 236
    p = Picture("hero", 1204, high + 2 * edge, "hitpad", 10)
    p.add(f'<rect width="1204" height="{high + 2 * edge}" fill="{FIELD}"/>')
    # Two bars of three hits.
    hits = [0.5, 0.85, 1.2, 1.9, 2.25, 2.6]
    for i, (c, at) in enumerate(zip("hitpad", hits)):
        x = edge + i * (letter + GAP)
        again = [(at, at + 0.38)] + ([(9.0, 9.38)] if c in "hd" else [])
        p.tile(x, edge, letter, high, [(DISPLAY.path(c, x + letter / 2, edge + 176, 232, "middle"), False)],
               again, tail=20)
    left = edge + 6 * (letter + GAP) + 16
    w = (1204 - edge - left - GAP) // 2
    h = (high - GAP) // 2
    p.sound(left, edge, w, h, "Ba-dum-tss", "1.5 s", "F1", [(3.1, 4.6)])
    p.sound(left + w + GAP, edge, w, h, "Air horn", "1.8 s", "F2", [(4.8, 6.6)])
    p.sound(left, edge + h + GAP, w, h, "Sad trombone", "3.0 s", "F3", [(5.9, 8.9)], still=0.62)
    p.sound(left + w + GAP, edge + h + GAP, w, h, "Wrong", "0.8 s", "F4", [(7.2, 8.0)])
    p.save()


def platforms():
    with open(os.path.join(ROOT, "scripts/readme-linux.svg"), encoding="utf-8") as file:
        linux = file.read().split(' d="')[1].split('"')[0]
    # Three in a line without a space between them: the gaps are in the pictures.
    for name, title, second, key, icon, x in [
        ("macos", "macOS", "11 or later, Apple and Intel", ".dmg", APPLE, 0),
        ("windows", "Windows", "10 or later, 64-bit", ".exe", WINDOWS, 2),
        ("linux", "Linux", "PipeWire or PulseAudio", ".tar.gz", linux, 4),
    ]:
        p = Picture(name, 400, 116, f"hitpad for {title}", 1)
        w, h = 396, 116
        p.add(f'<rect x="{x}" width="{w}" height="{h}" fill="{DEEP}"/>',
              f'<path d="{icon}" fill="{INK}" transform="translate({x + 22} 24) scale(1.9)"/>',
              f'<path d="{DISPLAY.path(title, x + 86, 58, 46)}" fill="{INK}"/>',
              f'<path d="{TEXT.path(second, x + 86, 90, 19)}" fill="{MUTED}"/>')
        wide = round(TEXT.width(key, 18) + 24)
        p.add(f'<rect x="{x + w - wide}" width="{wide}" height="34" fill="{FIELD}"/>',
              f'<path d="{TEXT.path(key, x + w - wide / 2, 23, 18, "middle")}" fill="{INK}"/>')
        p.save()


def bars(x, heights, width=8, step=12):
    """A wave around the line 0."""
    return "".join(f'<rect x="{x + i * step}" y="{-h / 2:g}" width="{width}" height="{h}"/>' for i, h in enumerate(heights))


def cards():
    w, h = 400, 208
    scale = lambda frames: [(t, f"transform:scaleY({v})") for t, v in frames]

    p = Picture("loudness", w, h, "Five sounds of different loudness become equally loud", 7)
    p.add(f'<rect width="{w}" height="{h}" fill="{DEEP}"/>')
    level = 0.62
    for i, loud in enumerate([1.0, 0.3, 0.78, 0.16, 0.5]):
        at = 1.4 + i * 0.12
        c = p.moves(scale([(0, loud), (at, loud), (at + 0.3, level), (5.6 + i * 0.12, level),
                           (5.9 + i * 0.12, loud), (7, loud)]), f"transform:scaleY({level})", "cubic-bezier(.2,.8,.2,1)")
        shape = [[52, 118, 160, 96, 60], [80, 160, 110, 146, 70], [160, 120, 90, 60, 36],
                 [60, 110, 160, 130, 84], [100, 160, 70, 140, 50]][i]
        p.add(f'<g transform="translate(0 104)" fill="{INK}"><g class="{c}">{bars(34 + i * 70, shape)}</g></g>')
    for y in (104 - 80 * level, 104 + 80 * level):
        p.add(f'<path d="M20 {y:g}H380" stroke="{MUTED}" stroke-width="2" stroke-dasharray="4 6" opacity=".7"/>')
    p.save()

    p = Picture("ducking", w, h, "A sound gets quieter while a voice speaks", 7)
    p.add(f'<rect width="{w}" height="{h // 2 - 2}" fill="{DEEP}"/>',
          f'<rect y="{h // 2 + 2}" width="{w}" height="{h // 2 - 2}" fill="{LIFT}"/>')
    lanes = [("You", 51, [(0, .05), (1.8, .05), (2.0, 1), (4.6, 1), (4.8, .05), (7, .05)], 1),
             ("Air horn", 157, [(0, 1), (1.9, 1), (2.1, .25), (5.0, .25), (5.5, 1), (7, 1)], .25)]
    for name, y, frames, still in lanes:
        p.add(f'<path d="{TEXT.path(name, 20, y + 6, 20)}" fill="{INK if name == "You" else MUTED}"/>')
        c = p.moves(scale(frames), f"transform:scaleY({still})")
        lane = []
        for phase in range(3):
            beat = [0.55, 1, 0.7, 0.95, 0.5, 0.85, 0.6]
            wave = [(k * 0.25, beat[(k + phase * 2) % 7]) for k in range(28)] + [(7, beat[phase * 2])]
            d = p.moves(scale(wave), "transform:scaleY(.8)")
            tall = [[70, 0, 0, 48, 0, 0, 78, 0, 0, 56, 0, 0, 74, 0, 0, 40, 0, 0, 66, 0, 0],
                    [0, 40, 0, 0, 76, 0, 0, 60, 0, 0, 44, 0, 0, 78, 0, 0, 58, 0, 0, 72, 0],
                    [0, 0, 60, 0, 0, 72, 0, 0, 50, 0, 0, 64, 0, 0, 46, 0, 0, 76, 0, 0, 52]][phase]
            shape = "".join(f'<rect x="{126 + i * 12}" y="{-t / 2:g}" width="8" height="{t}"/>' for i, t in enumerate(tall) if t)
            lane.append(f'<g class="{d}">{shape}</g>')
        p.add(f'<g transform="translate(0 {y})" fill="{INK}"><g class="{c}">{"".join(lane)}</g></g>')
    p.save()

    p = Picture("volumes", w, h, "Your own volume goes down, the one for the others stays", 7)
    mine = [70, 60, 50, 40, 30, 20]
    for name, y, steps in [("Me", 0, mine), ("Others", h // 2 + 2, [100])]:
        high = h // 2 - 2
        p.add(f'<rect y="{y}" width="{w}" height="{high}" fill="{DEEP}"/>')
        full = steps[0] * 4
        frames = [(0, 1), (1.6, 1)] + [(1.6 + k * 0.12, v / steps[0]) for k, v in enumerate(steps)][1:]
        frames += [(5.4, steps[-1] / steps[0])] + [(5.4 + k * 0.12, v / steps[0]) for k, v in enumerate(steps[::-1])][1:] + [(7, 1)]
        c = p.moves([(t, f"transform:scaleX({v:.3f})") for t, v in frames], f"transform:scaleX({steps[-1] / steps[0]:.3f})")
        p.add(f'<g class="{c}"><rect y="{y}" width="{full}" height="{high}" fill="{FIELD}"/>'
              f'<rect y="{y + high - 6}" width="{full}" height="6" fill="{INK}"/></g>',
              f'<path d="{TEXT.path(name, 22, y + 60, 26)}" fill="{INK}"/>')
        for k, v in enumerate(steps):
            outline = f'<path d="{DISPLAY.path(str(v), w - 22, y + 68, 56, "end")}" fill="{INK}"/>'
            if len(steps) == 1:
                p.add(outline)
                continue
            down, up, last = 1.6 + k * 0.12, 5.4 + (len(steps) - 1 - k) * 0.12, len(steps) - 1
            on = [(0, k == 0), (down, True), (down + 0.12, k == last), (up, True), (up + 0.12, k == 0), (7, k == 0)]
            c = p.moves([(t, f"opacity:{int(v)}") for t, v in on], f"opacity:{int(k == last)}", "step-end")
            p.add(f'<g class="{c}">{outline}</g>')
    p.save()


hero()
platforms()
cards()
