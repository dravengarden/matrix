"""Run separately on scratch storage with 5 GiB free."""
from contextlib import closing
from pathlib import Path
import io
import signal
import sqlite3
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

from kit import reader


class Copy(unittest.TestCase):
    def test_live_copy_refusal_explains_which_version_stays(self):
        for status in (1, -signal.SIGALRM, 128 + signal.SIGALRM):
            with self.subTest(status=status), patch.object(reader.subprocess, "run") as run, \
                    patch("sys.stderr", new_callable=io.StringIO) as err:
                run.return_value.returncode = status
                self.assertFalse(reader.live_copy(Path("scratch")))
                for text in ("10 秒", "1.5 秒", "升级前保留原版本", "回退时保留新版本"):
                    self.assertIn(text, err.getvalue())

    def test_commit_restarts_backup_and_publishes_a_matching_witness(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder).resolve()
            for directory in ("store/ledger", "witness", "ledger"):
                (root / directory).mkdir(parents=True)
            source = root / "store/ledger/ledger.sqlite"
            witness = root / "witness/generation"
            witness.write_bytes(b"a"*32)
            real = sqlite3.connect
            with closing(real(source)) as writer:
                writer.executescript("CREATE TABLE home(singleton, generation, padding);"
                                     "INSERT INTO home VALUES(1, zeroblob(32), zeroblob(1000000))")
                commits = []

                class Busy(sqlite3.Connection):
                    def backup(self, target, *, progress, **kw):
                        def commit(*args):
                            if not commits:
                                commits.append(1)
                                writer.execute("UPDATE home SET generation=?", (b"b"*32,))
                                writer.commit()
                                tmp = witness.with_suffix(".new")
                                tmp.write_bytes(b"b"*32)
                                tmp.replace(witness)
                            progress(*args)
                        super().backup(target, progress=commit, **kw)

                with patch.object(reader, "STATE", root), patch.object(
                    sqlite3, "connect", lambda *a, **kw: real(*a, **kw, factory=Busy)
                ):
                    reader.capture(root)
            self.assertEqual((root/"generation").read_bytes(), b"b"*32)
            with closing(real(root/"ledger/ledger.sqlite")) as copied:
                self.assertEqual(copied.execute("SELECT generation FROM home").fetchone(), (b"b"*32,))

    def test_copy_watchdog_covers_only_backup_and_only_scratch_skips_sync(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ("store/ledger", "witness", "ledger"):
                (root / name).mkdir(parents=True)
            (root/"witness/generation").write_bytes(bytes(32))
            real = sqlite3.connect
            with closing(real(root/"store/ledger/ledger.sqlite")) as db:
                db.executescript("CREATE TABLE home(singleton,generation);"
                                 "INSERT INTO home VALUES(1,zeroblob(32))")
            alarms = []
            modes = []

            class Probe(sqlite3.Connection):
                def backup(self, target, **kw):
                    for handle in (self, target):
                        modes.append(tuple(handle.execute("PRAGMA " + name).fetchone()[0]
                                           for name in ("journal_mode", "synchronous")))
                    alarms.append(signal.getitimer(signal.ITIMER_REAL)[0])
                    super().backup(target, **kw)

                def close(self):
                    alarms.append(signal.getitimer(signal.ITIMER_REAL)[0])
                    super().close()

            try:
                with patch.object(reader, "STATE", root), patch.object(
                    sqlite3, "connect", lambda *a, **kw: real(*a, **kw, factory=Probe)
                ):
                    reader.capture(root, watchdog=True)
            finally:
                signal.setitimer(signal.ITIMER_REAL, 0)
            self.assertEqual(modes[0][0], "delete")
            self.assertGreater(modes[0][1], 0)
            self.assertEqual(modes[1], ("off", 0))
            self.assertTrue(0 < alarms[0] <= 1.5)
            self.assertEqual(alarms[1:], [0, 0, 0])
            (root/"witness/generation").write_bytes(b"x"*32)
            (root/"generation").unlink()
            with patch.object(reader, "STATE", root), self.assertRaises(SystemExit):
                reader.capture(root)
            self.assertFalse((root/"generation").exists())

    def test_only_the_target_decides(self):
        with tempfile.TemporaryDirectory() as folder:
            (Path(folder)/"store/ledger").mkdir(parents=True)
            with patch.object(reader, "STATE", Path(folder)), patch.object(reader, "check", return_value=0) as check:
                self.assertEqual(reader.main("red", "red.json", "old", "old.json"), 0)
                check.assert_called_once_with("old", "old.json")


def pressure():
    with tempfile.TemporaryDirectory(dir=".") as folder:
        root = Path(folder).resolve()
        for directory in ("store/ledger", "witness", "ledger"):
            (root / directory).mkdir(parents=True)
        (root / "witness/generation").write_bytes(bytes(32))
        path = root / "store/ledger/ledger.sqlite"
        with closing(sqlite3.connect(path)) as db:
            assert db.execute("PRAGMA journal_mode=DELETE").fetchone() == ("delete",)
            db.executescript("CREATE TABLE home(singleton,generation); INSERT INTO home VALUES(1,zeroblob(32)); CREATE TABLE w(x); INSERT INTO w VALUES(0); CREATE TABLE big(b)")
            db.executemany("INSERT INTO big VALUES(zeroblob(1048576))", [()] * 2048)
            db.commit()
        stop = threading.Event()
        times, errors = [], []

        def writer():
            with closing(sqlite3.connect(path, timeout=5)) as db:
                try:
                    while not stop.is_set():
                        start = time.monotonic()
                        db.execute("UPDATE w SET x=x+1")
                        db.commit()
                        times.append(time.monotonic()-start)
                        time.sleep(.01)
                except sqlite3.Error as error:
                    errors.append(str(error))

        thread = threading.Thread(target=writer)
        thread.start()
        start = time.monotonic()
        try:
            with patch.object(reader, "STATE", root):
                reader.capture(root, watchdog=True)
        except SystemExit as error:
            assert "too busy" in str(error)
            print(error)
        finally:
            signal.setitimer(signal.ITIMER_REAL, 0)
            count = len(times)
            time.sleep(.2)
            stop.set()
            thread.join()
        print(path.stat().st_size, "bytes, seconds", time.monotonic()-start, "max", max(times),
              "commits", count, "after", len(times)-count, "errors", errors)
        assert count > 100 and len(times) > count and not errors and max(times) < 2
        with closing(sqlite3.connect(path)) as db:
            assert db.execute("SELECT x FROM w").fetchone() == (len(times),)


if __name__ == "__main__":
    pressure()
