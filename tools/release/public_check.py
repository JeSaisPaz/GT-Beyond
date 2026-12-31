#!/usr/bin/env python3
"""Fails when a repository holds something that must not be published: game data, raw Ghidra
output, game screenshots, tokens, private keys or a public IP address.

    public_check.py [--history] [--repo DIR]
    public_check.py --download DIR

Without --history it checks the tracked files (the index); with it, every file of every commit
of every ref. --download checks every file of an unpacked download instead (an AppImage's
squashfs-root, an installed Windows folder), and that none of our own programs names a folder of
the building PC. Findings are read from content; names are a second net. Exit code 1 on findings.
"""
import argparse
import collections
import fnmatch
import hashlib
import io
import ipaddress
import json
import re
import struct
import subprocess
import sys
import threading
import zipfile
import zlib
from pathlib import Path

try:
    from PIL import Image as _PILImage
except Exception:  # tests and minimal systems use the small built-in decoder
    _PILImage = None

# SHA-256 of the files of the owner's own disc (hashes only; also used by the mod server).
KNOWN_HASHES = Path(__file__).resolve().parents[2] / "scan" / "known_hashes.json"

# What is ours although a rule would catch it: rule -> path patterns ('*' also crosses '/').
# A file whose hash is on the disc list is never allowed.
ALLOW = {
    # Scripts compiled by our own GTTS compiler from our own sources.
    "compiled-script": (
        "mods/samples/*",
        "mods/fixtures/*",
        "runtime/adhoc/tests/fixtures/*",
        "runtime/mod/tests/fixtures/*",
        "tests/gtts/bench/fixtures/*",
        "rust/gtts-vm/tests/fixtures/breakpoints/main.adc",
    ),
    # A made-up word of a test.
    "secret": ("runtime/mod/tests/control_link_tests.cpp",),
    # Our fonts in the PSP's format, made by tools/fonts/make_pgf.py.
    "game-data": ("runtime/fonts/*.pgf",),
    "game-name": ("runtime/fonts/*.pgf",),
    # Bytes of a font, or of a made-up picture in a test oracle, read as an address.
    "ip-address": ("tools/fonts/src/*.ttf", "rust/hdtracks/tests/join.rs", "tools/hdtracks/tests/test_join.py"),
    # Our own icons and UI pictures. A picture of the PSP screen's size is flagged even here.
    "image": (
        "rust/launcher/icons/*", "rust/launcher/ui/*", "mods/samples/*/icon.png", "mods/samples/*/logo.png", "mods/samples/*/pictures/*.png",
        "runtime/mod/gtts/pictures/*.png", "runtime/mod/parts/*/pictures/*.png", "tools/gtts/live/tests/*/pictures/*.png",
        "tools/gtts/live/tests/testconn.reload/versions/badge.png", "tools/gtts/live/manual/colours/cars/s2000_sunset.0.png",
        "tools/gtts/live/manual/replace/pictures/replace/*.png",
    ),
    # A hand-made mod that overrides a file of the volume.
    "disc-path": ("rust/gtcore/tests/fixtures/*",),
}

# A download carries programs: ours, the compiler and the libraries it needs. Paths as in an
# AppImage's squashfs-root and an installed Windows folder. A file of the disc by its hash is
# never allowed.
_THIRD_PARTY = ("usr/lib/*.so", "usr/lib/*.so.*", "*zig/lib/*", "*.dll")
_PROGRAMS = (
    "AppRun", "AppRun.wrapped", "usr/bin/*", "usr/lib/x86_64-linux-gnu/webkit2gtk-4.1/*", "*zig/zig",
    "*zig/zig.exe", "*game-source/host/*", "gt-*.exe", "gtlauncher.exe", "uninstall.exe",
)
# Our fonts, made by tools/fonts/make_pgf.py.
_FONTS = ("*game-source/data/game/fonts/*.pgf",)
DOWNLOAD_ALLOW = {
    "binary": _PROGRAMS + _THIRD_PARTY,
    "game-data": _FONTS,
    "game-name": _FONTS,
    "image": ("GT Beyond.png", "gt-beyond.png", "usr/share/icons/*", "$PLUGINSDIR/*.bmp"),  # the last: NSIS's own
    # Object identifiers and key-file headers read as addresses and keys in other people's code.
    "ip-address": _THIRD_PARTY,
    "secret": _THIRD_PARTY,
}

