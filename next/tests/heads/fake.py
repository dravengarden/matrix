#!/etc/guest-python
"""The adapter of the synthetic package. It asks no model.

The first word of a prompt says what to do through the execution endpoint of
the worker, or directly where the files are on this Machine.
"""
import base64
import contextlib
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import threading
import time

if "--version" in sys.argv[1:]:
    print("fixture")
    sys.exit(0)
assert __debug__ and os.getuid() == 1000 and Path("/run/real-program-guest").is_file()
PROGRAM = Path(sys.argv[0]).name
assert PROGRAM in ("codex-acp", "agy-launch", "claude-agent-acp", "claude"), "unexpected call of the official program"
root = Path("/run/user/1000/story")
MODE = {"codex-acp": "agent-full-access", "agy-launch": "full-access"}.get(PROGRAM, "bypassPermissions")
OPTIONS = []
if PROGRAM == "claude-agent-acp":
    row = lambda *values: [dict(value=v, name=v) for v in values]
    OPTIONS = [dict(id="model", name="Model", category="model", type="select", currentValue="opus", options=row("opus", "sonnet")),
               dict(id="effort", name="Effort", category="thought_level", type="select", currentValue="default",
                    options=row("default", "high", "max"))]
frames = queue.Queue()
stopped = threading.Event()


def send(**message):
    print(json.dumps(dict(jsonrpc="2.0", **message)), flush=True)


def note(what):
    with (root / "turns").open("a") as log:
        print(what, file=log, flush=True)


class Far:
    """One connection to the execution endpoint, as the official program opens."""

    def __init__(self):
        from websockets.sync.client import connect
        descriptor = json.loads(Path(os.environ["COWBOY_EXECUTION_DESCRIPTOR"]).read_bytes())
        self.cwd = Path(descriptor["binding"]["workspace"]["cwd"])
        self.ws = connect(descriptor["endpoint"], proxy=None, additional_headers={
            "Authorization": "Bearer " + descriptor["bearer_token"]})
        self.number, self.exits, self.running = 0, {}, None
        self.call("initialize")

    def take(self, seconds):
        end, over = time.monotonic() + seconds, None
        while True:
            try:
                frame = json.loads(self.ws.recv(timeout=.2))
                break
            except TimeoutError:
                if time.monotonic() > end:
                    raise
                if over and time.monotonic() > over:
                    # Like the official program it does not wait for the command.
                    raise RuntimeError("cancelled") from None
            if stopped.is_set() and self.running:
                stopped.clear()
                over = time.monotonic() + 3
                self.number += 1
                self.ws.send(json.dumps(dict(id=self.number, method="process/terminate",
                                             params=dict(processId=self.running))))
        if frame.get("method") == "process/exited":
            self.exits[frame["params"]["processId"]] = frame["params"]["exitCode"]
        return frame

    def call(self, method, seconds=60, **params):
        self.number += 1
        self.ws.send(json.dumps(dict(id=self.number, method=method, params=params)))
        while True:
            frame = self.take(seconds)
            if frame.get("id") == self.number:
                if "result" not in frame:
                    raise RuntimeError(json.dumps(frame.get("error")))
                return frame["result"]

    def run(self, script, seconds=60):
        name = f"process-{time.monotonic_ns()}"
        self.call("process/start", seconds, processId=name, argv=["/bin/sh", "-c", script],
                  cwd=self.cwd.as_uri() + "/", env={}, tty=False, pipeStdin=False, arg0=None,
                  envPolicy=dict(inherit="all", ignoreDefaultExcludes=False, exclude=[], set={}, includeOnly=[]))
        self.running = name
        while name not in self.exits:
            self.take(seconds)
        self.running = None
        return self.exits[name]

    def read(self, name):
        data = self.call("fs/readFile", path=(self.cwd / name).as_uri())["dataBase64"]
        return base64.b64decode(data).decode()


class Near:
    def run(self, script, seconds=60):
        return subprocess.run(["/bin/sh", "-c", script], timeout=seconds).returncode

    def read(self, name):
        return Path(name).read_text()


far = None


def where():
    """The official program keeps one connection as long as it lasts."""
    global far
    if not os.environ.get("COWBOY_EXECUTION_DESCRIPTOR"):
        return Near()
    with contextlib.suppress(Exception):
        # Closed since the last turn. Nothing was asked on it yet.
        if far and not far.ws.ping().wait(2):
            raise TimeoutError
        if far:
            return far
    far = Far()
    return far


