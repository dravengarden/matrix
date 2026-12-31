import contextlib
import importlib.util
import io
import os
from pathlib import Path
import select
import shutil
import sqlite3
from subprocess import PIPE, Popen
import sys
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


class ReaderMetadata(unittest.TestCase):
    def test_newer_requirement_on_both_object_kinds(self):
        with tempfile.TemporaryFile() as cipher, \
                mock.patch.object(upload, "read_back", return_value=False), \
                mock.patch.object(upload.subprocess, "run", return_value=SimpleNamespace(returncode=0, stdout=b"200")) as put:
            for daily in (False, True):
                for newer in (False, True):
                    upload.transfer(cipher, "https://example.invalid/key", "test", b"", "abc", 1,
                                    daily=daily, newer=newer)
                    args = put.call_args.args[0]
                    self.assertEqual("x-amz-meta-matrix-restore: newer-release-required" in args, newer)
                    self.assertIn("If-None-Match: *", args)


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
        first = self.dirs["copies"] / f"ledger-without-witness-{now}-.tmpA00000P{15:020}.sqlite"
        with contextlib.closing(sqlite3.connect(first)) as db:
            db.executescript("CREATE TABLE home(singleton,blocked); INSERT INTO home VALUES(1,1)")
        self.rows = [first]
        for n in range(1, 15):
            path = first.with_name(f"ledger-without-witness-{now - n}-.tmpA{n:05}P{15-n:020}.sqlite")
            shutil.copyfile(first, path)
            self.rows.append(path)

        class Age:
            def __init__(self, _args, stdin, **_):
                self.stdout, self.returncode = stdin, 0

            def __enter__(self):
                return self

            def __exit__(self, *_):
                pass

            def kill(self):
                self.returncode = -9

        self.marked = []

        def transfer(_cipher, url, _region, _auth, _digest, _newest, daily=False, newer=False):
            if newer:
                self.marked.append(url)
            upload.check_timestamp(_newest)
            if any(f"-{path.name.split('-')[3]}-" in url for path in self.broken):
                raise RuntimeError("conditional upload failed")
            self.sent.append(url)

        def check_ledger(path):
            with contextlib.closing(sqlite3.connect(path)) as db:
                if db.execute("PRAGMA integrity_check(1)").fetchone() != ("ok",):
                    raise RuntimeError("damaged copy")

        for patch in (
            mock.patch.object(upload, "check_ledger", check_ledger),
            mock.patch.object(upload, "BACKUPS", self.dirs["copies"]),
            mock.patch.object(upload, "settings", lambda: ([], "b", "hourly/", "daily/", "r", b"")),
            mock.patch.object(upload, "transfer", transfer),
            mock.patch.object(upload.subprocess, "Popen", Age),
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

    def packed(self, number, raw):
        from compression import zstd
        import hashlib
        stamp = time.time_ns() // 1_000_000 - 100000 + number
        path = upload.BACKUPS / f"ledger-without-witness-{stamp}-.tmpCheck.zst1P{number:020}.sqlite"
        with contextlib.closing(sqlite3.connect(path)) as db:
            db.execute(f'CREATE TABLE "{upload.FORMAT}"(part INTEGER PRIMARY KEY, data BLOB NOT NULL) STRICT')
            db.executemany(f'INSERT INTO "{upload.FORMAT}" VALUES(?,?)',
                           [(0, hashlib.sha256(raw).digest()), (1, zstd.compress(raw))])
            db.commit()
        return path

    def test_old_index_damage_never_counts_as_two_restorable_copies(self):
        for row in self.rows[1:]:
            row.unlink()
        plain = self.rows[0]
        # Give the two intact files the oldest numbers.
        now = time.time_ns() // 1_000_000
        plain = plain.rename(plain.with_name(f"ledger-without-witness-{now-200000}-.tmpOldP{1:020}.sqlite"))
        with contextlib.closing(sqlite3.connect(plain)) as db:
            db.executescript("CREATE TABLE deliveries(recipient);"
                             "CREATE INDEX deliveries_recipient ON deliveries(recipient);"
                             "INSERT INTO deliveries VALUES('reviewrecipient')")
            start, = db.execute("SELECT (rootpage-1)*(SELECT page_size FROM pragma_page_size)"
                                " FROM sqlite_schema WHERE name='deliveries_recipient'").fetchone()
        packed = self.packed(2, plain.read_bytes())
        bad = bytearray(plain.read_bytes())
        bad[bad.index(b"reviewrecipient", start)] ^= 1
        for copy in (self.packed(3, bad), self.packed(4, bad)):
            with self.assertRaisesRegex(RuntimeError, "damaged copy"):
                upload.valid(copy)
        with mock.patch.object(upload, "SPACE", 0):
            self.assertIn("cannot inspect", self.run_unit())
        self.assertTrue(self.remote(plain) and self.remote(packed))
        self.assertEqual(len([url for url in self.sent if "hourly/" in url]), 2)
        self.assertTrue(upload.valid(plain))
        self.assertTrue(upload.valid(packed))
        # The legacy plain image follows exactly the same index check.
        broken = plain.with_name(plain.name.replace("Old", "Broken"))
        broken.write_bytes(bad)
        with self.assertRaisesRegex(RuntimeError, "damaged copy"):
            upload.valid(broken)

    def damaged_newest(self, count):
        raw = self.rows[0].read_bytes()
        for path in self.rows:
            path.unlink()
        good = [self.packed(i, raw) for i in range(1, count + 1)]
        last = self.packed(count + 1, raw)
        digest = upload.file_digest(last)
        bad = last.rename(last.with_name(last.name.replace(".zst1", f".checked2-{digest}.zst1")))
        self.assertTrue(upload.valid(bad))
        with contextlib.closing(sqlite3.connect(bad)) as db:
            db.execute(f'UPDATE "{upload.FORMAT}" SET data=zeroblob(32) WHERE part=0')
            db.commit()
        return good, bad

    def test_two_good_copies_allow_reclaiming_a_damaged_preproof_container(self):
        raw = self.rows[0].read_bytes()
        for path in self.rows:
            path.unlink()
        good = [self.packed(n, raw) for n in (1, 2)]
        bad = self.packed(3, raw)
        self.assertTrue(upload.valid(bad))
        with contextlib.closing(sqlite3.connect(bad)) as db:
            db.execute(f'UPDATE "{upload.FORMAT}" SET data=zeroblob(32) WHERE part=0')
            db.commit()
        (upload.BACKUPS / "room").write_text(str(1 << 50))
        self.assertIn("Removing damaged backup", self.run_unit())
        self.assertFalse(bad.exists())
        self.assertTrue(all(p.exists() and self.remote(p) for p in good))

    def test_one_good_copy_does_not_authorize_discarding_damage(self):
        good, bad = self.damaged_newest(1)
        (upload.BACKUPS / "room").write_text(str(1 << 50))
        self.assertIn("no room", self.run_unit())
        self.assertTrue(bad.exists() and good[0].exists())
        self.assertTrue(self.remote(good[0]))

    def test_old_checked_digest_cannot_bypass_expanded_check(self):
        raw = self.rows[0].read_bytes()
        packed = self.packed(1, raw)
        digest = upload.file_digest(packed)
        named = packed.rename(packed.with_name(packed.name.replace(".zst1", f".checked1-{digest}.zst1")))
        (self.dirs["cache"] / ("checked1-" + named.name)).write_text(digest)
        with mock.patch.object(upload, "check_ledger", side_effect=RuntimeError("bad index")):
            with self.assertRaisesRegex(RuntimeError, "bad index"):
                upload.valid(named)

    def test_old_uninspectable_plain_file_does_not_block_a_good_upload(self):
        old = self.rows[-1]
        with contextlib.closing(sqlite3.connect(old)) as db:
            db.executescript("UPDATE home SET blocked=0")
        self.assertIn(old.name, self.run_unit())
        self.assertTrue(old.exists() and not self.remote(old))
        self.assertTrue(self.remote(self.rows[0]))

    def test_damaged_newest_of_97_is_held_while_96_upload(self):
        good, bad = self.damaged_newest(96)
        marker = self.dirs["state"] / bad.name
        marker.touch()
        for _ in range(2):
            self.assertIn("Set apart " + bad.name, self.run_unit())
            self.assertTrue(bad.exists() and marker.exists())
            self.assertFalse(self.remote(bad))
            self.assertTrue(all(self.remote(path) for path in good))

    def test_damaged_newest_frees_room_before_any_good_copy(self):
        raw = self.rows[0].read_bytes()
        good, bad = self.damaged_newest(3)
        marker = self.dirs["state"] / bad.name
        marker.touch()
        upload.proof(good[0]).write_text(upload.identity(good[0].stat()))
        needed = upload.RESERVE + (64 << 20)
        self.disk(needed - 8192 + sum(p.stat().st_size for p in good + [bad]), needed)
        said = self.run_unit()
        self.assertIn(bad.name, said)
        self.assertFalse(bad.exists() or marker.exists())
        self.assertTrue(all(p.exists() for p in good))
        self.assertTrue(self.remote(good[-1]))
        self.assertGreaterEqual(upload.shutil.disk_usage(upload.BACKUPS).free, needed)
        fresh = self.packed(5, raw)
        self.assertEqual(self.run_unit(), "")
        self.assertTrue(self.remote(fresh))

    def test_damaged_oldest_of_97_stays_apart_and_the_rest_transfer(self):
        raw = self.rows[0].read_bytes()
        for path in self.rows:
            path.unlink()
        old, *others = (self.packed(i, raw) for i in range(1, 98))
        with contextlib.closing(sqlite3.connect(old)) as db:
            db.execute(f'UPDATE "{upload.FORMAT}" SET data=zeroblob(32) WHERE part=0')
            db.commit()
        before = old.read_bytes()
        pending = self.dirs["state"] / old.name
        pending.touch()
        for _ in range(2):
            self.assertIn("Set apart " + old.name, self.run_unit())
            self.assertEqual(old.read_bytes(), before)
            self.assertTrue(pending.exists())
            self.assertFalse(self.remote(old))
            self.assertTrue(all(self.remote(path) for path in others))

    def test_writer_failure_protects_older_files_under_both_retention_passes(self):
        (upload.BACKUPS / "backup-result").write_text("could not publish a verified restorable copy")
        (upload.BACKUPS / "room").write_text(str(1 << 50))
        before = self.here()
        self.assertIn("older copies protected", self.run_unit())
        self.assertEqual(before, self.here())
        self.assertTrue(all(self.remote(path) for path in self.rows))

    def test_digest_binds_import_and_publication_checks(self):
        path = self.rows[0]
        packed = self.packed(101, path.read_bytes())
        digest = upload.file_digest(packed)
        named = packed.rename(packed.with_name(packed.name.replace(".zst1", f".checked2-{digest}.zst1")))
        with mock.patch.object(upload, "check_ledger", wraps=upload.check_ledger) as check:
            for _ in range(2):
                self.assertTrue(upload.valid(named))
                self.assertTrue(upload.valid(path))
            self.assertEqual(check.call_count, 1)
            for copy in (named, path):
                with copy.open("ab") as out:
                    out.write(b"changed")
                with self.assertRaisesRegex(RuntimeError, "read-back mismatch"):
                    upload.valid(copy)

    def test_zstd_last_block_must_match_before_upload_or_emergency_removal(self):
        from compression import zstd
        import hashlib

        first = self.rows[0]
        raw = first.read_bytes() + bytes(upload.CHUNK)
        packed = first.with_name(first.name.replace("P000", ".zst1P000"))
        first.unlink()
        with contextlib.closing(sqlite3.connect(packed)) as db:
            db.execute(f'CREATE TABLE "{upload.FORMAT}" (part INTEGER PRIMARY KEY, data BLOB NOT NULL) STRICT')
            insert = f'INSERT INTO "{upload.FORMAT}" VALUES(?,?)'
            db.executemany(insert, [(0, hashlib.sha256(raw).digest()),
                                    (1, zstd.compress(raw[:upload.CHUNK])),
                                    (2, zstd.compress(raw[upload.CHUNK:]))])
            db.commit()
            self.assertTrue(upload.valid(packed))
            for block in [zstd.compress(b"other"), b"cut", zstd.compress(b"x") * 2]:
                db.execute(f'UPDATE "{upload.FORMAT}" SET data=? WHERE part=2', (block,))
                db.commit()
                self.assertIn("Set apart", self.run_unit())
                self.assertTrue(packed.exists())
                self.assertFalse(self.remote(packed))
                self.assertTrue(self.remote(self.rows[1]))

    def test_ciphertext_read_back_must_match_before_sending(self):
        before = self.here()
        with mock.patch.object(upload.hashlib, "file_digest") as digest:
            digest.return_value.hexdigest.return_value = "different"
            self.assertIn("ciphertext read-back mismatch", self.run_unit())
        self.assertFalse(self.sent)
        self.assertEqual(self.here(), before)

    def test_copies_between_two_runs_reach_the_remote_side_before_they_go(self):
        self.assertEqual(self.run_unit(), "")
        self.assertEqual(self.here(), {path.name for path in self.rows[:12]})
        for path in self.rows[12:]:
            self.assertTrue(self.remote(path), path.name)
        self.assertEqual(set(self.dirs["state"].iterdir()),
                         {upload.proof(path) for path in self.rows[:12]})
        # The next run has nothing to repeat for them.
        before = len(self.sent)
        self.assertEqual(self.run_unit(), "")
        self.assertEqual(len(self.sent), before + 2)

    def test_a_copy_that_cannot_be_sent_stays_and_says_so(self):
        self.broken = {self.rows[13]}
        said = self.run_unit()
        self.assertIn(f"Kept {self.rows[13].name} - conditional upload failed", said)
        self.assertIn("1 local copies are not in remote storage and were kept", said)
        self.assertEqual(self.here(), {p.name for p in (*self.rows[:12], self.rows[13])})

    def test_without_space_nothing_unproven_goes(self):
        full = SimpleNamespace(free=self.rows[0].stat().st_size + (17 << 20) + upload.RESERVE)
        def usage(_):
            # Room for the newest one only.
            return full if not self.sent else SimpleNamespace(free=upload.RESERVE)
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

    def disk(self, total, needed=0):
        """A disk that holds nothing but the copies, and how much the next one needs."""
        if needed:
            (self.dirs["copies"] / "room").write_text(str(needed))

        def usage(_):
            used = sum(p.stat().st_size for p in self.dirs["copies"].iterdir() if p.name != "room")
            return SimpleNamespace(free=total - used)
        patch = mock.patch.object(upload.shutil, "disk_usage", usage)
        patch.start()
        self.addCleanup(patch.stop)

    def age_all(self, hours):
        """The clock goes on, no new copy is made."""
        now = time.time_ns() + hours * 3_600_000_000_000
        patch = mock.patch.object(upload.time, "time_ns", lambda: now)
        patch.start()
        self.addCleanup(patch.stop)

    def test_encryption_stops_before_the_space_of_running_turns(self):
        with self.rows[0].open("ab") as file:
            file.truncate(8 << 20)
        with contextlib.closing(sqlite3.connect(self.rows[0])) as db:
            db.execute("PRAGMA user_version=1")
        size = self.rows[0].stat().st_size
        # Not even begun: what was enough before left 16 MiB.
        for free in (size + (17 << 20), size + (16 << 20) + upload.RESERVE - 1):
            with mock.patch.object(upload.shutil, "disk_usage", lambda _: SimpleNamespace(free=free)):
                self.assertIn("insufficient space", self.run_unit())
        # Another writer takes the space meanwhile.
        left = [size + (17 << 20) + upload.RESERVE] * 3 + [upload.RESERVE + (3 << 20), upload.RESERVE]
        written = []
        real = tempfile.TemporaryFile

        def staged(**kwargs):
            written.append(real(**kwargs))
            return contextlib.nullcontext(written[0])
        with (mock.patch.object(upload.shutil, "disk_usage",
                                lambda _: SimpleNamespace(free=left.pop(0) if len(left) > 1 else left[0])),
              mock.patch.object(upload.tempfile, "TemporaryFile", staged)):
            self.assertIn("insufficient space", self.run_unit())
        with written[0] as file:
            self.assertEqual(os.fstat(file.fileno()).st_size, 1 << 20)
        self.assertEqual(self.sent, [])
        self.assertEqual(self.here(), {path.name for path in self.rows})

    def test_an_outage_leaves_room_and_the_backup_goes_on_by_itself(self):
        size = self.rows[0].stat().st_size
        self.broken = set(self.rows)
        # The service skips its copies and the newest becomes stale.
        self.disk(upload.RESERVE + 17 * size, needed=upload.RESERVE + 10 * size)
        self.age_all(4)
        marker = self.dirs["state"] / self.rows[14].name
        marker.touch()
        said = self.run_unit()
        gone = self.rows[7:]
        self.assertEqual(self.here() - {"room"}, {p.name for p in self.rows[:7]})
        for path in gone:
            self.assertIn(f"Given up {path.name} - it never fully reached remote storage", said)
        self.assertIn("8 local copies were given up before they were sent", said)
        self.assertIn("over three hours old", said)
        self.assertFalse(marker.exists())
        # There is room again: the service makes the next copy and the store answers.
        now = upload.time.time_ns() // 1_000_000
        fresh = self.rows[0].with_name(f"ledger-without-witness-{now}-.tmpB0P00000000000000000016.sqlite")
        shutil.copyfile(self.rows[0], fresh)
        self.broken = set()
        (self.dirs["copies"] / "room").write_text("0")
        with mock.patch.object(upload.shutil, "disk_usage", lambda _: SimpleNamespace(free=1 << 40)):
            self.assertEqual(self.run_unit(), "")
        self.assertTrue(self.remote(fresh))

    def test_the_two_newest_good_copies_never_go(self):
        self.rows[0].write_bytes(b"truncated")
        self.disk(100 << 20, needed=1 << 40)
        said = self.run_unit()
        self.assertEqual(self.here() - {"room"}, {p.name for p in self.rows[1:3]})
        self.assertIn("no room for the next local copy", said)
        for path in self.rows:
            path.write_bytes(b"truncated")
        self.assertIn("read-back mismatch", self.run_unit())
        for path in self.rows:
            upload.receipt(path).unlink(missing_ok=True)
        self.assertIn("no room for the next local copy", self.run_unit())
        self.assertEqual(self.here() - {"room"}, {p.name for p in self.rows})

    def test_a_copy_in_remote_storage_goes_first(self):
        size = self.rows[0].stat().st_size
        upload.proof(self.rows[5]).write_text(upload.identity(self.rows[5].lstat()))
        upload.proof(self.rows[6]).write_text(upload.identity(self.rows[6].lstat()))
        # Its daily copy is still missing.
        (self.dirs["state"] / self.rows[6].name).touch()
        self.broken = set(self.rows)
        self.disk(upload.RESERVE + 17 * size, needed=upload.RESERVE + 4 * size)
        said = self.run_unit()
        self.assertIn(f"Removed {self.rows[5].name} - it is in remote storage", said)
        self.assertIn("1 local copies were given up", said)
        self.assertEqual(self.here() - {"room"},
                         {p.name for p in self.rows if p not in (self.rows[5], self.rows[14])})

    def test_a_long_outage_is_bounded_on_a_large_disk(self):
        self.broken = set(self.rows)
        with mock.patch.object(upload, "KEEP", 5):
            said = self.run_unit()
        self.assertEqual(self.here(), {p.name for p in self.rows[:10]})
        self.assertIn("5 local copies were given up", said)
        self.assertIn("conditional upload failed", said)

    def test_request_skips_disappeared_copy(self):
        spec = importlib.util.spec_from_file_location("request", Path(__file__).with_name("backup-request.py"))
        request = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(request)
        (upload.BACKUPS / "backup-result").write_text("ok")
        gone = upload.BACKUPS / "gone"
        with mock.patch.object(Path, "glob", return_value=[gone, self.rows[0]]), \
                mock.patch.object(request.subprocess, "run", side_effect=AssertionError):
            request.request(upload.BACKUPS, "never")

    def test_cleanup_abandoned_python_expansion(self):
        old = upload.BACKUPS / ".tmpa_b9x"
        old.touch()
        os.utime(old, (1, 1))
        self.assertEqual("", self.run_unit())
        self.assertFalse(old.exists())

    def test_held_old_copy_does_not_stop_reclaim_of_independent_surplus(self):
        self.pressure(4)
        real = upload.valid

        def inspect(path):
            if path == self.rows[3]:
                raise OSError("storage unavailable")
            return real(path)

        with mock.patch.object(upload, "valid", inspect):
            said = self.run_unit()
        self.assertIn("cannot inspect", said)
        self.assertIn("Given up " + self.rows[2].name, said)
        self.assertTrue(all(self.rows[i].exists() for i in [0, 1, 3]))

    def test_newer_reader_copies_upload_but_do_not_displace_current_pair(self):
        import hashlib
        raw = self.rows[0].read_bytes()
        for row in self.rows:
            row.unlink()
        files = []
        for number in range(1, 6):
            path = self.packed(number, raw)
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            label = ".needs-newer" if number > 3 else ""
            files.append(path.rename(path.with_name(path.name.replace(".zst1", f"{label}.checked2-{digest}.zst1"))))
        with mock.patch.object(upload, "SPACE", 1):
            self.assertIn("too many local copies", self.run_unit())
        self.assertEqual(self.here(), {p.name for p in files[1:]})
        self.assertTrue(all(self.remote(p) for p in files[1:]))
        self.assertEqual(len(self.marked), 3)  # two hourly, one daily
        with mock.patch.object(upload, "KEEP", 3):
            self.assertEqual("", self.run_unit())
        self.assertEqual(self.here(), {p.name for p in files[1:]})

    def pressure(self, count=3):
        for path in self.rows[count:]:
            path.unlink()
        self.rows = self.rows[:count]
        self.broken = set(self.rows)
        used = sum(p.stat().st_size for p in self.rows)
        self.disk(upload.RESERVE + used, needed=upload.RESERVE + 4096)

    def last_message(self, path):
        with contextlib.closing(sqlite3.connect(path)) as db:
            db.executescript("CREATE TABLE latest(message); INSERT INTO latest VALUES('only copy')")
        self.assertTrue(upload.valid(path))

    def change_name(self, index, stamp, sequence):
        path = self.rows[index]
        target = path.with_name(f"ledger-without-witness-{stamp}-.tmpNew123P{sequence:020}.sqlite")
        self.rows[index] = path.rename(target)
        self.broken.add(target)
        return target

    def check_held(self, reason):
        before = self.here()
        said = self.run_unit()
        self.assertEqual(before, self.here())
        self.assertNotIn("Given up", said)
        self.assertIn(reason, said)

    def test_clock_back_97_copies_with_space(self):
        now = time.time_ns() // 1_000_000
        for n in range(16, 98):
            p = self.rows[0].with_name(f"ledger-without-witness-{now+n*1000}-.tmpMore12P{n:020}.sqlite")
            shutil.copyfile(self.rows[0], p)
            self.rows.append(p)
        newest = self.change_name(-1, now - HOUR, 97)
        self.last_message(newest)
        self.check_held("future")
        self.assertFalse(self.sent)

    def test_caught_up_clock_with_damage_and_shortage(self):
        self.pressure(4)
        self.rows[1].write_bytes(b"truncated")
        newest = self.change_name(0, time.time_ns() // 1_000_000 - HOUR, 15)
        self.last_message(newest)
        self.check_held("clock went back")

    def test_future_without_inversion(self):
        self.pressure()
        self.change_name(0, time.time_ns() // 1_000_000 + HOUR, 15)
        self.check_held("future")

    def test_clock_reversal_fails_even_before_space_runs_short(self):
        self.change_name(0, time.time_ns() // 1_000_000 - HOUR, 15)
        self.check_held("clock went back")
        self.assertFalse(self.sent)

    def test_equal_clock(self):
        self.pressure()
        self.change_name(0, self.rows[1].name.split("-")[3], 15)
        self.check_held("equal")

    def test_duplicate_publication_number(self):
        self.pressure()
        self.change_name(0, self.rows[0].name.split("-")[3], 14)
        self.check_held("duplicate")

    def test_legacy_copy_can_upload_but_cannot_be_abandoned(self):
        self.pressure()
        old = self.rows[-1]
        legacy = old.rename(old.with_name(old.name.split("P")[0] + ".sqlite"))
        self.check_held("no room for the next local copy")
        self.broken.clear()
        (upload.BACKUPS / "room").write_text("0")
        for path in self.rows[:2]:
            path.unlink()
        with mock.patch.object(upload.shutil, "disk_usage", return_value=SimpleNamespace(free=1 << 40)):
            self.assertEqual(self.run_unit(), "")
        self.assertTrue(self.remote(legacy))

    def test_legacy_clock_faults_do_not_displace_numbered_copies(self):
        self.pressure(6)
        future = time.time_ns() // 1_000_000 + HOUR
        legacy = [p.rename(p.with_name(f"ledger-without-witness-{future}-.tmpOld{n}.sqlite"))
                  for n, p in enumerate(self.rows[4:])]
        (upload.BACKUPS / "room").write_text(str(1 << 40))
        said = self.run_unit()
        self.assertIn("Given up", said)
        self.assertEqual(self.here() - {"room"}, {p.name for p in self.rows[:2] + legacy})
        self.broken.clear()
        (upload.BACKUPS / "room").write_text("0")
        self.disk(1 << 40)
        self.assertEqual(self.run_unit(), "")
        self.assertTrue(self.remote(self.rows[0]))
        self.assertFalse(self.remote(legacy[0]))

    def test_legacy_with_equal_times_needs_individual_proof_and_finished_daily(self):
        self.pressure(7)
        stamp = self.rows[0].name.split("-")[3]
        verified, pending, unknown = [
            p.rename(p.with_name(f"ledger-without-witness-{stamp}-.tmpOld{n}.sqlite"))
            for n, p in enumerate(self.rows[4:])
        ]
        for path in (verified, pending):
            upload.proof(path).write_text(upload.identity(path.stat()))
        (self.dirs["state"] / pending.name).touch()
        upload.proof(unknown).write_text(upload.identity(verified.stat()))
        (upload.BACKUPS / "room").write_text(str(1 << 40))
        said = self.run_unit()
        self.assertIn("Removed " + verified.name, said)
        self.assertEqual(self.here() - {"room"},
                         {p.name for p in self.rows[:2] + [pending, unknown]})

    def test_stale_backlog_is_uploaded_newest_first_even_inside_retention(self):
        self.age_all(5)
        self.assertIn("over three hours old", self.run_unit())
        self.assertEqual([u.split("-")[3] for u in self.sent if "hourly/" in u],
                         [p.name.split("-")[3] for p in self.rows])
        self.assertEqual(self.here(), {p.name for p in self.rows[:12]})

    def large_outage(self, legacy_count, with_proof=False, stalled=False):
        # Real sparse SQLite files. Charge logical size to the model disk.
        mib = 1 << 20
        size = 600 * mib
        packed = size + size // 50 + 8 * mib
        needed = upload.RESERVE + size + 2 * packed + packed // 100 + 16 * mib
        (upload.BACKUPS / "room").write_text(str(needed))
        data = self.rows[0].read_bytes()
        for path in self.rows:
            path.unlink()
        start = time.time_ns() // 1_000_000
        clock = mock.patch.object(upload.time, "time_ns", lambda: (start + hour * HOUR) * 1_000_000)
        clock.start()
        self.addCleanup(clock.stop)

        def publish(n, at=None):
            stamp = start + (n if at is None else at) * HOUR
            suffix = f"P{n:020}" if n > 0 else ""
            path = upload.BACKUPS / f"ledger-without-witness-{stamp}-.tmpCopy01{suffix}.sqlite"
            with path.open("wb") as f:
                f.write(data)
                f.truncate(size)
            return path

        legacy = [publish(-n) for n in range(legacy_count)]
        if with_proof:
            for path in legacy:
                upload.proof(path).write_text(upload.identity(path.stat()))
        self.disk((22 << 30) + legacy_count * size)
        def free():
            return upload.shutil.disk_usage(upload.BACKUPS).free

        # Keep actual staging checks and SQLite validation. Fake encryption
        # produces only a few bytes, regardless of the logical input size.
        age = upload.subprocess.Popen

        def small(*args, **kwargs):
            proc = age(*args, **kwargs)
            kwargs["stdin"].seek(0, os.SEEK_END)
            proc.stdout = io.BytesIO(b"cipher")
            return proc

        numbered = []
        with (mock.patch.object(upload.subprocess, "Popen", small),
              mock.patch.object(upload, "file_digest", lambda p: str(p.stat().st_size))):
            for hour in range(1, 61):
                # A stalled upgrade was filled under the previous room estimate.
                old_room = upload.RESERVE + 2 * size + size // 50 + 32 * mib
                if free() >= (old_room if stalled else needed):
                    numbered.append(publish(hour))
                self.broken = set(legacy + numbered)
                if not stalled:
                    self.assertTrue(self.run_unit())
                    self.assertTrue(all(p.exists() for p in numbered[-2:]))
                    if not with_proof:
                        self.assertTrue(all(p.exists() for p in legacy))
            self.assertFalse(self.sent)
            if stalled:
                # A machine upgraded after the old uploader had already wedged.
                self.assertEqual((len(numbered), free() // mib), (34, 2128))
            else:
                self.assertEqual(len(numbered), 60)
                self.assertEqual(len(self.here() - {"room"}), 6)
                if with_proof:
                    self.assertFalse(any(p.exists() for p in legacy))
            self.broken.clear()
            hour = 61
            said = self.run_unit()
            self.assertTrue(self.remote(numbered[-1]), said)
            if stalled:
                self.assertIn("over three hours old", said)
            else:
                self.assertEqual(said, "")
            for p in legacy:
                self.assertTrue(with_proof or self.remote(p))
            self.assertGreaterEqual(free(), needed)
            hour += 1
            fresh = publish(len(numbered) + 1, at=hour)
            self.assertEqual(self.run_unit(), "")
            self.assertTrue(self.remote(fresh))
            self.assertEqual(len(self.here() - {"room"}), 3)

    def test_sixty_hour_outage_after_upgrade(self):
        self.large_outage(3)

    def test_sixty_hour_outage_one_legacy_copy(self):
        self.large_outage(1)

    def test_sixty_hour_outage_with_legacy_proofs(self):
        self.large_outage(3, with_proof=True)

    def test_recovers_from_already_stalled_upgrade(self):
        self.large_outage(3, stalled=True)

    def test_operational_error_on_newest(self):
        self.last_message(self.rows[0])
        self.pressure()
        real = upload.valid

        def inspect(path):
            if path == self.rows[0]:
                raise sqlite3.OperationalError("read failed")
            return real(path)

        with mock.patch.object(upload, "valid", inspect):
            self.check_held("cannot inspect")

    @unittest.skipIf(os.geteuid() == 0, "root can open mode 000")
    def test_unreadable_newest(self):
        self.last_message(self.rows[0])
        self.pressure()
        self.rows[0].chmod(0)
        self.check_held("cannot inspect")

    def test_read_error_on_second_copy_after_one_proven_corrupt(self):
        self.pressure(4)
        self.rows[0].write_bytes(b"truncated")
        (upload.BACKUPS / "room").write_text(str(1 << 40))
        real = upload.valid

        def inspect(path):
            if path == self.rows[1]:
                raise OSError("storage unavailable")
            return real(path)

        with mock.patch.object(upload, "valid", inspect):
            self.check_held("cannot inspect")

    def test_unexpected_home_is_not_sqlite_damage(self):
        self.pressure()
        with contextlib.closing(sqlite3.connect(self.rows[0])) as db:
            db.executescript("UPDATE home SET blocked=0")
        self.check_held("cannot inspect")

    def test_give_up_reaches_pipe_before_hung_transfer_is_terminated(self):
        script = """
import importlib.util, os, signal, sys
spec = importlib.util.spec_from_file_location("upload", sys.argv[1])
u = importlib.util.module_from_spec(spec)
spec.loader.exec_module(u)
u.BACKUPS = u.Path(sys.argv[2])
u.KEEP = 7
u.check_ledger = lambda path: None
def hang(*args):
    print("waiting", file=sys.stderr, flush=True)
    signal.pause()
u.send = hang
u.main()
"""
        # Use the real isolated interpreter and buffered pipe, like the unit.
        with Popen([sys.executable, "-I", "-B", "-c", script, upload.__file__,
                               self.dirs["copies"]], stdout=PIPE,
                              stderr=PIPE, text=True) as p:
            try:
                self.assertTrue(select.select([p.stderr], [], [], 10)[0])
                self.assertEqual(p.stderr.readline().strip(), "waiting")
            finally:
                p.terminate()
                output, _ = p.communicate(timeout=5)
        self.assertFalse(self.rows[-1].exists())
        self.assertIn("Given up " + self.rows[-1].name, output)


if __name__ == "__main__":
    unittest.main()
