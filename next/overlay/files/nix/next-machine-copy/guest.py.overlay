"""Disposable guest only. Protocol shapes from 68e580ad7ad79c634f211474a3e522253b27a265."""
import hashlib
import json
import os
from pathlib import Path
import queue
import socket
import subprocess
import sys
import threading
import time

from websockets.sync.server import serve
from websockets.exceptions import ConnectionClosed


def run(*cmd):
    return subprocess.check_output(cmd, text=True, timeout=20).strip()


def unit(name, *cmd):
    run("systemd-run", "--user", "--quiet", "--unit=" + name,
        "--property=Type=exec", "--setenv=PATH=" + os.environ["PATH"], *cmd)


def ctl(*args):
    return run("systemctl", "--user", *args)


def wait_for(probe):
    for _ in range(200):
        if probe():
            return
        time.sleep(.05)
    raise AssertionError(str(probe))


def hello(role, **extra):
    return dict(type="hello", role=role, min_protocol=1, max_protocol=13,
                build="fixture", **extra)


def worker(path, session, ready):
    stream = socket.socket(socket.AF_UNIX)
    stream.settimeout(10)
    stream.connect(path)
    message = json.dumps(hello("worker", session_id=session,
                               worker_epoch="epoch-" + session, generation="fixture")).encode()
    stream.sendall(len(message).to_bytes(4, "big") + message)
    with stream.makefile("rb") as frames:
        length = int.from_bytes(frames.read(4), "big")
        assert 0 < length < 1_000_000
        result = json.loads(frames.read(length))
        assert result["type"] == "welcome", result
        Path(ready).write_text(str(os.getpid()))
        stream.settimeout(None)
        # A disconnect or any instruction to the idle worker fails the unit.
        replay = False
        while True:
            header = frames.read(4)
            if not header:
                return
            length = int.from_bytes(header, "big")
            assert 0 < length < 1_000_000
            frame = json.loads(frames.read(length))
            assert not replay and frame == dict(type="replay", session_id=session,
                worker_epoch="epoch-" + session, after_runtime_seq=0), frame
            replay = True


def controller(ws):
    ws.send(json.dumps(dict(type="challenge", challenge_id="fixture", nonce="test",
                            expires_at_ms=int(time.time() * 1000) + 60000)))
    incoming = json.loads(ws.recv(timeout=15))
    assert incoming["type"] == "hello"
    info = incoming["hello"]
    ws.send(json.dumps(dict(type="welcome", protocol=81, controller_epoch=1,
                            heartbeat_interval_ms=30000, desired_components=[])))
    ws.send(json.dumps(dict(type="runtime", frame=hello("core"))))
    replies = queue.Queue()
    connections.put((info, ws, replies))
    try:
        for message in ws:
            frame = json.loads(message)
            if frame["type"] == "event" and frame["event"]["event"] in ("command_result", "adapter_response"):
                replies.put(frame["event"])
            if frame["type"] == "event" and frame["event"]["event"] == "browser":
                browser = frame["event"]["browser"]
                if browser["kind"] == "state":
                    replies.put(browser)
    except ConnectionClosed:
        pass


def machine_args(binary, root, number, runtime, usage):
    return [binary, "--machine-id", "fixture-" + str(number), "--service-id",
            "svc-" + str(number) * 32, "--socket", str(runtime),
            "--provider-usage-socket", str(usage), "--state-dir", str(root / "state"),
            "--spawn-mode", "systemd-user", "--desired-generation", "fixture", "--worker-command", "/run/current-system/sw/bin/false",
            "--controller-url", endpoint, "--max-sessions", "6"]


