"""Disposable guest. Machine launch adapted from 8193580b79fddb8ba9cffc661d2d8a38592e9741."""
import contextlib
import hashlib
import os
import json
from pathlib import Path
import queue
import signal
import subprocess
import sys
import threading
import time

from websockets.sync.server import serve
sys.path.insert(0, "/etc")
from provider import guest_only


class Cut(Exception):
    pass


class Trial:
    def __init__(self, root, cut):
        self.root = root
        self.cut = cut
        self.writes = []
        self.commits = []
        self.provider = None
        self.state = None

    def start(self):
        self.driver = self.stack.enter_context(subprocess.Popen(
            [sys.argv[2]], cwd=self.root, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            text=True))
        self.stack.callback(self.driver.kill)

    def input(self, text):
        driver = self.driver
        print(text, file=driver.stdin, flush=True)
        for line in driver.stdout:
            kind, body = line.rstrip().split(" ", 1)
            if kind == "state":
                self.state = json.loads(body)
                return
            if kind == "send":
                frame = json.loads(body).get("frame", {})
                if frame.get("type") == "core_command":
                    cmd = frame["command"]
                    name = cmd.get("command_id", "create")
                    assert name == ORDER[len(self.writes)], (name, self.writes)
                    self.writes.append(name)
                    if name == "create":
                        assert cmd["command"] == "ensure_session"
                        (self.root / "launch").write_text(json.dumps(cmd["session"]))
                        # A worker like the one surviving a broker restart. Register
                        # it before the Ensure reaches the broker for adoption.
                        ns = hashlib.sha256(bytes(self.root / "broker")).hexdigest()[:12]
                        unit = "cowboy-worker-" + ns + "-n-test"
                        self.provider = self.stack.enter_context(subprocess.Popen([
                            "systemd-run", "--user", "--pipe", "--quiet", "--collect",
                            "--unit=" + unit, "--working-directory=" + str(self.root),
                            "--setenv=PATH=" + os.environ["PATH"], sys.executable,
                            "/etc/provider.py"], stdout=subprocess.PIPE, text=True))
                        self.stack.callback(self.provider.kill)
                        self.stack.callback(subprocess.run, ["systemctl", "--user", "stop", unit],
                                            timeout=10, check=False)
                        assert self.provider.stdout.readline() == "registered\n"
                self.ws.send(body)
                continue
            assert kind in ("before", "after")
            step = (kind, int(body))
            self.commits.append(step)
            if step == self.cut:
                driver.kill()
                assert driver.wait(timeout=5) == -signal.SIGKILL
                raise Cut
            print("continue", file=driver.stdin, flush=True)
        raise AssertionError(("link exited", self.writes, text[:100], self.state))

    def until(self, kind):
        for _ in range(80):
            raw = self.ws.recv(timeout=6)
            msg = json.loads(raw)
            inner = msg.get("frame", {})
            name = inner.get("event", {}).get("event", inner.get("type", msg["type"]))
            if not self.cut:
                print("incoming", name, inner.get("worker", {}).get("state", ""), file=sys.stderr)
            assert inner.get("accepted", True), inner.get("reason")
            self.input(raw)
            if name == kind and (kind != "welcome" or inner):
                return inner
        raise AssertionError(kind)

    def story(self):
        self.input("open")
        self.until("welcome")
        self.input("create")
        self.input("bind")
        assert self.until("snapshot")["worker"]["worker_epoch"] == "epoch"
        (self.root / "adopted").touch()
        self.until("ready")
        self.input("first")
        assert self.writes == ORDER[:2], self.state
        self.until("turn_started")
        # Keep queued input separate from committed link attempts.
        self.input("queue")
        self.input("drain")
        assert self.state["queued"] == ["two"]
        self.until("permission_request")
        assert self.writes == ORDER[:2]
        self.input("approve")
        self.until("permission_resolved")
        assert self.until("turn_ended")["event"]["turn_id"] == "first"
        while self.until("snapshot")["worker"]["state"] != "running":
            pass
        self.input("drain")
        assert self.state["queued"] == []
        self.until("turn_started")
        self.until("update")
        self.input("stop")
        assert self.until("turn_ended")["event"]["stop_reason"] == "cancelled"
        assert self.writes == ORDER
        self.input("duplicates")
        for _ in range(100):
            if (self.root / "complete").exists():
                break
            time.sleep(.02)
        assert (self.root / "complete").exists()
        assert (self.root / "calls").read_text().splitlines() == ORDER[1:]
        assert self.state["attempts"] == [[i, "written" if i in ("first", "second") else "unknown"] for i in ORDER]
        assert [e["event"] for e in self.state["events"]] == EVENTS
        assert [e["update"]["content"]["text"] for e in self.state["events"]
                if e["event"] == "update"] == ["answer first", "answer second"]

    def recover(self):
        self.start()
        self.input("inspect")
        rev = 6 if self.cut[1] == 0 else self.cut[1] - (self.cut[0] == "before")
        assert self.state["revision"] == rev
        assert self.state["attempts"] == [
            [name, "written" if (name == "first" and rev >= 6) or (name == "second" and rev >= 13) else "unknown"]
            for name, pos in zip(ORDER, (2, 5, 9, 12, 15)) if rev >= pos]
        assert [e["event"] for e in self.state["events"]] == [
            e for e, pos in zip(EVENTS, (4, 6, 7, 8, 10, 11, 13, 14, 16)) if rev >= pos]
        queued = 7 <= rev < 12 or self.cut in (("after", 0), ("before", 7))
        assert self.state["queued"] == (["two"] if queued else [])
        prior = self.state
        written = self.writes.copy()
        self.input("duplicates")
        assert self.state == prior and self.writes == written

    def run(self):
        self.root.mkdir(mode=0o700)
        state = self.root / "state"
        state.mkdir()
        connected = queue.Queue()
        done = threading.Event()

        def controller(ws):
            connected.put(ws)
            done.wait(60)

        with contextlib.ExitStack() as stack:
            self.stack = stack
            ws = stack.enter_context(serve(controller, "127.0.0.1", 0, compression=None,
                                           ping_interval=None, close_timeout=1))
            threading.Thread(target=ws.serve_forever, daemon=True).start()
            endpoint = "http://127.0.0.1:" + str(ws.socket.getsockname()[1])
            machine = stack.enter_context(subprocess.Popen([
                sys.argv[1], "--no-browser", "--machine-id", "node", "--service-id",
                "svc-" + "1"*32, "--socket", str(self.root / "broker"),
                "--provider-usage-socket", str(self.root / "usage"), "--state-dir", str(state),
                "--workspace", "fixture=" + str(self.root.parent / "workspace"),
                "--spawn-mode", "systemd-user", "--desired-generation", "fixture",
                "--worker-command", "/run/current-system/sw/bin/false",
                "--controller-url", endpoint, "--max-sessions", "1"],
                stdout=subprocess.DEVNULL))
            stack.callback(machine.kill)
            stack.callback(done.set)
            self.ws = connected.get(timeout=15)
            self.start()
            try:
                self.story()
                assert self.cut is None
            except Cut:
                self.recover()
            print("passed", self.cut, len(self.writes), "commands")


ORDER = ["create", "first", "approve", "second", "stop"]
EVENTS = ["ready", "turn_started", "update", "permission_request", "permission_resolved",
          "turn_ended", "turn_started", "update", "turn_ended"]

if __name__ == "__main__":
    guest_only()
    base = Path("/run/user/1000/story")
    base.mkdir(mode=0o700)
    (base / "workspace").mkdir(mode=0o700)
    normal = Trial(base / "normal", None)
    normal.run()
    assert normal.commits == [(edge, i) for i in [*range(1, 7), 0, *range(7, 17)] for edge in ("before", "after")]
    for index, cut in enumerate(normal.commits):
        Trial(base / str(index), cut).run()
    print("all commit cuts passed")
