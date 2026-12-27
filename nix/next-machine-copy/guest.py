"""Disposable guest only. Protocol shapes from 68e580ad7ad79c634f211474a3e522253b27a265."""
import hashlib
import json
import os
from pathlib import Path
import queue
import shlex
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
            if frame["type"] == "event" and frame["event"]["event"] == "command_result":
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


def broken(point, check, *args):
    try:
        check(*args)
    except AssertionError as error:
        print("RED", point, error)
        return
    raise AssertionError("missed broken condition " + point)


def check_unit(text):
    lines = text.splitlines()
    for setting in ("PrivateTmp=no", "ProtectHome=no", "RuntimeDirectory=matrix-next-01",
                    "RuntimeDirectoryPreserve=no", "RuntimeDirectoryMode=0700"):
        assert setting in lines, setting
    for line in lines:
        assert not line.startswith(("InaccessiblePaths=", "TemporaryFileSystem=", "BindPaths=",
                                    "RootDirectory=", "RootImage=", "BindReadOnlyPaths=")), line
    command = text.replace(chr(92) + "\n", " ").split("ExecStart=")[1].splitlines()[0]
    args = shlex.split(command)
    assert args[:2] == ["/run/current-system/sw/bin/env", "-i"], "inherited environment"
    assert "--no-browser" in args
    assert args[args.index("--max-sessions") + 1] == "2", "capacity"
    assert not any(a.startswith("--workspace-storage-root") for a in args)
    for name, value in {
        "state-dir": str(second / "state"), "worktree-root": str(second / "worktrees"),
        "workspace-config": str(second / "config/workspaces.json"),
        "machine-id": "${NEXT_MACHINE_ID}", "service-id": "${NEXT_SERVICE_ID}",
        "socket": "%t/matrix-next-01/broker.sock", "provider-usage-socket": "%t/matrix-next-01/usage.sock",
    }.items():
        assert [a for a in args if a.startswith("--" + name + "=")] == [
            "--" + name + "=" + value], name


def prepare():
    second.mkdir()
    for sub in ("config", "state", "worktrees"):
        (second / sub).mkdir(mode=0o700)
    (second / "config/workspaces.json").write_text(json.dumps(
        dict(version=1, revision="empty-01", workspaces=[])))
    (second / "config/resident.env").write_text(
        f"NEXT_URL={endpoint}\nNEXT_MACHINE_ID=fixture-2\nNEXT_SERVICE_ID=svc-{'2'*32}\n"
        "NEXT_WORKER=/run/current-system/sw/bin/false\nNEXT_GENERATION=fixture\n")
    text = Path("/etc/resident-template").read_text().replace("@root@", str(second)).replace("@copy@", candidate)
    for point, old, new in (
        ("2 hidden state", "ProtectHome=no", "ProtectHome=yes"),
        ("2 private tmp", "PrivateTmp=no", "PrivateTmp=yes"),
        ("3 ambient roots", "env -i", "env"),
        ("3 shared worktrees", str(second / "worktrees"), str(first / "worktrees")),
        ("3 live config", str(second / "config/workspaces.json"), "/etc/matrix-machine/workspaces.json"),
        ("4 stale sockets", "RuntimeDirectoryPreserve=no", "RuntimeDirectoryPreserve=yes"),
        ("6 expanded capacity", "--max-sessions 2", "--max-sessions 6"),
    ):
        broken(point, check_unit, text.replace(old, new))
    check_unit(text)
    directory = Path.home() / ".config/systemd/user"
    directory.mkdir(parents=True, exist_ok=True)
    (directory / "matrix-next-machine.service").write_text(text)
    ctl("daemon-reload")
    ctl("set-environment", *[prefix + "_MACHINE_WORKTREE_ROOT=" + str(first / "worktrees")
                             for prefix in ("MATRIX", "COWBOY")])


