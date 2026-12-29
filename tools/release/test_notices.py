import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import notices


class Notices(unittest.TestCase):
    def test_what_the_game_links_is_added_once(self):
        """The launcher's public repository has no hdart: the game source says what the game links."""
        ours = notices.crate_notices(notices.ROOT, ["gt-build"])
        self.assertTrue(ours)
        with tempfile.TemporaryDirectory() as folder:
            game, out = Path(folder) / "notices.json", Path(folder) / "out.txt"
            game.write_text(json.dumps([ours[0], "tiny-skia 0.0.0 (BSD-3-Clause): LICENSE"]))
            subprocess.run([sys.executable, notices.__file__, out, game], check=True)
            text = out.read_text(encoding="utf-8")
        for notice in (ours[0], "tiny-skia 0.0.0 (BSD-3-Clause): LICENSE"):
            self.assertEqual(text.count(notice), 1, notice[:200])

    def test_a_program_that_is_not_here_is_said(self):
        with self.assertRaises(SystemExit) as said:
            notices.crate_notices(notices.ROOT, ["gt-build", "no-such-crate"])
        self.assertIn("no-such-crate", str(said.exception))


if __name__ == "__main__":
    unittest.main()
