"""One broken session: told when it was broken before the release, a reason to go back when it is new."""
import contextlib
import io
import json
import os
import re
import sqlite3
import subprocess
import sys
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).parent))
import page
from kit import faults
from kit.counts import sessions

JOIN = Path(__file__).parents[1] / "crates/service-core/src"
STOPPING = "503 without a body"
GONE = "502 of the edge"
GOOD = json.dumps(dict(owner={"Person": "owner"}, provider="codex", digest="d", creation="c"))


def ledger(**records):
    db = sqlite3.connect(":memory:")
    db.executescript("""CREATE TABLE service_sessions(session,registration); CREATE TABLE service_tree_names(name);
        CREATE TABLE service_begin(session); CREATE TABLE service_end(session); CREATE TABLE service_ops(session);
        CREATE TABLE link_views(session,body); CREATE TABLE automations(id,state,every_ms);
        CREATE TABLE automation_runs(session,state,plan);""")
    for name, (registration, view) in records.items():
        db.execute("INSERT INTO service_sessions VALUES(?,?)", (name, registration.encode()))
        db.execute("INSERT INTO link_views VALUES(?,?)", (name, view.encode()))
    return db


def health(*names, whole=()):
    answer = dict(blocked=False, machine_away_since_ms={"first": None}, records_checked=True)
    if names or whole:
        answer["dispatch_faults"] = dict(sessions=len(names), steps=["line", *whole], marks=[faults.mark(n) for n in names],
                                         whole=sorted({w.split(':')[-1] for w in whole}), stopped=list(whole))
    return answer


