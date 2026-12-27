"""Acceptance assertions on the same four faults as the Machine recordings."""
import json
from pathlib import Path
import sys
import time

from cuts import calls
from guest import Refused


def checked(probe):
    class Recovery(probe):
        ending = None
        missing = None
        sequence = None
        resuming = False
        welcomes = 0

        def observe(self, frame):
            super().observe(frame)
            kind = frame.get("type")
            if kind == "welcome":
                self.welcomes += 1
            if kind == "command_ack" and self.ending and frame["command_id"] == self.ending:
                assert frame["session_id"] == "n-test" and not frame["accepted"]
                assert frame["reason"] == "session has no live worker"
                assert self.missing is None
                self.missing = time.monotonic()
            if kind == "crashed_worker_drained":
                assert frame["session_id"] == "n-test" and self.sequence is not None

        def send(self, raw):
            cmd = json.loads(raw).get("frame", {}).get("command", {})
            action = cmd.get("command")
            if action == "hibernate_session":
                assert self.case in ("idle","busy") and self.ending is None
                assert cmd["session_id"] == "n-test" and cmd["expected_worker_epoch"] == self.epoch
                self.ending = cmd["command_id"]
            if action == "drain_crashed_worker":
                assert self.case == "uncertain" and self.sequence is not None
                assert cmd["acknowledged_uncertain_sequence"] == self.sequence
            if action == "ensure_session" and self.writes:
                assert self.resuming and not self.pid.exists()
                assert cmd["session"]["agent_session_id"] == "guest-thread-codex"
            assert action != "cancel_turn"
            super().send(raw)

        def same_line(self, prior):
            self.check()
            assert self.ws is prior and self.welcomes == 1 and prior.close_code is None

        def resume_missing(self, prior):
            self.call("end_worker","end",attempt_id=self.writes[1].split()[1])
            self.wait_for(lambda: self.missing)
            self.wait_for(lambda: "End anyway" in (self.summary().get("issue") or {}).get("reason",""))
            try:
                self.call("end_anyway","early",end_id=self.ending)
            except Refused:
                pass
            else:
                raise AssertionError("early End anyway accepted")
            time.sleep(max(0, self.missing + 61 - time.monotonic()))
            self.same_line(prior)
            self.call("end_anyway","confirm",end_id=self.ending)
            self.pump(1)
            assert len(self.writes) == 2 and not self.pid.exists()
            self.order.append("start")
            self.resuming = True
            self.call("resume","resume")
            self.until(lambda: self.snapshot["state"] == "running"
                       and self.snapshot["worker_epoch"] != self.epoch
                       and self.snapshot.get("agent_session_id") == "guest-thread-codex")
            self.pump(1)
            self.same_line(prior)
            old,new = (self.root/"worker-pids").read_text().splitlines()
            assert old == self.pid.name and (Path("/proc")/new/"exe").samefile("/etc/release-worker")
            assert calls(self.root) == ["initialize","initialize","session/new","first",
                                        "initialize","initialize","session/load"]
            assert len(self.writes) == 3 and self.answers() == ["answer first"]
            item, = self.state["items"]
            assert item["text"] == "one" and item["state"]["reply"] == "answer first"

        def healthy_again(self, prior):
            self.wait_for(lambda: not self.summary().get("issue"))
            self.order.append("second")
            (self.root/"thread-story").touch()
            self.call("prompt","two",text="two")
            self.until(lambda: len(self.state["items"]) == 2
                       and self.state["items"][1]["state"]["tag"] == "delivered")
            self.pump(1)
            self.same_line(prior)
            assert self.snapshot["worker_epoch"] == self.epoch and not self.summary().get("issue")
            assert self.answers() == ["answer first","answer second"]
            assert (self.pid/"exe").samefile("/etc/release-worker")
            assert len(self.writes) == 3
            self.verify_calls()

        def uncertain(self, prior):
            updates = [e["update"] for e in self.state["events"]
                       if e.get("update", {}).get("sessionUpdate") == "cowboy_uncertain_effect"]
            effect, = updates
            prior.close()
            self.wait_for(lambda: self.ws is not prior)
            self.connect()
            self.wait_for(lambda: self.snapshot and self.snapshot.get("uncertain_effect"))
            assert self.snapshot["worker_epoch"] == self.epoch
            assert self.snapshot["uncertain_effect"] == dict(method=effect["method"], sequence=effect["sequence"])
            assert self.pid.exists() and not self.drain and effect["sequence"] > 0
            self.wait_for(lambda: self.summary().get("issue"))
            self.sequence = effect["sequence"]
            self.call("end_worker","end",attempt_id=self.writes[1].split()[1])
            self.wait_for(lambda: self.drained and not self.pid.exists(),35)
            self.wait_for(lambda: (self.summary().get("worker") or {}).get("state") == "ended")
            self.pump(1)
            assert self.drain["acknowledged_uncertain_sequence"] == self.sequence
            assert len(self.writes) == 2 and self.state["items"][0]["text"] == "one"
            self.diagnostic("uncertain")
            actual = calls(self.root)
            expected = ["initialize","initialize","session/new","first"]
            # A confirmed drain can cancel an already returned ACP request.
            assert actual in (expected, expected + ["cancel-after-finish"]), actual

        def recovery(self, prior):
            self.same_line(prior)
            if self.case == "uncertain":
                self.uncertain(prior)
            elif self.case == "local-gap":
                self.healthy_again(prior)
            else:
                self.resume_missing(prior)
            self.check()
            assert not (self.root/"overlap").exists()
            print("RECOVERY passed", self.case, self.welcomes, calls(self.root), file=sys.stderr)

    return Recovery
