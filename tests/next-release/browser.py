"""Assemble once, then give each real-duration cut its own select.mts process."""
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import itertools
import json
import os
import re
import shutil
import subprocess
from threading import Lock
import time

from selection import CASES, layouts_for
import candidate

SCRIPT = "tests/session-choice/select.mts"
ORIGIN = "https://localhost:34871"


def historical(key):
    page = Path(os.environ[key]).resolve(strict=True)
    digest = subprocess.check_output(
        ["nix", "hash", "path", page, "--type", "sha256", "--base32"], text=True).strip()
    if digest != os.environ[key + "_HASH"]:
        raise ValueError(key + " differs from the release record")
    return page


def assemble(root, full):
    def run(*args, **kwargs):
        subprocess.run(args, check=True, **kwargs)

    run("node_modules/.bin/vite", "build", "--logLevel", "error", cwd="web")
    adapter, guard = root / "adapter", root / "guard"
    run("bash", "next/install/adapter.sh", "next/gui", adapter)
    guard.write_bytes(b"".join(Path(f"next/gui/{kind}-worker.js").read_bytes()
                               for kind in ("push", "off")))
    generation = str(int(time.time()) + 1)

    def build(name, web, *earlier):
        flags = ["--bundle", ORIGIN] if name == "offline" else []
        run("python3", "-B", "next/install/assemble.py", *flags, web, adapter,
            root / name, generation, guard, *earlier)

    if not full:
        build("current", "web/dist")
        run("python3", "-B", "next/install/check-pages.py", root / "current")
        return

    # Three distinct historical inputs. Retain the original hashes on disk.
    previous, installed, legacy = map(historical, ("PAGE_BEFORE", "PAGE_INSTALLED", "PAGE_MIGRATION"))
    copy = root / "installed"
    shutil.copytree(installed, copy)
    copy.chmod(0o755)
    for name in ("sw.js", "index.html"):
        file = copy / name
        data = file.read_text()
        old = os.environ["BUNDLE_ORIGIN"]
        if not old.startswith("https://") or old not in data:
            raise ValueError(f"wrong installed bundle origin in {name}")
        file.chmod(0o644)
        file.write_text(data.replace(old, ORIGIN))
    run("diff", "-qr", installed / "assets", copy / "assets")
    run("bash", "next/install/bundle/new-assets.sh", "web/dist", root)
    build("current", root / "web", previous, legacy)
    for transition in ("offline", "off"):
        build(transition, root / "web", copy, legacy)


def groups(plan, shards):
    # Round robin layouts at each duration. Start the longest waits first.
    gaps = sorted((c for c in plan.cases if c.startswith("gap-")),
                  key=lambda c: (-int(c.split("-")[-2]), c))
    cuts = [(case, [f"{layout} {case}"]) for case in gaps for layout in layouts_for(case, plan.layouts)]
    ordinary = sorted(c for c in plan.cases if c not in gaps and
                      not c.startswith("bundle-") and c != "updateInstalled")
    pages = [(f"page-{i}", [f"{layout} {c}" for c in ordinary[i::shards]
                            if layout in layouts_for(c, plan.layouts)])
             for i in range(min(shards, len(ordinary))) for layout in plan.layouts]
    pages = [group for group in pages if group[1]]
    # The second TLS server uses one fixed port, so only this lane is serial.
    edge = []
    bundle = sorted(c for c in plan.cases if c.startswith("bundle-"))
    if bundle:
        edge.append(("bundle", [f"{layout} {c}" for layout in plan.layouts for c in bundle if layout in layouts_for(c, plan.layouts)]))
    if "updateInstalled" in plan.cases:
        edge.extend((mode, [f"{layout} updateInstalled" for layout in layouts_for("updateInstalled", plan.layouts)])
                    for mode in ("offline", "off"))
    exact = {k[6:] for k in plan.checks if k.startswith("stand:")}
    if exact:
        for label in exact:
            case, sep, layout = label.partition("@")
            if sep and layout not in layouts_for(case, plan.layouts):
                raise ValueError("unmapped browser layout " + label)

        def selected(label):
            layout, case = label.split()
            targets = getattr(plan, "assignments", None) or {}
            return ((case in exact or case + "@" + layout in exact)
                    and layout in targets.get(case, plan.layouts))

        def keep(groups):
            return [(mode, subset) for mode, labels in groups
                    if (subset := [label for label in labels if selected(label)])]
        return keep(cuts), keep(pages), keep(edge)
    return cuts, pages, edge


def complete(output, labels):
    observed = re.findall(r"^ok (\S+ \S+) 1$", output, re.M)
    return bool(labels) and Counter(observed) == Counter(labels) and not re.search(
        r"^(FAILED |Asset privacy failure\b)", output, re.M)


