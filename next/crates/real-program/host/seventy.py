"""Cross the live-worker limit on one authenticated Machine line."""
import json
from pathlib import Path
import sys

from cuts import calls


def exercise(installed, base, source):
    class Sequence(installed):
        connections = 0
        welcomes = 0
        ending = None

        def setup(self):
            super().setup()
            (self.root/"seventy").touch()
            path = self.root/"config"
            config = json.loads(path.read_text())
            # This guest account ordinarily stops at 16. Keep concurrency,
            # spacing and the actual link capacity unchanged.
            config["account"]["policy"]["limits"].update(starts_per_hour=70, sessions_kept=70)
            path.write_text(json.dumps(config))

        def bridge(self, peer):
            self.connections += 1
            super().bridge(peer)

        def check(self):
            super().check()
            if hasattr(self, "line"):
                assert self.connections == self.welcomes == 1 and self.ws is self.line
                assert self.line.close_code is None and self.machine.poll() is None

        def send(self, body):
            cmd = json.loads(body).get("frame", {}).get("command", {})
            kind = cmd.get("command")
            if kind:
                expected = ("ensure_session", "prompt", "hibernate_session")
                assert kind == expected[len(self.writes) % 3], (self.sid, kind)
                if kind == "ensure_session":
                    launch = cmd["session"]
                    assert launch["session_id"] == self.sid and launch["provider"] == "codex"
                    assert launch["provider_generation_digest"] == self.digest
                    assert launch["provider_account_id"] == self.account
                else:
                    assert cmd["session_id"] == self.sid
                if kind == "hibernate_session":
                    assert cmd["expected_worker_epoch"] == self.epoch
                    self.ending = cmd["command_id"]
                self.writes.append(kind)
            self.ws.send(body)

        def observe(self, frame):
            if frame.get("type") == "welcome":
                self.welcomes += 1
            if not self.ending:
                return
            if frame.get("type") == "snapshot":
                worker = frame["worker"]
                if worker["worker_epoch"] == self.epoch and worker["state"] == "exited":
                    assert worker["session_id"] == self.sid and worker["exit_detail"] == "hibernated"
                    self.exited = True
            if frame.get("type") == "command_ack" and frame["command_id"] == self.ending:
                assert self.exited and frame["accepted"] and frame["session_id"] == self.sid
                self.confirmed = True

        def api(self, tag, **fields):
            self.check()
            return self.request("/v1/commands", json.dumps(dict(tag=tag, session=self.sid, **fields)))

        def delivered(self):
            page = self.api("history")
            self.state = page
            if not page["items"]:
                return False
            item, = page["items"]
            assert item["text"] == self.sid
            if item["state"]["tag"] != "delivered":
                return False
            assert item["state"]["reply"] == "answer " + self.sid
            self.target = page["summary"].get("worker") or {}
            return self.target.get("state") == "available"

        def story(self):
            self.wait_for(lambda: self.welcomes == 1)
            self.line = self.ws
            epochs = set()
            for i in range(1,71):
                self.sid = f"n-short-{i}"
                self.ending = None
                self.exited = self.confirmed = False
                before = len(calls(self.root))
                assert self.api("create", operation=f"create-{i}", first=self.sid,
                                provider="codex")["tag"] == "accepted"
                self.wait_for(self.delivered, 30)
                assert self.snapshot["session_id"] == self.sid
                self.epoch = self.snapshot["worker_epoch"]
                assert self.epoch and not self.epoch.startswith("broker-") and self.epoch not in epochs
                epochs.add(self.epoch)
                pids = (self.root/"worker-pids").read_text().splitlines()
                assert len(pids) == i
                proc = Path("/proc")/pids[-1]
                assert (proc/"exe").samefile("/etc/release-worker")
                assert self.api("end_worker", operation=f"end-{i}",
                                attempt_id=self.target["attempt_id"])["tag"] == "accepted"
                self.wait_for(lambda: self.confirmed and not proc.exists(), 35)
                self.wait_for(lambda: (self.api("history")["summary"].get("worker") or {}).get("state") == "ended")
                actual = calls(self.root)[before:]
                expected = ["initialize","initialize","session/new",self.sid]
                assert actual in (expected, expected + ["cancel-after-finish"]), actual
                assert len(self.writes) == i*3
                self.check()
                print("ended", self.sid, "one answer, one exit", file=sys.stderr)
            assert not (self.root/"overlap").exists()
            print("70 sessions, 70 epochs, one Machine connection", file=sys.stderr)

    trial = Sequence(base/"codex", None, False)
    trial.provider = "codex"
    trial.account = "11111111-1111-4111-8111-111111111111"
    trial.content = source
    trial.run()
