"""Projected worker settings only. A connected Machine with no workers can still be unusable."""
import json
import re
import sys
import time
from pathlib import Path


def need(condition, why):
    if not condition:
        raise ValueError(why)


def required(config):
    result = {}
    for account in [config["account"], *config.get("accounts", {}).values()]:
        generation = account["generation"]
        need(isinstance(generation, str) and generation.strip(), "missing worker generation")
        for place in [account["place"], *account.get("policy", {}).get("places", []),
                      *account.get("plugin", {}).get("places", [])]:
            machine = place["machine"]
            need(isinstance(machine, str) and machine.strip(), "missing Machine")
            result.setdefault(machine, set()).add(generation)
    return {machine: sorted(names) for machine, names in result.items()}


def compare(requests, registrations, *, stopped=None):
    need(requests, "no service worker requirements")
    for machine, names in requests.items():
        for name in names:
            entry = registrations.get(machine, {})
            program = entry.get("approved", {}).get(name)
            need(isinstance(program, str) and re.fullmatch(
                r"/nix/store/[a-z0-9]{32}-[^/]+/bin/matrix-acp-worker", program),
                f"{machine} has no approved executable for {name}")
            sides = ("stopped", "candidate") if machine == stopped else ("running", "candidate")
            for side in sides:
                need(entry.get(side, {}).get(name) == program,
                     f"{machine} {side} does not register {name} at {program}")


def verify(proof, *configs):
    need(0 <= time.time() - proof["observed"] <= 60, "expired worker observations")
    for cfg in configs:
        compare(required(cfg), proof["machines"])


if __name__ == "__main__":
    try:
        verify(json.loads(sys.stdin.readline()), *(json.loads(Path(p).read_text()) for p in sys.argv[1:]))
    except (ValueError, KeyError, TypeError, AttributeError, OSError) as exc:
        sys.exit(f"worker check refused: {exc}")