def timed(action, count):
    rows = []
    for _ in range(count):
        begin = time.monotonic()
        action()
        rows.append((time.monotonic() - begin) * 1000)
    rows.sort()
    return dict(median=rows[len(rows) // 2], p95=rows[len(rows) * 95 // 100], most=rows[-1])


def work(text):
    verb, _, name = text.partition(" ")
    if verb == "say":
        return name
    place = where()
    if verb == "append":
        assert place.run(f"printf x >>{name}") == 0
        return f"{name}={place.read(name)}"
    if verb == "slow":
        # A repeat would leave more than one begin.
        code = place.run(f"echo begin >>{name}; sleep 8; echo end >>{name}", 90)
        return f"exit {code}: {place.read(name).split()}" if code == 0 else "cancelled"
    if verb == "tick":
        # Longer than any bound of a worker. Only an end from outside stops it.
        code = place.run(f"echo b >>{name}; i=0; while [ $i -lt 400 ]; do echo t >>{name}; sleep 1; i=$((i+1)); done", 600)
        return "cancelled" if code else "exit 0"
    assert verb == "bench"
    place.run("printf x >sample")
    result = dict(command=timed(lambda: place.run("true"), 30), read=timed(lambda: place.read("sample"), 30))
    (root / name).write_text(json.dumps(result))
    return "measured"


def listen():
    for line in sys.stdin:
        frame = json.loads(line)
        if frame.get("method") == "session/cancel":
            stopped.set()
        else:
            frames.put(frame)
    frames.put(None)


def choose(params):
    with (root / "options").open("a") as log:
        print(json.dumps(params), file=log, flush=True)
    for option in OPTIONS:
        if option["id"] == params.get("configId"):
            option["currentValue"] = params["value"]


def sign():
    """The official sign-in and sign-out of Claude, without any network."""
    home = Path(os.environ["HOME"])
    if sys.argv[1:] == ["auth", "logout"]:
        (home / ".claude/.credentials.json").unlink(missing_ok=True)
        return
    assert sys.argv[1:3] == ["auth", "login"], "unexpected call of the official program"
    # What 2.1.354 printed in a place without a network. The code goes in as
    # one line, with the "#" in its middle. The question has no line end.
    print("Opening browser to sign in\u2026\nIf the browser didn't open, visit:\n"
          "https://claude.ai/oauth/authorize?fixture-of-one-piece\nPaste code here if prompted > ", end="", flush=True)
    line = sys.stdin.readline()
    assert line == "synthetic-code#synthetic-state\n", "another code"
    (home / ".claude").mkdir(exist_ok=True)
    (home / ".claude/.credentials.json").write_text("{}")
    (home / ".claude/.credentials.json").chmod(0o600)
    (home / ".claude.json").write_text(json.dumps(dict(oauthAccount=dict(
        accountUuid="44444444-4444-4444-8444-444444444444", organizationUuid="55555555-5555-4555-8555-555555555555"))))
    print("Login successful.", flush=True)


def main():
    global far
    session = "guest-thread"
    threading.Thread(target=listen, daemon=True).start()
    while frame := frames.get():
        method, ident, params = (frame.get(k) for k in ("method", "id", "params"))
        if method == "initialize":
            send(id=ident, result=dict(protocolVersion=1, agentCapabilities=dict(loadSession=True), authMethods=[]))
        elif method in ("session/new", "session/load", "session/resume"):
            send(id=ident, result=dict(sessionId=session, configOptions=OPTIONS, modes=dict(
                currentModeId=MODE, availableModes=[dict(id=MODE, name="Full access")])))
        elif method == "session/prompt":
            text, = [part["text"] for part in params["prompt"] if part["type"] == "text"]
            note(text)
            stopped.clear()
            if text.startswith("empty "):
                send(id=ident, error=dict(code=-32603, message="API Error: stream ended without receiving any events"))
                continue
            try:
                answer = work(text)
            except Exception as error:  # noqa: BLE001
                answer = f"failed: {type(error).__name__} {error}"
                if far:
                    far.ws.close()
                    far = None
            send(method="session/update", params=dict(sessionId=session, update=dict(
                sessionUpdate="agent_message_chunk", content=dict(type="text", text=answer))))
            # Only a command that ended by itself says so.
            send(id=ident, result=dict(stopReason="end_turn" if "cancelled" not in answer else "cancelled"))
        elif method in ("session/set_mode", "session/set_config_option", "session/set_model"):
            choose(params)
            send(id=ident, result=dict(configOptions=OPTIONS))
        elif ident is not None and method:
            print("unsupported", method, file=sys.stderr, flush=True)
            send(id=ident, error=dict(code=-32601, message="unsupported fixture request"))


sign() if PROGRAM == "claude" else main()
