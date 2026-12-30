#!/usr/bin/env python3
"""Writes the third-party notices that travel with a launcher download: THIRD_PARTY.md, the
licence files of every crate linked into the launcher and gt-build, of SDL and the launcher's fonts,
those of the game's host (GAME_NOTICES, the game source's notices.json from make_game_source.py), and
the files named after it (Zig, the game's fonts, FFmpeg). TypeScript's own two are added: the lessons run it.

    notices.py OUT GAME_NOTICES [LICENCE_FILE...]
"""
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
NAMES = ("LICENSE*", "LICENCE*", "COPYING*", "NOTICE*", "COPYRIGHT*", "UNLICENSE*", "*-LICENSE*", "OFL*")


def licence_files(folder):
    return sorted({f for pattern in NAMES for f in folder.glob(pattern) if f.is_file()})


def crate_notices(root, programs):
    """One text for each licence file of what `programs`, crates of the workspace in `root`, link: their normal
    dependencies, transitively."""
    out = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--manifest-path", str(root / "rust/Cargo.toml")],
        check=True,
        capture_output=True,
    ).stdout
    data = json.loads(out)
    packages = {p["id"]: p for p in data["packages"]}
    nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
    here = {packages[i]["name"]: i for i in data["workspace_members"]}
    if missing := set(programs) - set(here):
        sys.exit(f"{root / 'rust'} has no {', '.join(sorted(missing))}: its licences would be missing")
    todo = [here[name] for name in programs]
    seen = set()
    while todo:
        current = todo.pop()
        if current in seen:
            continue
        seen.add(current)
        todo += [d["pkg"] for d in nodes[current]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    # SDL's own sources are built in by a build dependency, which the walk above does not take.
    if "launcher" in programs:
        seen |= {i for i, p in packages.items() if p["name"] == "sdl3-src"}
    texts = []
    for crate in sorted((packages[i] for i in seen if packages[i]["source"]), key=lambda p: (p["name"], p["version"])):
        folder = Path(crate["manifest_path"]).parent
        files = licence_files(folder) + (licence_files(folder / "SDL") if crate["name"] == "sdl3-src" else [])
        texts += titled(f"{crate['name']} {crate['version']} ({crate['license']})", files)
        if not files:
            texts.append(f"{crate['name']} {crate['version']}: {crate['license']} (the crate carries no licence file)")
    return texts


def titled(title, files):
    return [f"{'=' * 70}\n{title}: {f.name}\n\n{f.read_text(encoding='utf-8', errors='replace')}" for f in files]


def game_notices(root):
    """What the game's host links, for the game source: the launcher's public repository does not have hdart."""
    return crate_notices(root, ["hdart"]) + titled("resvg", licence_files(root / "third_party/resvg"))


def main():
    out, game, *others = map(Path, sys.argv[1:])
    parts = [(ROOT / "THIRD_PARTY.md").read_text(encoding="utf-8")]
    parts += crate_notices(ROOT, ["launcher", "gt-build"]) + json.loads(game.read_text(encoding="utf-8"))
    parts += titled("xatlas", licence_files(ROOT / "third_party/xatlas"))
    # Their crates carry no licence file.
    parts += titled("wasmi", licence_files(ROOT / "third_party/wasmi"))
    parts += titled("fonts", licence_files(ROOT / "rust/launcher/ui/fonts") + licence_files(ROOT / "rust/carpaint/assets"))
    typescript = ROOT / "rust/launcher/ui/node_modules/typescript"
    parts += titled("TypeScript", [typescript / "LICENSE.txt", typescript / "ThirdPartyNoticeText.txt"])
    for f in others:
        parts += titled(f.parent.name, [f])
    # The launcher and the game link some of the same crates.
    out.write_text("\n\n".join(dict.fromkeys(parts)), encoding="utf-8")


if __name__ == "__main__":
    main()