# Our own archive, the game's drawings packed by the host's build: its files are checked in its place,
# and nothing in it is allowed to be what a rule catches.
DOWNLOAD_ARCHIVES = ("*game-source/host/*/hdart.zip",)

# What we build ourselves. It must not name a folder of the building PC; the compiler and the system's
# libraries we carry name their own authors'.
_OURS = (
    "usr/bin/*", "usr/lib/libav*", "usr/lib/libsw*", "*game-source/host/*", "gt-*.exe", "gtlauncher.exe",
    "av*.dll", "sw*.dll",
)
HOME_PATH = re.compile(rb"(?:/home/|/Users/|[A-Za-z]:[\\/]Users[\\/])[A-Za-z0-9._-]+[\\/]")

# Libraries under the GPL: a download must not carry them beside the MITNC-1.0 launcher.
GPL_LIBRARIES = ("libjbig.so*", "libjbig85.so*", "libreadline.so*", "libgdbm.so*")

# Signatures at the start of a file.
GAME_MAGIC = {
    b"\xf3\x19\xd3\x71": "GT.VOL volume",
    b"~PSP": "encrypted PSP module",
    b"\x00PBP": "PBP package",
    b"\x7fELF": "ELF binary",
    b"3SXT": "TXS3 texture",
    b"TXS3": "TXS3 texture",
    b"Tpp1": "menu picture",
    b"3LDM": "3D model",
    b"MDL3": "3D model",
    b"3bpg": "menu image container",
    b"RT03": "game text table",
    b"SGXD": "sound bank",
    b"ESGX": "engine sound",
    b"GTDB": "SpecDB table",
    b"GTID": "SpecDB index",
    b"GTST": "SpecDB strings",
    b"PSMF": "PSP movie",
    b"\x00PSF": "PARAM.SFO",
    b"CISO": "compressed disc image",
    b"MZ\x90\x00": "Windows binary",
}
ARCHIVE_MAGIC = (b"PK\x03\x04", b"\x1f\x8b\x08", b"7z\xbc\xaf", b"Rar!", b"\xfd7zXZ", b"\x28\xb5\x2f\xfd", b"BZh9")
GAME_SUFFIXES = (
    ".iso", ".cso", ".vol", ".pbp", ".prx", ".elf", ".at3", ".pmf", ".psmf", ".pgf", ".gpb", ".rt2", ".sgd", ".txs3",
    ".adc",
)
DISC_FOLDERS = re.compile(r"(^|/)(GT\.VOL|PSP_GAME|SAVEDATA)/", re.I)
DECOMPILER_FOLDERS = re.compile(r"^(decomp|ghidra)/")

