"""Run from repository root in the pinned shell on a clean disposable checkout."""

import argparse
from contextlib import contextmanager
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import traceback

import candidate
import probes
from browser import browser, groups, case_passes
from selection import HERE, git, revision
from policy import build, SCREENS
import scope
from focused import execute, pictures, service_test


def dependency(name, available):
    """Resolve only exact binary, test and flags matches, never suffixes."""
    target = service_test(name)
    if target is None or name in available:
        return name
    matches = [k for k in available if service_test(k) == target]
    return matches[0] if len(matches) == 1 else name


def pristine(head):
    if HERE != (Path.cwd() / "tests/next-release").resolve():
        raise RuntimeError("execute the candidate's own release script")
    if revision("HEAD") != head or git(
        "status", "--porcelain", "--untracked-files=normal"
    ):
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
    if (
        (Path("target").exists() and not owned.is_file())
        or target.exists()
        or target.is_symlink()
    ):
        raise RuntimeError("use a disposable build tree with its own target")
    Path("target").mkdir(exist_ok=True)
    owned.touch()
    target.symlink_to("../target")


def run(plan, head, logs, work, args):
    env = dict(
        os.environ,
        TMPDIR=str(work),
        logs=str(logs),
        work=str(work),
        head=head,
        tier=plan.tier,
        components=" ".join(plan.components),
        SESSION_FIXTURE=str(work / "session"),
        RUST_TEST_THREADS="3",
        CARGO_BUILD_JOBS="4",
        MATRIX_VISUAL_WORKERS="4",
    )
    for key in ("FILTER", "PRESS_SEEDS", "SLOW_ROOT", "GAP_BIN", "PYTHONOPTIMIZE"):
        env.pop(key, None)
    candidate.reject(env)
    for key in (
        "CLAUDECODE",
        "CARGO_TARGET_DIR",
        "CARGO_BUILD_BUILD_DIR",
        "EDGE_CONFIG",
        "SLOW_SERVICE",
        "SLOW_PAGE",
        "SLOW_CONFIG",
        "SLOW_OFFERS",
    ):
        env.pop(key, None)
    results = {}

    screens = {k[8:] for k in plan.checks if k.startswith("picture:")}

    differences = {}

    def step(name, focused=False):
        filename = f"focused-{plan.checks.index(name)}" if focused else name
        start = time.monotonic()
        ok = False
        with (logs / f"{filename}.log").open("w") as stream:
            try:
                if name in ("pictures", "filtered-pictures"):
                    differences.update(
                        pictures(
                            SCREENS if name == "pictures" else screens, env, stream
                        )
                    )
                elif focused:
                    execute(name, env, stream, args)
                elif name == "browser":
                    browser(plan, work, logs, args.wait_jobs, args.shards)
                else:
                    subprocess.run(
                        ["bash", HERE / "steps", name],
                        env=env,
                        check=True,
                        stdout=stream,
                        stderr=subprocess.STDOUT,
                    )
                if name == "packages":
                    for component in plan.components:
                        candidate.package(logs, head, component)
                ok = True
            except Exception:
                traceback.print_exc(file=stream)
        results[name] = dict(
            passed=ok, log=filename + ".log", seconds=round(time.monotonic() - start, 2)
        )
        if name in ("pictures", "filtered-pictures") and ok:
            requested = SCREENS if name == "pictures" else screens
            results[name].update(
                passed=not differences,
                screens_passed=sorted(requested - differences.keys()),
                differences=differences.copy(),
            )
        (logs / f"{filename}.json").write_text(json.dumps(results[name]))
        return results[name]["passed"]

    def compare():
        if screens:
            step("filtered-pictures")
            batch = results.pop("filtered-pictures")
            for screen in screens:
                results["picture:" + screen] = dict(
                    log=batch["log"],
                    seconds=batch["seconds"],
                    passed=screen in batch.get("screens_passed", ()),
                    changed_pixels=differences.get(screen, 0)
                    if "screens_passed" in batch
                    else None,
                )

    prepare()
    # An unbuildable component must fail before any long test lane starts.
    if plan.tier == "related":
        try:
            if plan.components:
                ok = step("packages")
                packaged = results.pop("packages")
                for name in plan.checks:
                    if name.startswith("build:"):
                        results[name] = packaged.copy()
                if not ok:
                    # A prerequisite failure must remain red even if no build
                    # group was selected explicitly for a walk-only change.
                    return results
            if plan.cases:
                step("browser")
                outcome = results.pop("browser")
                requested = {k[6:] for k in plan.checks if k.startswith("stand:")}
                passes = case_passes(plan, logs) if not outcome["passed"] else requested
                if not outcome["passed"] and passes == requested:
                    passes = set()  # Unattributed failure must stay visible.
                for case in requested:
                    results["stand:" + case] = dict(outcome, passed=case in passes)
            compare()
            dependencies = {
                "group:stand-in inventory + typecheck": [
                    "check:inventory",
                    "check:harness-types",
                ],
                "group:stand-in fixture declarations + typecheck": [
                    "check:inventory",
                    "check:harness-types",
                ],
                "group:HTTP reply + queueRows": [
                    "gate:quiet_record_preserves_notices_and_recovery_text",
                    "real:queueRows",
                ],
                "group:transcript/follow + queueRows": [
                    "gate:an_open_conversation_is_sent_as_it_grows",
                    "gate:states_and_notices_have_one_order",
                    "real:queueRows",
                ],
            }
            dependencies.update(probes.dependencies(plan, args.selection))
            for name in plan.checks:
                if name.startswith("group:direct importers of "):
                    path = name.removeprefix("group:direct importers of ")
                    dependencies[name] = [
                        k
                        for k, r in args.selection.items()
                        if k.startswith("bun:") and path in r["files"]
                    ]
                elif name.startswith("group:page build + types for "):
                    dependencies[name] = ["build:page", "check:types"]
                if name in results or name in dependencies:
                    continue
                step(name, True)
            available = {**args.carried, **results}
            # Consumer proof is part of the cross-language invocation.
            for name, needs in sorted(
                dependencies.items(), key=lambda item: item[0].startswith("group:")
            ):
                if name in plan.checks:
                    needs = [dependency(n, available) for n in needs]
                    results[name] = dict(
                        passed=bool(needs)
                        and all(available.get(n, {}).get("passed") for n in needs),
                        checks=needs,
                        seconds=0,
                    )
                    available[name] = results[name]
        finally:
            Path("next/target").unlink()
        pristine(head)
        return results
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
        native = (
            "gate",
            "joined",
            "websocket",
            "claude-guards",
            "claude-extended",
            "stories",
            "replay",
            "stop",
            "exchange",
            "rollback",
            "seeds",
        )
        step("adapter")
        for name in native:
            if name in plan.checks:
                step(name)
        pages.result()
        if "rehearsal" in plan.checks:
            guest.result()
    # Run pictures from the pinned page, isolated from concurrent browser load.
    compare()
    for name in ("pictures", "long-conversation"):
        if name in plan.checks:
            step(name)
    for name in plan.checks:
        if name not in results:
            step(name, True)
    if "browser" in results:
        results["browser"]["cases_passed"] = sorted(
            plan.cases if results["browser"]["passed"] else case_passes(plan, logs)
        )
    if os.readlink("next/target") != "../target":
        raise RuntimeError("unexpected build directory")
    Path("next/target").unlink()
    pristine(head)
    return results