class Faults(unittest.TestCase):
    def setUp(self):
        for name in ("remote", "asked"):
            self.enterContext(patch.object(page, name, side_effect=AssertionError("unexpected host call")))

    def release(self, rows, was, *answers, log=(), old=(), files=None, opens=0):
        """What the release tool finds after a change. `old` is the log of the minute before it, `log` the one since, or None.
        `files`: the answers for a path of the page. `opens`: how look.mts ends."""
        answers, self.slept = {"/healthz": list(answers), **{k: list(v) for k, v in (files or {}).items()}}, 0

        def look(path):
            left = answers.get(path, [b"page"])
            answer = left.pop(0) if len(left) > 1 else left[0]
            if answer == STOPPING:
                return Mock(returncode=0, stdout=b"", stderr=b"503")
            if answer == GONE:
                return Mock(returncode=0, stdout=b"<html>502 Bad Gateway</html>", stderr=b"502")
            return Mock(returncode=0, stdout=answer if isinstance(answer, bytes) else json.dumps(answer).encode(), stderr=b"200")

        def run(cmd, **_):
            if cmd is page.HEALTH:
                return look("/healthz")
            return look(cmd[-1].removeprefix(page.SITE)) if cmd[0] == "curl" else Mock(returncode=opens)
        counts = lambda: {k: v and dict(v) for k, v in rows.items()}
        out = io.StringIO()
        with tempfile.TemporaryDirectory() as tmp, patch.object(page.time, "sleep") as sleep, patch.object(page, "counts", counts), \
                contextlib.redirect_stdout(out):
            with patch.object(page, "told", lambda: was), patch.object(page, "asked", lambda _: "5000"), \
                    patch.object(page, "log", lambda since: list(old) if since == 4940 else self.fail(since)):
                before = page.before_change()
            for name in ("index.html", "sw.js"):
                (Path(tmp) / name).write_bytes(b"page")
            with patch.object(page.subprocess, "run", run), \
                    patch.object(page, "log", lambda since: self.assertEqual(since, 5000) or (log and list(log))):
                bad = page.healthy(Path(tmp), before)
            self.slept = sleep.call_count
        return bad, out.getvalue()

    def check(self, rows, *answers, log=()):
        return self.release(rows, health(), *answers, log=log)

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
            self.assertIn("WARNING since before the change: a session is left out", out)
            bad, _ = self.check(before, health("n-a", "n-b"))
            self.assertEqual(len(bad), 1, "another one")
            self.assertEqual(self.check(before, health())[0], [], "and it may heal")

    def test_what_only_the_service_knew_before_counts_too(self):
        rows = {"n-a": {}, "n-b": {}, "n-gone": None}
        self.assertEqual(self.release(rows, health("n-b"), health("n-b"))[0], [])
        self.assertEqual(len(self.release(rows, health("n-b"), health("n-a"))[0]), 1)

    def test_something_broken_before_without_a_session_is_only_told(self):
        """A queued run of an automation with an unreadable plan. It has no row among the sessions."""
        self.assertEqual(self.release({"n-a": {}}, health("n-run"), health("n-run"))[0], [])
        db = ledger(**{"n-a": (GOOD, '{"binding":{}}')})
        db.execute("INSERT INTO automation_runs VALUES('n-run','queued','x')")
        rows = sessions(db)
        self.assertEqual(self.release(rows, health(), health("n-run"))[0], [], "the service before did not tell it")
        db.execute("DELETE FROM automation_runs")
        self.assertEqual(list(page.lost(rows, sessions(db))), [])

    def test_a_step_that_fails_for_all_is_a_fault_if_it_is_new(self):
        bad, _ = self.check({}, health(whole=["aa:recover"]))
        self.assertIn("recover", bad[0])
        stood = health(whole=["aa:reports"])
        bad, out = self.release({}, stood, stood, log=["Machine recovery pending"] * 9)
        self.assertEqual(bad, [], "it stood still before")
        self.assertIn("WARNING since before the change", out)
        self.assertEqual(len(self.release({}, stood, health(whole=["aa:reports", "bb:reports"]))[0]), 1, "another account")
        older = health(whole=["reports"])
        del older["dispatch_faults"]["stopped"]
        self.assertEqual(self.release({}, older, stood)[0], [], "one that does not name the account")

    def test_a_service_too_old_to_tell_it_says_so_in_its_log(self):
        silent = dict(blocked=False, machine_away_since_ms={"first": None})
        now, line = health(whole=["aa:reports"]), ["Machine recovery pending"]
        self.assertEqual(self.release({}, silent, now, old=line * 50)[0], [])
        self.assertEqual(len(self.release({}, silent, now, old=line)[0]), 1, "one line can be its start")
        self.assertEqual(len(self.release({}, health(), now, old=line * 50)[0]), 1, "this one would have told it")

    def test_what_is_over_is_no_fault(self):
        one = "Dispatch left n-b out at again: unreadable"
        bad, out = self.check({"n-b": {}}, health(), log=[one])
        self.assertEqual(bad, [], "it came once and healed")
        self.assertIn("was in the log and is over: 1 times: " + one, out)
        self.assertEqual(self.slept, faults.LOOKS - 1, "the line made it look for the whole time")
        self.assertEqual(self.check({}, health(), log=["Machine recovery pending"] * 9)[0], [], "an account stood still and goes on")
        self.assertEqual(self.check({"n-b": {}}, health("n-b"), health())[0], [])
        self.check({}, health())
        self.assertEqual(self.slept, 0, "without a doubt one look is enough")

    def test_what_comes_later_is_seen_after_a_line(self):
        late = [health()] * 3 + [health("n-b")]
        self.assertEqual(len(self.check({"n-b": {}}, *late, log=["Dispatch left n-b out at line: unreadable"])[0]), 1)

    def test_a_fault_in_the_last_look_gets_one_more(self):
        late, line = [health()] * faults.LOOKS + [health("n-b")], ["Dispatch left n-a out at line: unreadable"]
        self.assertEqual(self.check({"n-b": {}}, *late, health(), log=line)[0], [], "it was short")
        self.assertEqual(self.slept, faults.LOOKS)
        self.assertEqual(len(self.check({"n-b": {}}, *late, log=line)[0]), 1, "it stays")

    def test_a_missed_first_answer_is_no_fault(self):
        for missed in (b"", b"<html>502 Bad Gateway</html>"):
            self.assertEqual(self.check({}, missed, health())[0], [])
            self.assertEqual(self.slept, 1)
            self.assertEqual(len(self.check({"n-b": {}}, missed, health("n-b"))[0]), 1, "what it says then counts")
            self.assertEqual(self.check({}, missed)[0], ["health {}", "unknown: /healthz does not answer"], "it never answers")

    def test_a_stop_that_is_not_its_own_is_told(self):
        """A service that is being stopped says 503 without a body. The stop of the release is over when this looks."""
        away = "unknown: the service turned requests away more than once, so somebody else stopped it or it is full"
        self.assertEqual(self.check({}, STOPPING, health())[0], [], "one says nothing about a release")
        self.assertEqual(self.slept, 1)
        self.assertEqual(self.check({}, STOPPING, GONE, GONE, health())[0], [], "stopped and started by somebody else")
        self.assertEqual(len(self.check({"n-b": {}}, STOPPING, health("n-b"))[0]), 1, "what it says then counts")
        self.assertEqual(self.check({}, STOPPING, health(), STOPPING, health(), log=["Machine recovery pending"])[0], [away], "again and again")
        self.assertEqual(self.check({}, *[STOPPING] * 6, health())[0], [away], "it lasted")
        self.assertEqual(self.check({}, STOPPING)[0], ["health {}", "unknown: /healthz does not answer", away], "it stays down")
        self.assertEqual(self.check({}, health())[0], [], "the next release starts anew")

    def test_a_file_that_was_turned_away_once_is_asked_again(self):
        for path in ("/", "/sw.js"):
            def found(*answers, **more):
                return self.release({}, health(), health(), files={path: answers}, **more)[0]
            other = [f"{path} is another file"]
            self.assertEqual(found(STOPPING, b"page"), [])
            self.assertEqual(found(STOPPING, GONE, b"page"), [], "stopped and started by somebody else")
            self.assertEqual(found(STOPPING, b"old page", b"page"), other, "a wrong file is never forgiven")
            self.assertEqual(found(GONE, b"page"), other, "only the service itself says that it is being stopped")
            self.assertEqual(found(b"", b"page"), other, "an empty file")
            self.assertEqual(found(STOPPING, GONE)[:1], other, "it does not come back")
            lasting = found(STOPPING)
            self.assertEqual(lasting[0], other[0])
            self.assertFalse(lasting[0].startswith(page.UNKNOWN), "so the release goes back")
            self.assertEqual(len(found(STOPPING, b"page", opens=3)), 1, "the browser was turned away too")
            self.assertEqual(found(b"page", opens=3), [], "only the browser was, once")
            self.assertEqual(found(b"page", opens=1), ["the page does not open"])

    @unittest.skipUnless(os.environ.get("MATRIX_VISUAL_PLAYWRIGHT"), "needs the browser of the development shell")
    def test_the_browser_asks_again_too(self):
        good = (200, b"<!doctype html><title>x</title><button>Sign in</button>")
        broken = (200, b"<!doctype html><button>Sign in</button><script>throw new Error('broken')</script>")
        for answers, want in (([good], 0), ([(503, b""), good], 3), ([(503, b""), (502, b"gone"), good], 3), ([(503, b"")], 1),
                              ([(503, b""), broken], 1)):
            left = list(answers)

            class Page(BaseHTTPRequestHandler):
                def do_GET(self):
                    code, body = (404, b"") if self.path != "/" else left.pop(0) if len(left) > 1 else left[0]
                    self.send_response(code)
                    self.send_header("Content-Type", "text/html")
                    self.send_header("Content-Length", str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)

                def log_message(self, *_):
                    pass
            with ThreadingHTTPServer(("127.0.0.1", 0), Page) as server:
                threading.Thread(target=server.serve_forever, daemon=True).start()
                done = subprocess.run(["node", str(Path(page.__file__).parent / "look.mts"), f"http://127.0.0.1:{server.server_port}/", "0.1"],
                                      capture_output=True, text=True, timeout=100)
                server.shutdown()
            self.assertEqual(done.returncode, want, (answers, done))

    def test_it_waits_until_every_record_was_read(self):
        reading = dict(health(), records_checked=False)
        self.assertEqual(len(self.check({"n-b": {}}, *[reading] * 9, health("n-b"))[0]), 1)
        self.assertEqual(self.check({"n-b": {}}, *[reading] * 9, health())[0], [])
        self.assertEqual(self.check({}, reading)[0], ["unknown: not every record was read"])

    def test_a_log_that_cannot_be_read_is_unknown(self):
        bad, _ = self.check({}, health(), log=None)
        self.assertEqual(bad, ["unknown: the log cannot be read"])
        for found, goes_back in ((bad, 0), ([*bad, "a real one"], 1)):
            with patch.object(page, "healthy", return_value=found), patch.object(page, "back") as back, \
                    contextlib.redirect_stdout(io.StringIO()), self.assertRaises(SystemExit) as end:
                page.check_or_back(None, {})
            self.assertEqual(back.call_count, goes_back)
        for answer, lines in (((0, "one\ntwo"), ["one", "two"]), ((0, ""), []), ((6, ""), None)):
            with patch.object(page, "remote", return_value=answer):
                self.assertEqual(page.log(0), lines)

    def test_the_command_for_the_log(self):
        """Run as it is, with stand-ins for the two programs of the host."""
        for journal, unit, want in (("printf 'Dispatch could not finish wake\\nother\\n'", "abc", (0, "Dispatch could not finish wake\n")),
                                    ("echo other", "abc", (0, "")), ("exit 1", "abc", (6, "")), ("true", "", (5, ""))):
            with tempfile.TemporaryDirectory() as tmp:
                for name, text in (("sudo", journal), ("systemctl", f"echo '{unit}'")):
                    (Path(tmp) / name).write_text("#!/usr/bin/env bash\n" + text + "\n")
                    (Path(tmp) / name).chmod(0o755)
                done = subprocess.run(["bash", "-c", page.LOG % 7], env={**os.environ, "PATH": f"{tmp}:{os.environ['PATH']}"},
                                      capture_output=True, text=True)
                self.assertEqual((done.returncode, done.stdout), want, (journal, unit))

    def test_nothing_is_switched_while_the_service_does_not_answer(self):
        for answer, lines in ((None, []), (health(), None)):
            with patch.object(page, "counts", dict), patch.object(page, "told", lambda: answer), \
                    patch.object(page, "log", lambda _: lines), patch.object(page, "asked", lambda _: "5000"), \
                    self.assertRaisesRegex(SystemExit, "nothing was switched"):
                page.before_change()

    def test_a_schedule_is_named_once_and_never_missed(self):
        db = ledger()
        db.execute("INSERT INTO automations VALUES('odd','active',0)")
        rows = sessions(db)
        self.assertEqual(self.release(rows, health(), health("automation:odd"))[0], [])
        self.assertEqual(list(page.lost(rows, {})), [])

    def test_the_command(self):
        tool = [sys.executable, "-I", str(Path(faults.__file__))]
        with tempfile.TemporaryDirectory() as tmp:
            paths = {}
            for name, answer in (("good", health()), ("bad", health("n-b"))):
                paths[name] = str(Path(tmp) / name)
                Path(paths[name]).write_text(json.dumps(answer))
            paths["none"] = str(Path(tmp) / "none")
            line = "Dispatch left n-b out at line: unreadable\n"
            for was, now, log, want in (("good", "good", "", 0), ("good", "bad", "", 1), ("bad", "bad", line, 0),
                                        ("good", "good", line, 3), ("good", "none", "", 3), ("none", "good", "", 3)):
                done = subprocess.run([*tool, paths[was], paths[now]], input=log, capture_output=True, text=True)
                self.assertEqual(done.returncode, want, (was, now, log, done))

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
