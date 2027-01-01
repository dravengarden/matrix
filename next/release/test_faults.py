"""One broken session: told when it was broken before the release, a reason to go back when it is new."""
import contextlib
import io
import json
import re
import sqlite3
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).parent))
import page
from kit import faults
from kit.counts import sessions

JOIN = Path(__file__).parents[1] / "crates/service-core/src"
GOOD = json.dumps(dict(owner={"Person": "owner"}, provider="codex", digest="d", creation="c"))


def ledger(**records):
    db = sqlite3.connect(":memory:")
    db.executescript("""CREATE TABLE service_sessions(session,registration); CREATE TABLE service_tree_names(name);
        CREATE TABLE service_begin(session); CREATE TABLE service_end(session); CREATE TABLE service_ops(session);
        CREATE TABLE link_views(session,body); CREATE TABLE automations(id,state,every_ms);""")
    for name, (registration, view) in records.items():
        db.execute("INSERT INTO service_sessions VALUES(?,?)", (name, registration.encode()))
        db.execute("INSERT INTO link_views VALUES(?,?)", (name, view.encode()))
    return db


def health(*names, whole=()):
    answer = dict(blocked=False, machine_away_since_ms={"first": None})
    if names or whole:
        answer["dispatch_faults"] = dict(sessions=len(names), steps=["line", *whole], marks=[faults.mark(n) for n in names], whole=list(whole))
    return answer


class Faults(unittest.TestCase):
    def check(self, before, *answers, log=""):
        """The faults that the release tool finds, and what it prints."""
        answers = list(answers)

        def run(cmd, **_):
            if not cmd[-1].endswith("healthz"):
                return Mock(returncode=0, stdout=b"page")
            return Mock(returncode=0, stdout=json.dumps(answers.pop(0) if len(answers) > 1 else answers[0]).encode())
        out = io.StringIO()
        with tempfile.TemporaryDirectory() as tmp, patch.object(page.subprocess, "run", run), patch.object(page.time, "sleep"), \
                patch.object(page, "asked", lambda command: log), \
                patch.object(page, "counts", lambda: {k: v and dict(v) for k, v in before.items()}), contextlib.redirect_stdout(out):
            for name in ("index.html", "sw.js"):
                (Path(tmp) / name).write_bytes(b"page")
            return page.healthy(Path(tmp), before), out.getvalue()

    def test_a_new_broken_session_is_a_fault(self):
        bad, _ = self.check({"n-a": {}, "n-b": {}}, health("n-b"))
        self.assertEqual(len(bad), 1, bad)
        self.assertIn(faults.mark("n-b"), bad[0])

    def test_one_that_was_broken_before_is_only_told(self):
        # The release before may have no such field. Its ledger copy tells it.
        for bad_row in (("no record", '{"binding":{}}'), ("{}", '{"binding":{}}'), (GOOD, "no record")):
            before = sessions(ledger(**{"n-a": (GOOD, '{"binding":{}}'), "n-b": bad_row}))
            bad, out = self.check(before, health("n-b"))
            self.assertEqual(bad, [])
            self.assertIn("WARNING left out since before the release", out)
            bad, _ = self.check(before, health("n-a", "n-b"))
            self.assertEqual(len(bad), 1, "another one")
            self.assertEqual(self.check(before, health())[0], [], "and it may heal")

    def test_what_only_the_service_knew_before_counts_too(self):
        with patch.object(page, "counts", lambda: {"n-a": {}, "n-b": {}, "n-gone": None}), \
                patch.object(page, "told", lambda: json.dumps(health("n-b")).encode()):
            before = page.before_change()
        self.assertEqual(self.check(before, health("n-b"))[0], [])
        self.assertEqual(len(self.check(before, health("n-a"))[0]), 1)

    def test_a_step_that_fails_for_all_is_always_a_fault(self):
        bad, _ = self.check({}, health(whole=["recover"]))
        self.assertIn("recover", bad[0])

    def test_a_single_moment_is_none(self):
        self.assertEqual(self.check({"n-b": {}}, health("n-b"), health())[0], [])

    def test_a_schedule_is_named_once_and_never_missed(self):
        db = ledger()
        db.execute("INSERT INTO automations VALUES('odd','active',0)")
        before = sessions(db)
        self.assertEqual(page.known(before), {faults.mark("automation:odd")})
        self.assertEqual(list(page.lost(before, {})), [])

    def test_the_log(self):
        lines = ["Dispatch left n-b out at reload: unreadable", "Dispatch could not finish recover", "Machine recovery pending",
                 "Machine recovery pending", "Machine recovery pending", "Dispatch left n-a out at line: storage", "Credential 3 refreshed by hawk"]
        new, old = faults.read(lines, {faults.mark("n-b")})
        self.assertEqual(new, ["3 times: Machine recovery pending", "1 times: Dispatch left n-a out at line: storage"])
        self.assertEqual(old, ["1 times: Dispatch left n-b out at reload: unreadable", "1 times: Dispatch could not finish recover"])
        self.assertEqual(len(self.check({}, health(), log="\n".join(lines[2:5]))[0]), 1)
        self.assertEqual(self.check({}, health(), log=lines[2])[0], [])

    def test_the_service_writes_these_lines(self):
        """The words live in two places. None may look like an error of a program to a watch that only searches for that."""
        said = [line for file in ("join/apart.rs", "host/storage.rs")
                for line in re.findall(r'eprintln!\("((?:Dispatch|Machine recovery)[^"]*)"', (JOIN / file).read_text())]
        self.assertEqual(len(said), 3, said)
        for line in said:
            for name, value in (("{session}", "n-b"), ("{step}", "reload"), ("{kind}", "storage")):
                line = line.replace(name, value)
            self.assertIsNotNone(faults.kind(line), line)
            self.assertNotRegex(line, r"(?i)\berror\b|\bpanic")


if __name__ == "__main__":
    unittest.main()
