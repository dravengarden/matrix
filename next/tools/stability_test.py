"""Preview only. Use real Git history and synthetic elapsed times."""
from pathlib import Path
import subprocess
import tempfile
import unittest

import stability as bd


class Stability(unittest.TestCase):
    def setUp(self):
        Path("target").mkdir(exist_ok=True)
        temp = tempfile.TemporaryDirectory(dir="target")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.file = self.root / "interfaces.txt"
        self.git("init", "-q")
        self.commit("pub fn sample::first()\n", "seed\n\nInterface-Reason: Initial list")

    def git(self, *args):
        subprocess.run(["git", "-c", "user.name=Fixture", "-c", "user.email=test@example.invalid",
                        *args], cwd=self.root, check=True)

    def commit(self, text, message):
        self.file.write_text(text)
        self.git("add", "interfaces.txt")
        self.git("commit", "-qm", message)

    def test_stale_and_uncommitted_lists_fail(self):
        changed = "pub fn sample::second()\n"
        with self.assertRaisesRegex(SystemExit, "interface drift"):
            bd.compare(self.root, changed)
        self.file.write_text(changed)
        with self.assertRaisesRegex(SystemExit, "uncommitted"):
            bd.compare(self.root, changed)

    def test_reason_belongs_to_the_changing_commit(self):
        self.commit("changed\n", "change\n\nInterface-Reason:  ")
        self.git("commit", "--allow-empty", "-qm", "later\n\nInterface-Reason: unrelated")
        with self.assertRaisesRegex(SystemExit, "Interface-Reason"):
            bd.compare(self.root, "changed\n")

    def test_reviewable_change_and_ordinary_followup(self):
        self.commit("new\n", "change\n\nInterface-Reason: Preserve unknown events")
        self.git("commit", "--allow-empty", "-qm", "ordinary refactor")
        bd.compare(self.root, "new\n")

    def test_limits_are_inclusive_and_use_unrounded_times(self):
        for name, limit in [("one-line", 5), ("gate", 30)]:
            bd.check_time(name, limit)
            with self.assertRaisesRegex(SystemExit, name):
                bd.check_time(name, limit + 0.0001)


if __name__ == "__main__":
    unittest.main()
