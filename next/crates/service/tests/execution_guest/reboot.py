"""Offline guest bridge for a hard reboot of the separate workspace VM."""
import copy
import json
import os
from pathlib import Path
import sys
import threading

sys.path.insert(0, "/etc")
import conversation
import split
from split import BASE, Installed, Split

mutate = False
split.SOURCE = Path("/var/lib/fixture/source")


class Reboot(Split):
    def connect(self):
        Installed.connect(self)
        self.peer = peer = copy.copy(self)
        peer.code_peer = True
        peer.calls = []
        peer.replies = []
        peer.cut_reply = threading.Event()
        peer.listen(("0.0.0.0", 8100))
        (BASE / "listener").touch()
        self.wait_for(lambda: self.online(), 60)

    def online(self):
        return self.request("/healthz")["machine_away_since_ms"]["code"] is None

    def send(self, body):
        command = json.loads(body).get("command", {})
        action = command.get("request", {}).get("action", {})
        if action.get("kind") == "recover":
            assert self.code_peer
            if mutate and self.calls:
                action["intent"]["operation_id"] = "different"
            self.calls.append((command["request_id"], action))
            assert len(self.calls) <= 2
            assert self.calls[0][1] == action, "changed recovery intent"
        super().send(body)

    def before_snapshot(self, host, packet):
        if not self.code_peer:
            return super().before_snapshot(host, packet)
        event = packet.get("event", {})
        if not self.calls or event.get("request_id") != self.calls[-1][0]:
            return False
        response = event["response"]
        assert response["kind"] == "prepared", response["kind"]
        self.replies.append(response["binding"])
        if len(self.replies) == 1:
            # The real Machine committed the replacement. Withhold the reply.
            host.close_socket()
            self.cut_reply.set()
            return True
        return False

    def reboot_and_recover(self):
        (BASE / "reboot").touch()
        self.wait_for(lambda: not self.online(), 50)
        (BASE / "away").touch()
        self.wait_for(self.online, 80)
        self.call("resume", "resume")

        def issue():
            return (self.state["sessions"][0].get("issue") or {}).get("input_id", "")

        self.until(lambda: issue().startswith("recover:"))
        ticket = issue()
        previous = self.peer.ws
        self.call("reevaluate", "restore", input_id=ticket)
        self.wait_for(self.peer.cut_reply.is_set, 35)
        self.wait_for(lambda: self.peer.ws is not previous and self.online(), 45)
        self.until(lambda: issue() == ticket)
        assert len(self.peer.calls) == 1
        assert len((self.root / "worker-pids").read_text().splitlines()) == 1
        assert self.peer.calls[0][1]["session_id"] == "n-test"
        intent = self.peer.calls[0][1]["intent"]
        assert intent["previous"] == self.original
        assert ticket == "recover:" + intent["operation_id"]
        self.call("reevaluate", "repeat", input_id=ticket)

    def verify_recovery(self):
        assert not self.peer.error, self.peer.error
        first, second = self.peer.calls
        assert first[0] != second[0] and first[1] == second[1]
        assert self.peer.replies == [self.binding, self.binding]
        assert self.binding["revision"] == self.original["revision"] + 1
        for key in ("id", "workspace", "runtime", "access"):
            assert self.binding[key] == self.original[key]
        for key in ("id", "incarnation"):
            assert self.binding["environment"][key] != self.original["environment"][key]
        assert not Path(self.binding["workspace"]["cwd"]).exists()
        assert not (Path(self.binding["runtime"]["cwd"]) / "proof").exists()
        print("PASS dropped first recovery reply, two requests, one successor, native Resume", flush=True)


os.umask(0o077)
BASE.mkdir()
(BASE / "workspace").mkdir()
conversation.exercise(Reboot, BASE, Path(sys.argv[4]), False)
(BASE / "done").touch()
