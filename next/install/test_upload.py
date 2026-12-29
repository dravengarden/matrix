import contextlib
import importlib.util
import io
import os
from pathlib import Path
import shutil
import sqlite3
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest import mock

spec = importlib.util.spec_from_file_location("upload", Path(__file__).with_name("upload.py"))
upload = importlib.util.module_from_spec(spec)
spec.loader.exec_module(upload)
HOUR = 3_600_000


def copies(*ages, size=1 << 20):
    now = 500_000 * HOUR + HOUR - 1
    return [(now - age, f"copy-{age}", SimpleNamespace(st_size=size)) for age in ages]


class Surplus(unittest.TestCase):
    def left(self, rows):
        gone = upload.surplus(rows)
        return [row for row in rows if row not in gone]

    def test_many_copies_in_one_hour_leave_the_days_before(self):
        burst = copies(*range(0, 3_000_000, 60_000))
        days = copies(*range(HOUR, 60 * HOUR, HOUR))
        left = self.left(burst + days)
        self.assertEqual(len(left), 48)
        self.assertEqual(left[:12], burst[:12])
        self.assertEqual(left[12:], days[:36])

    def test_a_large_ledger_keeps_three(self):
        rows = copies(*range(0, 10 * HOUR, HOUR), size=1 << 30)
        self.assertEqual(self.left(rows), rows[:3])
        rows = copies(*range(0, 10 * HOUR, HOUR), size=400 << 20)
        self.assertEqual(self.left(rows), rows[:5])


class OnlyProvenCopiesGo(unittest.TestCase):
    """The real files and the real order of work. Only age and the network are fake."""

    def setUp(self):
        root = tempfile.TemporaryDirectory()
        self.addCleanup(root.cleanup)
        self.dirs = {name: Path(root.name, name) for name in ("copies", "state", "cache")}
        for path in self.dirs.values():
            path.mkdir()
        self.sent, self.broken = [], set()
        now = time.time_ns() // 1_000_000
        first = self.dirs["copies"] / f"ledger-without-witness-{now}-.tmpA0.sqlite"
        with contextlib.closing(sqlite3.connect(first)) as db:
            db.executescript("CREATE TABLE home(singleton,blocked); INSERT INTO home VALUES(1,1)")
        self.rows = [first]
        for n in range(1, 15):
            path = first.with_name(f"ledger-without-witness-{now - n}-.tmpA{n}.sqlite")
            shutil.copyfile(first, path)
            self.rows.append(path)

        def age(args, stdin, stdout, **_):
            stdout.write(stdin.read())
            return SimpleNamespace(returncode=0)

        def transfer(_cipher, url, _region, _auth, _digest, _newest, daily=False):
            if any(f"-{path.name.split('-')[3]}-" in url for path in self.broken):
                raise RuntimeError("conditional upload failed")
            self.sent.append(url)

        for patch in (
            mock.patch.object(upload, "BACKUPS", self.dirs["copies"]),
            mock.patch.object(upload, "settings", lambda: ([], "b", "hourly/", "daily/", "r", b"")),
            mock.patch.object(upload, "transfer", transfer),
            mock.patch.object(upload.subprocess, "run", age),
            mock.patch.dict(os.environ, STATE_DIRECTORY=str(self.dirs["state"]),
                            CACHE_DIRECTORY=str(self.dirs["cache"])),
        ):
            patch.start()
            self.addCleanup(patch.stop)

    def run_unit(self):
        text = io.StringIO()
        with contextlib.redirect_stdout(text):
            try:
                upload.main()
            except RuntimeError as error:
                return f"{text.getvalue()}{error}"
        return ""

    def here(self):
        return {path.name for path in self.dirs["copies"].iterdir()}

    def remote(self, path):
        return any(f"hourly/ledger-without-witness-{path.name.split('-')[3]}-" in url for url in self.sent)

    def test_copies_between_two_runs_reach_the_remote_side_before_they_go(self):
        self.assertEqual(self.run_unit(), "")
        self.assertEqual(self.here(), {path.name for path in self.rows[:12]})
        for path in self.rows[12:]:
            self.assertTrue(self.remote(path), path.name)
        self.assertEqual([p.name for p in self.dirs["state"].iterdir()], [upload.proof(self.rows[0]).name])
        # The next run has nothing to repeat for them.
        before = len(self.sent)
        self.assertEqual(self.run_unit(), "")
        self.assertEqual(len(self.sent), before + 2)

    def test_a_copy_that_cannot_be_sent_stays_and_says_so(self):
        self.broken = {self.rows[13]}
        said = self.run_unit()
        self.assertIn(f"Kept {self.rows[13].name} - conditional upload failed", said)
        self.assertIn("1 surplus local copies are not in remote storage and were kept", said)
        self.assertEqual(self.here(), {p.name for p in (*self.rows[:12], self.rows[13])})

    def test_without_space_nothing_unproven_goes(self):
        full = SimpleNamespace(free=self.rows[0].stat().st_size + (17 << 20))
        def usage(_):
            # Room for the newest one only.
            return full if not self.sent else SimpleNamespace(free=0)
        with mock.patch.object(upload.shutil, "disk_usage", usage):
            said = self.run_unit()
        self.assertIn("insufficient space for encrypted backup", said)
        self.assertEqual(self.here(), {path.name for path in self.rows})

    def test_another_file_with_the_name_has_no_proof(self):
        self.broken = set(self.rows[12:])
        old = self.rows[14]
        upload.proof(old).write_text(upload.identity(old.lstat()))
        data = old.read_bytes()
        old.unlink()
        old.with_suffix(".x").write_bytes(b"")
        old.write_bytes(data)
        self.run_unit()
        self.assertTrue(old.exists())


if __name__ == "__main__":
    unittest.main()
