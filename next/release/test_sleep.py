"""No live Machines, network, or release state."""
import contextlib
import io
import json
import os
import runpy
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from contextlib import nullcontext
from pathlib import Path
from unittest.mock import Mock, patch

import page
import service

KIT = Path(__file__).parent / "kit"
sys.path.insert(0, str(KIT))
import snapshot


def status(since, other=None):
    return dict(blocked=False, machine_away_since_ms={"required": other, "portable": since})


class Portable(unittest.TestCase):
    def test_real_page_check(self):
        with tempfile.TemporaryDirectory() as tmp:
            for h, ok in [(status(None), True), (status(12), True), (status(None), True),
                          (status(12, 10), False), (status(False), False),
                          (dict(status(12), blocked=True), False), ({}, False)]:
                for name in ("index.html", "sw.js"):
                    (Path(tmp) / name).write_bytes(b"page")
                def run(cmd, **kwargs):
                    return Mock(returncode=0, stdout=json.dumps(h).encode() if cmd[-1].endswith("healthz") else b"page")
                with patch.object(page.subprocess, "run", run), patch.object(page, "counts", return_value={}), \
                        patch.object(page, "log", return_value=[]), patch.object(page.time, "sleep"):
                    self.assertEqual(page.healthy(Path(tmp), {}) == [], ok, h)

    def test_worker_check_never_needs_the_laptop(self):
        # The laptop has another worker build, at another kind of path, and is often asleep.
        import time
        import workers
        from kit.worker_guard import required, verify
        program = "/nix/store/" + "b" * 32 + "-worker/bin/matrix-acp-worker"
        def places(*names):
            return dict(places=[dict(machine=m) for m in names])
        config = dict(account=dict(place=dict(machine="required"), generation="worker-linux",
                                   policy=places("required", "portable")),
                      accounts=dict(mobile=dict(place=dict(machine="portable"), generation="worker-mac",
                                                policy=places("required", "portable"))))
        # An account that only lives on the laptop asks nothing of the other Machines either.
        self.assertEqual(required(config), {"required": ["worker-linux"]})
        row = dict(host="required", approved={"worker-linux": program})
        asked = []
        def observe(host, embedded=None):
            asked.append(host)
            if host != "required":
                raise subprocess.TimeoutExpired("ssh", 20)
            return "required", {"worker-linux": program}
        with patch.object(workers, "observe", observe):
            for routes in (dict(required=row), dict(required=row, portable=dict(host="laptop", approved={}))):
                proof = workers.collect(routes)
                verify(proof, config)
                verify(proof, config, config)
                workers.machine_change(routes, required(config), dict(required={"worker-linux": program}))
            with self.assertRaisesRegex(ValueError, "the laptop is updated separately"):
                workers.collect(routes, dict(portable={}))
        self.assertEqual(set(asked), {"required"})
        other = json.loads(json.dumps(config))
        other["account"]["generation"] = "worker-unknown"
        with self.assertRaisesRegex(ValueError, "worker-unknown"):
            verify(dict(proof, observed=time.time()), config, other)

    def test_wait_after_switch(self):
        # Use the installed script's loop, with a stub sleep so waiting is observable.
        for h, waits in [(status(12), False), (status(12, 10), True)]:
            result = subprocess.check_output(["bash", "-c", """
                source "$1/common.sh"
                HERE=$1
                answer() { echo "$fixture"; }
                sleep() { echo waited; }
                MACHINE_WAIT=1 machine_back
            """, "fake", str(KIT)], env=dict(os.environ, fixture=json.dumps(h)), text=True)
            self.assertEqual("waited" in result, waits)

    def test_service_keeps_version_both_directions(self):
        cfg = dict(plugins=[dict(directory="/a/pack")], accounts={
            "mobile": dict(place=dict(machine="portable"), generation="kept")})
        new = service.moved(cfg, "/a", "/b")
        self.assertEqual(new["accounts"], cfg["accounts"])
        self.assertEqual(service.moved(new, "/b", "/a"), cfg)

    def test_unsent_prompt_without_a_worker(self):
        from contextlib import closing
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "copy"
            def check(code, change="", phase="uncertain", current=None, queue="p", attempt=None):
                p.unlink(missing_ok=True)
                with closing(sqlite3.connect(p)) as db:
                    db.executescript("""
                        CREATE TABLE service_cursor(session,active);
                        CREATE TABLE attempts(attempt_id,destination,epoch,number,outcome);
                        CREATE TABLE link_targets(id,action BLOB,proof);
                        CREATE TABLE service_runs(session,epoch,worker,exited);
                        CREATE TABLE service_ends(session,epoch,worker,effect);
                        CREATE TABLE service_ops(session,id,attempt);
                        CREATE TABLE log(actor,revision,body);
                        INSERT INTO attempts VALUES('start','s',2,1,'{"tag":"unknown"}'),('end','s',2,2,'{"tag":"unknown"}');
                        INSERT INTO link_targets VALUES('start',CAST('"Start"' AS BLOB),NULL),('end',CAST('"Hibernate"' AS BLOB),NULL);
                        INSERT INTO service_runs VALUES('s',2,NULL,0);
                        INSERT INTO service_ends VALUES('s',2,'unbound-start-2','end');
                        INSERT INTO service_ops VALUES('s','command:p',NULL);
                    """)
                    db.execute("UPDATE link_targets SET proof=? WHERE id='end'", (json.dumps(dict(type="runtime", frame=dict(
                        type="command_ack", session_id="s", accepted=False, reason="session has no live worker"))),))
                    cursor = dict(phase=phase, queue=[queue] if queue else [], stopped=False, epoch=2, current=current, attempt_id=attempt)
                    db.execute("INSERT INTO log VALUES('session:s',1,?)", (json.dumps(dict(proposal=dict(
                        state=json.dumps(dict(cursor=cursor, decisions=[]))))),))
                    db.executescript(change)
                    db.commit()
                with patch.object(snapshot, "latest", return_value=nullcontext((0, p))), \
                     patch.object(sys, "argv", ["quiet.py"]), self.assertRaises(SystemExit) as out:
                    runpy.run_path(str(KIT / "quiet.py"))
                self.assertEqual(out.exception.code, code, change)
            refused = "UPDATE attempts SET outcome='{\"tag\":\"not_written\"}' WHERE attempt_id='start';"
            check(0, refused)
            check(0, refused + "DELETE FROM service_ends", phase="cold")
            # Nobody knows whether a worker runs, or whether the prompt left.
            # A Machine also answers End with "no live worker" while it still launches one.
            check(3)
            check(3, "DELETE FROM service_ends")
            check(3, refused + "UPDATE service_ops SET attempt='a'")
            check(3, refused + "DELETE FROM service_ops")
            check(3, refused + "UPDATE service_runs SET worker='w'", phase="cold")
            check(3, refused + "UPDATE service_runs SET epoch=3", phase="cold")
            check(3, refused, current="p")
            check(3, refused, queue="notice:c")
            check(4, "UPDATE attempts SET outcome=NULL WHERE attempt_id='end'")
            # Decided, but the account has no free place for it. It may go out at any second.
            for queue in ("p", None):
                with contextlib.redirect_stdout(io.StringIO()) as said:
                    check(3, "DELETE FROM service_ends", queue=queue, attempt="never-claimed")
                self.assertIn("start not sent, waits for a place", said.getvalue())
                self.assertNotIn("unclear", said.getvalue())
            with contextlib.redirect_stdout(io.StringIO()) as said:
                check(3, "DELETE FROM service_ends", attempt="start")
            self.assertIn("unclear", said.getvalue())

    def test_quiet(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "copy"
            cfg = Path(tmp) / "config"
            cfg.write_text(json.dumps(dict(scope="default", machines={"portable": {}, "required": {}},
                                           accounts={"mobile": dict(place=dict(machine="portable"))})))
            db = sqlite3.connect(p)
            db.executescript("""
                CREATE TABLE service_cursor(session,active);
                CREATE TABLE attempts(destination,outcome);
                CREATE TABLE service_runs(session,epoch,exited);
                CREATE TABLE service_ends(session,epoch);
                CREATE TABLE service_sessions(session,registration);
                CREATE TABLE log(actor,revision,body);
            """)
            state = dict(cursor=dict(phase="running", queue=[1], stopped=False), decisions=[{}])
            db.execute("INSERT INTO log VALUES('session:s',1,?)", (json.dumps(dict(proposal=dict(state=json.dumps(state)))),))
            db.execute("INSERT INTO service_sessions VALUES('s',?)", (json.dumps(dict(scope="mobile")),))
            def check(h, code):
                db.commit()
                with patch.object(snapshot, "latest", return_value=nullcontext((0,p))), \
                     patch.object(sys, "argv", ["quiet.py", str(cfg), json.dumps(h)]), self.assertRaises(SystemExit) as out:
                    runpy.run_path(str(KIT / "quiet.py"))
                self.assertEqual(out.exception.code, code)
            check(status(12), 0)
            check(status(None), 3)
            for actor, body, expected in [
                ("aside:s", "{}", 0), ("aside:s", "[]", 1),
                ("aside:other", "{}", 1), ("unknown:s", "{}", 1),
            ]:
                with self.subTest(actor=actor, state=body):
                    db.execute("INSERT INTO log VALUES(?,1,?)",
                               (actor, json.dumps(dict(actor=actor, proposal=dict(state=body)))))
                    check(status(12), expected)
                    if expected == 0:
                        db.execute("INSERT INTO attempts VALUES('s',NULL)")
                        check(status(12), 4)
                        db.execute("DELETE FROM attempts")
                db.execute("DELETE FROM log WHERE actor=?", (actor,))
            # Permanent deletion empties retained effect receipts. This must
            # never hide another session or turn damaged input into permission.
            db.execute("CREATE TABLE service_tree_names(name PRIMARY KEY)")
            db.execute("INSERT INTO service_tree_names VALUES('gone')")
            blank = dict(state="", log=[], messages=[], timers=[], effects=[])
            for kind in ("session", "steer", "end", "aside"):
                actor = kind + ":gone"
                db.execute("INSERT INTO log VALUES(?,1,?)",
                           (actor, json.dumps(dict(actor=actor, proposal=blank))))
            check(status(12), 0)
            check(status(None), 3)
            db.execute("INSERT INTO log VALUES('unknown:gone',1,?)",
                       (json.dumps(dict(actor="unknown:gone", proposal=blank)),))
            check(status(12), 1)
            db.execute("DELETE FROM log WHERE actor='unknown:gone'")
            for stmt, undo in [
                ("INSERT INTO service_sessions VALUES('gone','{}')", "DELETE FROM service_sessions WHERE session='gone'"),
                ("DELETE FROM service_tree_names", "INSERT INTO service_tree_names VALUES('gone')"),
                ("INSERT INTO attempts VALUES('gone',NULL)", "DELETE FROM attempts"),
                ("INSERT INTO service_cursor VALUES('gone',1)", "DELETE FROM service_cursor"),
            ]:
                db.execute(stmt)
                check(status(12), 1)
                db.execute(undo)
            db.execute("INSERT INTO service_runs VALUES('gone',2,0)")
            db.execute("INSERT INTO service_ends VALUES('gone',2)")
            check(status(12), 1)
            db.execute("UPDATE service_runs SET exited=1")
            check(status(12), 0)
            db.execute("UPDATE log SET body=? WHERE actor='session:gone'",
                       (json.dumps(dict(actor="session:other", proposal=blank)),))
            check(status(12), 1)
            db.execute("UPDATE log SET body=? WHERE actor='session:gone'",
                       (json.dumps(dict(actor="session:gone", proposal=dict(blank, messages=[1]))),))
            check(status(12), 1)
            # While a deletion still has rows, its history is no open work, and
            # the service is not quiet before the last of them is gone.
            db.execute("CREATE TABLE service_deletions(session,cleaned)")
            db.execute("INSERT INTO service_deletions VALUES('gone',-1)")
            db.execute("DELETE FROM log WHERE actor='session:gone'")
            db.execute("UPDATE log SET body=? WHERE actor='end:gone'",
                       (json.dumps(dict(actor="end:gone", proposal=dict(blank, state="{}"))),))
            check(status(12), 3)
            db.execute("UPDATE service_deletions SET cleaned=0")
            check(status(12), 1)
            db.execute("DELETE FROM log WHERE actor LIKE '%:gone'")
            # The optional Machine may sleep, but an account challenge must
            # block an ordinary switch regardless of worker availability.
            db.execute("CREATE TABLE native_logins(state TEXT,created INTEGER NOT NULL)")
            for state in ("sending", "sent", "completed", "cancelled", "failed"):
                db.execute("DELETE FROM native_logins")
                db.execute("INSERT INTO native_logins VALUES(?,?)", (state, 2_000_000))
                with patch("time.time", return_value=2_899.999):
                    check(status(12), 3 if state in ("sending", "sent") else 0)
                with patch("time.time", return_value=2_900):
                    check(status(12), 0)
                with patch("time.time", return_value=3_000):
                    check(status(12), 0)
            db.execute("UPDATE native_logins SET state='sent'")
            db.execute("INSERT INTO attempts VALUES('s',NULL)")
            check(status(12), 4)
            db.execute("DELETE FROM attempts")
            db.execute("DELETE FROM native_logins")
            db.execute("UPDATE service_sessions SET registration='{}'")
            check(status(12), 3)
            db.close()


if __name__ == "__main__":
    unittest.main()
