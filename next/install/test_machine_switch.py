import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch, call
import machine_switch as gate
from dataclasses import replace

from machine_switch import Evidence, Worker, compare


class Transfer(unittest.TestCase):
    def test_repair_empty_machine_and_confirm_replacement(self):
        wrong = (("other", "/fixture/fallback"),)
        good = self.before.running_slots
        slots = dict(running=dict(wrong), approved=dict(good), candidate=dict(good))
        before = Evidence.from_registration({"fixture": ["old"]}, {"machines": {"fixture": slots}},
                                            machine="fixture", workers=(), config="config",
                                            barrier="barrier", link="link")
        after = replace(before, link="new", running_slots=good)
        compare(before, after, set())
        with self.assertRaises(ValueError):
            compare(before, replace(after, running_slots=wrong), set())
        with self.assertRaises(ValueError):
            gate.inventory(replace(before, workers=(self.worker,)), {"old"})
        with self.assertRaises(ValueError):
            gate.inventory(replace(before, running_slots=good, candidate_slots=wrong), set())

    def setUp(self):
        self.worker = Worker("n-one", "epoch", "old", 123, "unit", 9, ("q",), ("task",), ())
        slots = (("old", "/fixture/worker"),)
        self.before = Evidence("fixture", "config", "barrier", "link", (self.worker,), ("old",), slots, slots)
        self.after = replace(self.before, link="next")

    def test_empty_machine_cannot_drop_requested_generation(self):
        empty = replace(self.before, workers=(), requested=("new",))
        with self.assertRaisesRegex(ValueError, "generation"):
            gate.inventory(empty, {"old"})

    def test_check_both_manifests_before_forward_and_back(self):
        empty = replace(self.before, workers=())
        gate.inventory(empty, {"old"})
        for field in ("running_slots", "candidate_slots"):
            for bad in ((), (("old", "/other"),), empty.running_slots * 2):
                with self.assertRaisesRegex(ValueError, "generation"):
                    gate.inventory(replace(empty, **{field: bad}), {"old"})

    def test_advance(self):
        compare(self.before, replace(self.after, workers=(replace(self.worker, sequence=10),)), {"old"})

    def test_recorded_completion(self):
        current = replace(self.worker, sequence=11, questions=(), tasks=())
        after = replace(self.after, workers=(current,), completed=(("n-one", "epoch", "questions", "q", 10),
                                                                   ("n-one", "epoch", "tasks", "task", 11)))
        compare(self.before, after, {"old"})
        for bad in (after.completed[:1], (("n-one", "epoch", "questions", "q", 9), *after.completed[1:])):
            with self.assertRaises(ValueError):
                compare(self.before, replace(after, completed=bad), {"old"})

    def test_open_command_refused(self):
        from machine_switch import inventory
        with self.assertRaises(ValueError):
            inventory(replace(self.before, workers=(replace(self.worker, commands=("cmd",)),)), {"old"})

    def test_limits_and_unknown_reconnect(self):
        with patch.object(gate, "ctl", side_effect=["", "", "old"]) as control:
            self.assertEqual(gate.restart(returning=True), "old")
            self.assertEqual(control.call_args_list, [
                call("reset-failed"), call("restart"), call("show", "-p", "InvocationID", "--value")])

        def missing(inv):
            raise TimeoutError
        for state, error in [("active", TimeoutError), ("failed", ValueError), ("inactive", ValueError)]:
            with patch.object(gate, "ctl", return_value=f"ActiveState={state}\nSubState=dead\nInvocationID=x"):
                with self.assertRaises(error):
                    gate.observed("x", missing)

    def test_enrollment_requires_ordinary_restart(self):
        for suffix in (b"=/path", b"\0/path"):
            with self.assertRaises(ValueError):
                gate.enrolled(b"resident\0--enrollment-token-file" + suffix)
        gate.enrolled(b"resident\0--no-browser")

    def test_interrupted_return_never_restarts_healthy_predecessor(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "pins").mkdir()
            pin = root / "pins/machine"
            previous, candidate = root / "old", root / "new"
            pin.symlink_to(candidate)
            path = pin.with_name("resident.pending")
            gate.journal(path, dict(pair=["pair"], returning=True, invocation="first",
                                    command=gate.fingerprint(b"args")))
            with patch.object(gate, "pair", return_value=["pair"]), patch.object(
                    gate, "running", return_value=("returned", b"args")), patch.object(gate, "restart") as restart:
                def recover(read):
                    return gate.reconcile(root, previous, candidate, {"old"}, read, self.before)
                with self.assertRaises(ValueError):
                    recover(lambda _: replace(self.after, workers=()))
                self.assertTrue(path.is_file())
                self.assertEqual(pin.readlink(), previous)
                self.assertEqual(recover(lambda _: self.after), self.after)
                restart.assert_not_called()
                self.assertFalse(path.exists())

    def test_not_a_reconnect(self):
        for change in (dict(epoch="late"), dict(pid=124), dict(invocation="new"),
                       dict(generation="new"), dict(sequence=8), dict(questions=()),
                       dict(tasks=()), dict(commands=("new",))):
            with self.assertRaises(ValueError):
                compare(self.before, replace(self.after, workers=(replace(self.worker, **change),)), {"old"})
        for change in (dict(barrier=""), dict(link="link"), dict(config="edit"),
                       dict(workers=()), dict(workers=(self.worker, self.worker))):
            with self.assertRaises(ValueError):
                compare(self.before, replace(self.after, **change), {"old"})


if __name__ == "__main__":
    unittest.main()
