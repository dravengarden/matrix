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
    def __init__(self, root, cut, stop_first):
        self.root = root
        self.stop_first = stop_first
        # One revision for each binding, attempt or event in the expected order.
        self.steps = ["bind", "create", "epoch", "ready", "first", "turn_started",
                      "update", "permission_request", "approve", "permission_resolved"]
        if not stop_first:
            self.steps.extend(["turn_ended", "second", "turn_started", "update"])
        self.steps.extend(["stop", "turn_ended"])
        self.order = [step for step in self.steps if step in COMMANDS]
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
                    assert name == self.order[len(self.writes)], (name, self.writes)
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
        assert self.writes == self.order[:2], self.state
        self.until("turn_started")
        # Keep queued input separate from committed link attempts.
        self.input("queue")
        self.input("drain")
        assert self.state["queued"] == ["two"]
        self.until("permission_request")
        assert self.writes == self.order[:2]
        self.input("approve")
        self.until("permission_resolved")
        self.input("drain")
        assert self.state["queued"] == ["two"]
        if not self.stop_first:
            assert self.until("turn_ended")["event"]["turn_id"] == "first"
            assert self.until("snapshot")["worker"]["state"] == "running"
            self.input("drain")
            assert self.state["queued"] == []
            self.until("turn_started")
            self.until("update")
        self.input("stop")
        assert self.until("turn_ended")["event"]["stop_reason"] == "cancelled"
        if self.stop_first:
            self.input("drain")
            assert self.state["queued"] == ["two"]
        assert self.writes == self.order
        self.input("duplicates")
        for _ in range(100):
            if (self.root / "complete").exists():
                break
            time.sleep(.02)
        assert (self.root / "complete").exists()
        assert (self.root / "calls").read_text().splitlines() == self.order[1:]
        self.check(len(self.steps))
        self.driver.kill()
        self.driver.wait(timeout=5)
        self.recover()

    def check(self, rev):
        assert self.state["revision"] == rev
        prefix = self.steps[:rev]
        assert self.state["attempts"] == [
            [name, "written" if name in ("first", "second") and pos < rev else "unknown"]
            for pos, name in enumerate(prefix, 1) if name in COMMANDS]
        events = self.state["events"]
        assert [e["event"] for e in events] == [name for name in prefix if name in EVENTS]
        answers = ["answer first", "answer second"][:prefix.count("update")]
        assert [e["update"]["content"]["text"] for e in events if e["event"] == "update"] == answers
        queued = rev >= 7 or self.cut in (("after", 0), ("before", 7))
        assert self.state["queued"] == (["two"] if queued and "second" not in prefix else [])

    def recover(self):
        self.start()
        self.input("inspect")
        rev = len(self.steps)
        if self.cut:
            rev = 6 if self.cut[1] == 0 else self.cut[1] - (self.cut[0] == "before")
        self.check(rev)
        prior = self.state
        written = self.writes.copy()
        self.input("duplicates")
        assert self.state == prior and self.writes == written

    def run(self):
        self.root.mkdir(mode=0o700)
        if self.stop_first:
            (self.root / "stop-first").touch()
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
                "--workspace", "fixture=" + str(self.root.parent.parent / "workspace"),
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


COMMANDS = {"create", "first", "approve", "second", "stop"}
EVENTS = {"ready", "turn_started", "update", "permission_request", "permission_resolved", "turn_ended"}


if __name__ == "__main__":
    guest_only()
    base = Path("/run/user/1000/story")
    base.mkdir(mode=0o700)
    (base / "workspace").mkdir(mode=0o700)
    for stop_first in (True, False):
        case = base / ("stop" if stop_first else "drain")
        case.mkdir(mode=0o700)
        normal = Trial(case / "normal", None, stop_first)
        normal.run()
        # Zero labels the distinct queue commit after the first TurnStarted.
        commits = list(range(1, len(normal.steps) + 1))
        commits.insert(6, 0)
        assert normal.commits == [(edge, i) for i in commits for edge in ("before", "after")]
        for index, cut in enumerate(normal.commits):
            Trial(case / str(index), cut, stop_first).run()
        print(case.name, len(normal.commits), "commit cuts passed")
