"""public_check.py on small repositories made here. Every forbidden sample is put together at run
time, so this file does not set the check off."""
import hashlib
import io
import json
import struct
import subprocess
import tempfile
import unittest
import zipfile
import zlib
from pathlib import Path

import public_check


def png(width, height):
    header = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    chunk = struct.pack(">I", 13) + b"IHDR" + header + struct.pack(">I", zlib.crc32(b"IHDR" + header))
    return b"\x89PNG\r\n\x1a\n" + chunk


FAKE_TXS3 = b"3SXT" + bytes(60)
PEM_KEY = ("-" * 5 + "BEGIN RSA PRIVATE KEY" + "-" * 5 + "\nAAAA\n").encode()
DISC_FILE = b"<cars>a file of the disc, by its hash</cars>"


class Repo(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name) / "repo"
        self.root.mkdir()
        self.hashes = Path(folder.name) / "known.json"
        self.hashes.write_text(json.dumps({"hashes": [hashlib.sha256(DISC_FILE).hexdigest()]}))
        self.git("init", "-q")

    def git(self, *args):
        identity = ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"]
        subprocess.run(["git", "-C", str(self.root), *identity, *args], check=True, capture_output=True)

    def write(self, files):
        for name, data in files.items():
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        self.git("add", "--all", "--force")

    def rules(self, history=False):
        found = public_check.check(self.root, history, self.hashes)
        return {(path, rule) for path, rule, _ in found}

    def test_a_renamed_texture_and_a_key_are_found_and_our_icon_is_not(self):
        self.write(
            {
                "data/save.dat": FAKE_TXS3,
                "deploy/id": PEM_KEY,
                "rust/launcher/icons/icon.png": png(512, 512),
            }
        )
        self.assertEqual(self.rules(), {("data/save.dat", "game-data"), ("deploy/id", "secret")})

    def test_a_file_deleted_later_is_found_only_in_history(self):
        self.write({"old.bin": FAKE_TXS3})
        self.git("commit", "-q", "-m", "add")
        self.git("rm", "-q", "old.bin")
        self.git("commit", "-q", "-m", "remove")
        self.assertEqual(self.rules(), set())
        self.assertEqual(self.rules(history=True), {("old.bin", "game-data")})

    def test_each_kind_of_content_is_caught(self):
        public_address = ".".join(["93", "184", "216", "34"])
        ghidra = b"  int iVar1;\n  undefined4 local_10;\n  iVar1 = FUN_08801234(local_10);\n"
        self.write(
            {
                "rust/launcher/ui/shot.png": png(960, 544),
                "docs/shot.png": png(100, 100),
                "cars.xml": DISC_FILE,
                "deploy.sh": f"ssh root@{public_address}\n".encode(),
                "token.txt": b"ghp_" + b"a1" * 18,
                "dump.c": ghidra,
                "notes.md": b"FUN_08801234 keeps its count in local_10; the server is 192.168.1.10, v1.2.3.4-rc\n",
            }
        )
        self.assertEqual(
            self.rules(),
            {
                ("rust/launcher/ui/shot.png", "screenshot"),
                ("docs/shot.png", "image"),
                ("cars.xml", "disc-file"),
                ("deploy.sh", "ip-address"),
                ("token.txt", "secret"),
                ("dump.c", "ghidra"),
            },
        )

    def test_a_download_carries_our_drawings_in_an_archive_that_is_looked_into(self):
        def archive(files):
            data = io.BytesIO()
            with zipfile.ZipFile(data, "w") as z:
                for name, content in files.items():
                    z.writestr(name, content)
            return data.getvalue()

        ours = "usr/lib/GT Beyond/game-source/host/linux/hdart.zip"
        self.write({ours: archive({"ui/a.svg": b"<svg/>"}), "usr/share/other.zip": archive({"a.svg": b"<svg/>"})})
        found = public_check.check_download(self.root / "usr", self.hashes)
        self.assertEqual([(path, rule) for path, rule, _ in found], [("share/other.zip", "archive")])
        self.write({ours: archive({"ui/a.svg": b"<svg/>", "ui/b.svg": FAKE_TXS3, "c.bin": DISC_FILE})})
        found = public_check.check_download(self.root / "usr", self.hashes)
        inside = "lib/GT Beyond/game-source/host/linux/hdart.zip!"
        self.assertEqual({(path, rule) for path, rule, _ in found if "!" in path},
                         {(inside + "ui/b.svg", "game-data"), (inside + "c.bin", "disc-file")})

    def test_our_programs_must_not_name_a_folder_of_the_building_pc(self):
        paths = (b"/home/me/src/lib.rs\0", b"C:\\Users\\me\\.cargo\\lib.rs\0", b"/Users/me/src/a.c\0")
        ours = ("usr/bin/gt-beyond", "gt-build.exe", "avcodec-61.dll", "usr/lib/x/game-source/host/linux/gt_native")
        for path, text in zip(ours, (*paths, paths[0])):
            self.write({path: b"\0" + text})
        # The compiler we carry names its own authors' folders.
        self.write({"usr/lib/x/zig/lib/std.zig": paths[1], "usr/bin/clean": b"see /home/ and /Users/ in the text"})
        found = public_check.check_download(self.root, self.hashes)
        self.assertEqual({path for path, rule, _ in found if rule == "home-path"}, set(ours))

    def test_a_download_with_a_gpl_library_is_refused(self):
        self.write({"usr/lib/libjbig.so.0": b"x", "usr/lib/libtiff.so.5": b"x"})
        found = public_check.check_download(self.root / "usr", self.hashes)
        self.assertEqual([(path, rule) for path, rule, _ in found], [("lib/libjbig.so.0", "gpl-library")])


if __name__ == "__main__":
    unittest.main()
