"""Run separately on scratch storage with 5 GiB free."""
from contextlib import closing
from pathlib import Path
import signal
import sqlite3
import tempfile
import threading
import time
import unittest
from unittest.mock import patch

from kit import reader


class Copy(unittest.TestCase):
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
        (root / "witness/generation").write_bytes(b"1")
        path = root / "store/ledger/ledger.sqlite"
        with closing(sqlite3.connect(path)) as db:
            assert db.execute("PRAGMA journal_mode=DELETE").fetchone() == ("delete",)
            db.executescript("CREATE TABLE w(x); INSERT INTO w VALUES(0); CREATE TABLE big(b)")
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