def storage_reload(binary, root):
    """A reconnect can re-advertise a project before its storage is admitted."""
    source = root / "development/checkout"
    source.mkdir(parents=True)
    (source.parent / ".cowboy-storage").write_text("cowboy-workspace-storage-v1\n")
    (root / "state").mkdir()
    (root / "default").mkdir()
    config = root / "workspaces.json"
    config.write_text(json.dumps(dict(version=1, revision="before", workspaces=[])))
    args = machine_args(binary, root, 3, root / "broker", root / "usage")
    unit("storage", *args, "--no-browser", "--workspace-config", str(config),
         "--worktree-root", str(root / "default"))
    try:
        _, ws, _ = connections.get(timeout=30)
        config.write_text(json.dumps(dict(version=1, revision="back",
                                          workspaces=[f"local={source}"])))
        ws.close()
        _, ws, replies = connections.get(timeout=30)
        ws.send(json.dumps(dict(type="command", command=dict(
            command="adapter_request", request_id="prepare", adapter="workspace",
            payload=dict(operation="create-test", root=str(source), session_id="n-guard")))))
        reply = replies.get(timeout=15)
        assert reply["request_id"] == "prepare" and not reply["accepted"], reply
        assert "project storage is not registered" in reply["detail"], reply
        assert not (root / "default/n-guard").exists()
        print("missing storage after reconnect refused")
    finally:
        ctl("stop", "storage")


def start(binary, root, number, isolated):
    root.mkdir(exist_ok=True)
    (root / "state").mkdir(exist_ok=True)
    runtime, usage = root / "broker", root / "usage"
    name = "resident-" + str(number)
    args = machine_args(binary, root, number, runtime, usage)
    unit(name, *args, *(["--no-browser"] if isolated else []))
    info, ws, replies = connections.get(timeout=30)
    assert info["machine_id"] == "fixture-" + str(number), info["machine_id"]
    wait_for(lambda: runtime.is_socket() and usage.is_socket())
    ws.send(json.dumps(dict(type="command", command=dict(
        command="browser", request_id="query",
        browser=dict(kind="query", account_id="11111111-1111-4111-8111-111111111111")))))
    reply = replies.get(timeout=10)
    if isolated:
        assert info.get("browser") is None
        assert reply["request_id"] == "query" and reply["accepted"] is False, reply
        assert reply["detail"] == "browser disabled", reply
    else:
        assert reply["request_id"] == "query" and reply.get("kind") == "state", reply
    namespace = hashlib.sha256(bytes(runtime)).hexdigest()[:12]
    session = "n-" + str(number)
    worker_name = "cowboy-worker-" + namespace + "-" + session
    ready = root / "ready"
    if (root / "waiting").exists():
        (root / "resume").touch()
    else:
        unit(worker_name, sys.executable, __file__, "worker", str(runtime), session, str(ready))
    wait_for(ready.exists)
    assert ctl("show", worker_name, "--value", "-p", "MainPID") == ready.read_text()
    return name, worker_name, ws


def inventory(root, units):
    result = {}
    for name in units:
        assert ctl("is-active", name) == "active"
        result[name] = ctl("show", name, "-p", "MainPID,InvocationID,ActiveState,ControlGroup")
    for path in [root, *root.rglob("*")]:
        meta = path.lstat()
        data = (os.readlink(path) if path.is_symlink() else
                hashlib.sha256(path.read_bytes()).hexdigest() if path.is_file() else None)
        result[str(path)] = (meta.st_dev, meta.st_ino, meta.st_uid, meta.st_gid,
                             meta.st_mode, meta.st_mtime_ns, meta.st_size, data)
    return result


def compare(phase):
    current = inventory(first, protected)
    changes = sorted(k for k in current.keys() | before.keys() if current.get(k) != before.get(k))
    assert not changes, (phase, changes)
    assert first_ws.ping().wait(5), "first connection lost"
    assert connections.empty(), "unexpected reconnect"
    print(phase, "unchanged", len(current), "entries")


