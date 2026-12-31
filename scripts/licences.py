#!/usr/bin/env python3
"""Prints the licence texts of the libraries in the app, which have to come with
the program."""

import json
import platform
import subprocess
from pathlib import Path

PREFIXES = ("licen", "copying", "notice", "copyright", "unlicense")


def cargo(*args):
    return subprocess.run(["cargo", *args], check=True, capture_output=True, text=True).stdout


target = f"{platform.machine()}-unknown-linux-gnu"
# Only what is linked in, not build tools or tests.
used = set(
    cargo("tree", "--locked", "-p", "app", "-e", "normal", "--target", target,
          "--prefix", "none", "--format", "{p}")
    .replace(" (*)", "").replace(" (proc-macro)", "").splitlines()
)
packages = json.loads(cargo("metadata", "--locked", "--format-version", "1",
                            "--filter-platform", target))["packages"]

texts = {}
for package in sorted(packages, key=lambda package: package["name"]):
    label = f"{package['name']} v{package['version']}"
    if package["source"] is None or label not in used:
        continue
    folder = Path(package["manifest_path"]).parent
    # Some bring along a C library with a licence of its own.
    files = [
        file
        for file in [*folder.glob("*"), *folder.glob("*/*")]
        if file.is_file() and file.name.lower().startswith(PREFIXES) and file.suffix != ".rs"
    ]
    link = package["repository"] or f"https://crates.io/crates/{package['name']}"
    label = f"{label} ({package['license'] or 'see text'}) {link}"
    if not files:
        texts.setdefault("No licence file included; see the link.", []).append(label)
    for file in sorted(files):
        text = file.read_text(errors="replace").strip()
        labels = texts.setdefault(text, [])
        if label not in labels:
            labels.append(label)

for text, labels in texts.items():
    print("=" * 79, *labels, "-" * 79, text, "", sep="\n")
