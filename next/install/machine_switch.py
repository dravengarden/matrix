"""Machine-only release primitive. The gate owns the lock, pins and durable start fence."""
from dataclasses import dataclass, replace
import os
from pathlib import Path
import subprocess
import tempfile

UNIT = "matrix-next-machine.service"


@dataclass(frozen=True)
class Worker:
    session: str
    epoch: str
    generation: str
    pid: int
    invocation: str
    sequence: int
    questions: tuple
    tasks: tuple
    commands: tuple


@dataclass(frozen=True)
class Evidence:
    machine: str
    config: str
    barrier: str
    link: str
    workers: tuple[Worker, ...]


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def inventory(snapshot, accepted):
    require(snapshot.machine and snapshot.config and snapshot.barrier and snapshot.link,
            "missing authenticated inventory or start barrier")
    rows = {}
    for row in snapshot.workers:
        require(row.session and row.session not in rows and row.epoch and row.generation in accepted
                and row.pid > 1 and row.invocation and row.sequence >= 0, "unexpected worker")
        rows[row.session] = row
    return rows


def compare(before, after, accepted):
    old = inventory(before, accepted)
    new = inventory(after, accepted)
    require(before.link != after.link and
            replace(before, workers=after.workers, link=after.link) == after, "wrong reconnect")
    require(old.keys() == new.keys(), "inventory changed")
    for session, row in old.items():
        current = new[session]
        require(current.sequence >= row.sequence and replace(row, sequence=current.sequence) == current,
                "worker identity, replay or outstanding work changed")


def ctl(*args):
    return subprocess.check_output(["systemctl", "--user", *args, UNIT],
                                   text=True, timeout=65).strip()


def running(program):
    info = dict(line.split("=", 1) for line in ctl("show", "-p",
                "ActiveState,InvocationID,MainPID,NeedDaemonReload").splitlines())
    require(info["ActiveState"] == "active" and info["NeedDaemonReload"] == "no"
            and info["InvocationID"] and int(info["MainPID"]) > 1, "unstable unit")
    proc = Path("/proc") / info["MainPID"]
    require((proc / "exe").resolve(strict=True) == program / "bin/.next-machine-copy-wrapped",
            "unexpected resident")
    return info["InvocationID"], (proc / "cmdline").read_bytes()


def point(link, target):
    with tempfile.TemporaryDirectory(dir=link.parent) as tmp:
        staged = Path(tmp) / "next"
        staged.symlink_to(target)
        os.replace(staged, link)
    directory = os.open(link.parent, os.O_DIRECTORY)
    try:
        os.fsync(directory)
    finally:
        os.close(directory)


def switch(root, previous, candidate, accepted, observe):
    """Observe must prove the same durable fence and authenticated, replayed inventory.
    The caller journals this pair and keeps both GC roots until reconciliation.
    """
    link = root / "pins/machine"
    require(previous != candidate and link.readlink() == previous, "stale machine selection")
    for program in (previous, candidate):
        require(program.parent == Path("/nix/store") and program.resolve(strict=True) == program
                and os.access(program / "bin/next-machine-copy", os.X_OK)
                and os.access(program / "bin/.next-machine-copy-wrapped", os.X_OK), "bad program")
    invocation, command = running(previous)
    before = observe(invocation)
    inventory(before, accepted)
    require(link.readlink() == previous and running(previous) == (invocation, command), "stale baseline")

    def activate(program):
        point(link, program)
        ctl("restart")
        current = ctl("show", "-p", "InvocationID", "--value")
        require(current and current != invocation, "no new invocation")
        after = observe(current)
        compare(before, after, accepted)
        require(link.readlink() == program and running(program) == (current, command),
                "unstable resident or changed arguments")
        return after

    try:
        return activate(candidate)
    except (ValueError, subprocess.CalledProcessError):
        # A manager timeout or lost observation has an unknown outcome. The
        # caller reconciles under the fence instead of issuing another restart.
        require(link.readlink() == candidate, "selection changed during update")
        activate(previous)
        raise
