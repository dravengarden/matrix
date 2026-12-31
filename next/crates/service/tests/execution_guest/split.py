"""Two separately enrolled Machines, one offline guest, no provider network."""
import copy
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import threading

sys.path.insert(0, "/etc")
from guest import BASE, NAME, guest_only
from installed import Installed

guest_only()
TOKEN = "synthetic-code-machine-token"
SOURCE = BASE / "source"


class Split(Installed):
    code_peer = False
    probed = False
    reply = None

    def setup(self):
        super().setup()
        path = self.root / "config"
        config = json.loads(path.read_bytes())
        executor = json.loads(Path("/etc/execution.json").read_bytes())["executor"]
        config["machines"]["code"] = hashlib.sha256(TOKEN.encode()).hexdigest()
        config["service_id"] = NAME
        config["execution"] = dict(service=NAME, worker="fixture", code="code",
                                   workspace="project", source_path=str(SOURCE),
                                   executor_digest="sha256:" + executor["sha256"])
        path.write_text(json.dumps(config))

    def connect(self):
        super().connect()
        self.peer = peer = copy.copy(self)
        peer.code_peer = True
        peer.root = root = BASE / "code"
        root.mkdir()
        (root / "state").mkdir()
        port = peer.listen(("127.0.0.1", 0))
        peer.machine = child = self.stack.enter_context(subprocess.Popen([
            sys.argv[1], "--no-browser", "--machine-id", "code", "--service-id", NAME,
            "--socket", str(root/"broker"), "--provider-usage-socket", str(root/"usage"),
            "--state-dir", str(root/"state"), "--workspace", "project=" + str(SOURCE),
            "--spawn-mode", "systemd-user", "--desired-generation", "fixture",
            "--worker-command", sys.argv[2], "--execution-config", "/etc/execution.json",
            "--controller-url", f"http://127.0.0.1:{port}", "--max-sessions", "1",
            "--enrollment-token", TOKEN], stdout=subprocess.DEVNULL))
        self.stack.callback(child.kill)
        self.wait_for(lambda: self.request("/healthz")["machine_away_since_ms"]["code"] is None)

    def before_snapshot(self, host, packet):
        # Hold the first real snapshot at the guest bridge. These synthetic
        # probes exercise the startup ordering without changing the worker.
        frame = packet.get("frame", {})
        if self.code_peer or self.probed or frame.get("type") != "snapshot":
            return
        worker = frame["worker"]
        epoch = worker["worker_epoch"]
        if epoch.startswith("broker-"):
            return
        self.probed = True
        identity = dict(session_id=worker["session_id"], worker_epoch=epoch)
        self.arrived = threading.Event()

        def describe(label, claimed_epoch):
            self.arrived.clear()
            request = dict(identity, request_id=label, binding=self.binding,
                           command=dict(kind="describe"))
            request["worker_epoch"] = claimed_epoch
            host.send(json.dumps(dict(type="runtime", frame=dict(
                type="execution_request", request=request))))
            assert self.arrived.wait(10), label
            assert self.reply["request_id"] == label
            return self.reply["response"]

        assert describe("probe_early", epoch) == dict(kind="refused", reason="unavailable")
        host.send(json.dumps(dict(type="runtime", frame=dict(
            identity, type="worker_event", runtime_seq=1, agent_no=worker.get("agent_no"),
            event=dict(event="update", update={"sessionUpdate": "fixture"})))))
        assert describe("probe_old", "other") == dict(kind="refused", reason="identity_mismatch")
        result = describe("probe_current", epoch)
        assert result["kind"] == "call" and result["response"]["kind"] == "ready", result["kind"]
        print("PASS early Describe unavailable, event activates only its epoch before snapshot",
              file=sys.stderr, flush=True)

    def restart_host(self):
        import signal
        self.ready.clear()
        os.killpg(self.driver.pid, signal.SIGKILL)
        self.driver.wait(timeout=10)
        self.start()
        self.peer.port = self.port
        self.peer.driver = self.driver
        self.peer.killed = self.killed
        self.ready.set()
        self.wait_for(lambda: all(value is None for value in
                                 self.request("/healthz")["machine_away_since_ms"].values()), 40)

    def interruptions(self):
        self.original = self.binding
        epoch = self.snapshot["worker_epoch"]
        for machine in (self.peer, self, None):
            checks = self.peer.descriptions
            if machine is None:
                self.restart_host()
            else:
                previous = machine.ws
                previous.close()
                self.wait_for(lambda: previous is not machine.ws, 40)
            self.wait_for(lambda: self.peer.descriptions > checks, 35)
            self.until(lambda: not self.state["sessions"][0].get("issue"))
            assert self.snapshot["worker_epoch"] == epoch
            assert self.binding == self.original
            print("PASS live split recovery", checks, flush=True)

    descriptions = 0

    def machine_only(self, packet):
        if self.code_peer:
            print("code frame", packet.get("type"), packet.get("frame", {}).get("type"), packet.get("event", {}).get("event"), flush=True, file=sys.stderr)
        response = packet.get("event", {}).get("response")
        if response:
            print("execution response", response["kind"], response.get("reason"), flush=True, file=sys.stderr)
        return False

    def send(self, body):
        packet = json.loads(body)
        reply = packet.get("frame", {}).get("reply", {})
        if reply.get("request_id", "").startswith("probe_"):
            self.reply = reply
            self.arrived.set()
            return
        action = packet.get("command", {}).get("request", {}).get("action")
        if action:
            assert self.code_peer == (action["kind"] != "prepare_runtime")
            cmd = action.get("command", {})
            if cmd.get("kind") == "describe":
                self.descriptions += 1
            assert action["kind"] != "close"
            print("execution", action["kind"], cmd.get("kind"),
                  cmd.get("invocation", {}).get("method"), flush=True, file=sys.stderr)
        launch = packet.get("frame", {}).get("command", {}).get("session")
        if isinstance(launch, dict):
            assert not self.code_peer
            self.binding = launch["execution_binding"]
            assert self.binding["environment"]["machine_id"] == "code"
            assert self.binding["runtime"]["cwd"] == launch["cwd"]
        super().send(body)

    def story(self):
        (self.root/"no-question").touch()
        self.call("create", "one", first="one", provider="codex")
        try:
            self.wait_for(lambda: (self.root/"roundtrip").exists(), 30)
        except AssertionError:
            self.input("inspect")
            print(self.state["sessions"], file=sys.stderr)
            raise
        workspace = Path(self.binding["workspace"]["cwd"])
        runtime = Path(self.binding["runtime"]["cwd"])
        assert self.probed
        assert workspace.is_relative_to(self.peer.root)
        assert runtime.is_relative_to(self.root)
        assert (workspace/"proof").read_text() == "once"
        assert not (runtime/"proof").exists() and not (SOURCE/"proof").exists()
        self.until(lambda: self.answers() == ["answer first"])
        self.verify_calls()
        self.peer.machine.kill()
        self.peer.machine.wait(timeout=10)
        self.until(lambda: (self.state["sessions"][0].get("issue") or {}).get("state") == "held")
        assert "Code Machine offline" in self.state["sessions"][0]["issue"]["reason"]
        assert (workspace/"proof").read_text() == "once"
        print("PASS split execution, single remote effect, file read and visible offline hold", flush=True, file=sys.stderr)


os.umask(0o077)
BASE.mkdir()
(BASE/"workspace").mkdir()
SOURCE.mkdir()
subprocess.run(["git", "init", "-q"], cwd=SOURCE, check=True)
subprocess.run(["git", "-c", "user.name=fixture", "-c", "user.email=test@example.invalid",
                "commit", "-qm", "initial", "--allow-empty"], cwd=SOURCE, check=True)
trial = Split(BASE/"codex", None, False, "normal")
trial.provider = "codex"
trial.content = Path(sys.argv[4])
trial.account = "11111111-1111-4111-8111-111111111111"
trial.run()
