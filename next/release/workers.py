"""The operator owns the SSH routes and the approved generation-to-program map."""
import json
import os
import sys
from pathlib import Path
import re
import subprocess
import time

from kit.worker_guard import PORTABLE, need, registration, required, transition, verify


def observe(host, embedded=None, user=None):
    """USER: whose Machine it is, where that account has no login of its own."""
    need(re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._-]*", host), "invalid worker host")
    cmd = [] if host == "local" else ["ssh", "-oBatchMode=yes", "-oConnectTimeout=10", host]
    if user is not None:
        need(re.fullmatch(r"[a-z][a-z0-9-]*", user) and host != "local", "invalid user of a Machine")
        cmd.append(f"cd / && sudo -n -u {user} env XDG_RUNTIME_DIR=/run/user/$(id -u {user})")
    script = Path(__file__).with_name("resident_probe.py").read_bytes()
    data = ("EMBEDDED = " + repr(embedded or {}) + "\n").encode() + script
    return json.loads(subprocess.check_output([*cmd, "python3", "-IB", "-"], timeout=20,
                      input=data))


def observed(route):
    user = {"user": route["user"]} if "user" in route else {}
    return observe(route["host"], route.get("embedded"), **user)


def fixed(routes, candidates):
    need(PORTABLE not in (candidates or {}), "the laptop is updated separately")
    return {machine: route for machine, route in routes.items() if machine != PORTABLE}


def collect(routes, candidates=None):
    routes = fixed(routes, candidates)
    proof = {"observed": time.time(), "machines": {}}
    for machine, route in routes.items():
        actual, running = observed(route)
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


def record_override(keep, override, label, **details):
    record = dict(utc=time.strftime("%FT%TZ", time.gmtime()), override=override, release=label,
                  pid=os.getpid(), uid=os.getuid(), command=sys.argv[0], **details)
    with (keep / "worker-overrides.jsonl").open("a") as log:
        print(json.dumps(record), file=log, flush=True)
        os.fsync(log.fileno())
    print("WARNING: logged worker override", override, file=sys.stderr)


def machine_change(routes, requests, candidates, *, override=None, keep=None):
    """Allow one named outage during repair, never a missing replacement slot."""
    routes = fixed(routes, candidates)
    need(candidates and candidates.keys() <= requests.keys() <= routes.keys(), "missing Machine or request")
    for machine, slots in candidates.items():
        entry = dict(approved=routes[machine]["approved"], candidate=slots)
        for generation in requests[machine]:
            registration(machine, entry, generation, "candidate")

    proof = {"observed": time.time(), "machines": {}}
    unavailable = None
    for machine, route in routes.items():
        try:
            actual, running = observed(route)
        except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
            # 75 is the explicit stopped-resident result. Unknown builds, bad
            # pins and identity mismatches are never transport failures.
            if isinstance(error, subprocess.CalledProcessError) and error.returncode not in (75, 255):
                raise
            names = set(requests.get(machine, ()))
            need(unavailable is None and len(names) == 1 and keep is not None
                 and override == f"{machine}={next(iter(names))}",
                 f"{machine} unavailable: explicit matching worker override required")
            unavailable = machine
            proof["machines"][machine] = dict(approved=route["approved"], unavailable=True,
                                               candidate=candidates.get(machine, {}))
            continue
        need(actual == machine, f"wrong Machine on {route['host']}")
        proof["machines"][machine] = dict(approved=route["approved"], running=running,
                                          candidate=candidates.get(machine, running))
    need(0 <= time.time() - proof["observed"] <= 60, "expired worker observations")
    seen = {m: names for m, names in requests.items() if m != unavailable}
    transition(seen, seen, proof["machines"])
    if unavailable:
        record_override(keep, override, "machine-repair", candidates=candidates)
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
        record_override(keep, override, label)
    return json.dumps(proof) + "\n"
