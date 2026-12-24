#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Writes the licenses of everything that goes into a build: licenses.py OUT.txt [TARGET]

First come NOTICE and LICENSE of the program itself, then what is bundled outside crates,
then every crate.
"""
import json
import os
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# Bundled, but not a crate, so cargo does not know about it.
BUNDLED = {
    "Sofia Sans, Sofia Sans Extra Condensed (OFL-1.1)": "crates/app/ui/fonts/OFL.txt",
    "Apple's sample of an audio driver, which the macOS driver follows (MIT)": "crates/driver/THIRD-PARTY.md",
}


def read(path):
    with open(path, encoding="utf-8", errors="replace") as f:
        return f.read().strip()


out, target = sys.argv[1], sys.argv[2:3]
args = ["cargo", "metadata", "--format-version=1", "--locked"]
meta = json.loads(subprocess.check_output(args + (["--filter-platform", target[0]] if target else [])))
own, nodes = set(meta["workspace_members"]), {n["id"]: n for n in meta["resolve"]["nodes"]}

# Only what ends up in the program: dependencies of the build and of the tests do not count.
seen, queue = set(), [p["id"] for p in meta["packages"] if p["name"] == "hitpad" and p["id"] in own]
while queue:
    node = queue.pop()
    if node in seen:
        continue
    seen.add(node)
    for dep in nodes[node]["deps"]:
        if any(kind["kind"] is None for kind in dep["dep_kinds"]):
            queue.append(dep["pkg"])

texts = {}
for package in meta["packages"]:
    if package["id"] in seen - own:
        folder = os.path.dirname(package["manifest_path"])
        found = sorted(f for f in os.listdir(folder) if f.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE")))
        paths = []
        for name in (os.path.join(folder, f) for f in found):
            paths += [os.path.join(name, f) for f in sorted(os.listdir(name))] if os.path.isdir(name) else [name]
        text = "\n\n".join(read(p) for p in paths)
        key = text or f"License: {package['license']}"
        texts.setdefault(key, []).append(f"{package['name']} {package['version']} ({package['license']})")

with open(out, "w", encoding="utf-8") as f:
    f.write(read(os.path.join(ROOT, "NOTICE")) + "\n\n" + read(os.path.join(ROOT, "LICENSE")) + "\n")
    f.write("\n" + "=" * 78 + "\nThe program is built from the works below. Thanks to their authors.\n")
    f.write("The source of each crate is at https://crates.io/crates/<name>.\n")
    parts = [([title], read(os.path.join(ROOT, path))) for title, path in BUNDLED.items()]
    parts += [(sorted(names), text) for text, names in sorted(texts.items(), key=lambda x: x[1][0])]
    for names, text in parts:
        f.write("\n" + "=" * 78 + "\n" + "\n".join(names) + "\n" + "-" * 78 + "\n" + text + "\n")
print(f"{out}: {sum(map(len, texts.values()))} crates")
