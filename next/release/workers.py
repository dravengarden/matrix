"""The operator owns the SSH routes and the approved generation-to-program map."""
import json
from pathlib import Path
import re
import subprocess
import time

from kit.worker_guard import compare, need, required


def observe(host):
    need(re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._-]*", host), "invalid worker host")
    cmd = [] if host == "local" else ["ssh", "-oBatchMode=yes", "-oConnectTimeout=10", host]
    return json.loads(subprocess.check_output([*cmd, "python3", "-IB", "-"], timeout=20,
                      input=Path(__file__).with_name("resident_probe.py").read_bytes()))


def collect(routes, candidates=None):
    proof = {"observed": time.time(), "machines": {}}
    for machine, route in routes.items():
        actual, running = observe(route["host"])
        need(actual == machine, f"wrong Machine on {route['host']}")
        proof["machines"][machine] = dict(approved=route["approved"], running=running,
                                          candidate=(candidates or {}).get(machine, running))
    need(set(candidates or {}) <= routes.keys(), "candidate without a Machine")
    return proof


def check(keep, *configs):
    proof = collect(json.loads((keep / "worker-pins.json").read_text()))
    for config in configs:
        compare(required(config), proof["machines"])
    return json.dumps(proof) + "\n"
