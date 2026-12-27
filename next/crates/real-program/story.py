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


class UnexpectedCalls(AssertionError):
    pass


class Trial:
    def __init__(self, root, cut, stop_first, control=False):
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
        self.control = control
        self.restarted = False
        self.snapshot = None
        self.writes = []
        self.control_acks = set()
        self.commits = []
        self.provider = None
        self.state = None

    def start(self):
        # Joined service adapter replaces the guest endpoint executable here.
        self.driver = self.stack.enter_context(subprocess.Popen(
            [sys.argv[2]], cwd=self.root, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            text=True))
        self.stack.callback(self.driver.kill)

    def input(self, text):
        driver = self.driver
        print(text, file=driver.stdin, flush=True)
        for line in driver.stdout:
            kind, body = line.rstrip().split(" ", 1)
            if kind == "closed":
                assert text == "disconnect" and body == "socket"
                continue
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
                        self.register(cmd["session"])
                self.ws.send(body)
                if frame.get("type") == "core_command" and name != "create":
                    if self.control and self.restarted and name == "approve":
                        self.ws.send(body)
                    self.checkpoint(("sent", self.steps.index(name) + 1))
                continue
            assert kind in ("before", "after")
            step = (kind, int(body))
            self.checkpoint(step)
            print("continue", file=driver.stdin, flush=True)
        raise AssertionError(("link exited", self.writes, text[:100], self.state))

    def register(self, launch):
        (self.root / "launch").write_text(json.dumps(launch))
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

    def checkpoint(self, step):
        self.commits.append(step)
        if step == self.cut and not self.restarted:
            self.driver.kill()
            assert self.driver.wait(timeout=5) == -signal.SIGKILL
            raise Cut

    def receive(self):
        raw = self.ws.recv(timeout=8)
        inner = json.loads(raw).get("frame", {})
        assert inner.get("accepted", True), inner.get("reason")
        if inner.get("type") == "command_ack" and inner["command_id"] in ("approve", "stop"):
            self.control_acks.add(inner["command_id"])
        self.input(raw)
        if inner.get("type") == "welcome":
            workers = inner["workers"]
            assert len(workers) <= 1
            self.snapshot = workers[0] if workers else None
        if inner.get("type") == "snapshot":
            self.snapshot = inner["worker"]
        if self.snapshot:
            assert self.snapshot["worker_epoch"] == "epoch"
        return inner.get("type")

    def connect(self, timeout=15):
        self.ws = self.connected.get(timeout=timeout)
        self.snapshot = None
        self.input("open")
        for _ in range(80):
            if self.receive() == "welcome":
                return
        raise AssertionError("missing broker welcome")

    def duplicates(self):
        prior = self.state
        count = len(self.writes)
        self.input("duplicates")
        assert self.state == prior and len(self.writes) == count

    def through(self, revision):
        for _ in range(80):
            if self.state["revision"] >= revision:
                return
            self.receive()
        raise AssertionError(("missing event", revision))

    def queued(self):
        """Optional interruption while the first turn is running."""

    def story(self):
        rev = self.state["revision"]
        if rev < 2:
            self.input("create")
        if rev < 3:
            self.input("bind")
        if rev < 4:
            if not self.snapshot:
                while self.receive() != "snapshot":
                    pass
            (self.root / "adopted").touch()
            self.through(4)
        if rev < 5:
            self.input("first")
            assert self.writes == self.order[:2], self.state
        self.through(6)
        if rev <= 6 and not self.state["queued"]:
            self.input("queue")
        if rev <= 8:
            self.input("drain")
            assert self.state["queued"] == ["two"]
            self.queued()
            self.through(8)
            assert self.writes == self.order[:2]
            self.input("approve")
        self.through(10)
        if rev <= 10:
            self.input("drain")
            assert self.state["queued"] == ["two"]
        if not self.stop_first:
            self.through(11)
            if rev < 12:
                while self.snapshot["state"] != "running":
                    self.receive()
                self.input("drain")
                assert self.state["queued"] == []
            self.through(14)
        if rev < len(self.steps) - 1:
            self.input("stop")
        self.through(len(self.steps))
        assert self.state["events"][-1]["stop_reason"] == "cancelled"
        if self.stop_first:
            self.input("drain")
            assert self.state["queued"] == ["two"]
        self.duplicates()
        self.check(len(self.steps))
        self.verify_calls(self.order)

    def verify_calls(self, expected):
        assert self.writes == expected, (self.writes, expected)
        if expected == self.order:
            for _ in range(100):
                if (self.root / "complete").exists():
                    break
                time.sleep(.02)
            assert (self.root / "complete").exists()
        log = self.root / "calls"
        actual = log.read_text().splitlines() if log.exists() else []
        if actual != expected[1:]:
            raise UnexpectedCalls(actual, expected[1:])

    def check(self, rev):
        assert self.state["revision"] == rev
        prefix = self.steps[:rev]
        written = set(self.control_acks)
        if "ready" in prefix:
            written.add("create")
        if "turn_started" in prefix:
            written.add("first")
        if prefix.count("turn_started") == 2:
            written.add("second")
        assert self.state["attempts"] == [
            [name, "written" if name in written else "unknown"]
            for name in prefix if name in COMMANDS], (self.state["attempts"], written)
        events = self.state["events"]
        assert [e["event"] for e in events] == [name for name in prefix if name in EVENTS]
        answers = ["answer first", "answer second"][:prefix.count("update")]
        assert [e["update"]["content"]["text"] for e in events if e["event"] == "update"] == answers
        queued = rev >= 7 or self.cut in (("after", 0), ("before", 7))
        assert self.state["queued"] == (["two"] if queued and "second" not in prefix else [])

    def recover(self):
        self.restarted = True
        self.ws.close()
        self.start()
        self.input("inspect")
        edge, index = self.cut
        rev = 6 if index == 0 else index - (edge == "before")
        self.check(rev)
        self.connect()
        if rev >= 4:
            assert self.snapshot and self.snapshot["session_id"] == "n-test"
        if rev == len(self.steps):
            # Killed after recording the last event but before sending its ACK.
            # Feed its replay to the reopened link even though the log is full.
            while self.receive() != "worker_event":
                pass
            self.check(rev)
        self.duplicates()
        if edge == "after" and index and self.steps[index-1] in COMMANDS:
            # Committed before socket handoff. A new endpoint cannot tell
            # this case from a lost response. Never manufacture a retry.
            assert self.state["attempts"][-1] == [self.steps[index-1], "unknown"]
            self.verify_calls([s for s in self.steps[:index-1] if s in COMMANDS])
            print("held unknown", self.steps[index-1])
            return
        self.story()

    def run(self):
        self.root.mkdir(mode=0o700)
        if self.stop_first:
            (self.root / "stop-first").touch()
        state = self.root / "state"
        state.mkdir()
        self.connected = queue.Queue()
        done = threading.Event()

        def controller(ws):
            self.connected.put(ws)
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
            self.start()
            self.connect()
            try:
                self.story()
                assert self.cut is None
            except Cut:
                self.recover()
            assert self.restarted == bool(self.cut)
            print("passed", self.cut, len(self.writes), "commands")


