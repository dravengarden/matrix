"""Projected worker settings only. A connected Machine with no workers can still be unusable."""
import json
import re
import sys
import time
from pathlib import Path

# The laptop (see availability.py) has its own worker build, is updated on its own and is
# often asleep. No release waits for it, asks it or needs its worker on another Machine.
PORTABLE = "portable"


def need(condition, why):
    if not condition:
        raise ValueError(why)


def required(config):
    result = {}
    for account in [config["account"], *config.get("accounts", {}).values()]:
        generation = account["generation"]
        need(isinstance(generation, str) and generation.strip(), "missing worker generation")
        if account["place"]["machine"] == PORTABLE:
            continue
        for place in [account["place"], *account.get("policy", {}).get("places", []),
                      *account.get("plugin", {}).get("places", [])]:
            machine = place["machine"]
            need(isinstance(machine, str) and machine.strip(), "missing Machine")
            if machine == PORTABLE:
                continue
            result.setdefault(machine, set()).add(generation)
    return {machine: sorted(names) for machine, names in result.items()}


def registration(machine, entry, name, side):
    program = entry.get("approved", {}).get(name)
    need(isinstance(program, str) and re.fullmatch(
        r"/nix/store/[a-z0-9]{32}-[^/]+/bin/matrix-acp-worker", program),
        f"{machine} has no approved executable for {name}")
    need(entry.get(side, {}).get(name) == program,
         f"{machine} {side} does not register {name} at {program}")


def compare(requests, registrations, *, stopped=None):
    need(requests, "no service worker requirements")
    for machine, names in requests.items():
        for name in names:
            entry = registrations.get(machine, {})
            registration(machine, entry, name, "stopped" if machine == stopped else "running")
            registration(machine, entry, name, "candidate")


def transition(before, after, machines, override=None):
    """Only a proven, pre-existing shortfall on the same Machine may persist."""
    for machine in before.keys() | after.keys():
        entry = machines.get(machine, {})
        running = entry.get("running")
        target = entry.get("candidate")
        need(isinstance(running, dict) and isinstance(target, dict), f"{machine}: missing worker observations")
        old = set()
        for name in before.get(machine, ()):
            try:
                registration(machine, entry, name, "running")
            except ValueError as error:
                print("WARNING: before switch:", error, file=sys.stderr)
                old.add(name)
        for name in after.get(machine, ()):
            try:
                registration(machine, entry, name, "candidate")
            except ValueError as error:
                if override == f"{machine}={name}":
                    print("WARNING: explicit worker override:", override, error, file=sys.stderr)
                elif name in old and running.get(name) == target.get(name):
                    print("WARNING: still unavailable:", error, file=sys.stderr)
                else:
                    raise


def verify(proof, *configs):
    need(0 <= time.time() - proof["observed"] <= 60, "expired worker observations")
    if len(configs) == 1:
        compare(required(configs[0]), proof["machines"])
    else:
        current, proposed = configs
        transition(required(current), required(proposed), proof["machines"], proof.get("override"))


if __name__ == "__main__":
    try:
        verify(json.loads(sys.stdin.readline()), *(json.loads(Path(p).read_text()) for p in sys.argv[1:]))
    except (ValueError, KeyError, TypeError, AttributeError, OSError) as exc:
        sys.exit(f"worker check refused: {exc}")
