import unittest

import libraries


class Owners(unittest.TestCase):
    def test_the_package_of_each_file_and_no_diversion(self):
        said = """diversion by dash from: /usr/bin/xdg-open
diversion by dash to: /usr/bin/xdg-open.distrib
libz1:amd64: /usr/lib/x86_64-linux-gnu/libz.so.1
libc6:amd64, libc6:i386: /usr/share/doc/libc.so.6
xdg-utils: /usr/bin/xdg-open
"""
        self.assertEqual(libraries.owners(said), {
            "libz.so.1": "libz1:amd64", "libc.so.6": "libc6:amd64", "xdg-open": "xdg-utils"})


if __name__ == "__main__":
    unittest.main()
