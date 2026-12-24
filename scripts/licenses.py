#!/usr/bin/env python3
"""Собирает лицензии всех крейтов, вошедших в сборку: licenses.py куда.txt [цель]"""
import json
import os
import subprocess
import sys

out, target = sys.argv[1], sys.argv[2:3]
args = ["cargo", "metadata", "--format-version=1", "--locked"]
meta = json.loads(subprocess.check_output(args + (["--filter-platform", target[0]] if target else [])))
own, nodes = set(meta["workspace_members"]), {n["id"]: n for n in meta["resolve"]["nodes"]}

# Только то, что попадает в программу: зависимости сборки и тестов не считаются.
seen, queue = set(), [p["id"] for p in meta["packages"] if p["name"] == "kvak" and p["id"] in own]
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
        text = "\n\n".join(open(p, encoding="utf-8", errors="replace").read().strip() for p in paths)
        key = text or f"Лицензия: {package['license']}"
        texts.setdefault(key, []).append(f"{package['name']} {package['version']} ({package['license']})")

with open(out, "w", encoding="utf-8") as f:
    f.write("kvak использует чужой открытый код. Спасибо его авторам.\n")
    for text, names in sorted(texts.items(), key=lambda x: x[1][0]):
        f.write("\n" + "=" * 78 + "\n" + "\n".join(sorted(names)) + "\n" + "-" * 78 + "\n" + text + "\n")
print(f"{out}: {sum(map(len, texts.values()))} крейтов")