def check_process(name, info):
    pid = ctl("show", name, "-p", "MainPID", "--value")
    proc = Path("/proc") / pid
    assert (proc / "exe").resolve() == Path(candidate).with_name(".next-machine-copy-wrapped"), (proc / "exe").resolve()
    env = (proc / "environ").read_bytes().split(bytes(1))
    assert not any(v.startswith((b"MATRIX_MACHINE_", b"COWBOY_MACHINE_")) for v in env)
    args = (proc / "cmdline").read_bytes().decode().split(chr(0))
    for arg in ("--worktree-root=" + str(second / "worktrees"), "--state-dir=" + str(second / "state"),
                "--service-id=svc-" + "2"*32, "--machine-id=fixture-2"):
        assert arg in args, arg
    for path in [first / "state", aliases, *targets]:
        assert (proc / "root" / path.relative_to("/")).samefile(path), path
    assert not info.get("workspaces") and info["workspace_revision"] == "empty-01"
    assert info["capacity"]["max_sessions"] == 2 and info["capacity"]["draining"]
    print("GREEN shared view, own roots, empty workspace inventory, capacity 2")


def start(binary, root, number, isolated):
    if isolated:
        runtime, usage = runtime_dir / "broker.sock", runtime_dir / "usage.sock"
        name = "matrix-next-machine"
        assert not runtime_dir.exists()
        # Test several manual starts without waiting for the pilot's one-hour limit.
        if name + ".service" in ctl("list-units", "--all", "--plain", "--no-legend", name + ".service"):
            ctl("reset-failed", name)
        ctl("start", name)
    else:
        (root / "state").mkdir(exist_ok=True)
        (root / "worktrees").mkdir(exist_ok=True)
        runtime, usage = root / "broker", root / "usage"
        name = "resident-" + str(number)
        args = machine_args(binary, root, number, runtime, usage)
        unit(name, *args, "--worktree-root", str(root / "worktrees"))
    info, ws, replies = connections.get(timeout=30)
    assert info["machine_id"] == "fixture-" + str(number), info["machine_id"]
    wait_for(lambda: runtime.is_socket() and usage.is_socket())
    ws.send(json.dumps(dict(type="command", command=dict(
        command="browser", request_id="query",
        browser=dict(kind="query", account_id="11111111-1111-4111-8111-111111111111")))))
    reply = replies.get(timeout=10)
    if isolated:
        check_process(name, info)
        assert info.get("browser") is None
        assert reply["request_id"] == "query" and reply["accepted"] is False, reply
        assert reply["detail"] == "browser disabled", reply
    else:
        assert reply["request_id"] == "query" and reply.get("kind") == "state", reply
    namespace = hashlib.sha256(bytes(runtime)).hexdigest()[:12]
    session = "n-2" if isolated else "existing"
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
    paths = [root, *root.rglob("*"), *aliases.iterdir(), foreign, foreign / "marker"]
    if root == second:
        paths.extend([runtime_dir, *runtime_dir.iterdir()])
    for path in paths:
        meta = path.lstat()
        data = (os.readlink(path) if path.is_symlink() else
                hashlib.sha256(path.read_bytes()).hexdigest() if path.is_file() else None)
        result[str(path)] = (meta.st_dev, meta.st_ino, meta.st_uid, meta.st_gid,
                             meta.st_mode, meta.st_mtime_ns, meta.st_size, data)
    return result


def compare(phase, root, units, before, ws):
    current = inventory(root, units)
    changes = sorted(k for k in current.keys() | before.keys() if current.get(k) != before.get(k))
    assert not changes, (phase, changes)
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(2)
        client.connect(str(aliases / "live/control.sock"))
        live.accept()[0].close()
    assert ws.ping().wait(5), "connection lost"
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

    def reject(a, b, expected, flag=True):
        args = machine_args(candidate, root, 3, a, b)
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
    compare("refusals", first, protected, before, first_ws)