def publish(status, receipt):
    tmp = status.with_suffix(".tmp")
    tmp.write_text(json.dumps(receipt, indent=2) + "\n")
    tmp.replace(status)


@contextmanager
def diagnostics(path):
    # Also capture setup and inherited descriptors of tools invoking children.
    with path.open("w") as stream:
        saved = [os.dup(fd) for fd in (1, 2)]
        try:
            for fd in (1, 2):
                os.dup2(stream.fileno(), fd)
            yield stream
        finally:
            sys.stdout.flush()
            sys.stderr.flush()
            for fd, original in enumerate(saved, 1):
                os.dup2(original, fd)
                os.close(original)


def summary(receipt, logs):
    results = receipt["results"]
    failures = [name for name, row in results.items() if not row["passed"]]
    state = "PASS" if receipt["passed"] else "FAIL"
    lines = [f"{state} {receipt['head'][:10]} {len(results)-len(failures)}/{len(results)} "
             f"in {receipt['seconds']:.2f}s  {logs}"]
    failures.sort(key=lambda key: results[key].get("skipped", False))
    for name in failures[:8]:
        row = results[name]
        detail = "skipped" if row.get("skipped") else row.get("log", "result.json")
        lines.append(" ".join(f"{name}  {detail}".split())[:250])
    if len(failures) > 8:
        lines.append(f"{len(failures)-8} more in result.json")
    return "\n".join(lines) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("base")
    parser.add_argument("head")
    parser.add_argument("--plan", action="store_true")
    parser.add_argument("--full", action="store_true")
    parser.add_argument("--reason", "--full-reason")
    parser.add_argument("--pictures-reason")
    parser.add_argument("--wide-reason")
    parser.add_argument("--sign-off", type=Path)
    parser.add_argument("--nightly", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--repair", type=Path, metavar="PREVIOUS_RESULT_JSON")
    parser.add_argument("--edges", type=Path)
    parser.add_argument("--driver", type=Path, help="offline exact-group runner")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--wait-jobs", type=int, choices=range(1, 33), default=12)
    parser.add_argument("--shards", type=int, choices=(1, 2, 3, 4), default=2)
    args = parser.parse_args(argv)
    try:
        receipt, plan = build(args)
        args.base_revision = receipt["base"]
        args.head_revision = receipt["head"]
        args.inventory = plan.inventory
        args.selection = receipt["groups"]
        args.carried = receipt["carried"]
    except (ValueError, KeyError, OSError, subprocess.CalledProcessError) as exc:
        parser.error(str(exc))
    head = receipt["head"]
    receipt["browser_results"] = sum(
        len(labels) for lane in groups(plan, args.shards) for _, labels in lane
    )
    try:
        scope.width(receipt, args)
        scope.decisions(receipt, args)
    except (ValueError, KeyError, TypeError, AttributeError, OSError) as exc:
        parser.error(str(exc))
    # Reason is the first field, on the first output line, before any setup.
    if args.plan:
        print(json.dumps(receipt, indent=2).replace("{\n  ", "{", 1), flush=True)
        return 0
    pristine(head)
    candidate.reject(os.environ)
    for driver in (
        args.driver,
        os.environ.get("OFFLINE_REHEARSAL") if args.full else None,
    ):
        if driver:
            if not Path(driver).is_absolute():
                parser.error("driver must be an absolute candidate path")
            path = Path(driver).resolve(strict=True).relative_to(Path.cwd())
            git("ls-files", "--error-unmatch", "--", str(path))
    logs = (
        args.out
        or Path(tempfile.gettempdir()) / f"release-{head[:10]}-{time.time_ns()}"
    ).resolve()
    if logs.is_relative_to(Path.cwd()):
        raise ValueError("keep evidence outside the checkout")
    logs.mkdir(parents=True)
    prefix = " ".join((receipt.get("reason") or "").split())
    if prefix:
        print(prefix, end="  ", flush=True)
    publish(logs / "plan.json", receipt)
    status = logs / "result.json"
    publish(status, dict(receipt, passed=False))
    start = time.monotonic()
    with diagnostics(logs / "runner.log") as stream:
        try:
            with tempfile.TemporaryDirectory(dir=Path.cwd().parent, prefix="r-") as root:
                results = run(plan, head, logs, Path(root), args)
            if set(results) - set(plan.checks):
                raise RuntimeError("executed an unplanned group")
        except Exception:
            traceback.print_exc(file=stream)
            receipt.update(seconds=time.monotonic()-start, error="runner.log")
            publish(status, receipt)
            line = f"FAIL {head[:10]}  {logs / 'runner.log'}"
            (logs / "summary.txt").write_text(line + "\n")
            results = None
    if results is None:
        print(line)
        return 1
    for name in plan.checks:
        row = results.setdefault(name, dict(passed=False, skipped=True))
        row["tested_at"] = head
        row["receipt"] = str(status)
    results.update(receipt["carried"])
    receipt["open_gaps"] = [
        key
        for key in receipt["open_gaps"]
        if not results.get(receipt["gap_checks"][key], {}).get("passed")
    ]
    passed = (
        bool(results)
        and not receipt["open_gaps"]
        and all(row["passed"] is True for row in results.values())
    )
    receipt.update(
        candidate_build=head,
        passed=passed,
        seconds=time.monotonic() - start,
        results=results,
    )
    publish(status, receipt)
    message = summary(receipt, logs)
    (logs / "summary.txt").write_text(message)
    print(message, end="")
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main())
