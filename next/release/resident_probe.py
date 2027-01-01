"""Run on a Linux Machine as the resident user. Print only the confirmed worker pair."""
import json
import os
from pathlib import Path
import subprocess


def one(values, key):
    found = [s.split("=", 1)[1] for s in values if s.startswith(key + "=")]
    if len(found) != 1 or not found[0]:
        raise ValueError("missing or repeated " + key)
    return found[0]


class Stopped(ValueError):
    pass


def state():
    data = subprocess.check_output(["systemctl", "--user", "show", "matrix-next-machine.service",
                                    "-p", "ActiveState,MainPID,InvocationID,NeedDaemonReload,WorkingDirectory"],
                                   text=True).splitlines()
    if one(data, "ActiveState") in ("inactive", "failed", "activating") and one(data, "MainPID") == "0":
        raise Stopped("Machine has no running resident")
    if one(data, "ActiveState") != "active" or one(data, "NeedDaemonReload") != "no":
        raise ValueError("Machine not running with the loaded unit")
    return one(data, "MainPID"), one(data, "InvocationID"), Path(one(data, "WorkingDirectory"))



def stopped(root):
    """Only for restoring a stopped resident. Never issue a running observation for it."""
    def confirm():
        data = subprocess.check_output(["systemctl", "--user", "show", "matrix-next-machine.service",
                                        "-p", "ActiveState,MainPID,WorkingDirectory,NeedDaemonReload"],
                                       text=True).splitlines()
        if (one(data, "ActiveState") not in ("inactive", "failed") or one(data, "MainPID") != "0"
                or one(data, "NeedDaemonReload") != "no" or Path(one(data, "WorkingDirectory")).resolve(strict=True) != root.resolve(strict=True)):
            raise ValueError("expected a stopped Machine with a known unit")
    confirm()
    config = (root / "config/resident.env").read_text().splitlines()
    machine, generation, worker = [one(config, "NEXT_" + key) for key in ("MACHINE_ID", "GENERATION", "WORKER")]
    check_pin(root, worker)
    confirm()
    return machine, {generation: worker}


def check_pin(root, worker):
    if (root / "pins/worker").resolve(strict=True) / "bin/matrix-acp-worker" != Path(worker) or not os.access(worker, os.X_OK):
        raise ValueError("worker pin differs or cannot run")


def registrations(process, name, worker, embedded):
    slots = {}
    # An explicit empty map is a reviewed build without a second slot.
    program = str((process / "exe").readlink())
    if not isinstance(embedded, dict) or program not in embedded:
        raise ValueError(f"unknown built-in registrations for {program}")
    slot = embedded[program]
    if not program.startswith("/nix/store/") or not isinstance(slot, dict) or len(slot) > 1:
        raise ValueError("invalid built-in worker record")
    if slot:
        generation, executable = next(iter(slot.items()))
        if not os.access(executable, os.X_OK):
            raise ValueError("missing built-in worker")
        slots[generation] = executable
    # The broker adds the explicit command after its built-in slot.
    slots[name] = worker
    return slots


def observe():
    pid, invocation, root = state()
    process = Path("/proc") / pid
    args = (process / "cmdline").read_bytes().decode().split(chr(0))
    config = (root / "config/resident.env").read_text().splitlines()
    machine, name, worker = [one(args, "--" + field) for field in
                             ("machine-id", "desired-generation", "worker-command")]
    if [machine, name, worker] != [one(config, "NEXT_" + field) for field in ("MACHINE_ID", "GENERATION", "WORKER")]:
        raise ValueError("running worker settings differ from restart settings")
    check_pin(root, worker)
    slots = registrations(process, name, worker, globals().get("EMBEDDED", {}))
    if state() != (pid, invocation, root):
        raise ValueError("Machine changed during probe")
    return machine, slots


if __name__ == "__main__":
    try:
        print(json.dumps(observe()))
    except Stopped:
        raise SystemExit(75)
