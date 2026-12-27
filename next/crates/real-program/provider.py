"""Fake worker implementing the broker protocol of 68e580ad7ad79c634f211474a3e522253b27a265."""
import json
import os
from pathlib import Path
import socket
import subprocess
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
    stream = socket.socket(socket.AF_UNIX)
    remote = Path("remote").exists()
    stream.settimeout(420 if remote else 30)
    stream.connect("broker")
    incoming = stream.makefile("rb")
    history = []
    turn = None
    calls = []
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
        size = int.from_bytes(incoming.read(4), "big")
        assert 0 < size < 1_000_000
        return json.loads(incoming.read(size))

    def snapshot():
        launch = json.loads(Path("launch").read_text())
        send(type="snapshot", worker=dict(launch=launch,
            session_id="n-test", worker_epoch="epoch", generation="fixture",
            state="busy" if turn else "running", current_turn_id=turn,
            supports_current_turn=True, delivery_controls=dict(version=2, next_checkpoint=False),
            last_runtime_seq=len(history), pending_permissions=[],
            pending_prompt_count=0, drain_requested=False))

    def event(name, **fields):
        history.append(dict(type="worker_event", session_id="n-test", worker_epoch="epoch",
                            runtime_seq=len(history)+1, event=dict(event=name, **fields)))
        send(**history[-1])

    send(type="hello", role="worker", min_protocol=1, max_protocol=13, build="fixture",
         session_id="n-test", worker_epoch="epoch", generation="fixture")
    welcome = read()
    assert welcome["type"] == "welcome", welcome.get("reason")
    print("registered", flush=True)
    if remote:
        threading.Thread(target=heartbeat, daemon=True).start()
        Path("registered").touch()
    wait_for("adopted", 25 if remote else 5)
    snapshot()
    event("ready", agent_session_id=None)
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
        with open("calls", "a", encoding="utf8") as log:
            log.write(ident + "\n")
        # Count receipt before application, including a repeated answer.
        if ident == "approve" and ident in calls:
            continue
        assert ident == expected[len(calls)]
        calls.append(ident)
        send(type="command_ack", command_id=ident, accepted=True, session_id="n-test")
        if cmd["command"] == "prompt":
            assert turn is None
            assert cmd["content"][0]["text"] == ("one" if ident == "first" else "two")
            turn = cmd["turn_id"]
            assert turn == ident
            snapshot()
            event("turn_started", turn_id=turn, command_id=ident)
            if remote and ident == "first":
                wait_for("offline", 30)
            event("update", cmid=ident, update=dict(sessionUpdate="agent_message_chunk",
                  content=dict(type="text", text="answer " + ident)))
            if turn == "first":
                event("permission_request", request_id="ask", tool_call=dict(title="fixture"),
                      options=[dict(optionId="yes", kind="allow_once")])
                if remote:
                    Path("produced").touch()
        else:
            if cmd["command"] == "permission":
                assert turn == "first" and cmd["request_id"] == "ask" and cmd["option_id"] == "yes"
                event("permission_resolved", request_id="ask", option_id="yes")
                if stop_first:
                    continue
                reason = "end_turn"
            else:
                assert cmd["command"] == "cancel_turn" and turn == ("first" if stop_first else "second")
                assert cmd["target"] == dict(worker_epoch="epoch", turn_id=turn)
                reason = "cancelled"
            event("turn_ended", turn_id=turn, stop_reason=reason)
            turn = None
            snapshot()


if __name__ == "__main__":
    guest_only()
    worker()