# Written so that no pattern below matches this file itself.
_DASHES = "-" * 5
SECRETS = {
    "private key": re.compile((_DASHES + r"BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY(?: BLOCK)?" + _DASHES).encode()),
    "GitHub token": re.compile(rb"\b(?:gh[pousr]_[A-Za-z0-9]{36}|github_pat_[A-Za-z0-9_]{60,})"),
    "AWS key": re.compile(rb"\bAKIA[0-9A-Z]{16}\b"),
    "Google key": re.compile(rb"\bAIza[0-9A-Za-z_-]{35}"),
    "Slack token": re.compile(rb"\bxox[abprs]-[0-9A-Za-z-]{20,}"),
    "API key": re.compile(rb"\bsk-(?:ant-|proj-)?[A-Za-z0-9_-]{40,}"),
    "signed token": re.compile(rb"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{20,}"),
    "password on a command line": re.compile(rb"\bsshpass\s+-p\s*\S"),
    "password in the source": re.compile(
        rb"(?i)\b(?:password|passwd|api_?key|secret|token)[\"']?\s*[:=]\s*[\"'][^\"'\s$<>{}()]{12,}[\"']"
    ),
    # A line of an .env file: no space, no quotes, no code behind it, and a digit in it.
    "password in a settings file": re.compile(
        rb"(?im)^\s*(?:export\s+)?\w*(?:password|passwd|api_?key|secret|token)=(?=\S*\d)[^\s\"'$<>{}(),;]{12,}\s*$"
    ),
}
IPV4 = re.compile(rb"(?<![\w.-])(?:(?:25[0-5]|2[0-4]\d|1?\d?\d)\.){3}(?:25[0-5]|2[0-4]\d|1?\d?\d)(?![\w.-]*\d)(?!\w)")
IPV6 = re.compile(rb"(?<![\w:.])[23][0-9a-fA-F]{3}:(?:[0-9a-fA-F]{0,4}:){1,6}[0-9a-fA-F]{0,4}(?![\w:])")

# Ghidra's own comments, and the code its decompiler writes: it declares its generated locals and
# types unknown values. Prose that only mentions such a name is our analysis, not output.
GHIDRA_WARNING = re.compile(
    rb"/\* WARNING: (?:Subroutine does not return|Removing |Globals starting with|Could not |Unknown calling|"
    rb"Treating indirect|Control flow|Type propagation|Bad instruction)"
)
GHIDRA_DECLARATION = re.compile(
    rb"(?m)^[ \t]*(?:[A-Za-z_]\w*[ \t*]+){1,3}(?:[a-z]{1,3}Var\d+|local_[0-9a-f]{1,4}|extraout_[A-Za-z]\w*)"
    rb"(?:[ \t]*\[\d+\])?;"
)
GHIDRA_UNKNOWN = re.compile(rb"\bundefined[1248]?[ \t*]+(?:(?:thunk_)?FUN_0[0-9a-f]{7}|param_\d+)\b")
GHIDRA_NAME = re.compile(rb"\b(?:FUN|DAT|LAB|PTR)_(?:FUN_)?0[0-9a-f]{7}\b")
DATA_SUFFIXES = (".json", ".jsonl", ".csv", ".tsv", ".txt")


def image_size(data):
    """(width, height) for a picture or video, (0, 0) when the size is not read, None otherwise."""
    if data.startswith(b"\x89PNG\r\n\x1a\n"):
        return struct.unpack(">II", data[16:24]) if len(data) >= 24 else (0, 0)
    if data.startswith(b"BM") and len(data) >= 26 and data[6:10] == b"\0\0\0\0":
        w, h = struct.unpack("<ii", data[18:26])
        return w, abs(h)
    if data.startswith((b"GIF87a", b"GIF89a")):
        return struct.unpack("<HH", data[6:10]) if len(data) >= 10 else (0, 0)
    if data.startswith(b"\xff\xd8\xff"):
        at = 2
        while at + 9 <= len(data) and data[at] == 0xFF:
            if data[at + 1] in (0xC0, 0xC1, 0xC2):
                h, w = struct.unpack(">HH", data[at + 5 : at + 9])
                return w, h
            at += 2 + struct.unpack(">H", data[at + 2 : at + 4])[0]
        return 0, 0
    if (data[:4] == b"RIFF" and data[8:12] in (b"WEBP", b"AVI ")) or data[4:8] == b"ftyp":
        return 0, 0
    if data.startswith((b"\x1a\x45\xdf\xa3", b"\x00\x00\x01\x00", b"DDS ")):
        return 0, 0
    return None


def psp_screen(size):
    return any(size == (480 * n, 272 * n) for n in range(1, 5))


