"""Cut the kit after stopping the timers, using private files for unit state."""
from itertools import product
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

KIT = Path(__file__).parent / "kit"


class Timers(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = root = Path(tmp.name)
        for name in ("recover.sh", "between.sh"):
            (root/name).write_bytes((KIT/name).read_bytes())
        (root/"common.sh").write_text((KIT/"common.sh").read_text()+r"""
H=$ROOT E=$ROOT MARK=$ROOT/step
id() { echo 0; }
lock() { :; }
page_pending() { return 1; }
before_link() { :; }
machine_back() { :; }
runs() { [ ! -f "$ROOT/down" ]; }
answers() { runs; }
steady() { runs; }
unit_state() { cat "$ROOT/$1"; }
systemctl() {
  local op=$1 unit
  shift
  for unit in "$@"; do
    case "$op:$unit" in
      start:matrix-next.service) rm -f "$ROOT/down";;
      start:*.timer) echo active > "$ROOT/$unit";;
      stop:*.timer) echo inactive > "$ROOT/$unit";;
      stop:*.service) exit 5;;
    esac
  done
}
""")
        (root/"current").symlink_to("releases/old")
        (root/"service.of-old.json").write_text("old")
        self.upload = root/"matrix-next-upload.service"
        self.upload.write_text("inactive")
        self.timers = [root/f"matrix-next-{name}.timer" for name in ("backup","upload")]

    def shell(self, cmd, rc=0):
        proc = subprocess.run(["bash", "-c", cmd], text=True, cwd=self.root, capture_output=True,
                              env=dict(os.environ, ROOT=str(self.root)), timeout=5)
        self.assertEqual(proc.returncode, rc, proc)

    def cut(self):
        self.shell(". ./common.sh; begin switch old new none; kill -9 $$", -9)
        self.assertEqual([x.read_text().strip() for x in self.timers], ["inactive"]*2)

    def test_recover_twice(self):
        for states in product(("active","inactive"), repeat=2):
            with self.subTest(states=states):
                for path, state in zip(self.timers, states):
                    path.write_text(state)
                self.cut()
                for _ in range(2):
                    self.shell("bash recover.sh")
                    self.assertEqual(tuple(x.read_text().strip() for x in self.timers), states)
                    self.assertFalse((self.root/"step").exists())

    def test_upload_already_busy_or_starts_after_halt(self):
        for timer in self.timers:
            timer.write_text("active")
        self.upload.write_text("activating")
        self.shell(". ./common.sh; begin switch old new none", 3)
        self.assertFalse((self.root/"step").exists())
        self.assertTrue(all(x.read_text().strip()=="active" for x in self.timers))
        self.upload.write_text("inactive")
        self.cut()
        (self.root/"down").touch()
        self.upload.write_text("active")
        self.shell("bash between.sh new", 3)
        self.assertFalse((self.root/"down").exists())
        (self.root/"down").touch()
        self.shell("bash between.sh old --before", 3)
        self.assertFalse((self.root/"down").exists())
        self.assertEqual((self.root/"service.json").read_text(), "old")
        self.shell("bash recover.sh")
        self.assertTrue(all(x.read_text().strip()=="active" for x in self.timers))
