#!/usr/bin/env python3
"""Collects the game source gt-build compiles: the units of tools/native/build_game.py (x64/windows), their
headers, the generated link inputs and the host, described by source.json; notices.json has the licences of what the
host links. data/ holds what the host reads besides
the disc (fonts, GE reciprocal tables, and in run/ the mod schemas); gt-build copies it into the build folder.

  make_game_source.py --checkout DIR --gen DIR/link/gen --host gt_native [...] --recip recip_tables.txt
      --vol DIR --out DIR

The PC Options page needs `npm ci --prefix tools/adhoc` once. --gen is a gen folder build_game.py has linked once (it
completes the alias file). --host: the host executable
for this system first, then the files that go beside it (hdart.zip from its build folder among them).
"""
import argparse
import hashlib
import importlib.util
import json
import platform
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from notices import game_notices

GROUP = 32  # build_game.py --group


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--checkout", required=True, type=Path)
    ap.add_argument("--gen", required=True, type=Path)
    ap.add_argument("--host", required=True, type=Path, nargs="+")
    ap.add_argument("--recip", required=True, type=Path, help="work/hw/ge/recip_tables.txt (measured on a PSP)")
    ap.add_argument("--vol", required=True, type=Path,
                    help="an extracted GT.VOL of the disc: the PC Options page is made from it (needs node)")
    ap.add_argument("--out", required=True, type=Path)
    ap.add_argument("--system", default=platform.system().lower(), choices=("linux", "windows"),
                    help="the system --host is for (default: this one)")
    args = ap.parse_args()
    root, out = args.checkout.resolve(), args.out.resolve()
    # All of it is packed: nothing of an earlier run, or of one that failed, may be in it.
    if out.exists() and any(out.iterdir()):
        sys.exit(f"{out} is not empty")
    spec = importlib.util.spec_from_file_location("build_game", root / "tools/native/build_game.py")
    game = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(game)

    plain = [*game.CFLAGS, "-Irewrite/include"]
    for d in game.LIBC:
        plain += ["-isystem", "{zig_lib}/" + d]
    native = [*plain, "-Iruntime/native"]
    flags = {"plain": plain, "native": native, "glue": [*native, "-std=gnu11", "-ffreestanding", "-fno-builtin"]}
    # The link line of build_game.py.
    link = ["-static", "-no-pie", f"--image-base={game.IMAGE_BASE:#x}", "-e", "gt_game_image",
            "--allow-multiple-definition", "--wrap=fn_str_existpatch_002230ac",
            "-z", "max-page-size=0x10000", "-z", "separate-loadable-segments",
            "--strip-debug", "--error-limit=0", "gen/gt_native_aliases.ld", "@{rsp}", "-o", "{out}"]

    files = {}  # path in the source folder -> file it comes from
    for name in ("gt_native_fn_table.S", "gt_native_traps.c", "gt_native_shims.c", "gt_native_imports.h",
                 "gt_native_aliases.ld"):
        files[f"gen/{name}"] = args.gen / name
    units = [(["gen/gt_native_fn_table.S"], "plain"), (["gen/gt_native_traps.c"], "plain"),
             (["gen/gt_native_shims.c"], "native"), (["runtime/native/game_image_glue.c"], "glue")]
    for name in ("game_image_glue.c", "race_hooks.c", "record_hooks.c"):  # the first includes the other two
        files[f"runtime/native/{name}"] = root / "runtime/native" / name
    # The import stubs' files are replaced by the generated shims.
    stubs = {int(i["stub_va"], 16) for i in json.loads((root / "tools/native/imports.json").read_text())["imports"]}
    folders = {}
    for line in (root / "config/link_manifest.tsv").read_text().splitlines():
        if line and not line.startswith("#"):
            addr, src = line.split("\t")[:2]
            if int(addr, 16) not in stubs:
                folders.setdefault(src.rpartition("/")[0], {})[src] = None
                files[src] = root / src
    # build_game.py's grouping: the files of a folder, GROUP at a time, are one unit.
    for members in folders.values():
        members = sorted(members)
        units += [(members[i:i + GROUP], "plain") for i in range(0, len(members), GROUP)]
    # Every header: rewrite/include reaches into runtime/.
    for folder, pattern in (("rewrite", "**/*.h"), ("rewrite", "**/*.inc"), ("runtime", "**/*.h"), ("runtime", "**/*.inc")):
        for f in (root / folder).glob(pattern):
            files[f.relative_to(root).as_posix()] = f
    # fonts/ beside the program, where the host looks first.
    for f in (root / "runtime/fonts").iterdir():
        files[f"data/game/fonts/{f.name}"] = f
    # run/: what the host reads in the folder it runs in; the launcher puts it there.
    for f in [*(root / "schemas/patches").glob("*.json"), root / "runtime/mod/tables/table_schemas.json"]:
        files[f"data/run/{f.relative_to(root).as_posix()}"] = f
    files["data/recip_tables.txt"] = args.recip
    # builtin/: our differences to the disc's menus (PC Options), which gt-build applies (tools/pcoptions/delta.mjs).
    tmp = Path(tempfile.mkdtemp())
    subprocess.run(["node", root / "tools/pcoptions/build.mjs", "--vol", args.vol, "--out", tmp / "full",
                    "--delta", tmp / "delta"], check=True)
    for f in (tmp / "delta").rglob("*.gtpd"):
        files[f"builtin/{f.relative_to(tmp / 'delta').as_posix()}"] = f
    system = args.system
    host = []
    for f in args.host:
        host.append(f"host/{system}/{f.name}")
        files[host[-1]] = f

    digest = hashlib.sha256(json.dumps([units, flags, link]).encode())
    for path, src in sorted(files.items()):
        data = src.read_bytes()
        digest.update(f"{path}\0{len(data)}\0".encode())
        digest.update(data)
        target = out / path
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, target)
    shutil.rmtree(tmp)
    # For bundle.py. Not in the version: other words are no reason to build the game again.
    (out / "notices.json").write_text(json.dumps(game_notices(root)))
    (out / "source.json").write_text(json.dumps({"version": digest.hexdigest()[:16], "units": units, "flags": flags,
                                                  "link": link, "host": {system: host}}))
    print(f"{sum(len(u) for u, _ in units)} files in {len(units)} units, {len(files)} files copied, version {digest.hexdigest()[:16]}")


if __name__ == "__main__":
    main()