def content_findings(data, known):
    """(rule, message) for what the bytes alone say."""
    found = []
    if hashlib.sha256(data).hexdigest() in known:
        found.append(("disc-file", "a file of the game disc"))
    kind = GAME_MAGIC.get(data[:4])
    if kind:
        rule = "binary" if kind in ("ELF binary", "Windows binary") else "game-data"
        found.append((rule, f"game data or binary: {kind}"))
    elif data[4:8] == b"PGF0":
        found.append(("game-data", "game data: PGF font"))
    elif data[0x8001:0x8006] == b"CD001":
        found.append(("game-data", "game data: disc image"))
    elif data[:4] == b"RIFF" and data[8:16] == b"WAVEfmt " and data[20:22] in (b"\xfe\xff", b"\x70\x02"):
        found.append(("game-data", "game data: ATRAC audio"))
    elif data[:4] == b"ADCH":
        found.append(("compiled-script", "compiled Adhoc script"))
    if data.startswith(ARCHIVE_MAGIC):
        found.append(("archive", "archive: its content cannot be checked"))
    size = image_size(data)
    if size is not None:
        if psp_screen(size):
            found.append(("screenshot", f"picture of the PSP screen's size {size[0]}x{size[1]}"))
        else:
            found.append(("image", "picture or video (game screenshot or art?)"))
    for name, pattern in SECRETS.items():
        if pattern.search(data):
            found.append(("secret", name))
    for pattern in (IPV4, IPV6):
        for match in pattern.finditer(data):
            try:
                address = ipaddress.ip_address(match.group().decode())
            except ValueError:
                continue
            # 6.0.0.0 is the version of the common controls in every Windows program's manifest.
            if address.is_global and not address.is_multicast and str(address) != "6.0.0.0":
                found.append(("ip-address", f"public IP address {address}"))
                break
    if GHIDRA_WARNING.search(data) or len(GHIDRA_DECLARATION.findall(data)) >= 2 or GHIDRA_UNKNOWN.search(data):
        found.append(("ghidra", "raw Ghidra output"))
    return found


def path_findings(path):
    found = []
    if path.lower().endswith(GAME_SUFFIXES):
        rule = "compiled-script" if path.lower().endswith(".adc") else "game-name"
        found.append((rule, "name of a game data file"))
    if DISC_FOLDERS.search(path):
        found.append(("disc-path", "inside a folder of the game disc"))
    if DECOMPILER_FOLDERS.search(path):
        found.append(("ghidra", "decompiler folder"))
    return found


def git(repo, *args):
    return subprocess.run(["git", "-C", str(repo), *args], check=True, capture_output=True).stdout


def tracked_blobs(repo, history):
    """blob id -> the paths it has, in the index or anywhere in history."""
    blobs = collections.defaultdict(set)
    if history:
        # Every (blob, path) any commit introduced, merges included.
        log = git(repo, "log", "--all", "--root", "-m", "--raw", "-z", "--no-renames", "--abbrev=64", "--format=")
        fields = log.split(b"\0")
        at = 0
        while at + 1 < len(fields):
            meta = fields[at].lstrip(b"\n")
            if not meta.startswith(b":"):
                at += 1
                continue
            _, mode, _, blob, status = meta.split()
            if status != b"D" and mode != b"160000":
                blobs[blob.decode()].add(fields[at + 1].decode("utf-8", "replace"))
            at += 2
    for entry in git(repo, "ls-files", "-s", "-z").split(b"\0")[:-1]:
        meta, path = entry.split(b"\t", 1)
        mode, blob, _ = meta.split()
        if mode != b"160000":
            blobs[blob.decode()].add(path.decode("utf-8", "replace"))
    return blobs


