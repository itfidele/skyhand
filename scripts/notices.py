#!/usr/bin/env python3
"""Collect the license files bundled with Skyhand's locked dependencies.

Usage: scripts/notices.py TARGET > target/release/THIRD_PARTY_NOTICES.txt
"""
import collections
import json
import pathlib
import re
import subprocess
import sys

if len(sys.argv) != 2:
    sys.exit("Usage: scripts/notices.py TARGET")
target = sys.argv[1]
metadata = json.loads(subprocess.check_output([
    "cargo", "metadata", "--locked", "--format-version=1", "--filter-platform", target,
]))
# cargo metadata unifies test and application features. Use cargo tree to
# exclude dependencies enabled solely by test features such as GPUI test-support.
tree = subprocess.check_output([
    "cargo", "tree", "--locked", "--workspace", "--target", target,
    "--prefix", "none", "--edges", "normal", "--format", "{p}",
], encoding="utf-8")
used = set(re.findall(r"^(\S+) v(\S+)", tree, re.M))
if not used:
    sys.exit("Cargo returned no dependencies")

NAMES = re.compile(r"^(licen[cs]e|copying|notice|copyright|unlicense)", re.I)
texts = collections.defaultdict(list)
missing = []
for package in sorted(metadata["packages"], key=lambda p: (p["name"], p["version"])):
    key = package["name"], package["version"]
    if key not in used:
        continue
    used.remove(key)
    if package["source"] is None:
        continue
    title = f'{package["name"]} {package["version"]}'
    license = package["license"] or package["license_file"]
    if not license:
        sys.exit(f"{title} declares no license")
    root = pathlib.Path(package["manifest_path"]).parent
    # Include nested license directories and the native libraries in sys crates.
    found = {f for f in [*root.glob("*"), *root.glob("*/*")]
             if NAMES.match(f.name) and f.is_file()}
    for folder in ("LICENSES", "licenses"):
        found.update(f for f in root.glob(f"{folder}/*") if f.is_file())
    if package["license_file"]:
        declared = (root / package["license_file"]).resolve()
        if not declared.is_relative_to(root.resolve()):
            sys.exit(f"{title} refers to a license outside the package")
        found.add(declared)
    for file in sorted(found):
        if file.is_symlink() or not file.resolve().is_relative_to(root.resolve()):
            sys.exit(f"Unexpected license path in {title}")
        text = file.read_text("utf-8", "replace").strip()
        if not text or "\0" in text:
            sys.exit(f"Invalid license text for {title} in {file.name}")
        texts[text].append(title)
    if not found:
        link = package["repository"] or "https://crates.io/crates/" + package["name"]
        authors = ", ".join(package["authors"])
        missing.append(f'{title} — {license} — {link}' + (f" — {authors}" if authors else ""))
if used:
    sys.exit(f"Missing package metadata for {sorted(used)}")

sys.stdout.reconfigure(encoding="utf-8", newline="\n")
print("Skyhand includes the following third-party software.\n")
print("SQLite is in the public domain. https://sqlite.org/copyright.html\n")
if missing:
    print("The following packages provide license metadata without a bundled license text.\n")
    print("\n".join(missing))
for text, titles in sorted(texts.items(), key=lambda item: item[1][0]):
    print(f'\n{"=" * 78}\n{", ".join(dict.fromkeys(titles))}\n{"=" * 78}\n\n{text}')
