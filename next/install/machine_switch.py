"""Machine-only release primitive. The gate owns the lock, pins and durable start fence."""
from dataclasses import asdict, dataclass, replace
import hashlib
import json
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
    # Service requirements and both manifests, even with zero active workers.
    # A registration is a (generation, absolute executable) pair.
    requested: tuple[str, ...]
    running_slots: tuple[tuple[str, str], ...]
    candidate_slots: tuple[tuple[str, str], ...]
    # Service receipts: session, epoch, collection, item, contiguous event number.
    completed: tuple = ()
    approved: tuple[tuple[str, str], ...] = ()

    @classmethod
    def from_registration(cls, requests, proof, **observations):
        machine = observations["machine"]
        slots = proof["machines"][machine]
        return cls(**observations, requested=tuple(sorted(requests[machine])),
                   running_slots=tuple(sorted(slots["running"].items())),
                   candidate_slots=tuple(sorted(slots["candidate"].items())),
                   approved=tuple(sorted(slots["approved"].items())))


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def inventory(snapshot, accepted):
    require(snapshot.machine and snapshot.config and snapshot.barrier and snapshot.link,
            "missing authenticated inventory or start barrier")
    running = dict(snapshot.running_slots)
    candidate = dict(snapshot.candidate_slots)
    require(len(running) == len(snapshot.running_slots) and len(candidate) == len(snapshot.candidate_slots),
            "ambiguous worker generation")
    approved = dict(snapshot.approved)
    require(len(approved) == len(snapshot.approved), "ambiguous approved generation")
    for generation in snapshot.requested:
        if generation not in accepted:
            expected = approved.get(generation)
            require(expected and Path(expected).is_absolute() and candidate.get(generation) == expected,
                    f"unregistered worker generation {generation}")
    # All in-use workers still need the identical executable on both sides.
    for generation in accepted:
        executable = running.get(generation)
        require(executable and Path(executable).is_absolute() and approved.get(generation, executable) == executable
                and candidate.get(generation) == executable, f"unregistered worker generation {generation}")
    rows = {}
    for row in snapshot.workers:
        require(row.session and row.session not in rows and row.epoch and row.generation in accepted
                and row.pid > 1 and row.invocation and row.sequence >= 0, "unexpected worker")
        require(not row.commands, "wait for outstanding commands")
        rows[row.session] = row
    return rows


def compare(before, after, accepted, *, unchanged=False, returning=False):
    old = inventory(before, accepted)
    new = inventory(after, accepted)
    expected = before.running_slots if returning else before.candidate_slots
    require(after.running_slots == expected, "unexpected worker registrations after reconnect")
    require((unchanged or before.link != after.link) and
            replace(before, running_slots=expected, workers=after.workers, link=after.link, completed=after.completed) == after, "wrong reconnect")
    require(old.keys() == new.keys(), "inventory changed")
    for session, row in old.items():
        current = new[session]
        for field in ("questions", "tasks"):
            keep = tuple(item for item in getattr(row, field) if not any(
                (sid, epoch, kind, value) == (session, row.epoch, field, item)
                and row.sequence < number <= current.sequence
                for sid, epoch, kind, value, number in after.completed))
            row = replace(row, **{field: keep})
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
    sync(link.parent)


def sync(folder):
    directory = os.open(folder, os.O_DIRECTORY)
    try:
        os.fsync(directory)
    finally:
        os.close(directory)



def journal(path, record):
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        staged = Path(tmp) / "intent"
        with staged.open("xb") as out:
            os.fchmod(out.fileno(), 0o600)
            out.write(json.dumps(record).encode())
            out.flush()
            os.fsync(out.fileno())
        os.replace(staged, path)
    sync(path.parent)


def finish(path):
    path.unlink()
    sync(path.parent)


def fingerprint(command):
    return hashlib.sha256(command).hexdigest()


def baseline(before):
    return fingerprint(json.dumps(asdict(before), sort_keys=True).encode())


def observed(invocation, observe):
    try:
        return observe(invocation)
    except (TimeoutError, subprocess.TimeoutExpired):
        # Lost transport is inconclusive. A dead unit or a replacement is not.
        state = dict(line.split("=", 1) for line in ctl(
            "show", "-p", "ActiveState,InvocationID,SubState").splitlines())
        require(state["ActiveState"] not in ("failed", "inactive")
                and state["SubState"] != "auto-restart"
                and state["InvocationID"] == invocation, "resident died during observation")
        raise


def restart(returning=False):
    if returning:
        ctl("reset-failed")
    ctl("restart")
    current = ctl("show", "-p", "InvocationID", "--value")
    require(current, "no new invocation")
    return current


def pair(previous, candidate, accepted, before):
    require(previous != candidate, "same program")
    for program in (previous, candidate):
        require(program.parent == Path("/nix/store") and program.resolve(strict=True) == program
                and os.access(program / "bin/next-machine-copy", os.X_OK)
                and os.access(program / "bin/.next-machine-copy-wrapped", os.X_OK), "bad program")
    inventory(before, accepted)
    return [str(previous), str(candidate), sorted(accepted), before.machine, before.config, before.barrier, baseline(before)]


def enrolled(command):
    require(not any(a.split(b"=", 1)[0] == b"--enrollment-token-file" for a in command.split(b"\0")),
            "ordinary restart required after enrollment")


def switch(root, previous, candidate, accepted, observe):
    """The gate saves the exact baseline under its barrier before observe returns."""
    link = root / "pins/machine"
    path = link.with_name("resident.pending")
    require(not path.exists() and not link.with_name("worker.pending").exists(), "recover first")
    invocation, command = running(previous)
    enrolled(command)
    before = observe(invocation)
    record = dict(pair=pair(previous, candidate, accepted, before), invocation=invocation,
                  command=fingerprint(command), returning=False)
    require(link.readlink() == previous and running(previous) == (invocation, command), "stale baseline")
    journal(path, record)
    point(link, candidate)
    return _settle(root, previous, candidate, accepted, observe, before, start=True)


def reconcile(root, previous, candidate, accepted, observe, before):
    return _settle(root, previous, candidate, accepted, observe, before, start=False)


def _settle(root, previous, candidate, accepted, observe, before, *, start):
    """Under the original lock and fence. Recovery calls omit start and never retry the candidate."""
    link = root / "pins/machine"
    path = link.with_name("resident.pending")
    record = json.loads(path.read_bytes())
    require(record["pair"] == pair(previous, candidate, accepted, before)
            and link.readlink() in (previous, candidate), "different release or fence")

    def prove(program, current):
        after = observed(current, observe)
        compare(before, after, accepted, returning=program == previous, unchanged=program == previous and current == record["invocation"])
        inv, args = running(program)
        require(link.readlink() == program and inv == current and fingerprint(args) == record["command"],
                "unstable resident or changed arguments")
        return after

    rejection = None
    if link.readlink() == candidate and not record["returning"]:
        try:
            current = restart() if start else running(candidate)[0]
            require(current != record["invocation"], "unchanged invocation")
            result = prove(candidate, current)
        except (ValueError, subprocess.CalledProcessError, ProcessLookupError, FileNotFoundError) as error:
            rejection = error
        else:
            finish(path)
            return result
    if not record["returning"]:
        journal(path, dict(record, returning=True))
    if link.readlink() != previous:
        point(link, previous)
    # A cut can leave the predecessor already running. Never restart it twice.
    try:
        current = running(previous)[0]
    except (ValueError, ProcessLookupError, FileNotFoundError):
        current = restart(returning=True)
    result = prove(previous, current)
    finish(path)
    if rejection:
        raise rejection
    return result