def read_blobs(repo, ids):
    """(id, bytes) of each object, through one `git cat-file`."""
    command = ["git", "-C", str(repo), "cat-file", "--batch"]
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as process:

        def feed():
            process.stdin.write("".join(i + "\n" for i in ids).encode())
            process.stdin.close()

        writer = threading.Thread(target=feed, daemon=True)
        writer.start()
        for wanted in ids:
            header = process.stdout.readline().split()
            if len(header) != 3:
                raise SystemExit(f"public_check: object {wanted} is missing")
            data = process.stdout.read(int(header[2]))
            process.stdout.read(1)
            yield wanted, data
        writer.join()


def file_findings(path, data, content, allow):
    """(rule, message) of one file that no pattern of `allow` excuses."""
    found = content + path_findings(path)
    # A data file full of Ghidra's names is an export of the analysis.
    if path.endswith(DATA_SUFFIXES) and len(GHIDRA_NAME.findall(data)) >= 100:
        found.append(("ghidra", "export of Ghidra's analysis"))
    return [
        (rule, message) for rule, message in found
        if not any(fnmatch.fnmatchcase(path, pattern) for pattern in allow.get(rule, ()))
    ]


def known_disc_hashes(known_hashes):
    return set(json.loads(Path(known_hashes).read_text())["hashes"])


# ---- HD tracks download (hd-tracks-<n>.zip) -------------------------------------------------------------

HD_TRACKS_FILES = ("recipes.tsv", "library.tsv", "version")
HD_TRACKS_FOLDERS = ("drawings/", "materials/")
DEFAULT_TEXTURE_KEYS = Path(__file__).resolve().parents[2] / "work/hdtracks/gv/all_keys.tsv"


def texture_key(rgba, width, height):
    """The game's name for a picture (texture_key of runtime/ge/hdtex.cpp)."""
    def mix(h, v):
        h ^= (v + 0x9E3779B97F4A7C15 + (h << 6) + (h >> 2)) & 0xFFFFFFFFFFFFFFFF
        return (h * 0xFF51AFD7ED558CCD) & 0xFFFFFFFFFFFFFFFF
    h, at, n = 0xCBF29CE484222325, 0, len(rgba)
    while at + 8 <= n:
        h = mix(h, int.from_bytes(rgba[at:at + 8], "little"))
        at += 8
    tail = int.from_bytes(bytes(rgba[at:]) + bytes(8 - (n - at)), "little")
    return f"{width}x{height}-{mix(h, tail ^ n):016x}"


def png_rgba(data):
    """(width, height, RGBA bytes) of an 8-bit PNG, or None."""
    if not data.startswith(b"\x89PNG\r\n\x1a\n"):
        return None
    width = height = 0
    type_, depth, colour, chunks = 0, 0, 0, []
    at = 8
    while at + 12 <= len(data):
        n = struct.unpack(">I", data[at:at + 4])[0]
        tag, body = data[at + 4:at + 8], data[at + 8:at + 8 + n]
        if len(body) != n:
            return None
        at += 12 + n
        if tag == b"IHDR" and n == 13:
            width, height, depth, colour = struct.unpack(">IIBB", body[:10])
        elif tag == b"IDAT":
            chunks.append(body)
        elif tag == b"IEND":
            break
    channels = {2: 3, 6: 4}.get(colour)
    if not width or not height or depth != 8 or channels is None or width > 4096 or height > 4096:
        return None
    try:
        raw = zlib.decompress(b"".join(chunks))
    except zlib.error:
        return None
    row = width * channels
    if len(raw) != (row + 1) * height:
        return None
    out = bytearray(width * height * 4)
    prev = bytearray(row)
    for y in range(height):
        line = bytearray(raw[y * (row + 1) + 1:(y + 1) * (row + 1)])
        kind = raw[y * (row + 1)]
        if kind > 4:
            return None
        for i in range(row):
            a = line[i - channels] if i >= channels else 0
            b = prev[i]
            c = prev[i - channels] if i >= channels else 0
            if kind == 1:
                line[i] = (line[i] + a) & 255
            elif kind == 2:
                line[i] = (line[i] + b) & 255
            elif kind == 3:
                line[i] = (line[i] + ((a + b) >> 1)) & 255
            elif kind == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                line[i] = (line[i] + (a if pa <= pb and pa <= pc else b if pb <= pc else c)) & 255
        for x in range(width):
            src = x * channels
            dst = (y * width + x) * 4
            if channels == 4:
                out[dst:dst + 4] = line[src:src + 4]
            else:
                out[dst:dst + 3] = line[src:src + 3]
                out[dst + 3] = 255
        prev = line
    return width, height, bytes(out)


