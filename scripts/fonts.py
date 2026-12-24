#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Cuts the interface fonts out of the variable Sofia Sans.

    scripts/fonts.py DIR    DIR holds SofiaSans.ttf and SofiaSansExtraCondensed.ttf

Needs fontTools. The result is in git, so this runs only when the set of letters changes.

Sofia Sans draws Bulgarian Cyrillic unless the text is marked as Russian, and Slint has no way
to mark it. So the Russian forms go into the character map; Ukrainian and Belarusian use them too.
"""

import sys
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

OUT = Path(__file__).resolve().parent.parent / "crates/app/ui/fonts"
CUTS = [("SofiaSans", 400), ("SofiaSans", 500), ("SofiaSans", 700), ("SofiaSansExtraCondensed", 700)]
# Latin with its extensions, Cyrillic, punctuation, currency, arrows and math that names of sounds use.
LETTERS = [(0x20, 0x24F), (0x2B0, 0x2FF), (0x300, 0x36F), (0x400, 0x4FF), (0x1E00, 0x1EFF), (0x2000, 0x22FF)]


def russian(font):
    """The replacements that the font keeps under locl for Russian."""
    gsub = font["GSUB"].table
    for script in gsub.ScriptList.ScriptRecord:
        for lang in script.Script.LangSysRecord:
            if lang.LangSysTag.strip() != "RUS":
                continue
            for index in lang.LangSys.FeatureIndex:
                feature = gsub.FeatureList.FeatureRecord[index]
                if feature.FeatureTag == "locl":
                    for lookup in feature.Feature.LookupListIndex:
                        for table in gsub.LookupList.Lookup[lookup].SubTable:
                            yield from getattr(table, "ExtSubTable", table).mapping.items()


def cut(source, weight, out):
    font = TTFont(source)
    forms = dict(russian(font))
    if not forms:
        sys.exit(f"{source}: no Russian forms")
    for table in font["cmap"].tables:
        table.cmap = {code: forms.get(name, name) for code, name in table.cmap.items()}
    font = instancer.instantiateVariableFont(font, {"wght": weight}, updateFontNames=False)
    font["OS/2"].usWeightClass = weight
    family = font["name"].getDebugName(16) or font["name"].getDebugName(1)
    style = {400: "Regular", 500: "Medium", 700: "Bold"}[weight]
    for record, text in {1: family, 2: "Regular", 4: f"{family} {style}", 16: family, 17: style}.items():
        font["name"].setName(text, record, 3, 1, 0x409)

    options = subset.Options()
    options.layout_features = ["kern", "mark", "mkmk", "ccmp", "liga", "locl"]
    options.name_IDs = [0, 1, 2, 3, 4, 6, 13, 14, 16, 17]
    options.hinting = False
    cutter = subset.Subsetter(options)
    cutter.populate(unicodes=[code for first, last in LETTERS for code in range(first, last + 1)])
    cutter.subset(font)
    font.save(out)
    print(f"{out.name}: {out.stat().st_size // 1024} KB, {len(font.getBestCmap())} characters")


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    OUT.mkdir(parents=True, exist_ok=True)
    for name, weight in CUTS:
        cut(Path(sys.argv[1]) / f"{name}.ttf", weight, OUT / f"{name}-{weight}.ttf")


main()
