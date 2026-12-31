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
        def hold():
            log.append("held")
            yield state()
            log.append("released")
        tool=Mock(SERVICE="fixture", halt=lambda **kw:log.append("installer"),run=lambda *a:log.append(a[-1]))
        with patch.object(rolling,"hold",hold):
            rolling.prepare(tool)
            tool.halt(disable=False)
            tool.halt(disable=False)
        self.assertEqual(log,["held","fixture","released","installer","installer"])

    def test_refusal_never_executes_stop_or_installer(self):
        tool=Mock()
        with patch.object(rolling,"hold",side_effect=rolling.Refusal("blocked")):
            rolling.prepare(tool)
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
                with rolling.hold():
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