if __name__ == "__main__":
    if not Path("/run/resident-test-vm").is_file() or os.getuid() != 1000:
        raise SystemExit("requires disposable test guest")
    run("systemd-detect-virt", "--vm")
    if sys.argv[1] == "worker":
        worker(*sys.argv[2:])
        home = Path(sys.argv[4]).parent
        Path(sys.argv[4]).unlink()
        (home / "waiting").touch()
        wait_for((home / "resume").exists)
        worker(*sys.argv[2:])
        raise SystemExit(0)
    control, candidate = sys.argv[1:]
    connections = queue.Queue()
    base = Path("/run/user/1000/residents")
    base.mkdir(mode=0o700)
    first = base / "first"
    second = base / "second"
    runtime_dir = Path("/run/user/1000/matrix-next-01")
    aliases = Path("/tmp/cowboy-execution-1000")
    aliases.mkdir(mode=0o700)
    foreign = base / "foreign"
    foreign.mkdir()
    print("control", control, "candidate", candidate)
    with serve(controller, "127.0.0.1", 0, ping_interval=None) as server:
        endpoint = "http://127.0.0.1:" + str(server.socket.getsockname()[1])
        threading.Thread(target=server.serve_forever, daemon=True).start()
        # Red control: the unmodified program inventories an unrecorded fake.
        probe = "cowboy-browser-control"
        unit(probe, "/run/current-system/sw/bin/sleep", "infinity")
        assert ctl("is-active", probe) == "active"
        first.mkdir()
        for filename in ("broker", "usage"):
            (first / filename).write_text("control marker")
        # Negative control simulates an invisible target in a shared alias directory.
        stale = aliases / "invisible"
        stale.symlink_to(first / "hidden")
        resident, first_worker, first_ws = start(control, first, 1, False)
        assert not stale.is_symlink(), "expected startup sweep"
        print("RED 1 invisible target removed by startup sweep")
        targets = [first / "state/live", foreign]
        targets[0].mkdir()
        live = socket.socket(socket.AF_UNIX)
        live.bind(str(targets[0] / "control.sock"))
        live.listen()
        (foreign / "marker").write_text("foreign")
        (aliases / "live").symlink_to(targets[0])
        (aliases / "foreign").symlink_to(foreign)
        (first / "worktrees/marker").write_text("first")
        prepare()
        print("GREEN unit visibility, roots, cleanup and limit checks")
        assert subprocess.call(["systemctl", "--user", "is-active", probe]) != 0
        print("control replaced both markers, handled a query and removed the browser fixture")
        browser = "cowboy-browser-protected"
        unit(browser, "/run/current-system/sw/bin/sleep", "infinity")
        protected = [resident, first_worker, browser]
        time.sleep(2)
        before = inventory(first, protected)
        rejections()
        for action in ("stop", "kill"):
            name, fake, ws = start(candidate, second, 2, True)
            compare("start before " + action, first, protected, before, first_ws)
            pid = ctl("show", name, "-p", "MainPID", "--value")
            child = (second / "ready").read_text()
            assert int(pid) > 1 and int(child) > 1
            if action == "stop":
                ctl("stop", name)
            else:
                assert child == survivor, "the worker must reconnect in place"
                # Browser cleanup by the original is intentional on its own restart.
                (second / "state/live").mkdir()
                (aliases / "second").symlink_to(second / "state/live")
                (second / "worktrees/marker").write_text("second")
                time.sleep(1)
                reverse = inventory(second, [name, fake])
                ctl("stop", resident)
                wait_for((first / "waiting").exists)
                compare("first stopped", second, [name, fake], reverse, ws)
                resident, first_worker, first_ws = start(control, first, 1, False)
                compare("first restarted", second, [name, fake], reverse, ws)
                assert (first / "worktrees/marker").read_text() == "first"
                browser = "cowboy-browser-after-restart"
                unit(browser, "/run/current-system/sw/bin/sleep", "infinity")
                protected = [resident, first_worker, browser]
                time.sleep(1)
                before = inventory(first, protected)
                ctl("kill", "--signal=KILL", name)
            wait_for(lambda: not Path("/proc", pid).exists())
            wait_for(lambda: not runtime_dir.exists())
            print("GREEN runtime removed after", action)
            compare(action, first, protected, before, first_ws)
            if action == "stop":
                wait_for((second / "waiting").exists)
                survivor = child
        print("coexistence passed")
