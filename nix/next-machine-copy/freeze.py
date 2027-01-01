"""Disposable guest only. The Machine stands still for 50 s beside live workers,
which systemd keeps in units of their own, as on the hosts."""
import hashlib
import json
from pathlib import Path
import queue
import socket
import sys
import threading
import time

import guest
from guest import ctl, run, unit, wait_for
from websockets.sync.server import serve

STILL = 50


def worker(path, session):
    """Reports every 5 s and reads whatever comes. Ends with its connection."""
    stream = socket.socket(socket.AF_UNIX)
    stream.connect(path)

    def send(frame):
        data = json.dumps(frame).encode()
        stream.sendall(len(data).to_bytes(4, "big") + data)

    def beat():
        while True:
            time.sleep(5)
            send(dict(type="heartbeat"))

    send(guest.hello("worker", session_id=session, worker_epoch="epoch-" + session,
                     generation="fixture"))
    threading.Thread(target=beat, daemon=True).start()
    with stream.makefile("rb") as frames:
        while header := frames.read(4):
            frame = json.loads(frames.read(int.from_bytes(header, "big")))
            print("received", frame["type"], flush=True)


def state(name):
    return dict(line.split("=", 1) for line in
                ctl("show", name, "-p", "ActiveState,MainPID,InvocationID").splitlines())


def log(name):
    return run("journalctl", "--user", "--no-pager", "-o", "cat", "-u", name)


def check(binary, label, repaired):
    root = Path("/run/user/1000") / label
    (root / "state").mkdir(parents=True)
    broker, name = root / "broker", "machine-" + label
    unit(name, *guest.machine_args(binary, root, 1, broker, root / "usage"), "--no-browser")
    guest.connections.get(timeout=30)
    wait_for(broker.is_socket)
    machine = state(name)
    namespace = hashlib.sha256(bytes(broker)).hexdigest()[:12]

    def start(session):
        result = "cowboy-worker-" + namespace + "-" + session
        unit(result, sys.executable, "-u", __file__, "worker", str(broker), session)
        wait_for(lambda: "received welcome" in log(result))
        return result

    def stand_still(names, late=()):
        for each in names:
            ctl("kill", "--signal=STOP", each)
        time.sleep(STILL)
        for each in names:
            if each in late:
                time.sleep(3)
            # The control has stopped its worker by now.
            if state(each)["ActiveState"] == "active":
                ctl("kill", "--signal=CONT", each)
        time.sleep(20)
        assert state(name) == machine, "the Machine must be the same process"

    # Only the Machine, then all of it, where the worker comes back last.
    for case in ("machine", "all"):
        session = start("n-" + case)
        before = state(session)
        stand_still([name, session] if case == "all" else [name], late=[session])
        kept = state(session) == before
        print(label, case, "kept" if kept else "LOST", flush=True)
        assert kept or not repaired, log(name)
        if case == "all" and not repaired:
            assert not kept, "the control no longer shows the fault"
        if kept:
            ctl("stop", session)
    notices = log(name).count("Machine did not run for a while")
    print(label, "notices", notices)
    assert notices == (2 if repaired else 0), log(name)

    # A worker that alone is silent is still judged, and its unit stopped.
    session = start("n-silent")
    began = time.monotonic()
    ctl("kill", "--signal=STOP", session)
    while state(session)["ActiveState"] in ("active", "deactivating"):
        assert time.monotonic() - began < 120, "a silent worker was never judged"
        time.sleep(1)
    silent = time.monotonic() - began
    print(label, f"silent worker stopped after {silent:.0f} s")
    assert silent > 35
    ctl("stop", name)


if __name__ == "__main__":
    if sys.argv[1] == "worker":
        worker(*sys.argv[2:])
        raise SystemExit(0)
    if not Path("/run/resident-test-vm").is_file():
        raise SystemExit("requires disposable test guest")
    run("systemd-detect-virt", "--vm")
    guest.connections = queue.Queue()
    with serve(guest.controller, "127.0.0.1", 0, ping_interval=None) as server:
        guest.endpoint = "http://127.0.0.1:" + str(server.socket.getsockname()[1])
        threading.Thread(target=server.serve_forever, daemon=True).start()
        check(sys.argv[1], "repaired", True)
        if len(sys.argv) > 2:
            check(sys.argv[2], "control", False)
    print("freeze passed")
