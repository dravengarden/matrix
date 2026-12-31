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
        for change in [dict(version=2),dict(online=[]),dict(away=["second"]),dict(stable=False),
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

    def test_settings_and_units_are_separate(self):
        import service
        for args in [dict(values={"some":True}),dict(hidden="second"),dict(unit="changed")]:
            with self.assertRaises(SystemExit):
                service.live("test",1,rolling=True,**args)

class Recovery(unittest.TestCase):
    def test_every_identity_cursor_and_question_survives(self):
        before = state(online=["first","portable"], away=[])
        def current(**args):
            return dict(before, pid=15, stable=False, workers=[dict(before["workers"][0], **args)])
        rolling.compare(before,current(seq=4, approvals=["b","a"]))
        for now in [current(worker="other"),current(session="other"),current(generation="g2"),
                    current(machine="portable"),current(seq=2),current(approvals=["b"]),
                    dict(current(), workers=[]),dict(current(), online=["first"],away=["portable"]),
                    dict(current(),blocked=["unconfirmed worker"]),before]:
            with self.subTest(now=now), self.assertRaises(rolling.Refusal):
                rolling.compare(before,now)

    def test_interrupted_switch_retains_requirements_and_rejects_a_partial_record(self):
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "step"
            path.write_text("switch a b none\n")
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
        for target, code in [("new", 0), ("old", 1), ("neither", 3)]:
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
steady() { :; }
put() { :; }
same_run() { echo stable; }
run_id() { echo pid; }
systemctl() { echo "mock $*"; }
python3() {
  if [ "${3:-}" = restored ]; then echo "verify $5"; [ "$5" = "$GOOD" ]; else return 0; fi
}
activate() {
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
                self.assertEqual(result.stdout.count("return old"), int(target != "new"))
                self.assertEqual((root / "step").exists(), code == 3)
                self.assertEqual("mock stop matrix-next.service" in result.stdout, code == 3)
