import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import make_game_source


class Out(unittest.TestCase):
    def test_a_folder_with_files_of_an_earlier_run_is_refused(self):
        with tempfile.TemporaryDirectory() as out:
            (Path(out) / "source.json").write_text("{}")
            done = subprocess.run([sys.executable, make_game_source.__file__, "--checkout", out, "--gen", out, "--host", out,
                                   "--recip", out, "--vol", out, "--out", out], capture_output=True, text=True)
            self.assertIn("is not empty", done.stderr)
            self.assertEqual((done.returncode, (Path(out) / "source.json").read_text()), (1, "{}"))


if __name__ == "__main__":
    unittest.main()
