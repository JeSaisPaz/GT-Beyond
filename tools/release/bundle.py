#!/usr/bin/env python3
"""Builds the launcher's download for this system: the AppImage on Linux, the NSIS installer on Windows.
--windows on Linux cross-builds the installer with MinGW-w64 and makensis.

  bundle.py --game-source DIR --zig ARCHIVE --ffmpeg DIR [--tauri CMD] [--windows]

--game-source: what make_game_source.py wrote for this system (the host, the game's C sources, fonts).
--zig: the Zig archive pinned in pins.env. --ffmpeg: the install folder of third_party/build_ffmpeg.sh.
The download lands in rust/target/release/bundle/.
"""
import argparse
import hashlib
import json
import os
import platform
import shlex
import shutil
import subprocess
import sys
import tarfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LAUNCHER = ROOT / "rust/launcher"
STAGE = LAUNCHER / "stage"


def run(*command, **kwargs):
    print("+", shlex.join(map(str, command)), flush=True)
    subprocess.run(command, check=True, **kwargs)


def main():
    pins = dict(line.split("=", 1) for line in (ROOT / "tools/release/pins.env").read_text().splitlines()
                if line and not line.startswith("#"))
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--game-source", required=True, type=Path)
    ap.add_argument("--zig", required=True, type=Path)
    ap.add_argument("--ffmpeg", required=True, type=Path)
    # shortcut: the npx default downloads the Tauri CLI from npm at release time with no SHA-256
    # check; upgrade by pinning its SHA-256 in pins.env (like ZIG_*_SHA256) and verifying it here,
    # passing the verified CLI through --tauri.
    default_tauri = f"npx --yes @tauri-apps/cli@{pins['TAURI_CLI_VERSION']}"
    ap.add_argument("--tauri", default=default_tauri)
    ap.add_argument("--windows", action="store_true", help="cross-build the Windows installer")
    args = ap.parse_args()
    if args.tauri == default_tauri:
        print("bundle.py: warning: --tauri not given: the Tauri CLI is downloaded from npm without "
              "SHA-256 verification (known issue, see the comment at --tauri)", file=sys.stderr)

    on_windows = platform.system() == "Windows"
    cross = args.windows and not on_windows
    windows = args.windows or on_windows
    exe = ".exe" if windows else ""
    triple = ("x86_64-pc-windows-gnu" if cross else "x86_64-pc-windows-msvc") if windows else "x86_64-unknown-linux-gnu"
    to_target = ["--target", triple] if cross else []
    pinned = pins["ZIG_WINDOWS_SHA256" if windows else "ZIG_LINUX_SHA256"]
    # Python 3.10 of Ubuntu 22.04 has no hashlib.file_digest.
    if hashlib.sha256(args.zig.read_bytes()).hexdigest() != pinned:
        sys.exit(f"{args.zig} is not the Zig pinned in tools/release/pins.env")
    if not (args.game_source / "source.json").is_file():
        sys.exit(f"{args.game_source} has no source.json (tools/release/make_game_source.py)")

    shutil.rmtree(STAGE, ignore_errors=True)
    STAGE.mkdir(parents=True)
    unpacked = STAGE / "unpacked"
    if args.zig.suffix == ".zip":
        with zipfile.ZipFile(args.zig) as archive:
            archive.extractall(unpacked)
    else:
        with tarfile.open(args.zig) as archive:
            archive.extractall(unpacked, filter="data")
    (top,) = unpacked.iterdir()
    top.rename(STAGE / "zig")
    unpacked.rmdir()
    shutil.copytree(args.game_source, STAGE / "game-source")

    run("cargo", "build", "--locked", "--release", "--manifest-path", ROOT / "rust/Cargo.toml", "-p", "gt-build",
        *to_target)
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "rust/target"))
    if cross:
        target /= triple
    shutil.copy2(target / f"release/gt-build{exe}", STAGE / f"gt-build-{triple}{exe}")
    shutil.copy2(args.ffmpeg / f"bin/gt-at3wav{exe}", STAGE / f"gt-at3wav-{triple}{exe}")

    licences = [STAGE / "zig/LICENSE", *sorted((STAGE / "game-source/data/game/fonts").glob("OFL*"))]
    licences += sorted(args.ffmpeg.resolve().parent.glob("ffmpeg-*/COPYING.LGPLv2.1"))
    if windows:
        licences.append(ROOT / "tools/release/zlib/LICENSE")  # in the game host
        licences += sorted((ROOT / "tools/release/webview2").iterdir())
    # Always: an existing node_modules is not necessarily what package-lock.json pins.
    run(shutil.which("npm"), "ci", "--prefix", LAUNCHER / "ui")
    run(sys.executable, ROOT / "tools/release/notices.py", STAGE / "THIRD_PARTY_NOTICES.txt", *licences)

    # Keys are relative to rust/launcher, values are places in the download's resource folder.
    resources = {
        "stage/zig/": "zig/",
        "stage/game-source/": "game-source/",
        "stage/THIRD_PARTY_NOTICES.txt": "THIRD_PARTY_NOTICES.txt",
        "../../LICENSE": "LICENSE",
    }
    env = dict(os.environ)
    if windows:
        shutil.copytree(args.ffmpeg / "bin", STAGE / "libs", ignore=shutil.ignore_patterns("*.exe", "*.lib"))
        if cross:
            # The MinGW build loads WebView2 through a DLL, which its crate carries; MSVC links it in.
            import tomllib  # Python 3.11; the Ubuntu 22.04 release builds only for Linux, with 3.10

            lock = tomllib.loads((ROOT / "rust/Cargo.lock").read_text())
            (version,) = [p["version"] for p in lock["package"] if p["name"] == "webview2-com-sys"]
            registry = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry/src"
            loader = next(registry.glob(f"*/webview2-com-sys-{version}/x64/WebView2Loader.dll"))
            shutil.copy2(loader, STAGE / "libs")
        resources["stage/libs/"] = "./"  # FFmpeg's DLLs, beside the executables, and WebView2's
    else:
        # The AppImage tool copies the libraries each bundled program needs, and gives every library
        # an $ORIGIN search path: right for the host's too, which run beside it from the data folder.
        env["LD_LIBRARY_PATH"] = os.pathsep.join(filter(None, [str(args.ffmpeg.resolve() / "lib"),
                                                               env.get("LD_LIBRARY_PATH")]))
        env["NO_STRIP"] = "1"
        # The AppImage tools are AppImages themselves: unpack them instead of needing FUSE.
        env["APPIMAGE_EXTRACT_AND_RUN"] = "1"
    bundle = {"active": True, "externalBin": ["stage/gt-build", "stage/gt-at3wav"], "resources": resources}
    (STAGE / "tauri.release.json").write_text(json.dumps({"bundle": bundle}))

    # Tauri looks for it before build.rs fills it.
    (LAUNCHER / "ui/dist").mkdir(exist_ok=True)
    command = shlex.split(args.tauri)
    command[0] = shutil.which(command[0]) or command[0]
    run(*command, "build", "--bundles", "nsis" if windows else "appimage", *to_target, "--config", "stage/tauri.release.json",
        cwd=LAUNCHER, env=env)


if __name__ == "__main__":
    main()
