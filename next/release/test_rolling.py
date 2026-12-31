"""Only simulated release drivers, never the system manager."""
import unittest
from unittest.mock import patch, Mock
from contextlib import contextmanager

from kit import rolling


def state(**values):
    return dict(dict(version=1, pid=12, stable=True, online=["first"], away=["portable"], blocked=[],
                     workers=[dict(session="n-s", machine="first", worker="w", generation="g", seq=3, approvals=["a"])]), **values)


class Switch(unittest.TestCase):
    def test_decision(self):
        rolling.check(state())
        for change in [dict(version=2),dict(online=[]),dict(away=["first"]),dict(stable=False),
                       dict(workers=[{}]),dict(online=["first","first"]),dict(workers=state()["workers"]*2),
                       dict(blocked=["provider sign-in"]),dict(blocked=["unknown"]),dict(blocked=["worker write"])]:
            with self.subTest(change=change),self.assertRaises(rolling.Refusal):
                rolling.check(state(**change))

    def test_only_stops_inside_hold_and_once(self):
        log=[]
        @contextmanager
        def hold(marker):
            log.append("held")
            yield state()
            log.append("released")
        tool=Mock(SERVICE="fixture", halt=lambda **kw:log.append("installer"),run=lambda *a:log.append(a[-1]))
        with patch.object(rolling,"hold",hold):
            rolling.prepare(tool, None)
            tool.halt(disable=False)
            tool.halt(disable=False)
        self.assertEqual(log,["held","fixture","released","installer","installer"])

    def test_refusal_never_executes_stop_or_installer(self):
        tool=Mock()
        with patch.object(rolling,"hold",side_effect=rolling.Refusal("blocked")):
            rolling.prepare(tool, None)
            with self.assertRaises(SystemExit) as out:
                tool.halt(disable=False)
        self.assertEqual(out.exception.code,78)
        tool.run.assert_not_called()

    def test_no_auto_switch_on_delayed_or_closed_hold(self):
        for expired in (True, False):
            with patch.object(rolling,"report",return_value=state()), \
                 patch.object(rolling.select,"select",return_value=([1],[],[])), \
                 patch.object(rolling.time,"monotonic",side_effect=[0,6 if expired else 2]), \
                 self.assertRaises(rolling.Refusal):
                with patch.object(rolling,"save"), rolling.hold(None):
                    self.fail("late hold")

    def test_busy_report_is_bounded(self):
        with patch.object(rolling,"report",return_value=state(blocked=["provider sign-in"])), \
             patch.object(rolling.time,"monotonic",side_effect=[0,1,7]), \
             patch.object(rolling.time,"sleep") as pause, self.assertRaises(SystemExit):
            rolling.ready()
        pause.assert_called_once_with(.5)

    def test_final_page_check_does_not_reverse_a_healthy_service_switch(self):
        import page
        rows = {"first":None, "second":123, "portable":456}
        health = dict(blocked=False, machine_away_since_ms=rows)
        self.assertTrue(page.rolling_ready(health))
        self.assertFalse(page.ready(health))
        self.assertFalse(page.rolling_ready(dict(health,blocked=True)))
        rows["first"]=1
        rows["portable"]=None
        self.assertFalse(page.rolling_ready(health))

    def test_settings_and_units_are_separate(self):
        import service
        for args in [dict(values={"some":True}),dict(hidden="second"),dict(unit="changed")]:
            with self.assertRaises(SystemExit):
                service.live("test",1,rolling=True,**args)

