"""Tests for check_public_names.py. Every name and address here is made up."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import check_public_names as check


class AddressTest(unittest.TestCase):
    def test_only_public_addresses_are_reported(self):
        for text in ["192.0.2.7", "198.51.100.7", "203.0.113.7", "10.1.2.3", "192.168.1.5/24", "100.64.0.1",
                     "127.0.0.1:3333", "2001:db8::1", "fd00::1", "2000::/3", "8.8.8.8", "::1",
                     "1.2.3.4.5", "v1.2.300.4", "12:30:45", "a::b"]:
            self.assertEqual(list(check.addresses(text)), [], text)
        for text in ["9.9.9.9", "`9.9.9.9`", "ipv4:9.9.9.9", "http://9.9.9.9:80/", "2620:fe::fe", "(2620:fe::fe/128)"]:
            self.assertEqual(len(list(check.addresses(text))), 1, text)


class PrivateNameTest(unittest.TestCase):
    def run_check(self, content, allowed, *args, names="(?<![a-z])zebra(?![a-z])\n"):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(["git", "init", "-q"], cwd=root, check=True)
            (root / "tools").mkdir()
            (root / "tools/check_public_names.py").write_bytes(Path(check.__file__).read_bytes())
            allow = root / "tools/public-names-allow.json"
            allow.write_text(json.dumps(allowed))
            (root / "code.rs").write_text(content)
            environment = {k: v for k, v in os.environ.items() if k != "MATRIX_PRIVATE_NAMES"}
            if names is not None:
                (root / ".git/names").write_text(names)
                environment["MATRIX_PRIVATE_NAMES"] = str(root / ".git/names")
            result = subprocess.run([sys.executable, "tools/check_public_names.py", *args], cwd=root,
                                    env=environment, capture_output=True, text=True)
            return result, json.loads(allow.read_text())

    def test_a_new_name_fails_without_being_printed(self):
        result, _ = self.run_check("let host = 1; // Zebra", {})
        self.assertEqual(result.returncode, 1)
        self.assertIn("code.rs:1: private name (pattern 1)", result.stderr)
        self.assertNotIn("zebra", (result.stdout + result.stderr).lower())

    def test_an_address_is_found_in_every_list_form(self):
        names = r"(?<![0-9.])9\.8\.7\.6(?![0-9])" + "\n2620:fe:1:2\n"
        for content in ["Ipv4Addr::new(9, 8, 7, 6)", "Ipv4Addr::new(\n    9,\n    8,\n    7,\n    6,\n)", "[9u8, 0].len(); [9,8,7,6]",
                        "[1, 9, 8, 7, 6, 2]", "[0x09, 0x08, 0x07, 0x06]", "2620:00fe:0001:0002::1",
                        "Ipv6Addr::new(0x2620, 0xfe, 1, 2, 0, 0, 0, 1)"]:
            result, _ = self.run_check(content, {}, names=names)
            self.assertEqual(result.returncode, 1, content)
            self.assertIn("rewritten address", result.stderr)
        for content in ["Ipv4Addr::new(9, 8, 7, 5)", "Ipv4Addr::new(19, 8, 7, 6)", "[9, 8, 7, 600]", "9.8, 7, 6, 5"]:
            self.assertEqual(self.run_check(content, {}, names=names)[0].returncode, 0, content)

    def test_an_allowance_is_a_ceiling(self):
        self.assertEqual(self.run_check("zebra", {"code.rs": 1})[0].returncode, 0)
        self.assertEqual(self.run_check("zebra zebra", {"code.rs": 1})[0].returncode, 1)

    def test_update_only_lowers(self):
        self.assertEqual(self.run_check("zebra", {"code.rs": 3, "gone.rs": 2}, "--update")[1], {"code.rs": 1})
        self.assertEqual(self.run_check("zebra zebra", {"code.rs": 1}, "--update")[1], {"code.rs": 1})

    def test_without_the_list_the_check_says_it_was_skipped(self):
        result, _ = self.run_check("zebra", {}, names=None)
        self.assertEqual(result.returncode, 0)
        self.assertIn("SKIPPED", result.stdout)

    def test_an_empty_list_is_an_error(self):
        self.assertNotEqual(self.run_check("", {}, names="# nothing\n")[0].returncode, 0)


if __name__ == "__main__":
    unittest.main()
