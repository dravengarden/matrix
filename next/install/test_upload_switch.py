"""Focused switch checks. The guest rehearsal also runs the real timer and uploader."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import upload_switch as u


class SwitchTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        self.old, self.new = root / "old", root / "new"
        for output in (self.old, self.new):
            output.mkdir()
            (output / "upload").touch()
        self.active = root / "active"
        self.active.symlink_to(self.old)
        self.state = "inactive"

        def show(command, unit, prop, name, value):
            self.assertEqual((command, prop, value), ("show", "-p", "--value"))
            if unit == u.TIMER:
                self.assertEqual(name, "ActiveState")
                return "active"
            return {"LoadState": "loaded", "FragmentPath": str(u.UNITS / u.UNIT),
                    "ExecStart": f"path={self.active}/upload ;", "ActiveState": self.state,
                    "Result": "success"}[name]

        mocks = patch.multiple(u, ACTIVE=self.active, check=lambda root: None, systemctl=show)
        mocks.start()
        self.addCleanup(mocks.stop)

    def test_lost_receipt_and_stale_pair(self):
        for _ in range(2):
            self.assertEqual(u.switch(self.old, self.new), self.new / "upload")
        with self.assertRaisesRegex(ValueError, "stale"):
            u.switch(self.old, self.old)
        self.assertEqual(self.active.readlink(), self.new)

    def test_return_after_failure_only(self):
        self.state = "activating"
        with self.assertRaisesRegex(ValueError, "running"):
            u.switch(self.old, self.new, returning=True)
        self.state = "failed"
        with self.assertRaisesRegex(ValueError, "failed"):
            u.switch(self.old, self.new)
        self.assertEqual(self.active.readlink(), self.old)
        self.assertEqual(u.switch(self.old, self.new, returning=True), self.new / "upload")


if __name__ == "__main__":
    unittest.main()