def shrink_half(width, height, rgba):
    w, h = max(width // 2, 1), max(height // 2, 1)
    out = bytearray(w * h * 4)
    for y in range(h):
        for x in range(w):
            for c in range(4):
                total = 0
                for dy in (0, 1):
                    for dx in (0, 1):
                        sy, sx = min(y * 2 + dy, height - 1), min(x * 2 + dx, width - 1)
                        total += rgba[(sy * width + sx) * 4 + c]
                out[(y * w + x) * 4 + c] = (total + 2) // 4
    return w, h, bytes(out)


def load_texture_keys(path):
    """The keys of the disc's course textures, first column of `hdtracks list`."""
    keys = set()
    for line in Path(path).read_text().splitlines():
        if line.strip():
            keys.add(line.split("\t")[0])
    return keys


def check_hd_tracks_zip(zip_path, keys):
    """Findings of the HD tracks download: places outside the five files/folders, and pictures whose
    key, as it is or shrunk, is a key of the disc."""
    findings = []
    sizes = {tuple(int(v) for v in key.split("-")[0].split("x")) for key in keys}
    try:
        archive = zipfile.ZipFile(zip_path)
    except (OSError, zipfile.BadZipFile) as error:
        return [(str(zip_path), "hd-tracks-file", f"cannot read the zip: {error}")]
    with archive:
        for name in sorted(archive.namelist()):
            if name.endswith("/"):
                continue
            if not (name in HD_TRACKS_FILES or any(name.startswith(folder) for folder in HD_TRACKS_FOLDERS)) or ".." in name.split("/") or name.startswith("/"):
                findings.append((name, "hd-tracks-file", "outside the five places of the HD tracks download"))
            if keys and name.lower().endswith(".png"):
                try:
                    data = archive.read(name)
                except (OSError, zipfile.BadZipFile):
                    findings.append((name, "hd-tracks-picture", "cannot read the picture"))
                    continue
                if _PILImage is not None:
                    try:
                        image = _PILImage.open(io.BytesIO(data)).convert("RGBA")
                    except Exception:
                        findings.append((name, "hd-tracks-picture", "not an 8-bit RGB/RGBA PNG"))
                        continue
                    width, height, rgba = image.size[0], image.size[1], image.tobytes()
                else:
                    picture = png_rgba(data)
                    if picture is None:
                        findings.append((name, "hd-tracks-picture", "not an 8-bit RGB/RGBA PNG"))
                        continue
                    width, height, rgba = picture
                if _PILImage is None and max(width, height) > 512:
                    findings.append((name, "hd-tracks-picture", "too large to check without Pillow"))
                    continue
                hits = []
                while True:
                    if (width, height) in sizes:
                        key = texture_key(rgba, width, height)
                        if key in keys:
                            hits.append(key)
                            break
                    if width == 1 and height == 1:
                        break
                    if _PILImage is not None and max(width, height) > 512:
                        size = (max(width // 2, 1), max(height // 2, 1))
                        image = _PILImage.merge("RGBA", [band.resize(size, _PILImage.Resampling.BOX) for band in image.split()])
                        width, height, rgba = image.size[0], image.size[1], image.tobytes()
                    else:
                        width, height, rgba = shrink_half(width, height, rgba)
                if hits:
                    findings.append((name, "disc-texture", f"a texture of the disc: {hits[0]}"))
    return findings


def check(repo, history=False, known_hashes=KNOWN_HASHES):
    """Sorted (path, rule, message) findings of the repository."""
    known = known_disc_hashes(known_hashes)
    blobs = tracked_blobs(repo, history)
    findings = set()
    for blob, data in read_blobs(repo, sorted(blobs)):
        content = content_findings(data, known)
        for path in blobs[blob]:
            findings.update((path, *found) for found in file_findings(path, data, content, ALLOW))
    return sorted(findings)


def check_download(folder, known_hashes=KNOWN_HASHES, keys=None):
    """Sorted (path, rule, message) findings of every file under `folder`."""
    known = known_disc_hashes(known_hashes)
    if keys is None and DEFAULT_TEXTURE_KEYS.is_file():
        keys = load_texture_keys(DEFAULT_TEXTURE_KEYS)
    findings = []
    for file in sorted(Path(folder).rglob("*")):
        # What a link inside leads to is looked at in its own place.
        if file.is_symlink() and not file.resolve().is_relative_to(Path(folder).resolve()):
            findings.append((file.relative_to(folder).as_posix(), "link", f"a link out of the download: {file.readlink()}"))
        if file.is_file() and not file.is_symlink():
            data = file.read_bytes()
            path = file.relative_to(folder).as_posix()
            if any(fnmatch.fnmatchcase(file.name, pattern) for pattern in GPL_LIBRARIES):
                findings.append((path, "gpl-library", "a GPL library"))
            if fnmatch.fnmatchcase(file.name, "hd-tracks-*.zip"):
                findings += [(f"{path}!{name}", rule, message) for name, rule, message in check_hd_tracks_zip(file, keys or set())]
                continue
            ours = any(fnmatch.fnmatchcase(path, pattern) for pattern in _OURS)
            parts, allow = [(path, data)], DOWNLOAD_ALLOW
            if any(fnmatch.fnmatchcase(path, pattern) for pattern in DOWNLOAD_ARCHIVES) and zipfile.is_zipfile(file):
                with zipfile.ZipFile(io.BytesIO(data)) as archive:
                    parts = [(f"{path}!{name}", archive.read(name)) for name in archive.namelist()]
                allow = {}
            for name, part in parts:
                found = file_findings(name, part, content_findings(part, known), allow)
                home = HOME_PATH.search(part) if ours else None
                if home:
                    found.append(("home-path", f"a folder of the building PC: {home.group().decode()}"))
                findings += [(name, *item) for item in found]
    return findings


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--history", action="store_true", help="check every commit, not only the tracked files")
    parser.add_argument("--repo", default=".", help="repository to check (default: the current folder)")
    parser.add_argument("--download", metavar="DIR", help="check every file of an unpacked download instead")
    parser.add_argument("--hd-tracks", metavar="ZIP", help="check an hd-tracks-<n>.zip download")
    parser.add_argument("--keys", metavar="TSV", help="disc texture keys (hdtracks list output) for --hd-tracks/--download")
    args = parser.parse_args(argv)
    if args.hd_tracks:
        keys_path = Path(args.keys) if args.keys else DEFAULT_TEXTURE_KEYS
        if not keys_path.is_file():
            print(f"public_check: no disc texture keys at {keys_path} (pass --keys)", file=sys.stderr)
            return 2
        findings = check_hd_tracks_zip(Path(args.hd_tracks), load_texture_keys(keys_path))
    else:
        keys = load_texture_keys(args.keys) if args.keys else None
        findings = check_download(args.download, keys=keys) if args.download else check(args.repo, args.history)
    for path, rule, message in findings:
        print(f"{path}: [{rule}] {message}")
    rules = collections.Counter(rule for _, rule, _ in findings)
    summary = ", ".join(f"{rule} {count}" for rule, count in sorted(rules.items()))
    print(f"public_check: {len(findings)} findings ({summary})" if findings else "public_check: nothing found")
    return 1 if findings else 0


if __name__ == "__main__":
    sys.exit(main())
