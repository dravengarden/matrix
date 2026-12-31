"""Execute exact fake-provider probes, reusing ordinary receipts in a full run."""
from collections import Counter, defaultdict
from pathlib import Path
import re
import subprocess
import sys

from check_guards import HERE, names


def profiles():
    # Open service receipts minus the ordinary-only coverage audit. Closed
    # entries are the named guards among those ordinary-only tests.
    rows = [line.split() for line in (HERE / "claude-profiles.txt").read_text().splitlines()]
    if Counter(r[0] for r in rows) != {"open": 94, "closed": 19} or len({r[2] for r in rows}) != len(rows):
        raise ValueError("invalid service profile inventory")
    return rows


def reuse(logs, lane, binary, tests):
    text = (logs / (lane + ".log")).read_text()
    if lane == "gate":
        passed = re.findall(r"^ +PASS \[[^\]]+\] \( *\d+/\d+\) " + re.escape(binary) + r" (\S+)$", text, re.M)
    else:
        passed = re.findall(r"^test (\S+) \.\.\. ok$", text, re.M)
    for test in tests:
        if passed.count(test) != 1:
            raise ValueError(f"expected one ordinary pass for {binary} {test} in {lane}")
        print(f"test {test} ... ok")


def run(kind, logs=None):
    common = set(names("guards"))
    batches = defaultdict(list)
    for profile, lane, name in profiles():
        if (name in common) == (kind == "guards"):
            batches[profile, lane].append(name)
    for (profile, lane), tests in batches.items():
        binary = {"lib": "service", "handoff": "service", "joined": "service::joined"}.get(lane, "service::host")
        if logs and profile == "closed":
            reuse(logs, lane if lane in {"joined", "websocket"} else "gate", binary, tests)
            continue
        args = ["cargo", "test", "--locked", "-p", "service"]
        if profile == "open":
            args += ["--features", "claude-open"]
        args += ["--lib"] if binary == "service" else ["--test", binary.split("::")[1]]
        args += ["--", "--exact"]
        if lane in {"joined", "websocket", "handoff"}:
            args += ["--ignored"]
        # Cargo treats zero matches as success. Verify even non-guard probes.
        result = subprocess.run(args + tests, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        print(result.stdout, flush=True)
        result.check_returncode()
        passed = re.findall(r"^test (\S+) \.\.\. ok$", result.stdout, re.M)
        if Counter(passed) != Counter(tests):
            raise ValueError(f"{profile} {lane} missing {set(tests)-set(passed)}")


if __name__ == "__main__":
    run(sys.argv[1], Path(sys.argv[2]) if len(sys.argv) == 3 else None)
