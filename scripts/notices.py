#!/usr/bin/env python3
"""Collect the license texts that must accompany the binaries.

Usage: scripts/notices.py TARGET > target/release/THIRD_PARTY_NOTICES.txt
"""
import collections
import json
import pathlib
import re
import subprocess
import sys

metadata = json.loads(subprocess.run(
    ["cargo", "metadata", "--locked", "--format-version=1", "--filter-platform", sys.argv[1]],
    stdout=subprocess.PIPE, check=True).stdout)
packages = {p["id"]: p for p in metadata["packages"]}
nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}

# Follow normal dependencies only. Build and test tools are not distributed.
queue = list(metadata["workspace_members"])
used = set(queue)
while queue:
    for dep in nodes[queue.pop()]["deps"]:
        if dep["pkg"] not in used and any(kind["kind"] is None for kind in dep["dep_kinds"]):
            used.add(dep["pkg"])
            queue.append(dep["pkg"])

NAMES = re.compile(r"^(licen[cs]e|copying|notice|copyright|unlicense)", re.I)
texts = collections.defaultdict(list)
missing = []
for package in sorted((packages[i] for i in used), key=lambda p: (p["name"], p["version"])):
    if package["source"] is None:
        continue
    title = f'{package["name"]} {package["version"]}'
    license = package["license"] or package["license_file"]
    if not license:
        sys.exit(f"{title} declares no license")
    root = pathlib.Path(package["manifest_path"]).parent
    # One level down covers bundled C and C++ sources, such as whisper.cpp.
    found = [f for f in [*root.glob("*"), *root.glob("*/*")] if NAMES.match(f.name) and f.is_file()]
    for file in sorted(found):
        texts[file.read_text("utf-8", "replace").strip()].append(title)
    if not found:
        missing.append(f'{title} — {license} — {package["repository"] or "https://crates.io/crates/" + package["name"]}')

sys.stdout.reconfigure(encoding="utf-8", newline="\n")
print("Skyhand includes the following third-party software.\n")
print("SQLite is in the public domain. https://sqlite.org/copyright.html\n")
print("These packages do not include a license file. Their declared license applies:\n")
print("\n".join(missing))
for text, titles in sorted(texts.items(), key=lambda item: item[1][0]):
    print(f'\n{"=" * 78}\n{", ".join(dict.fromkeys(titles))}\n{"=" * 78}\n\n{text}')
