"""Fake worker implementing the broker protocol of 68e580ad7ad79c634f211474a3e522253b27a265."""
import json
import fcntl
import os
from pathlib import Path
import socket
import subprocess
import sys
import threading
import time


def guest_only():
    if (not __debug__ or os.getuid() != 1000 or
            not Path("/run/real-program-guest").is_file()):
        raise SystemExit("requires disposable test guest")
    subprocess.run(["systemd-detect-virt", "--vm"], stdout=subprocess.DEVNULL, check=True, timeout=5)


def wait_for(path, seconds):
    end = time.monotonic() + seconds
    while not Path(path).exists():
        assert time.monotonic() < end, path
        time.sleep(.02)


def worker():
    def arg(flag):
        return sys.argv[sys.argv.index("--" + flag) + 1]

    broker = Path(arg("socket"))
    assert broker.is_relative_to("/run/user/1000/story") and broker.name == "broker"
    os.chdir(broker.parent)
    assert arg("session-id") == "n-test"
    provider = arg("provider")
    assert provider in ("fixture", "codex", "antigravity")
    installed = {}
    native = None
    if provider != "fixture":
        # Same launch fields as worker_launch_declaration. Never invoke any
        # package executable or read the account home.
        if "--launch-gate" in sys.argv:
            expected = os.environ["COWBOY_ACCOUNT_WORKER_LAUNCH"] + "\n"
            assert len(expected) == 37 and sys.stdin.buffer.read(37) == expected.encode()
        digest = arg("provider-generation-digest")
        content = Path("state/plugins") / provider / "active/content"
        release = json.loads((content / "plugin-release.json").read_bytes())
        manifest = json.loads((content / "package.cowboy-provider").read_bytes())["manifest"]
        assert digest == release["artifact_digest"] and manifest["id"] == provider
        assert manifest["version"] == arg("provider-version") == release["plugin_version"]
        account = arg("provider-account-id") if "--provider-account-id" in sys.argv else "default"
        assert provider != "antigravity" or account != "default"
        native = "guest-thread-" + provider
        installed = dict(provider_generation_digest=digest, provider_account_id=account,
                         provider_auth_generation=int(arg("provider-auth-generation")),
                         provider_behavior=manifest["runtime"]["behavior"],
                         agent_session_id=arg("resume") if "--resume" in sys.argv else None)
    assert arg("cwd") == "/run/user/1000/story/workspace"
    with open("calls", "a") as log:
        print("start", file=log)
    epoch = "epoch"
    if Path("loss").exists():
        guard = open("live", "a")
        try:
            fcntl.flock(guard, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            Path("overlap").touch()
            raise
        starts = Path("calls").read_text().splitlines().count("start")
        assert starts in (1, 2)
        epoch = "epoch" if starts == 1 else "fresh"
        Path("pid").write_text(str(os.getpid()))
    if installed:
        if epoch == "fresh":
            assert installed["agent_session_id"] == native
        else:
            assert installed["agent_session_id"] is None
    stream = socket.socket(socket.AF_UNIX)
    remote = Path("remote").exists()
    stream.settimeout(420 if remote else 30)
    stream.connect("broker")
    incoming = stream.makefile("rb")
    history = []
    turn = None
    calls = []
    materialized = bool(installed.get("agent_session_id"))
    stop_first = Path("stop-first").exists()
    expected = ["first", "approve", "stop"] if stop_first else ["first", "approve", "second", "stop"]

    write_lock = threading.Lock()

    def send(**frame):
        data = json.dumps(frame).encode()
        with write_lock:
            stream.sendall(len(data).to_bytes(4, "big") + data)

    def heartbeat():
        # Only the remote link fails. The worker still reports to its broker.
        while True:
            time.sleep(5)
            send(type="heartbeat")

    def read():
        header = incoming.read(4)
        if not header:
            raise SystemExit(0)
        size = int.from_bytes(header, "big")
        assert 0 < size < 1_000_000
        return json.loads(incoming.read(size))

    def snapshot(state, pending=0):
        launch = dict(session_id="n-test", provider=provider, provider_version=arg("provider-version"),
                      generation=arg("generation"), cwd=arg("cwd"), **installed)
        # Fresh native IDs become materialized only when the first turn starts.
        thread = installed.get("agent_session_id") if state == "starting" else native
        send(type="snapshot", worker=dict(launch=launch, agent_session_id=thread,
            native_thread_materialized=materialized if installed else None,
            session_id="n-test", worker_epoch=epoch, generation="fixture",
            state=state, current_turn_id=turn,
            supports_current_turn=True, delivery_controls=dict(version=2, next_checkpoint=False),
            last_runtime_seq=len(history), pending_permissions=[],
            pending_prompt_count=pending, drain_requested=False))

    def event(name, **fields):
        history.append(dict(type="worker_event", session_id="n-test", worker_epoch=epoch,
                            runtime_seq=len(history)+1, event=dict(event=name, **fields)))
        send(**history[-1])

    send(type="hello", role="worker", min_protocol=1, max_protocol=13, build="fixture",
         session_id="n-test", worker_epoch=epoch, generation="fixture")
    welcome = read()
    assert welcome["type"] == "welcome", welcome.get("reason")
    print("registered", flush=True)
    if remote:
        threading.Thread(target=heartbeat, daemon=True).start()
        Path("registered").touch()
    # ACP announces configuration before Status::Running. There is no Ready.
    snapshot("starting")
    if installed and epoch != "fresh":
        event("agent_session_id", agent_session_id=native)
    event("config_options", options=[])
    event("status", state="running", detail=None)
    snapshot("running")
    while True:
        frame = read()
        if frame["type"] == "ack":
            if frame["runtime_seq"] == len(history) and calls == expected:
                Path("complete").touch()
            continue
        if frame["type"] == "replay":
            for prior in history[frame["after_runtime_seq"]:]:
                send(**prior)
            continue
        assert frame["type"] == "worker_command", frame["type"]
        cmd = frame["command"]
        ident = cmd["command_id"]
        if cmd["command"] == "prompt":
            name = {"one": "first", "two": "second"}[cmd["content"][0]["text"]]
        else:
            name = {"permission": "approve", "cancel_turn": "stop"}[cmd["command"]]
        with open("calls", "a", encoding="utf8") as log:
            log.write(name + " " + ident + "\n")
        # Count receipt before application, including a repeated answer.
        if name == "approve" and name in calls:
            continue
        assert name == expected[len(calls)]
        calls.append(name)
        if Path("die").exists():
            Path("dying").touch()
            os.kill(os.getpid(), 9)
        if cmd["command"] == "prompt":
            assert turn is None
            # The worker reports a queued prompt before acknowledging. The
            # broker observes the subsequent turn transitions via events.
            snapshot("running", pending=1)
        send(type="command_ack", command_id=ident, accepted=True, session_id="n-test")
        if cmd["command"] == "prompt":
            assert cmd["content"][0]["text"] == ("one" if name == "first" else "two")
            turn = cmd["turn_id"]
            assert turn == ident
            materialized = True
            event("turn_started", turn_id=turn, command_id=ident)
            if remote and name == "first":
                wait_for("offline", 30)
            event("update", cmid=ident, update=dict(sessionUpdate="agent_message_chunk",
                  content=dict(type="text", text="answer " + name)))
            if name == "first":
                event("permission_request", request_id="ask", tool_call=dict(title="fixture"),
                      options=[dict(option_id="yes", kind="allow_once")])
                if remote:
                    Path("produced").touch()
        else:
            if cmd["command"] == "permission":
                assert turn and cmd["request_id"] == "ask" and cmd["option_id"] == "yes"
                event("permission_resolved", request_id="ask", option_id="yes")
                if stop_first:
                    continue
                reason = "end_turn"
            else:
                assert cmd["command"] == "cancel_turn" and turn
                assert cmd["target"] == dict(worker_epoch=epoch, turn_id=turn)
                reason = "cancelled"
            event("turn_ended", turn_id=turn, stop_reason=reason)
            turn = None


if __name__ == "__main__":
    guest_only()
    worker()
