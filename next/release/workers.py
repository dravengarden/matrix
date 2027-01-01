"""The operator owns the SSH routes and the approved generation-to-program map."""
import json
import os
import sys
from pathlib import Path
import re
import subprocess
import time

from kit.worker_guard import need, required, transition, verify


def observe(host, embedded=None):
    need(re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._-]*", host), "invalid worker host")
    cmd = [] if host == "local" else ["ssh", "-oBatchMode=yes", "-oConnectTimeout=10", host]
    script = Path(__file__).with_name("resident_probe.py").read_bytes()
    data = ("EMBEDDED = " + repr(embedded or {}) + "\n").encode() + script
    return json.loads(subprocess.check_output([*cmd, "python3", "-IB", "-"], timeout=20,
                      input=data))


def collect(routes, candidates=None):
    proof = {"observed": time.time(), "machines": {}}
    for machine, route in routes.items():
        actual, running = observe(route["host"], route.get("embedded"))
        need(actual == machine, f"wrong Machine on {route['host']}")
        proof["machines"][machine] = dict(approved=route["approved"], running=running,
                                          candidate=(candidates or {}).get(machine, running))
    need(set(candidates or {}) <= routes.keys(), "candidate without a Machine")
    return proof


def pins(keep):
    path = keep / "worker-pins.json"
    if not path.is_file():
        raise ValueError(f"Missing {path}. Install the reviewed Machine routes and worker pins on the operator host.")
    return json.loads(path.read_text())


def machine_change(routes, requests, candidates):
    """Before moving a resident, require explicit evidence for its replacement."""
    proof = collect(routes, candidates)
    need(0 <= time.time() - proof["observed"] <= 60, "expired worker observations")
    transition(requests, requests, proof["machines"])
    return proof


def check(keep, *configs, override=None, label=None):
    proof = collect(pins(keep))
    if override is not None:
        need(re.fullmatch(r"[A-Za-z0-9._-]+=[A-Za-z0-9._-]+", override), "expected MACHINE=GENERATION")
        machine, generation = override.split("=")
        need(len(configs) == 2 and generation in required(configs[1]).get(machine, []),
             "override not requested by proposed settings: " + override)
        proof["override"] = override
    if configs:
        verify(proof, *configs)
    if override:
        record = dict(utc=time.strftime("%FT%TZ", time.gmtime()), override=override, release=label,
                      pid=os.getpid(), uid=os.getuid(), command=sys.argv[0])
        with (keep / "worker-overrides.jsonl").open("a") as log:
            print(json.dumps(record), file=log, flush=True)
            os.fsync(log.fileno())
        print("WARNING: logged worker override", override, file=sys.stderr)
    return json.dumps(proof) + "\n"