def rejections():
    root = base / "negative"
    root.mkdir()
    (root / "state").mkdir()
    broker, usage = root / "broker", root / "usage"
    regular = root / "regular"
    regular.write_text("kept")
    alias = root / "linked"
    alias.symlink_to(first)
    dangling = root / "dangling"
    dangling.symlink_to("absent")

    def reject(a, b, expected, flag=True, files=None):
        args = machine_args(candidate, root, 3, a, b)
        if files:
            args += ["--code-adapter-socket", str(files)]
        if flag:
            args.append("--no-browser")
        proc = subprocess.run(args, text=True, capture_output=True, timeout=8)
        assert proc.returncode != 0 and expected in proc.stderr, (args, proc.stderr)
        assert not list((root / "state").iterdir())
        assert not broker.exists() and not usage.exists()
        assert regular.read_text() == "kept" and dangling.is_symlink()

    reject(broker, usage, "requires --no-browser", False)
    reject(broker, broker, "coincide")
    reject(alias / "new", usage, "canonical")
    for path in (regular, dangling, first / "broker", first / "usage"):
        reject(path, usage, "occupied")
        reject(broker, path, "occupied")
    for path in ("/run/matrix/provider-usage.sock", "/run/cowboy/provider-usage.sock",
                 "/run/user/1000/matrix/matrix-machine.sock",
                 "/run/user/1000/cowboy/cowboy-machine.sock"):
        reject(path, usage, "reserved")
        reject(broker, path, "reserved")
    reject(broker, usage, "coincide", files=broker)
    reject(broker, usage, "canonical", files=alias / "new")
    reject(broker, usage, "occupied", files=regular)
    compare("refusals")


if __name__ == "__main__":
    if not Path("/run/resident-test-vm").is_file() or os.getuid() != 1000:
        raise SystemExit("requires disposable test guest")
    run("systemd-detect-virt", "--vm")
    if sys.argv[1] == "worker":
        worker(*sys.argv[2:])
        if sys.argv[3] == "n-2":
            home = Path(sys.argv[4]).parent
            (home / "waiting").touch()
            wait_for((home / "resume").exists)
            worker(*sys.argv[2:])
        raise SystemExit(0)
    control, candidate = sys.argv[1:]
    connections = queue.Queue()
    base = Path("/run/user/1000/residents")
    base.mkdir(mode=0o700)
    first = base / "first"
    with serve(controller, "127.0.0.1", 0, ping_interval=None) as server:
        endpoint = "http://127.0.0.1:" + str(server.socket.getsockname()[1])
        threading.Thread(target=server.serve_forever, daemon=True).start()
        storage_reload(candidate, base / "storage")
        if control == "storage-only":
            raise SystemExit(0)
        # Red control: the unmodified program inventories an unrecorded fake.
        probe = "cowboy-browser-control"
        unit(probe, "/run/current-system/sw/bin/sleep", "infinity")
        assert ctl("is-active", probe) == "active"
        first.mkdir()
        for filename in ("broker", "usage"):
            (first / filename).write_text("control marker")
        resident, first_worker, first_ws = start(control, first, 1, False)
        assert subprocess.call(["systemctl", "--user", "is-active", probe]) != 0
        print("control replaced both markers, handled a query and removed the browser fixture")
        browser = "cowboy-browser-protected"
        unit(browser, "/run/current-system/sw/bin/sleep", "infinity")
        protected = [resident, first_worker, browser]
        time.sleep(2)
        before = inventory(first, protected)
        rejections()
        second = base / "second"
        for action in ("stop", "kill"):
            name, fake, ws = start(candidate, second, 2, True)
            compare("start before " + action)
            pid = ctl("show", name, "-p", "MainPID", "--value")
            child = (second / "ready").read_text()
            assert int(pid) > 1 and int(child) > 1
            if action == "stop":
                ctl("stop", name)
            else:
                assert child == survivor, "the worker must reconnect in place"
                ctl("kill", "--signal=KILL", name)
            wait_for(lambda: not Path("/proc", pid).exists())
            compare(action)
            if action == "stop":
                # Only this fixture removes its own stale names. Reuse the state.
                wait_for((second / "waiting").exists)
                survivor = child

                for item in ("broker", "usage", "ready"):
                    (second / item).unlink()
        print("coexistence passed")
