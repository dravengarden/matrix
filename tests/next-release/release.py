"""Run from repository root in the pinned shell on a clean disposable checkout."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import traceback

from browser import browser, groups
from selection import HERE, git, plan_for, revision


def pristine(head):
    if revision("HEAD") != head or git("status", "--porcelain", "--untracked-files=normal"):
        raise RuntimeError("run in a clean checkout of the selected head")


def prepare():
    subprocess.run(["just", "install"], check=True)
    subprocess.run(["just", "setup"], cwd="next", check=True)
    modules = Path("tests/session-choice/node_modules")
    modules.mkdir(exist_ok=True)
    pw = Path(os.environ["MATRIX_VISUAL_PLAYWRIGHT"]) / "playwright"
    link = modules / "playwright"
    if not link.is_symlink():
        link.symlink_to(pw)
    if link.resolve(strict=True) != pw.resolve(strict=True):
        raise RuntimeError("unexpected Playwright installation")
    target = Path("next/target")
    owned = Path("target/.release-build")
    if (Path("target").exists() and not owned.is_file()) or target.exists() or target.is_symlink():
        raise RuntimeError("use a disposable build tree with its own target")
    Path("target").mkdir(exist_ok=True)
    owned.touch()
    target.symlink_to("../target")


def run(plan, head, logs, work, args):
    env = dict(os.environ, TMPDIR=str(work), logs=str(logs), work=str(work), head=head, tier=plan.tier, components=" ".join(plan.components),
               SESSION_FIXTURE=str(work / "session"), RUST_TEST_THREADS="3",
               CARGO_BUILD_JOBS="4", MATRIX_VISUAL_WORKERS="4")
    for key in ("FILTER", "PRESS_SEEDS", "SLOW_ROOT", "GAP_BIN", "PYTHONOPTIMIZE"):
        env.pop(key, None)
    results = {}

    def step(name):
        start = time.monotonic()
        ok = False
        with (logs / f"{name}.log").open("w") as stream:
            try:
                if name == "browser":
                    browser(plan, work, logs, args.wait_jobs, args.shards)
                else:
                    subprocess.run(["next/tools/with-llvm", "bash", HERE / "steps", name], env=env, check=True,
                                   stdout=stream, stderr=subprocess.STDOUT)
                ok = True
            except Exception:
                traceback.print_exc(file=stream)
        results[name] = dict(passed=ok, seconds=round(time.monotonic() - start, 2))
        (logs / f"{name}.json").write_text(json.dumps(results[name]))
        print(name, results[name], flush=True)
        return ok

    prepare()
    # An unbuildable component must fail before any long test lane starts.
    if not step("packages"):
        Path("next/target").unlink()
        return results
    # Check generated sources before any concurrent readers.
    for name in ("types", "bindings", "parity", "web"):
        if name in plan.checks:
            step(name)

    with ThreadPoolExecutor(2) as pool:
        pages = pool.submit(step, "browser")
        if "rehearsal" in plan.checks:
            # Independent Nix artifacts and an isolated guest. No shared web/dist.
            guest = pool.submit(step, "rehearsal")
        native = ("gate", "claude-guards", "claude-extended", "stories", "replay", "stop", "joined",
                  "websocket", "exchange", "rollback", "seeds")
        step("adapter")
        for name in native:
            if name in plan.checks:
                step(name)
        pages.result()
        if "rehearsal" in plan.checks:
            guest.result()
    # Isolate timing-sensitive probes from browser contention. Pictures rebuild
    # web/dist and must never race assembly. Packages consume committed Git only.
    for name in ("pictures", "long-conversation"):
        if name in plan.checks:
            step(name)
    if os.readlink("next/target") != "../target":
        raise RuntimeError("unexpected build directory")
    Path("next/target").unlink()
    pristine(head)
    return results


def require_green(directory, head):
    state, key, commit = (directory / "latest").read_text().split()
    if state != "green" or not re.fullmatch(r"[0-9]{8}T[0-9]{6}Z", key):
        raise RuntimeError("nightly round incomplete or red")
    receipt = json.loads((directory / key / "result.json").read_text())
    if (receipt["head"] != commit or receipt["passed"] is not True or receipt["tier"] != "e"
            or not re.fullmatch(r"[0-9a-f]{40}", commit)):
        raise RuntimeError("invalid nightly receipt")
    git("merge-base", "--is-ancestor", commit, head)
    return key


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base")
    parser.add_argument("head")
    parser.add_argument("--plan", action="store_true")
    parser.add_argument("--full", action="store_true")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--require-green", type=Path)
    parser.add_argument("--wait-jobs", type=int, choices=range(1, 33), default=12)
    parser.add_argument("--shards", type=int, choices=(1, 2, 3, 4), default=2)
    args = parser.parse_args()
    base, head = revision(args.base), revision(args.head)
    paths, plan = plan_for(base, head, args.full)
    jobs = groups(plan, args.shards)
    receipt = dict(base=base, head=head, paths=paths, tier=plan.tier, checks=plan.checks,
                   cases=sorted(plan.cases), layouts=plan.layouts, components=plan.components,
                   browser_results=sum(len(labels) for lane in jobs for _, labels in lane),
                   wait_jobs=args.wait_jobs, shards=args.shards)
    print(json.dumps(receipt, indent=2), flush=True)
    if args.plan:
        return 0
    pristine(head)
    logs = (args.out or Path(tempfile.gettempdir()) / f"release-{head[:10]}-{time.time_ns()}").resolve()
    if logs.is_relative_to(Path.cwd()):
        raise ValueError("keep evidence outside the checkout")
    logs.mkdir(parents=True)
    print(f"Evidence in {logs}", flush=True)
    status = logs / "result.json"
    status.write_text(json.dumps(dict(receipt, passed=False)))
    start = time.monotonic()
    # Nix nests its own temporary directory below the caller's. That can
    # overflow sockaddr_un before a staged service prints its listener.
    with tempfile.TemporaryDirectory(dir=Path.cwd().parent, prefix="r-") as root:
        results = run(plan, head, logs, Path(root), args)
    passed = set(results) == set(plan.checks) and all(r["passed"] for r in results.values())
    receipt.update(passed=passed, seconds=time.monotonic()-start, results=results)
    if args.require_green:
        receipt["nightly"] = require_green(args.require_green, head)
    tmp = logs / ".result"
    tmp.write_text(json.dumps(receipt, indent=2))
    tmp.replace(status)
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main())
