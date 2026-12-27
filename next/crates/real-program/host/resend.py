"""Separate person-action control for the lost second write in the drain story."""
import json
from pathlib import Path
import sys

from cuts import calls


def control(sweep):
    class Resend(sweep):
        ending = None
        exited = False
        confirmed = False

        def send(self, raw):
            cmd = json.loads(raw).get("frame", {}).get("command", {})
            if cmd.get("command") == "prompt" and len(self.writes) == 3:
                # The host wrote to its socket. Discard exactly this frame
                # before forwarding it to the Machine, then kill the host.
                assert not self.restarted and cmd["session_id"] == "n-test"
                self.writes.append("second " + cmd["command_id"])
                self.kill()
                return
            if cmd.get("command") == "hibernate_session":
                assert not self.ending and cmd["expected_worker_epoch"] == self.old
                assert cmd["session_id"] == "n-test"
                self.ending = cmd["command_id"]
                self.ws.send(raw)
                return
            if cmd.get("command") == "ensure_session" and self.writes:
                assert self.confirmed and not self.pid.exists()
                assert cmd["session"]["agent_session_id"] == "guest-thread-codex"
            super().send(raw)

        def observe(self, frame):
            super().observe(frame)
            if not self.ending:
                return
            if frame.get("type") == "snapshot":
                worker = frame["worker"]
                if worker["worker_epoch"] == self.old and worker["state"] == "exited":
                    assert worker["exit_detail"] == "hibernated"
                    self.exited = True
            if frame.get("type") == "command_ack" and frame["command_id"] == self.ending:
                assert self.exited and frame["accepted"]
                self.confirmed = True

        def worker(self):
            page = self.request("/v1/commands", json.dumps(dict(tag="history", session="n-test")))
            return page["summary"].get("worker") or {}

        def story(self):
            super().story()
            assert self.restarted
            self.unknown_second()
            original = self.state["items"][1]
            self.old = self.snapshot["worker_epoch"]
            self.pid = Path("/proc")/(self.root/"worker-pids").read_text().strip()
            assert (self.pid/"exe").samefile("/etc/release-worker")
            self.call("end_worker", "end", attempt_id=self.worker()["attempt_id"])
            self.wait_for(lambda: self.confirmed and not self.pid.exists(), 35)
            self.wait_for(lambda: self.worker().get("state") == "ended")
            self.order = ["start","first","approve","second","start"]
            self.call("resume", "resume")
            self.until(lambda: self.snapshot["worker_epoch"] != self.old
                       and self.snapshot["state"] == "running")
            self.pump(1)
            before = calls(self.root)
            assert before[:5] == ["initialize","initialize","session/new","first","approve"]
            assert before[5:-3] in ([], ["cancel-after-finish"])
            assert before[-3:] == ["initialize","initialize","session/load"]
            assert len(self.writes) == 5 and self.state["items"][1] == original
            # New person action, using only text retrieved through history.
            (self.root/"thread-story").touch()
            self.order.append("second")
            self.call("prompt", "person-copy", text=original["text"])
            self.until(lambda: len(self.state["items"]) == 3
                       and self.state["items"][2]["state"]["tag"] == "delivered")
            self.pump(1)
            self.check()
            first, unknown, copy = self.state["items"]
            assert first["state"]["reply"] == "answer first" and unknown == original
            assert copy["prompt"] == "person-copy" and copy["text"] == original["text"]
            assert copy["state"]["reply"] == "answer second"
            assert self.answers() == ["answer first","answer second"]
            assert [w.split()[0] for w in self.writes] == self.order
            assert self.writes[-1] != self.writes[3]
            assert calls(self.root) == before + ["second"]
            print("original unknown preserved, one explicit copy delivered", file=sys.stderr)

    return Resend
