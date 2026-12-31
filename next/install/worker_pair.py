"""Two pinned worker commands, using the resident's existing registered slot."""
from dataclasses import dataclass, replace
import hashlib
import os
from pathlib import Path
import re
import tempfile

from machine_switch import compare, ctl, inventory, point, require, running


@dataclass(frozen=True)
class Bundle:
    generation: str
    package: Path

    @property
    def executable(self):
        return self.package / "bin/matrix-acp-worker"


def choose(pair, default, bound):
    """An existing binding wins in both directions. None means a proven fresh launch."""
    first, second = pair
    require(first.generation != second.generation and first.package != second.package,
            "ambiguous worker pair")
    choices = {item.generation: item for item in pair}
    require(default in choices and (bound is None or bound in choices), "unknown worker generation")
    return choices[default if bound is None else bound]


def edit(data, old, new):
    lines = data.splitlines(keepends=True)
    for key, before, after in (("NEXT_GENERATION", old.generation, new.generation),
                               ("NEXT_WORKER", old.executable, new.executable)):
        indices = [i for i, line in enumerate(lines) if line.lstrip().startswith((key + "=").encode())]
        require(len(indices) == 1 and lines[indices[0]].rstrip(b"\n") == f"{key}={before}".encode(),
                "unexpected worker settings")
        lines[indices[0]] = f"{key}={after}\n".encode()
    return b"".join(lines)


def write(path, data):
    with tempfile.TemporaryDirectory(dir=path.parent) as tmp:
        stage = Path(tmp) / "env"
        with stage.open("xb") as out:
            os.fchmod(out.fileno(), 0o600)
            out.write(data)
            out.flush()
            os.fsync(out.fileno())
        os.replace(stage, path)
    directory = os.open(path.parent, os.O_DIRECTORY)
    try:
        os.fsync(directory)
    finally:
        os.close(directory)


def prepare(root, resident, registered, extra, named, observe, *, retire=False):
    """Gate proves registered is compiled into resident and pins both packages.
    Only change the second slot while all service accounts name registered.
    The fenced inventory must include unresolved starts and detached leases.
    """
    pair = registered, extra
    require(named == {registered.generation}, "service must still select the registered worker")
    choose(pair, registered.generation, None)
    for item in pair:
        require(re.fullmatch(r"[A-Za-z0-9._-]{1,128}", item.generation)
                and item.package.parent == Path("/nix/store")
                and item.package.resolve(strict=True) == item.package
                and item.executable.resolve(strict=True) == item.executable
                and os.access(item.executable, os.X_OK), "bad worker")
    old, new = (extra, registered) if retire else pair
    pin = root / "pins/worker"
    env = root / "config/resident.env"
    require((root / "pins/machine").readlink() == resident and pin.readlink() == old.package
            and env.is_file() and not env.is_symlink(), "stale installation")
    original = env.read_bytes()
    updated = edit(original, old, new)
    invocation, command = running(resident)
    before = observe(invocation)
    inventory(before, named)
    require(before.config == hashlib.sha256(original).hexdigest(), "stale worker settings")
    args = command.split(b"\0")
    for flag, source, target in (("--worker-command=", old.executable, new.executable),
                                  ("--desired-generation=", old.generation, new.generation)):
        found = [i for i, arg in enumerate(args) if arg.startswith(flag.encode())]
        require(len(found) == 1 and args[found[0]] == f"{flag}{source}".encode(), "wrong running worker")
        args[found[0]] = f"{flag}{target}".encode()
    require(running(resident) == (invocation, command) and env.read_bytes() == original
            and pin.readlink() == old.package, "stale baseline")
    # The environment is the boot decision. Both outputs already have independent GC roots.
    write(env, updated)
    point(pin, new.package)
    ctl("restart")
    current = ctl("show", "-p", "InvocationID", "--value")
    require(current and current != invocation, "resident did not restart")
    after = observe(current)
    compare(replace(before, config=hashlib.sha256(updated).hexdigest()), after, named)
    require(running(resident) == (current, b"\0".join(args)) and env.read_bytes() == updated
            and pin.readlink() == new.package, "incorrect worker pair")
    return after


def select(pair, previous, target, evidence, change):
    """Change the service's new-start choice only, using its scoped compare-and-set."""
    accepted = {item.generation for item in pair}
    inventory(evidence, accepted)
    require(previous != target, "unchanged selection")
    choose(pair, previous, target)
    for row in evidence.workers:
        choose(pair, target, row.generation)
    require(change(evidence, previous, target) == target, "selection unconfirmed")


def settings(document, machine, previous, target):
    """Build the scoped settings edit for the service owner, preserving every other field."""
    import copy

    updated = copy.deepcopy(document)
    accounts = list(updated.get("accounts", {}).values())
    if updated.get("account") is not None:
        accounts.append(updated["account"])
    matches = [a for a in accounts if a["place"]["machine"] == machine]
    require(machine in updated["machines"] and matches and previous != target
            and all(a["generation"] == previous for a in matches), "stale service placement")
    for account in matches:
        account["generation"] = target
    return updated