def partial_passes(output, labels, returncode):
    """Only salvage a complete, explicitly attributed case failure."""
    if returncode != 1 or re.search(r"^Asset privacy failure", output, re.M):
        return []
    passed = re.findall(r"^ok (\S+ \S+) 1$", output, re.M)
    failed = re.findall(r"^FAILED (\S+ \S+) 1(?: |$)", output, re.M)
    if not failed or len(set(labels)) != len(labels):
        return []
    if Counter(passed + failed) != Counter(labels):
        return []
    return passed


def browser(plan, root, logs, jobs, shards):
    env = dict(os.environ, FONTCONFIG_FILE=os.environ["MATRIX_VISUAL_FONTS"],
               ROUNDS="1", PAGE=str(root / "current"))
    for key in ("PAGE_BEFORE", "PAGE_MIGRATION", "BUNDLE_TEST", "BUNDLE_TRANSITION", "PICTURES", "PYTHONOPTIMIZE"):
        env.pop(key, None)
    updates = {c for c in plan.cases if c.startswith("update") and c != "updateInstalled"}
    if updates:
        env["PAGE_BEFORE"] = str(historical("PAGE_BEFORE"))
    if updates & {"updateFull", "updateNearlyFull", "updateTabs", "updateSent"}:
        env["PAGE_MIGRATION"] = str(historical("PAGE_MIGRATION"))
    inventory = json.loads(subprocess.check_output(
        ["node", SCRIPT, "--inventory"], env=dict(env, BUNDLE_TEST="1")))
    expected = getattr(plan, "inventory", CASES)
    if Counter(inventory) != Counter(expected):
        raise RuntimeError(f"case inventory drift: {set(inventory) ^ expected}")
    full = "updateInstalled" in plan.cases or any(c.startswith("bundle-") for c in plan.cases)
    package = logs / "packages" / "page"
    if not full and package.is_dir():
        package = candidate.package(logs, candidate.revision("HEAD"), "page")
        # Run the narrow page check on the exact Nix output built above.
        (root / "current").symlink_to(package.resolve(strict=True))
    else:
        assemble(root, full)
    run_groups(plan, root, logs, jobs, shards, env)


def run_groups(plan, root, logs, jobs, shards, env):

    # Stagger browser creation so long waits overlap without a burst of TLS
    # key generation, profile startup and composer presses on the same tick.
    admission = Lock()
    last_launch = 0.0

    def run(group):
        nonlocal last_launch
        with admission:
            time.sleep(max(0, last_launch + 1 - time.monotonic()))
            last_launch = time.monotonic()
        mode, labels = group
        directory = logs / (labels[0].split()[0] + "-" + mode)
        directory.mkdir()
        settings = dict(env, RESULTS=str(directory))
        if mode in ("bundle", "offline", "off"):
            settings.update(BUNDLE_TEST="1", PAGE_BEFORE=str(root / "installed"),
                            PAGE=str(root / ("off" if mode == "off" else "offline")))
            if mode != "bundle":
                settings["BUNDLE_TRANSITION"] = mode
        log = directory / "run.log"
        start = time.monotonic()
        with log.open("w") as stream:
            result = subprocess.run(["node", SCRIPT, "--exact", *labels], env=settings,
                                    stdout=stream, stderr=subprocess.STDOUT)
        output = log.read_text()
        ok = result.returncode == 0 and complete(output, labels)
        (directory / "result.json").write_text(json.dumps(dict(
            labels=labels, seconds=time.monotonic() - start, passed=ok,
            returncode=result.returncode)))
        return ok

    cuts, pages, edge = groups(plan, shards)
    with (ThreadPoolExecutor(jobs) as waits, ThreadPoolExecutor(len(plan.layouts)*shards) as normal,
          ThreadPoolExecutor(1) as serial):
        outcomes = list(itertools.chain(waits.map(run, cuts), normal.map(run, pages),
                                        serial.map(run, edge)))
    if not all(outcomes):
        raise RuntimeError(f"{outcomes.count(False)} browser groups failed or incomplete")


def case_passes(plan, logs):
    """A failed shard cannot erase evidence from the other completed shards."""
    counts = Counter()
    for file in logs.glob("*/result.json"):
        if not file.parent.name.startswith(plan.layouts):
            continue
        row = json.loads(file.read_text())
        if row["passed"] is True:
            counts.update(row["labels"])
        elif row.get("returncode") == 1:
            counts.update(partial_passes((file.parent / "run.log").read_text(),
                                         row["labels"], row["returncode"]))
    exact = {k[6:] for k in plan.checks if k.startswith("stand:")}
    if exact:
        return {label for label in exact
                if all(counts[f"{layout} {label.split('@')[0]}"] ==
                       (2 if label.split('@')[0] == "updateInstalled" else 1)
                       for layout in ([label.split('@')[1]] if '@' in label else (getattr(plan, "assignments", None) or {}).get(label, layouts_for(label, plan.layouts))))}
    return {case for case in plan.cases
            if all(counts[f"{layout} {case}"] == (2 if case == "updateInstalled" else 1)
                   for layout in layouts_for(case, plan.layouts))}
