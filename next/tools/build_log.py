"""Best-effort local build history. Never persist command lines or diagnostic text."""
from collections import Counter
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import time

NAME = r"[A-Za-z0-9_-]+"
STORE = Path("/srv/storage/fast0/agent/builds/next")
TEST = re.compile(rf"\s*(?:PASS|FAIL|TIMEOUT|LEAK)\s+\[\s*([0-9.]+)s\]\s+\(\s*\d+/\d+\) ({NAME})(?:::| )")
CACHE = re.compile(r"Cache (hits|misses)( \(Rust\))?\s+(\d+)$")
BUILD = re.compile(rf"\s*(?:Checking|Compiling) ({NAME}) v[0-9]")


def totals(lines):
    seconds, counts, compiled = Counter(), Counter(), {}
    cache, timings = Counter(), []
    case_ms = Counter()
    for line in lines:
        if match := TEST.match(line):
            duration, name = match.groups()
            ms = round(float(duration) * 1000)
            seconds[name] += ms
            # Match to nextest list offline without writing test names or output.
            if name in ("service", "service-core", "service-host", "service-mcp"):
                identity = line[match.start(2):].strip()
                case_ms[hashlib.sha256(identity.encode()).hexdigest()[:24]] += ms
            counts[name] += 1
        elif match := BUILD.match(line):
            compiled.setdefault(match[1], None)
        elif match := CACHE.match(line):
            cache[("rust_" if match[2] else "") + match[1]] += int(match[3])
        elif line.strip().startswith("Timing report saved to "):
            timings.append(Path(line.strip().removeprefix("Timing report saved to ")))
    for path in timings:
        try:
            if path.parent != Path.cwd() / "target/cargo-timings" or path.is_symlink():
                continue
            data = path.read_text().split("const UNIT_DATA = ", 1)[1]
            units, _ = json.JSONDecoder().raw_decode(data)
            for unit in units:
                name = unit["name"]
                if re.fullmatch(NAME, name):
                    compiled[name] = round((compiled.get(name) or 0) + float(unit["duration"]), 3)
        except (OSError, IndexError, KeyError, ValueError, TypeError):
            continue
    return dict(compiled_s=compiled, tests=counts, case_ms=case_ms,
                test_s={n: ms / 1000 for n, ms in seconds.items()}, cache=cache)


def append(record, directory=STORE):
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    day = record["time"][:10]
    row = (json.dumps(record, separators=(",", ":"), allow_nan=False) + "\n").encode()
    fd = os.open(directory / (day + ".ndjson"),
                 os.O_APPEND | os.O_CREAT | os.O_WRONLY | os.O_NOFOLLOW, 0o600)
    try:
        os.write(fd, row)
    finally:
        os.close(fd)
    for path in directory.glob("????-??-??.ndjson"):
        if path.stat().st_mtime < time.time() - 90 * 86400:
            path.unlink(missing_ok=True)


def publish(record, lines):
    # No queue, network, inherited pipes or lock held while writing history.
    try:
        if os.fork():
            return
    except OSError:
        return
    try:
        os.setsid()
        os.closerange(0, 1 << 20)
        os.nice(10)
        now = datetime.now(timezone.utc).isoformat()
        append(dict(record, time=now, service="matrix-next-build", msg=record["mode"],
                    level="info" if record["result"] == 0 else "error", **totals(lines)))
    finally:
        os._exit(0)
