"""Additional cases on the disposable execution guest's Split trial."""
import json
from pathlib import Path
import sys
import threading

sys.path.insert(0, "/etc")
import endpoint
import boundary
from split import SOURCE, Split


class Cut(Split):
    invocation = None
    operation = None

    def check(self):
        super().check()
        if hasattr(self, "peer") and self.peer.error:
            raise self.peer.error

    def before_snapshot(self, host, packet):
        # Both directions are independent. Interrupt the code line after
        # the effect, before the service receives the operation's answer.
        if self.code_peer:
            event = packet.get("event", {})
            if self.invocation and event.get("request_id") == self.invocation:
                self.wait_for(lambda: self.observed.is_set() or len(self.starts) > 1, 5)
                self.invocation = None
                host.close_socket()
                self.lost.set()
            return
        frame = packet.get("frame", {})
        request = frame.get("request", {})
        if request.get("command", {}).get("invocation", {}).get("method") != "process/start":
            return super().before_snapshot(host, packet)
        assert self.operation is None, "unexpected second worker invocation"
        self.operation = request
        # Send the actual request first. Replay with the same operation ID
        # but a distinct transport correlation, as a reconnecting peer would.
        host.send(json.dumps(packet))
        request["request_id"] = "probe_retry"
        if Path("/etc/repeat-mutant").exists():
            request["command"]["invocation"]["operation_id"] = "different"
        host.send(json.dumps(packet))
        return True

    def send(self, body):
        command = json.loads(body).get("command", {})
        action = command.get("request", {}).get("action", {})
        call = action.get("command", {})
        if call.get("invocation", {}).get("method") == "process/start":
            assert self.code_peer
            self.starts.append(command["request_id"])
            self.invocation = command["request_id"]
        if call.get("kind") == "observe":
            self.observed.set()
        super().send(body)

    def story(self):
        boundary.config(self.root)
        boundary.absent(self)
        self.peer.lost = threading.Event()
        self.peer.observed = threading.Event()
        self.peer.starts = []
        (self.root / "no-question").touch()
        with endpoint.serve("normal"):
            self.call("create", "one", first="one", provider="codex")
            self.wait_for(self.peer.lost.is_set, 30)
            self.until(lambda: (self.state["sessions"][0].get("issue") or {}).get("state") == "held")
            assert "Code Machine offline" in self.state["sessions"][0]["issue"]["reason"]
            workspace = Path(self.binding["workspace"]["cwd"])
            assert workspace.is_relative_to(self.peer.root)
            assert Path(self.binding["runtime"]["cwd"]).is_relative_to(self.root)
            assert not (SOURCE / "proof").exists()
            self.wait_for(lambda: (workspace / "proof").exists())
            assert len(self.peer.starts) == 1, "duplicate invocation"
            assert self.peer.observed.is_set(), "same operation was not observed"
            assert (workspace / "proof").read_text() == "once"
            assert not (Path(self.binding["runtime"]["cwd"]) / "proof").exists()
            self.check()
            endpoint.once()
            print("PASS T8 interrupted reply, repeat observes, held, one remote effect", flush=True)
