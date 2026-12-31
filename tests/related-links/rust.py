"""Record the executed lines of Rust tests, one LLVM profile set per test.

    python3 -B rust.py --bins cargo.json --out DIR [--jobs 4] SUITE[:FILTER]...

SUITE is gate, joined, websocket, handoff or guards. Run in next/ of a clean
checkout, inside the pinned shell, with SESSION_FIXTURE set and the llvm-tools of
the same compiler on PATH. cargo.json is the message output of
`cargo test --no-run --message-format json` with cov-rustc as
RUSTC_WORKSPACE_WRAPPER. Counters live in a mapped file, so a killed service
child keeps what it executed. A failed test is reported and writes no link.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time

ROOT = Path.cwd().parent


def binaries(file):
    tests, tools = [], {}
    for line in file.read_text().splitlines():
        if not line.startswith("{"):
            continue
        message = json.loads(line)
        if message.get("reason") != "compiler-artifact" or not message.get("executable"):
            continue
        target = message["target"]
        if message["profile"]["test"]:
            tests.append((Path(message["manifest_path"]).parent, target["kind"][0], target["name"], message["executable"]))
        else:
            tools[target["name"]] = message["executable"]
    return tests, tools


def listed(package, binary, *flags):
    text = subprocess.check_output([binary, "--list", "--format", "terse", *flags], cwd=package, text=True,
                                   env=dict(os.environ, LLVM_PROFILE_FILE="/dev/null"))
    return re.findall(r"^(\S+): test$", text, re.M)


def executed(data):
    """Source lines by file with a positive counter, and all lines with a counter."""
    hit, known = {}, {}
    for unit in data["data"]:
        for file in unit["files"]:
            path = Path(file["filename"])
            if not path.is_relative_to(ROOT):
                continue
            name = str(path.relative_to(ROOT))
            segments = file["segments"]
            for entry, following in zip(segments, segments[1:]):
                line, _, count, has_count, _, gap = entry
                if not has_count or gap:
                    continue
                last = max(line, following[0] - (following[1] == 1))
                known.setdefault(name, set()).update(range(line, last + 1))
                if count > 0:
                    hit.setdefault(name, set()).update(range(line, last + 1))
    return hit, known


def spans(lines):
    result = []
    for line in sorted(lines):
        if result and result[-1][1] == line - 1:
            result[-1][1] = line
        else:
            result.append([line, line])
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("suites", nargs="+")
    parser.add_argument("--bins", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--only", help="regular expression over test names")
    args = parser.parse_args()
    tests, tools = binaries(args.bins)
    args.out.mkdir(parents=True, exist_ok=True)
    work = []
    for suite in args.suites:
        for package, kind, target, binary in tests:
            name = f"{package.name}::{target}" if kind == "test" else f"{package.name}"
            if kind == "bin":
                name += f"::bin/{target}"
            if suite == "gate":
                chosen = sorted(set(listed(package, binary)) - set(listed(package, binary, "--ignored")))
            elif suite == "joined" and name == "service::joined":
                chosen = [t for t in listed(package, binary, "--ignored") if "recovery" not in t]
            elif suite == "websocket" and name == "service::host":
                chosen = [t for t in listed(package, binary, "--ignored") if "websocket::" in t]
            elif suite == "guards" and name in ("service", "service::joined", "service::host"):
                listing = (package / "claude-guards.txt").read_text().split("\n") + (package / "claude-extended.txt").read_text().split("\n")
                available = set(listed(package, binary))
                chosen = sorted(available & set(listing))
            else:
                continue
            work += [(suite, package, name, binary, test) for test in chosen
                     if not args.only or re.search(args.only, test)]
    print(f"{len(work)} tests", flush=True)

    def run(item):
        suite, package, name, binary, test = item
        target = args.out / re.sub(r"[^\w.-]", "_", f"{suite}--{name}--{test}")
        if target.with_name(target.name + ".json").exists():
            return True
        folder = Path(tempfile.mkdtemp(prefix="c"))
        try:
            start = time.monotonic()
            # The names of the pack and the temporary folder stay as in a plain run.
            result = subprocess.run([binary, "--include-ignored", "--exact", test], cwd=package, text=True, capture_output=True,
                                    timeout=900, env=dict(os.environ, LLVM_PROFILE_FILE=f"{folder}/%p-%m%c.profraw", RUST_BACKTRACE="0"))
            seconds = time.monotonic() - start
            if re.findall(r"^test (\S+) \.\.\. ok$", result.stdout, re.M) != [test] and not re.search(r"^test result: ok\. 1 passed", result.stdout, re.M):
                target.with_name(target.name + ".failed").write_text(result.stdout[-6000:] + result.stderr[-3000:])
                print("FAILED", name, test, flush=True)
                return False
            raw = [p for p in folder.glob("*.profraw") if p.stat().st_size]
            profile = folder / "x.profdata"
            subprocess.run(["llvm-profdata", "merge", "-sparse", "-failure-mode=all", *raw, "-o", profile], check=True, capture_output=True)
            objects = [x for tool in tools.values() for x in ("-object", tool)]
            data = json.loads(subprocess.run(["llvm-cov", "export", binary, *objects, f"-instr-profile={profile}", "-skip-expansions",
                                              "-skip-functions", "-num-threads=1"], check=True, capture_output=True).stdout)
            hit, known = executed(data)
            if not hit:
                raise RuntimeError("no executed lines")
            out = dict(suite=suite, binary=name, test=test, seconds=round(seconds, 2), profiles=len(raw),
                       lines={path: spans(lines) for path, lines in sorted(hit.items())})
            target.with_name(target.name + ".json").write_text(json.dumps(out, separators=(",", ":")))
            target.with_name(target.name + ".failed").unlink(missing_ok=True)
            known_file = args.out / f"known-{suite}-{re.sub(r'[^a-z]', '_', name)}"
            if not known_file.exists():
                known_file.write_text(json.dumps({path: spans(lines) for path, lines in known.items()}))
            return True
        except Exception as error:
            print("GAP", name, test, str(error)[:300], getattr(error, "stderr", b"")[-300:], flush=True)
            return False
        finally:
            shutil.rmtree(folder, ignore_errors=True)

    start = time.monotonic()
    with ThreadPoolExecutor(args.jobs) as pool:
        results = list(pool.map(run, work))
    print(f"{results.count(True)} recorded, {results.count(False)} failed, {time.monotonic()-start:.0f} s")


if __name__ == "__main__":
    main()
