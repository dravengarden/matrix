"""Exercise the kit with a private ledger and no host units."""
import contextlib
from contextlib import closing
import io
import itertools
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from kit import reader

KIT = Path(__file__).parent / "kit"


class Return(unittest.TestCase):
    def test_live_snapshot_includes_wal_and_matching_witness(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root/"store/ledger").mkdir(parents=True)
            (root/"witness").mkdir()
            (root/"witness/generation").write_bytes(b"o"*32)
            (root/"ledger").mkdir()
            db = sqlite3.connect(root/"store/ledger/ledger.sqlite")
            self.addCleanup(db.close)
            db.executescript("PRAGMA journal_mode=WAL; CREATE TABLE home(singleton,generation); CREATE TABLE t(x); INSERT INTO t VALUES(1)")
            db.execute("INSERT INTO home VALUES(1,?)", (b"o"*32,))
            db.commit()
            with patch.object(reader, "STATE", root):
                reader.capture(root)
            db.execute("INSERT INTO t VALUES(2)")
            copy = sqlite3.connect(root/"ledger/ledger.sqlite")
            self.addCleanup(copy.close)
            self.assertEqual(copy.execute("SELECT * FROM t").fetchall(), [(1,)])
            self.assertEqual((root/"generation").read_bytes(), b"o"*32)

    def test_no_older_release_starts_over_a_deletion_that_is_not_finished(self):
        with tempfile.TemporaryDirectory() as tmp:
            file = Path(tmp)/"ledger.sqlite"
            self.assertEqual(reader.unfinished(file), 0)
            with closing(sqlite3.connect(file)) as db:
                db.executescript("CREATE TABLE service_deletions(session,cleaned); INSERT INTO service_deletions VALUES('a',-1),('b',0),('c',1)")
            self.assertEqual(reader.unfinished(file), 1)

        def ask(left, online=True, serving=True, answers=True):
            """What it says with these looks, and how long it waited."""
            now = [0]
            with patch.object(reader, "look", side_effect=left) as look, patch.object(reader, "serving", return_value=serving), \
                 patch.object(reader.time, "monotonic", lambda: now[0]), \
                 patch.object(reader.time, "sleep", lambda seconds: now.__setitem__(0, now[0] + seconds)), \
                 contextlib.redirect_stdout(io.StringIO()) as said:
                return reader.check("old", "old.json", online, answers), look.call_count, now[0], said.getvalue()
        self.assertEqual(ask([0])[:3], (0, 1, 0))
        self.assertEqual(ask([2, 1, 0])[:3], (0, 3, 20))
        self.assertEqual(ask([1, None])[:3], (1, 2, 10))
        # Who does not run or answer finishes nothing. Then the stopped ledger is the place.
        for more, wanted in ((dict(), (1, reader.DELETION_WAIT)), (dict(online=False), (reader.ONLY_DELETIONS, 0)),
                             (dict(serving=False), (0, 0)), (dict(answers=False), (0, 0))):
            code, _, seconds, said = ask(itertools.repeat(1), **more)
            self.assertEqual((code, seconds), wanted, more)
            self.assertIn("1 permanent deletion(s) not finished", said)

    def test_a_newer_release_that_does_not_start_leaves_no_deletion_in_the_way(self):
        """Killed between the decision and the last piece. The reader and the kit are real, the programs are not."""
        def recover(able):
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                (root/"store/ledger").mkdir(parents=True)
                with closing(sqlite3.connect(root/"store/ledger/ledger.sqlite")) as db:
                    db.executescript("CREATE TABLE service_deletions(session,cleaned); INSERT INTO service_deletions VALUES('a',-1)")
                for name in ("new", "old"):
                    (root/"releases"/name).mkdir(parents=True)
                (root/"current").symlink_to("releases/new")
                (root/"step").write_text("switch old new none\n")
                for name in ("service", "service.of-old", "service.to-new"):
                    (root/(name+".json")).write_text("old" if "old" in name else "new")
                (root/"backups").mkdir()
                for name in ("7-.tmpb", "60-.tmpa", "900-.tmpc.needs-newer.checked2-0.zst1P1"):
                    (root/"backups"/f"ledger-without-witness-{name}.sqlite").touch()
                for file in ("recover.sh", "between.sh"):
                    (root/file).write_bytes((KIT/file).read_bytes())
                (root/"reader.py").write_text(f"""
import sys
from pathlib import Path
sys.path.insert(0, {str(KIT)!r})
import reader
ledger = Path({tmp!r})/"store/ledger/ledger.sqlite"
reader.STATE = Path({tmp!r})
reader.look = lambda *_: reader.unfinished(ledger)
reader.serving = lambda: False
args = sys.argv[1:]
sys.exit(reader.check(*args[1:], online=True, answers=args[0] == "--before") if args[0].startswith("--") else reader.main(*args))
""")
                (root/"common.sh").write_text((KIT/"common.sh").read_text()+r"""
E=$ROOT H=$ROOT MARK=$ROOT/step B=$ROOT/backups
id() { echo 0; }
lock() { :; }
systemctl() { :; }
unit_state() { echo inactive; }
page_pending() { return 1; }
signed_out() { :; }
machine_back() { :; }
close_pages() { CLOSER=; }
runs() { [ -e "$H/up" ]; }
health() { runs; }
answers() { runs; }
steady() { runs; }
systemd-run() {
  echo "asked ${*: -1}"
  case "${*: -1}" in *"/releases/$ABLE/"*) ;; *) echo "no room" >&2; return 1;; esac
  command python3 -c 'import sqlite3,sys; db=sqlite3.connect(sys.argv[1]); db.execute("UPDATE service_deletions SET cleaned=0"); db.commit()' "$ROOT/store/ledger/ledger.sqlite"
}
python3() {
  case "$*" in *reader.py*) command python3 "$@"; return;; esac
  echo "install $4"
  bash "$HERE/between.sh" "$4" || return 73
  [ "$4" = old ] || return 1
  ln -sfn releases/old "$H/current"; touch "$H/up"
}
""")
                result = subprocess.run(["bash", root/"recover.sh"], text=True, capture_output=True, env=dict(os.environ, ROOT=tmp, ABLE=able))
                return result, (root/"service.json").read_text(), (root/"step").exists()

        for able in ("new", "old"):
            result, settings, cut = recover(able)
            self.assertEqual((result.returncode, settings, cut), (0, "old", False), result)
            self.assertIn("RETURNED to old", result.stdout)
        result, settings, cut = recover("none")
        self.assertEqual((result.returncode, settings, cut), (3, "new", True), result)
        self.assertNotIn("RETURNED", result.stdout)
        self.assertIn("no room", result.stdout)
        self.assertIn("What a person can do", result.stdout)
        self.assertIn("ledger-without-witness-60-.tmpa.sqlite", result.stdout)

    def run_kit(self, path, mode):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root/"current").symlink_to("releases/new")
            (root/"previous").symlink_to("releases/old")
            for name in ("service", "service.of-old", "service.to-new"):
                (root/(name+".json")).write_text("old" if "old" in name else "new")
            if path == "rolling":
                (root/"step").write_text("rolling old new none\n{}\n")
            if path == "recover":
                (root/"step").write_text("switch old new none\n")
            for file in ("back.sh", "recover.sh", "between.sh"):
                (root/file).write_bytes((KIT/file).read_bytes())
            (root/"common.sh").write_text((KIT/"common.sh").read_text()+r"""
E=$ROOT H=$ROOT MARK=$ROOT/step
id() { echo 0; }
lock() { :; }
systemctl() { :; }
unit_state() { echo inactive; }
page_pending() { return 1; }
window() { :; }
quiet() { :; }
check_workers() { exit 2; }
warn_places() { :; }
check_config() { :; }
health() { [ ! -e "$H/down" ]; }
runs() { health; }
answers() { health; }
steady() { return 1; }
can_return() { echo "read $1"; [ "$MODE" != refuse ]; }
close_pages() { CLOSER=; }
python3() {
    echo "install $4"
    if [ "$4" = old ]; then touch "$H/down"; return 73; fi
    rm -f "$H/down"
}
""")
            result = subprocess.run(["bash", root/("back.sh" if path=="back" else "recover.sh"), *(["old","new"] if path=="back" else [])],
                                    text=True, capture_output=True, env=dict(os.environ,ROOT=tmp,MODE=mode))
            self.assertFalse((root/"down").exists(), result)
            self.assertEqual((root/"service.json").read_text(), "new")
            self.assertIn("read old", result.stdout)
            if path == "back":
                self.assertIn("WARNING", result.stderr)
            self.assertEqual(result.returncode, 2 if path=="back" and mode=="refuse" else 3, result)
            if mode=="refuse":
                self.assertNotIn("install",result.stdout)
            else:
                self.assertIn("install old\ninstall new", result.stdout)
                self.assertIn("Newer release new is answering", result.stderr)
                self.assertTrue((root/"step").exists())

    def test_no_gap_on_refusal_and_restart_on_stopped_reader_failure(self):
        for path in ("back","recover","rolling"):
            for mode in ("refuse","race"):
                with self.subTest(path=path, mode=mode):
                    self.run_kit(path,mode)

    def leaving(self, call, left, signed_out, change=None, runs="new", **more):
        """A kit function with an account that is, or is not, in the next configuration."""
        def config(*names):
            return json.dumps(dict(account=dict(provider_account_id="main", one_sign_in="main"), accounts={
                name + end: dict(provider_account_id=name, one_sign_in=name) for name in names for end in ("", "-far")}))
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ("new", "old"):
                (root/"releases"/name).mkdir(parents=True)
            (root/"current").symlink_to("releases/" + runs)
            (root/"step").write_text("back new old none\n")
            for name in ("service", "service.of-new"):
                (root/(name+".json")).write_text(config("kept", "extra"))
            then = json.loads(config("kept") if left else config("kept", "extra"))
            if change:
                now = dict(then, machines=dict(near="key", far="key"))
                (root/"service.json").write_text(json.dumps(now))
                then = json.loads(json.dumps(now))
                change(then)
            (root/"service.of-old.json").write_text(json.dumps(then))
            return subprocess.run(["bash", "-c", r"""
                . "$KIT/common.sh"; E=$ROOT H=$ROOT MARK=$ROOT/step
                python3() { case "$*" in *reader.py*) echo "reader $*";; *) command python3 "$@";; esac; }
                check_workers() { :; }; check_places() { :; }; cmp() { :; }; answers() { :; }; check_config() { echo "checked $*"; }
                systemd-run() { echo "asked ${*: -3}"; [ "$GONE" = 1 ] || { echo "still signed in" >&2; return 1; }; }
                """ + call], text=True, capture_output=True, env=dict(os.environ, ROOT=tmp, KIT=str(KIT), GONE=str(int(signed_out)), **more))

    def test_an_account_leaves_only_after_its_sign_out(self):
        for call, then in (("can_return old", "reader"), ('settled_ledger old "$E/service.of-old.json"', "reader"),
                           ('preflight new "$E/service.of-old.json"', "checked")):
            with self.subTest(call=call):
                refused = self.leaving(call, True, False)
                self.assertNotEqual(refused.returncode, 0)
                self.assertIn("/releases/new/service/bin/service extra\nstill signed in", refused.stdout)
                self.assertNotIn(then, refused.stdout)
                allowed = self.leaving(call, True, True)
                self.assertEqual(allowed.returncode, 0, allowed)
                self.assertEqual([allowed.stdout.count(text) for text in ("asked", then + " ")], [1, 1])
                kept = self.leaving(call, False, False)
                self.assertEqual((kept.returncode, "asked" in kept.stdout), (0, False), kept)

    def test_a_cut_way_back_asks_the_release_that_knows_the_account(self):
        # Killed after `current` names the release before, which has no such command.
        result = self.leaving('settled_ledger old "$E/service.of-old.json"', True, True, runs="old")
        self.assertEqual(result.returncode, 0, result)
        self.assertIn("/releases/new/service/bin/service extra", result.stdout)

    def test_a_copy_is_gone_before_nobody_can_wipe_it(self):
        def native(then):
            del then["accounts"]["extra-far"], then["accounts"]["extra"]["one_sign_in"]
        def enrolment(then):
            del then["machines"]["far"]
        for change, asked in ((native, ["service extra\n"]), (enrolment, ["extra far\n", "kept far\n", "main far\n"])):
            with self.subTest(change=change.__name__):
                refused = self.leaving("can_return old", False, False, change)
                self.assertNotEqual(refused.returncode, 0)
                self.assertNotIn("reader", refused.stdout)
                allowed = self.leaving("can_return old", False, True, change)
                self.assertEqual(allowed.returncode, 0, allowed)
                self.assertEqual(allowed.stdout.count("asked"), len(asked))
                for line in asked:
                    self.assertIn(line, allowed.stdout)
        forced = self.leaving("can_return old", False, False, native, WITH_COPIES="1")
        self.assertEqual((forced.returncode, "asked" in forced.stdout), (0, False), forced)
        self.assertIn("WARNING: the copies of extra stay", forced.stderr)


if __name__ == "__main__":
    unittest.main()
