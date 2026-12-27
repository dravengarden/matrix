"""Disposable guest. Machine launch adapted from 8193580b79fddb8ba9cffc661d2d8a38592e9741."""
import contextlib
from concurrent.futures import ThreadPoolExecutor
import os
import json
from pathlib import Path
import queue
import signal
import sqlite3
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


DIGEST = "sha256:" + "a"*64


def check_frame(packet):
    cmd = packet.get("frame", {}).get("command", {})
    if isinstance(cmd, dict):
        assert cmd.get("command") != "stop_session", "destructive stop_session"
        assert not (cmd.get("command_id") or "").startswith("reset-"), "reset stop"


class Trial:
    provider = "fixture"

    @property
    def digest(self):
        return DIGEST

    def __init__(self, root, cut, stop_first, mode="normal"):
        self.root, self.cut, self.stop_first, self.mode = root, cut, stop_first, mode
        self.order = ["start", "first", "approve"] + ([] if stop_first else ["second"]) + ["stop"]
        self.restarted = False
        self.writes = []
        self.commits = 0
        self.state = None
        self.accepted = []
        self.restored = []
        self.snapshot = None
        self.refusal = None

    def start(self):
        self.driver = self.stack.enter_context(subprocess.Popen(
            [sys.argv[2]], cwd=self.root, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            text=True, start_new_session=True))
        def shutdown(child):
            if child.poll() is None:
                os.killpg(child.pid, signal.SIGKILL)
        self.stack.callback(shutdown, self.driver)

    def send(self, body):
        packet = json.loads(body)
        check_frame(packet)
        frame = packet.get("frame", {})
        if frame.get("type") != "core_command":
            self.ws.send(body)
            return
        cmd = frame["command"]
        kind = cmd["command"]
        name = self.order[len(self.writes)]
        if kind == "ensure_session":
            assert name == "start"
            launch = cmd["session"]
            assert launch["session_id"] == "n-test" and launch["provider"] == self.provider
            assert launch["provider_generation_digest"] == self.digest
            # Guest-only adapter. Empty selects the built-in fixture command.
            if self.mode != "refuse" and self.provider == "fixture":
                launch["provider_generation_digest"] = ""
            self.writes.append("start")
        else:
            assert kind == dict(first="prompt", second="prompt", third="prompt", approve="permission",
                                stop="cancel_turn")[name]
            self.writes.append(name + " " + cmd["command_id"])
        self.ws.send(json.dumps(packet) if self.provider == "fixture" else body)
        if self.cut == name and not self.restarted:
            self.kill()
        if name == "approve" and self.mode == "duplicate":
            assert self.restarted
            self.ws.send(body)

    def kill(self):
        os.killpg(self.driver.pid, signal.SIGKILL)
        assert self.driver.wait(timeout=5) == -signal.SIGKILL
        raise Cut

    def input(self, text):
        print(text, file=self.driver.stdin, flush=True)
        for line in self.driver.stdout:
            kind, body = line.rstrip().split(" ", 1)
            if kind == "commit":
                if not self.restarted:
                    self.commits = int(body)
            elif kind == "kill":
                assert int(body) == self.cut and not self.restarted
                self.kill()
            elif kind == "send":
                self.send(body)
            elif kind == "closed":
                assert text == "disconnect", text
            elif kind == "state":
                self.state = json.loads(body)
                return
            elif kind == "answer":
                return json.loads(body)
            else:
                assert kind == "ok"
                return
        raise AssertionError(("endpoint exited", self.writes, text[:100], self.state))

    def receive(self, timeout=8):
        packet = json.loads(self.ws.recv(timeout=timeout))
        inner = packet.get("frame", {})
        kind = inner.get("type")
        if kind == "welcome":
            workers = inner["workers"]
            assert len(workers) <= 1
            self.snapshot = workers[0] if workers else None
        if kind == "snapshot":
            self.snapshot = inner["worker"]
        if kind in ("snapshot", "welcome") and self.snapshot:
            launch = self.snapshot.get("launch")
            if launch and not launch.get("provider_generation_digest"):
                assert launch["provider"] == "fixture" and launch["session_id"] == "n-test"
                launch["provider_generation_digest"] = DIGEST
        if not inner.get("accepted", True):
            self.refusal = inner["reason"]
        self.input(json.dumps(packet))
        if kind == "worker_event" and inner["event"]["event"] == "turn_started":
            # Queue the second input while the turn runs, before feeding the
            # question. The dispatcher can still be processing the first frame.
            deadline = time.monotonic() + 5
            while True:
                self.input("inspect")
                if len(self.events()) >= inner["runtime_seq"]:
                    break
                assert time.monotonic() < deadline, self.state
                time.sleep(.005)
        return kind

    def connect(self, timeout=15):
        self.ws = self.connected.get(timeout=timeout)
        self.snapshot = None
        self.input("open")
        while self.receive() != "welcome":
            pass

    def until(self, condition):
        deadline = time.monotonic() + 10
        while True:
            self.input("inspect")
            if condition():
                return
            assert time.monotonic() < deadline, (self.writes, self.state, self.snapshot)
            try:
                self.receive(.03)
            except TimeoutError:
                pass

    def call(self, tag, operation, **fields):
        body = dict(tag=tag, session="n-test", operation=operation, **fields)
        answer = self.input("call " + json.dumps(body))
        assert answer["tag"] == "accepted" and answer["operation"] == operation, answer
        if operation not in self.accepted:
            self.accepted.append(operation)
        return answer

    def events(self):
        return [e["event"] for e in self.state["events"]]

    def queued(self):
        if self.mode == "duplicate" and not self.restarted:
            self.kill()

    def answers(self):
        return [e["update"]["content"]["text"] for e in self.state["events"]
                if e["event"] == "update" and e["update"]["sessionUpdate"] == "agent_message_chunk"]

    def story(self):
        self.call("create", "one", first="one", provider=self.provider)
        if self.mode in ("refuse", "die"):
            self.failure()
            return
        self.until(lambda: "turn_started" in self.events())
        self.call("prompt", "two", text="two")
        self.input("inspect")
        self.queued()
        self.until(lambda: "permission_request" in self.events())
        # Act on the HTTP view. A replay uses the existing receipt.
        if "approval" not in self.restored:
            self.until(lambda: self.state["items"][0]["state"].get("approval"))
        if self.provider == "fixture":
            self.call("approve", "approval", request="ask", epoch=1, sequence=1, option="yes")
        else:
            approval = self.state["items"][0]["state"]["approval"]
            self.call("approve", "approval", request=approval["request"],
                      epoch=approval["epoch"], sequence=approval["sequence"], option="yes")
        self.until(lambda: "permission_resolved" in self.events())
        if not self.stop_first:
            self.until(lambda: len(self.answers()) == 2)
        if "cancel" not in self.restored:
            self.until(lambda: self.state["items"][int(not self.stop_first)]["state"]["tag"] == "running")
        self.call("stop", "cancel", prompt="one" if self.stop_first else "two")
        self.until(lambda: self.events().count("turn_ended") == (1 if self.stop_first else 2))
        ended = [e for e in self.state["events"] if e["event"] == "turn_ended"]
        assert ended[-1]["stop_reason"] == ("cancelled" if self.provider == "fixture" else "Cancelled")
        self.until(lambda: self.state["items"][int(not self.stop_first)]["state"]["tag"] == "delivered")
        self.check_history()
        self.verify_calls()

    def pump(self, seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            self.input("inspect")
            try:
                self.receive(.05)
            except TimeoutError:
                pass

    def failure(self):
        self.pump(1.5)
        assert self.snapshot["state"] == "crashed"
        assert [i["text"] for i in self.state["items"]] == ["one"]
        if self.mode == "refuse":
            if not self.restarted:
                assert self.refusal and "not installed" in self.refusal, self.refusal
            assert self.state["sessions"][0]["start"]["tag"] == "unknown"
            assert self.writes == ["start"] and not (self.root / "calls").exists()
        else:
            assert (self.root / "dying").is_file()
            assert self.state["items"][0]["state"]["tag"] == "unknown"
            assert len(self.writes) == 2
            self.verify_calls()
        if not self.restarted:
            self.kill()
        print("verified", self.mode, "unknown after restart", file=sys.stderr)

    def check_history(self):
        assert [s.split()[0] for s in self.writes] == self.order
        assert [a[0] for a in self.state["attempts"]][1:] == [s.split()[1] for s in self.writes[1:]]
        expected = ["config_options", "status", "turn_started", "update", "permission_request",
                    "permission_resolved", "turn_ended"]
        answers = ["answer first"]
        if not self.stop_first:
            expected.extend(["turn_started", "update", "turn_ended"])
            answers.append("answer second")
        if self.provider == "fixture":
            assert self.events() == expected
        else:
            # Keep the full transcript. Worker lifecycle and capability
            # updates are independent of the command and answer sequence.
            turns = [e for e in self.state["events"] if e["event"] == "turn_started"]
            assert [e["command_id"] for e in turns] == [
                w.split()[1] for w in self.writes if w.split()[0] in ("first", "second")]
            actions = [e["event"] for e in self.state["events"]
                       if e["event"] in ("turn_started", "permission_request", "permission_resolved", "turn_ended")
                       or (e["event"] == "update" and e["update"]["sessionUpdate"] == "agent_message_chunk")]
            assert actions == expected[2:], actions
        assert self.answers() == answers
        items = self.state["items"]
        assert [i["text"] for i in items] == ["one", "two"]
        assert [i["state"]["reply"] for i in items if i["state"]["tag"] == "delivered"] == answers
        if self.stop_first:
            assert items[1]["state"]["tag"] == "waiting"

    def verify_calls(self):
        log = self.root / "calls"
        actual = log.read_text().splitlines() if log.exists() else []
        if actual != self.writes:
            raise UnexpectedCalls(actual, self.writes)

    def recover(self):
        self.restarted = True
        if getattr(self, "ws", None):
            self.ws.close()
        (self.root / "cut").unlink(missing_ok=True)
        # The dead process cannot race this independent admission check.
        path = getattr(self, "path", self.root / "journal/ledger.sqlite")
        with contextlib.closing(sqlite3.connect(path.as_uri()+"?mode=ro", uri=True)) as db:
            ops = [r[0][8:] for r in db.execute(
                "SELECT id FROM service_ops WHERE session='n-test' ORDER BY rowid")]
            claims = db.execute("SELECT count(*) FROM attempts").fetchone()[0]
        self.start()
        self.input("inspect")
        self.restored = ops
        assert all(op in ops for op in self.accepted), (ops, self.accepted)
        texts = [x for x in ops if x in ("one", "two")]
        assert [i["text"] for i in self.state["items"]] == texts, (ops, self.state)
        if texts and len(self.state["attempts"]) < 2:
            print("first visible before attempt", self.cut, file=sys.stderr)
        self.connect()
        self.input("inspect")
        if claims > len(self.writes):
            # The claim committed just before the write. The service cannot
            # distinguish this from a lost reply. Do not tell it which happened.
            assert claims == len(self.writes) + 1
            self.call("create", "one", first="one", provider=self.provider)
            if "two" in ops:
                self.call("prompt", "two", text="two")
            if "approval" in ops:
                self.call("approve", "approval", request="ask", epoch=1, sequence=1, option="yes")
            if "cancel" in ops:
                self.call("stop", "cancel", prompt="one" if self.stop_first else "two")
            self.pump(1.2)
            assert len(self.writes) == claims - 1
            assert len(self.state["attempts"]) == claims
            assert [i["text"] for i in self.state["items"]] == texts
            with contextlib.closing(sqlite3.connect(path.as_uri()+"?mode=ro", uri=True)) as db:
                outcome, = db.execute("SELECT outcome FROM attempts WHERE number=?", (claims,)).fetchone()
            assert json.loads(outcome)["tag"] == "unknown", outcome
            action = self.order[claims - 1]
            if action == "start":
                assert self.state["sessions"][0]["start"]["tag"] == "unknown"
            if action in ("first", "second"):
                assert self.state["items"][int(action == "second")]["state"]["tag"] == "unknown"
            self.verify_calls()
            print("held unknown", self.cut, action, file=sys.stderr)
            return
        self.story()

    def run(self):
        self.root.mkdir(mode=0o700)
        if self.mode == "die":
            (self.root / "die").touch()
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
                "--worker-command", sys.argv[3],
                "--controller-url", endpoint, "--max-sessions", "1"],
                stdout=subprocess.DEVNULL))
            stack.callback(machine.kill)
            stack.callback(done.set)
            if self.cut:
                (self.root / "cut").write_text(str(self.cut))
            try:
                self.start()
                self.connect()
                self.story()
                assert self.cut is None
            except Cut:
                self.recover()
            assert self.restarted == (bool(self.cut) or self.mode != "normal")
            print("passed", self.cut, len(self.writes), "commands")



if __name__ == "__main__":
    guest_only()
    base = Path("/run/user/1000/story")
    base.mkdir(mode=0o700)
    (base / "workspace").mkdir(mode=0o700)
    (base / "fail").mkdir()
    for mode in ("refuse", "die"):
        Trial(base / "fail" / mode, None, True, mode).run()
    try:
        Trial(base / "fail" / "negative", None, True, "duplicate").run()
    except UnexpectedCalls as mismatch:
        actual, expected = mismatch.args
        assert actual == expected[:3] + expected[2:]
        print("caught duplicate approval")
    else:
        raise AssertionError("duplicate escaped")

    def sweep(stop_first):
        case = base / ("stop" if stop_first else "drain")
        case.mkdir(mode=0o700)
        normal = Trial(case / "normal", None, stop_first)
        normal.run()
        print("commits", normal.commits)
        cuts = normal.order + list(range(1, normal.commits + 1))
        for n in cuts:
            print("testing", case.name, n, file=sys.stderr)
            Trial(case / str(n), n, stop_first).run()
        print(case.name, len(cuts), "cuts passed", file=sys.stderr)

    with ThreadPoolExecutor(max_workers=2) as pool:
        list(pool.map(sweep, (True, False)))
