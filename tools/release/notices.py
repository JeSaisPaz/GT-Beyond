#!/usr/bin/env python3
"""Writes the third-party notices that travel with a launcher download: THIRD_PARTY.md, the
licence files of every crate linked into the launcher, of SDL and the launcher's fonts, and the
files named after OUT (Zig, the game's fonts, FFmpeg). TypeScript's own two are added: the lessons run it.
The download also carries gt-build, and the game's host links one crate, hdart, each with what it needs.

    notices.py OUT [LICENCE_FILE...]
"""
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
NAMES = ("LICENSE*", "LICENCE*", "COPYING*", "NOTICE*", "COPYRIGHT*", "UNLICENSE*", "*-LICENSE*", "OFL*")


def licence_files(folder):
    return sorted({f for pattern in NAMES for f in folder.glob(pattern) if f.is_file()})


def linked_crates():
    """The packages the download's programs link: their normal dependencies, transitively."""
    out = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--manifest-path", str(ROOT / "rust/Cargo.toml")],
        check=True,
        capture_output=True,
    ).stdout
    data = json.loads(out)
    packages = {p["id"]: p for p in data["packages"]}
    nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
    todo = [i for i, p in packages.items() if p["name"] in ("launcher", "gt-build", "hdart")]
    seen = set()
    while todo:
        current = todo.pop()
        if current in seen:
            continue
        seen.add(current)
        todo += [d["pkg"] for d in nodes[current]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    # SDL's own sources are built in by a build dependency, which the walk above does not take.
    seen |= {i for i, p in packages.items() if p["name"] == "sdl3-src"}
    return sorted((packages[i] for i in seen if packages[i]["source"]), key=lambda p: (p["name"], p["version"]))


def main():
    parts = [(ROOT / "THIRD_PARTY.md").read_text(encoding="utf-8")]

    def add(title, files):
        for f in files:
            parts.append(f"{'=' * 70}\n{title}: {f.name}\n\n{f.read_text(encoding='utf-8', errors='replace')}")

    for crate in linked_crates():
        folder = Path(crate["manifest_path"]).parent
        files = licence_files(folder) + (licence_files(folder / "SDL") if crate["name"] == "sdl3-src" else [])
        add(f"{crate['name']} {crate['version']} ({crate['license']})", files)
        if not files:
            parts.append(f"{crate['name']} {crate['version']}: {crate['license']} (the crate carries no licence file)")
    add("resvg", licence_files(ROOT / "third_party/resvg"))
    add("fonts", licence_files(ROOT / "rust/launcher/ui/fonts"))
    typescript = ROOT / "rust/launcher/ui/node_modules/typescript"
    add("TypeScript", [typescript / "LICENSE.txt", typescript / "ThirdPartyNoticeText.txt"])
    for f in map(Path, sys.argv[2:]):
        add(f.parent.name, [f])
    Path(sys.argv[1]).write_text("\n\n".join(parts), encoding="utf-8")


if __name__ == "__main__":
    main()
