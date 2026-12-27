"""Two disposable guests, real Machine and worker, synthetic native profile."""
import json
import os
from pathlib import Path
import sys
import time

sys.path.insert(0, "/etc")
from guest import BASE, Host, Refused, guest_only
from installed import Installed
from provider import wait_for

CONTENT = Path("/etc/codex-package").resolve()
ACCOUNT = "11111111-1111-4111-8111-111111111111"


def stage():
    trial = Installed(BASE/"codex", None, False)
    trial.account, trial.provider, trial.content = ACCOUNT, "codex", CONTENT
    trial.release = json.loads((CONTENT/"plugin-release.json").read_bytes())
    package = trial.root/"state/plugins/codex"
    generation = Path("generations")/trial.digest.removeprefix("sha256:")
    (package/generation).mkdir(parents=True)
    (package/generation/"content").symlink_to(CONTENT)
    (package/"active").symlink_to(generation)
    trial.native_profile()


def endpoint():
    from tls import TLS

    class Codex(Installed, TLS):
        def queued(self):
            self.rtt()
            self.input("inspect")
            assert self.state["items"][1]["state"]["tag"] == "waiting"
            assert self.events().count("turn_started") == 1
            old = self.ws
            (self.root/"queued-offline").touch()
            if self.case == "tls":
                return
            if self.case == "silent":
                wait_for("blackhole", 5)
                pong = old.ping()
            self.wait_for(lambda: self.request("/healthz")["machine_away_since_ms"]["fixture"] is not None, 35)
            (self.root/"away").touch()
            if self.case == "silent":
                elapsed = time.monotonic() - self.last_frame
                print("silent expiry seconds", elapsed, flush=True)
                assert 29 <= elapsed <= 34 and not pong.is_set()
                (self.root/"expired").touch()
            self.wait_for(lambda: self.ws is not old, 400)
            self.connect()
            self.wait_for(lambda: self.snapshot and self.snapshot["current_turn_id"] == self.writes[1].split()[1])
            assert len(self.writes) == 2
            self.rtt()

        def verify_calls(self):
            # The VM driver reads the independent ACP log from the peer.
            assert [w.split()[0] for w in self.writes] == self.order

        def observe(self, frame):
            Installed.observe(self, frame)
            if frame.get("type") == "command_ack" and frame["command_id"] == self.end_command:
                assert not frame["accepted"] and frame["reason"] == "session has no live worker"
                self.missing = time.monotonic()

        end_command = None
        missing = None
        resuming = False

        def send(self, raw):
            cmd = json.loads(raw).get("frame", {}).get("command", {})
            if self.case not in ("worker","power"):
                return Installed.send(self, raw)
            if cmd.get("command") == "hibernate_session":
                assert self.end_command is None and cmd["expected_worker_epoch"] == self.old_epoch
                self.end_command = cmd["command_id"]
                self.ws.send(raw)
                return
            if cmd.get("command") == "ensure_session" and self.writes:
                assert self.resuming and cmd["session"]["agent_session_id"] == "guest-thread-codex"
            Host.send(self, raw)

        def loss(self):
            self.order = ["start","first","start"]
            self.call("create", "one", first="one", provider=self.provider)
            self.until(lambda: self.answers() == ["answer first"])
            self.old_epoch = self.snapshot["worker_epoch"]
            old = self.ws
            (self.root/"busy").touch()
            wait_for("killed", 20)
            if self.case == "power":
                self.wait_for(lambda: self.request("/healthz")["machine_away_since_ms"]["fixture"] is not None, 40)
                (self.root/"away").touch()
                self.wait_for(lambda: self.ws is not old, 90)
                self.connect()
            else:
                self.wait_for(lambda: self.snapshot and self.snapshot["state"] in ("exited","crashed"), 25)
            self.input("inspect")
            assert len(self.writes) == 2 and [i["text"] for i in self.state["items"]] == ["one"]
            self.call("end_worker", "end", attempt_id=self.writes[1].split()[1])
            self.wait_for(lambda: self.missing, 20)
            try:
                self.call("end_anyway", "early", end_id=self.end_command)
            except Refused:
                pass
            else:
                raise AssertionError("early confirmation accepted")
            time.sleep(max(0, 61 - (time.monotonic()-self.missing)))
            assert len(self.writes) == 2
            self.call("end_anyway", "confirm", end_id=self.end_command)
            self.pump(1)
            assert len(self.writes) == 2
            self.resuming = True
            self.call("resume", "resume")
            self.until(lambda: self.snapshot and self.snapshot["state"] == "running"
                       and self.snapshot["worker_epoch"] != self.old_epoch
                       and self.events().count("agent_session_id") >= 1)
            self.pump(1)
            assert self.snapshot["agent_session_id"] == "guest-thread-codex"
            assert [i["text"] for i in self.state["items"]] == ["one"]
            print("after End anyway", self.case, self.state["items"][0]["state"]["tag"],
                  "answers",len(self.answers()),"commands",[w.split()[0] for w in self.writes],flush=True)
            # This story waited for a reply before the kill. Closing that
            # written turn must preserve the reply, including in HTTP history.
            result = self.state["items"][0]["state"]
            assert result["tag"] == "delivered" and result["reply"] == "answer first", result["tag"]
            assert self.answers() == ["answer first"]
            self.verify_calls()

    trial = Codex(Path.cwd(), None, False)
    trial.provider, trial.account, trial.content = "codex", ACCOUNT, CONTENT
    trial.run()


if __name__ == "__main__":
    guest_only()
    os.umask(0o077)
    if sys.argv[1] == "stage":
        stage()
    else:
        endpoint()