COMMANDS = {"create", "first", "approve", "second", "stop"}
EVENTS = {"ready", "turn_started", "update", "permission_request", "permission_resolved", "turn_ended"}


if __name__ == "__main__":
    guest_only()
    base = Path("/run/user/1000/story")
    base.mkdir(mode=0o700)
    (base / "workspace").mkdir(mode=0o700)
    (base / "stop").mkdir(mode=0o700)
    try:
        Trial(base / "stop" / "duplicate", ("before", 9), True, control=True).run()
    except UnexpectedCalls as mismatch:
        assert mismatch.args == (["first", "approve", "approve", "stop"],
                                 ["first", "approve", "stop"])
        print("worker recorded duplicate approval after reconnect")
    else:
        raise AssertionError("duplicate escaped")
    for stop_first in (True, False):
        case = base / ("stop" if stop_first else "drain")
        case.mkdir(mode=0o700, exist_ok=True)
        normal = Trial(case / "normal", None, stop_first)
        normal.run()
        # Zero labels the distinct queue commit after the first TurnStarted.
        commits = list(range(1, len(normal.steps) + 1))
        commits.insert(6, 0)
        expected = [(edge, i) for i in commits for edge in ("before", "after")]
        assert [c for c in normal.commits if c[0] != "sent"] == expected
        assert [i for edge, i in normal.commits if edge == "sent"] == [
            normal.steps.index(name) + 1 for name in normal.order[1:]]
        for index, cut in enumerate(normal.commits):
            print("testing", case.name, cut, file=sys.stderr)
            Trial(case / str(index), cut, stop_first).run()
        print(case.name, len(normal.commits), "cuts passed")
