"""Operator opt-in. Read only through the current service, never a ledger copy."""
import json
import os
import sys
import tempfile
import select
import socket
import sqlite3
from contextlib import closing
import struct
import subprocess
import time
from contextlib import contextmanager
from pathlib import Path

SOCKET = "/var/lib/matrix-next/store/rolling.sock"
CONFIG = Path("/etc/matrix-next/service.json")


class Refusal(Exception):
    pass


class EmptyReport(Refusal):
    """The service may close the socket at its one-second reporting deadline."""


class Pending(Refusal):
    """The Machine withheld its entire list during a start or command."""


def agent_hosts(config):
    accounts = [config.get("account"), *config.get("accounts", {}).values()]
    return {a["place"]["machine"] for a in accounts if a and a.get("place")} - {"portable"}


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
    require(names(up) and names(down) and set(up) - {"portable"}
            and set(up).isdisjoint(down), "required Machine missing")
    require(type(row["stable"]) is bool and (not before or row["stable"]), "recent reconnect")
    require(isinstance(row["blocked"], list) and (not before or not row["blocked"]), "unsettled work or incomplete evidence")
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


def report(peer, mode, prior=None):
    peer.settimeout(5)
    peer.connect(SOCKET)
    pid = struct.unpack("3i", peer.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[0]
    require(pid > 0 and service_pid() == pid, "different service process")
    peer.sendall(mode)
    with peer.makefile("rb") as reader:
        line = reader.readline(1024 * 1024)
    if not line and service_pid() == pid:
        raise EmptyReport("incomplete service report")
    require(line.endswith(b"\n"), "incomplete service report")
    row = json.loads(line)
    check(row, mode == b"H")
    require(row["pid"] == pid and service_pid() == pid, "service changed")
    cfg = json.loads(CONFIG.read_text())
    require(set(row["online"] + row["away"]) == set(cfg["machines"]), "different Machine inventory")
    hosts = agent_hosts(cfg).intersection(row["online"])
    require(hosts if prior is None else hosts.intersection(prior), "no original session Machine online")
    return row


LEDGER = Path("/var/lib/matrix-next/store/ledger/ledger.sqlite")


def recorded(old, missing=None, through=None):
    # Exceptions need positive evidence from this same ledger, never a
    # backup or just the disappearance of a snapshot. Read only applied events.
    identity = old["session"], old["worker"]
    try:
        with closing(sqlite3.connect(LEDGER.as_uri() + "?mode=ro", uri=True, timeout=.2)) as db:
            if missing is None:
                return db.execute(
                    "SELECT 1 FROM service_runs r JOIN transcript_heads h ON h.session=r.session AND h.epoch=r.worker "
                    "WHERE r.session=? AND r.worker=? AND exited=1 AND h.applied>=? "
                    "AND (restart=1 OR EXISTS(SELECT 1 FROM transcript_events t WHERE "
                    "t.session=r.session AND t.epoch=r.worker AND t.seq>? AND t.seq<=h.applied "
                    "AND json_extract(frame,'$.frame.event.event')='status' "
                    "AND json_extract(frame,'$.frame.event.state')='exited'))",
                    (*identity, old["seq"], old["seq"])).fetchone() is not None
            answered = db.execute(
                "SELECT json_extract(frame,'$.frame.event.request_id') FROM transcript_events "
                "JOIN transcript_heads USING(session,epoch) WHERE session=? AND epoch=? AND seq>? AND seq<=? "
                "AND seq<=applied AND json_extract(frame,'$.frame.event.event')='permission_resolved'",
                (*identity, old["seq"], through))
            return missing <= {item[0] for item in answered}
    except sqlite3.Error:
        return False


def compare(before, now):
    check(before)
    check(now, False)
    require(now["pid"] != before["pid"], "original service still running")
    returned = set(before["online"]).intersection(now["online"]) - {"portable"}
    require(returned, "no original Machine has returned")
    working = {w["machine"] for w in before["workers"]} - {"portable"}
    require(not working or returned & working, "no original working Machine has returned")
    workers = {w["session"]: w for w in now["workers"]}
    withheld = "snapshot or command pending" in now["blocked"]
    reported = {w["machine"] for w in now["workers"]}
    pending = False
    for old in before["workers"]:
        if old["machine"] not in returned:
            continue
        w = workers.get(old["session"])
        if w is None and recorded(old):
            continue
        if w is None and withheld and old["machine"] not in reported:
            pending = True
            continue
        require(w is not None and all(w[k] == old[k] for k in ("machine", "worker", "generation")),
                "original worker missing or replaced")
        require(w["seq"] >= old["seq"], "worker replay incomplete")
        missing = set(old["approvals"]) - set(w["approvals"])
        require(not missing or recorded(old, missing, w["seq"]), "original approval missing")
    if pending:
        raise Pending("worker list not yet available")
    return set(before["online"]) - set(now["online"])


def save(path, before):
    # Commit evidence and recovery mode together before stopping any unit.
    # Shell tools only consume the first line. Never print the second.
    header = path.read_text().split()
    require(len(header) == 4 and header[0] == "preparing", "wrong release marker")
    with tempfile.NamedTemporaryFile(dir=path.parent, mode="w", delete=False) as tmp:
        try:
            print("rolling", *header[1:], file=tmp)
            print(json.dumps(before), file=tmp)
            tmp.flush()
            os.fsync(tmp.fileno())
            os.replace(tmp.name, path)
        finally:
            Path(tmp.name).unlink(missing_ok=True)
    directory = os.open(path.parent, os.O_DIRECTORY)
    try:
        os.fsync(directory)
    finally:
        os.close(directory)


def await_return(before, seconds):
    end = time.monotonic() + seconds
    pending = False
    while True:
        try:
            with socket.socket(socket.AF_UNIX) as peer:
                absent = compare(before, report(peer, b"S", before["online"]))
            if absent:
                require(time.monotonic() >= end, "waiting for the remaining Machines")
                print("Machines still away:", ", ".join(sorted(absent)))
            print("Returning Machines verified against original workers, positions and approvals")
            return
        except EmptyReport as error:
            # A missed poll must not turn a pending inventory into evidence
            # of loss. Never extend the deadline or declare it healthy.
            if pending:
                if time.monotonic() >= end + 360:
                    raise Pending("worker list still unavailable") from error
            elif time.monotonic() >= end:
                raise
            time.sleep(.5)
        except Pending:
            pending = True
            if not seconds or time.monotonic() >= end + 360:
                raise
            time.sleep(.5)
        except (Refusal, OSError, ValueError, subprocess.SubprocessError) as error:
            pending = False
            if time.monotonic() >= end:
                raise Refusal(str(error) if isinstance(error, Refusal) else type(error).__name__) from error
            time.sleep(.5)


def restored(path, target):
    lines = path.read_text().splitlines()
    fields = lines[0].split() if lines else []
    require(len(lines) == 2 and len(fields) == 4 and fields[0] == "rolling"
            and target in fields[1:3], "missing or mismatched recovery evidence")
    before = json.loads(lines[1])
    check(before)
    await_return(before, 0 if target == fields[1] else 15)


@contextmanager
def hold(marker):
    with socket.socket(socket.AF_UNIX) as peer:
        since = time.monotonic()
        row = report(peer, b"H")
        save(marker, row)
        require(time.monotonic() - since < 5 and not select.select([peer], [], [], 0)[0], "expired hold")
        yield row


def prepare(tool, marker):
    # The first halt is the last point after installer checks but before any
    # unit stops. Its own rollback must still use the ordinary halt.
    original = tool.halt

    def first(disable=False):
        tool.halt = original
        started = False
        try:
            require(not disable, "removal is not a rolling switch")
            with hold(marker) as before:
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
    if len(sys.argv) == 1:
        ready()
    elif len(sys.argv) == 4 and sys.argv[1] == "restored":
        try:
            restored(Path(sys.argv[2]), sys.argv[3])
        except Pending:
            print("Still waiting for a complete worker list; service not verified", file=sys.stderr)
            sys.exit(75)
        except (OSError, Refusal, ValueError) as error:
            raise SystemExit(f"Recovery incomplete: {error if isinstance(error, Refusal) else type(error).__name__}")
    else:
        raise SystemExit("invalid release check")
