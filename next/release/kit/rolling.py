"""Operator opt-in. Read only through the current service, never a ledger copy."""
import json
import select
import socket
import struct
import subprocess
import time
from contextlib import contextmanager
from pathlib import Path

SOCKET = "/var/lib/matrix-next/store/rolling.sock"
CONFIG = Path("/etc/matrix-next/service.json")


class Refusal(Exception):
    pass


def require(ok, why):
    if not ok:
        raise Refusal(why)


def names(xs):
    return isinstance(xs, list) and all(isinstance(x, str) and x for x in xs) and len(xs) == len(set(xs))


def check(row, before=True):
    require(isinstance(row, dict) and set(row) == {
        "version", "pid", "stable", "online", "away", "workers", "blocked"
    }, "unknown service report")
    require(type(row["version"]) is int and row["version"] == 1
            and type(row["pid"]) is int and row["pid"] > 0, "unknown service")
    up, down = row["online"], row["away"]
    require(names(up) and names(down) and set(up) - {"portable"} and set(down) <= {"portable"}
            and set(up).isdisjoint(down), "required Machine missing")
    require(type(row["stable"]) is bool and (not before or row["stable"]), "recent reconnect")
    require(row["blocked"] == [], "unsettled work or incomplete evidence")
    require(isinstance(row["workers"], list), "missing workers")
    seen = set()
    for w in row["workers"]:
        require(isinstance(w, dict) and set(w) == {"session", "machine", "worker", "generation", "seq", "approvals"}
                and all(isinstance(w[k], str) and w[k] for k in ("session", "machine", "worker", "generation"))
                and type(w["seq"]) is int and w["seq"] >= 0 and names(w["approvals"])
                and w["machine"] in up and w["session"] not in seen, "incomplete or duplicate worker")
        seen.add(w["session"])


def service_pid():
    return int(subprocess.check_output(["systemctl", "show", "matrix-next.service", "-p", "MainPID", "--value"],
                                       timeout=2))


def report(peer, mode):
    peer.settimeout(5)
    peer.connect(SOCKET)
    pid = struct.unpack("3i", peer.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[0]
    require(pid > 0 and service_pid() == pid, "different service process")
    peer.sendall(mode)
    with peer.makefile("rb") as reader:
        line = reader.readline(1024 * 1024)
    require(line.endswith(b"\n"), "incomplete service report")
    row = json.loads(line)
    check(row, mode == b"H")
    require(row["pid"] == pid and service_pid() == pid, "service changed")
    cfg = json.loads(CONFIG.read_text())
    require(set(row["online"] + row["away"]) == set(cfg["machines"]), "different Machine inventory")
    return row


@contextmanager
def hold():
    with socket.socket(socket.AF_UNIX) as peer:
        since = time.monotonic()
        row = report(peer, b"H")
        require(time.monotonic() - since < 5 and not select.select([peer], [], [], 0)[0], "expired hold")
        yield row


def prepare(tool):
    # The first halt is the last point after installer checks but before any
    # unit stops. Its own rollback must still use the ordinary halt.
    original = tool.halt

    def first(disable=False):
        tool.halt = original
        started = False
        try:
            require(not disable, "removal is not a rolling switch")
            with hold() as before:
                print("Held dispatch for", len(before["workers"]), "workers", flush=True)
                started = True
                tool.run("systemctl", "stop", tool.SERVICE)
        except Exception as error:
            if started:
                raise
            print("Update cancelled before stop:", error if isinstance(error, Refusal) else type(error).__name__)
            # SystemExit bypasses the installer's automatic rollback. No unit has stopped.
            raise SystemExit(78) from error
        original(disable=disable)
    tool.halt = first


def ready():
    # A slow upload, login, dispatch, or unstable Machine gets a few seconds.
    # No lease is held while polling. Unsupported versions never fall back.
    end = time.monotonic() + 6
    while True:
        try:
            with socket.socket(socket.AF_UNIX) as peer:
                check(report(peer, b"S"))
            return
        except (Refusal, OSError, ValueError, subprocess.SubprocessError) as error:
            if time.monotonic() >= end:
                raise SystemExit(f"Update cancelled: {error if isinstance(error, Refusal) else type(error).__name__}")
            time.sleep(.5)


if __name__ == "__main__":
    ready()