class Recovery(unittest.TestCase):
    def test_only_agents_are_eligible_even_if_no_workers_were_running(self):
        config = dict(machines={"browser":{}, "first":{}, "portable":{}},
                      machine_browsers={"desk":"browser"},
                      account={"place":{"machine":"first"}},
                      accounts={"travel":{"place":{"machine":"portable"}}})
        self.assertEqual(rolling.agent_hosts(config), {"first"})

    def test_browser_or_idle_machine_alone_cannot_prove_old_work(self):
        before = state(online=["first","idle","browser"])
        for name in ("idle","browser"):
            with self.assertRaises(rolling.Refusal):
                rolling.compare(before, state(pid=13, online=[name],workers=[]))

    def test_wait_for_other_machine_then_accept_original_worker(self):
        before = state(online=["first","second","portable"],away=[])
        now = state(pid=13,away=["second","portable"])
        clock = [0.]
        def later(seconds):
            clock[0] += seconds
        with patch.object(rolling,"report",return_value=now), \
                patch.object(rolling.time,"monotonic",lambda:clock[0]),patch.object(rolling.time,"sleep",later):
            rolling.await_return(before,15)
        self.assertEqual(clock[0],15)

    def test_report_deadline_during_a_known_pending_start(self):
        clock = [0.]
        def later(seconds):
            clock[0] += seconds
        pending = state(pid=13, workers=[], blocked=["snapshot or command pending"])
        def progress(*args):
            if clock[0] == 16:
                raise rolling.EmptyReport()
            return pending if clock[0] < 17 else state(pid=13)
        with patch.object(rolling, "report", side_effect=progress), \
                patch.object(rolling.time, "monotonic", lambda: clock[0]), \
                patch.object(rolling.time, "sleep", later):
            rolling.await_return(state(), 15)
        self.assertEqual(clock[0], 17)
        with patch.object(rolling, "report", side_effect=rolling.EmptyReport), \
                self.assertRaises(rolling.EmptyReport):
            rolling.await_return(state(), 0)

    def test_long_start_is_neither_missing_nor_verified(self):
        clock = [0.]
        def later(seconds):
            clock[0] += seconds
        pending = state(pid=13, workers=[],blocked=["snapshot or command pending"])
        def progress(*args):
            return pending if clock[0] < 22 else state(pid=13)
        with patch.object(rolling,"report",side_effect=progress), \
                patch.object(rolling.time,"monotonic",lambda:clock[0]),patch.object(rolling.time,"sleep",later):
            rolling.await_return(state(),15)
        self.assertEqual(clock[0],22)
        with patch.object(rolling,"report",return_value=pending), \
                patch.object(rolling.time,"monotonic",lambda:clock[0]),patch.object(rolling.time,"sleep",later), \
                self.assertRaises(rolling.Pending):
            rolling.await_return(state(),15)
        with self.assertRaises(rolling.Refusal) as result:
            rolling.compare(state(),dict(pending,workers=[dict(state()["workers"][0],worker="wrong")]))
        self.assertNotIsInstance(result.exception, rolling.Pending)

    def test_every_identity_cursor_and_question_survives(self):
        before = state(online=["first","portable"], away=[])
        def current(**args):
            return dict(before, pid=15, stable=False, workers=[dict(before["workers"][0], **args)])
        rolling.compare(before,current(seq=4, approvals=["b","a"]))
        for now in [current(worker="other"),current(session="other"),current(generation="g2"),
                    current(machine="portable"),current(seq=2),current(approvals=["b"]),
                    dict(current(), workers=[]),dict(current(), online=[],workers=[]),before]:
            with self.subTest(now=now), self.assertRaises(rolling.Refusal):
                rolling.compare(before,now)

    def test_only_previously_connected_work_counts(self):
        rolling.check(state(away=["second", "portable"]))
        before = state(online=["first","second","portable"], away=[])
        rolling.compare(before,state(pid=15,away=["second","portable"],
                        blocked=["browser sign-in","machine work","worker write","unconfirmed worker"]))
        with self.assertRaises(rolling.Refusal):
            rolling.compare(before,state(pid=15,workers=[],online=["portable"]))

    def test_proof_for_answer_and_normal_end(self):
        import tempfile
        import sqlite3
        from pathlib import Path
        with tempfile.TemporaryDirectory() as root, patch.object(rolling,"LEDGER",Path(root)/"ledger"):
            db=sqlite3.connect(rolling.LEDGER)
            db.executescript("""
                CREATE TABLE service_runs(session,worker,exited,restart);
                INSERT INTO service_runs VALUES('n-s','w',1,0);
                CREATE TABLE transcript_heads(session,epoch,applied);
                INSERT INTO transcript_heads VALUES('n-s','w',3);
                CREATE TABLE transcript_events(session,epoch,seq,frame);
                INSERT INTO transcript_events VALUES('n-s','w',4,'{"frame":{"event":{"event":"permission_resolved","request_id":"a"}}}');
            """)
            no_worker=state(pid=15,workers=[])
            answered=state(pid=15,workers=[dict(state()["workers"][0],seq=4,approvals=[])])
            for now in [no_worker,answered]:
                with self.assertRaises(rolling.Refusal):
                    rolling.compare(state(),now)
            db.executescript("UPDATE transcript_heads SET applied=4; UPDATE service_runs SET restart=1;")
            rolling.compare(state(),answered)
            rolling.compare(state(),no_worker)
            db.executescript("""
                UPDATE service_runs SET restart=0;
                UPDATE transcript_heads SET applied=5;
                INSERT INTO transcript_events VALUES('n-s','w',5,'{"frame":{"event":{"event":"status","state":"crashed"}}}');
            """)
            with self.assertRaises(rolling.Refusal):
                rolling.compare(state(),no_worker)
            db.executescript("UPDATE transcript_events SET frame=replace(frame,'crashed','exited') WHERE seq=5")
            db.close()
            rolling.compare(state(),no_worker)


    def test_interrupted_switch_retains_requirements_and_rejects_a_partial_record(self):
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "step"
            path.write_text("preparing a b none\n")
            rolling.save(path,state())
            self.assertEqual(path.stat().st_mode & 0o777,0o600)
            self.assertEqual(path.read_text().splitlines()[0],"rolling a b none")
            with patch.object(rolling,"report",return_value=state(pid=15)):
                rolling.restored(path,"b")
            path.write_text("rolling a b none\n")
            with self.assertRaises(rolling.Refusal):
                rolling.restored(path,"b")

    def test_incomplete_until_replay_arrives(self):
        with patch.object(rolling,"report",side_effect=[state(pid=13,workers=[]),state(pid=13)]), \
                patch.object(rolling.time,"sleep") as sleep:
            rolling.await_return(state(),15)
            sleep.assert_called_once()
        with patch.object(rolling,"report",return_value=state(pid=13,workers=[])), \
                self.assertRaises(rolling.Refusal):
            rolling.await_return(state(),0)

    def test_shell_returns_once_and_keeps_marker_if_both_sides_fail(self):
        import os
        import subprocess
        import tempfile
        from pathlib import Path
        kit = Path(__file__).resolve().parent / "kit"
        for target, code in [("new", 0), ("old", 1), ("missing",1), ("neither", 3), ("refused",2)]:
            with self.subTest(target=target), tempfile.TemporaryDirectory() as folder:
                root = Path(folder)
                (root / "releases/new").mkdir(parents=True)
                (root / "releases/new/release.py").touch()
                (root / "current").symlink_to("releases/old")
                (root / "switch.sh").write_bytes((kit / "switch.sh").read_bytes())
                (root / "common.sh").write_text((kit / "common.sh").read_text() + r"""
H=$FIXTURE E=$FIXTURE MARK=$FIXTURE/step
lock() { :; }
id() { echo 0; }
stat() { echo 600:0; }
preflight() { :; }
health() { :; }
window() { :; }
fresh_copy() { :; }
steady() { [ "$GOOD" != neither ]; }
put() { echo "config $1"; }
same_run() { echo stable; }
run_id() { echo pid; }
systemctl() { echo "mock $*"; }
unit_state() { echo inactive; }
python3() {
  if [ "${3:-}" = restored ]; then echo "verify $5"; [ "$5" = "$GOOD" ]; else return 0; fi
}
activate() {
  if [ "$GOOD" = refused ]; then return 1; fi
  echo "rolling old new none" >"$MARK"
  ln -sfn releases/new "$H/current"
}
bring() {
  echo "return $1"
  ln -sfn "releases/$1" "$H/current"
}
""")
                cmd = ["bash", root / "switch.sh", "old", "new", "--rolling"]
                result = subprocess.run(cmd, env=dict(os.environ, FIXTURE=folder, GOOD=target),
                                        text=True, capture_output=True)
                self.assertEqual(result.returncode, code, result)
                self.assertEqual(result.stdout.count("return old"), int(target not in ("new", "refused")))
                self.assertEqual((root / "step").exists(), code == 3)
                self.assertNotIn("mock stop matrix-next.service",result.stdout)
                if target=="refused":
                    self.assertIn("service.of-old.json",result.stdout)
