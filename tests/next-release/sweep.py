#!/usr/bin/env python3
"""sweep.py PAGE BEFORE LOGS [--jobs N] [--all] [LABEL...]: every browser case on one built page.

BEFORE is the page of the release before. Each case has its own browser and its own simulated time, so many run side by side. A case that is red
runs again alone, three times: green each time it is unsteady, otherwise it stays red. A LABEL is a pattern for names like "chromium-phone link"."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from browser import SCRIPT, drift
from selection import LAYOUTS

# These compare two or three earlier releases and run in the full gate (browser.py).
OTHER_PAGES = {"updateInstalled", "updateFull", "updateNearlyFull", "updateTabs", "updateSent"}
# The asset server has a fixed port. A loopback of its own for each keeps them apart.
# With nothing but a loopback a browser says that it is offline, so there is a way out. Every address is this host
# itself, so a second host that an earlier page names refuses at once.
ALONE = ["unshare", "-rn", "sh", "-c", "ip link set lo up && ip link add out type dummy && ip addr add 192.0.2.2/24 dev out && "
         'ip link set out up && ip route add default via 192.0.2.1 && '
         'ip route add local 0.0.0.0/1 dev lo && ip route add local 128.0.0.0/1 dev lo && exec "$@"', "sh"]
PER_START = 6
AGAIN = 3
# Every case once in each engine, in the form that people use. --all adds the other two.
USED = ["chromium-desktop", "webkit-phone"]


def labels(env, layouts):
    found = json.loads(subprocess.check_output(["node", SCRIPT, "--inventory"], env=env, cwd=HERE.parents[1]))
    if text := drift(found):
        raise SystemExit("case inventory drift, " + text)
    names = [n for n in found if n not in OTHER_PAGES]
    return [f"{layout} {name}" for name in names for layout in layouts]


def sweep(page, before, logs, jobs=6, parts=(), layouts=USED):
    """How many cases ran, those that are red and those that are unsteady, with their words."""
    logs.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, PAGE=str(page), PAGE_BEFORE=str(before), BUNDLE_TEST="1", ROUNDS="1", RESULTS=str(logs),
               FONTCONFIG_FILE=os.environ["MATRIX_VISUAL_FONTS"])
    env.pop("BUNDLE_TRANSITION", None)
    todo = [n for n in labels(env, layouts) if not parts or any(re.search(p, n) for p in parts)]
    # A start of its own for each group, and no two layouts of a case at the same time.
    groups = [todo[i::-(-len(todo) // PER_START)] for i in range(-(-len(todo) // PER_START))]

    def run(numbered):
        number, group = numbered
        out = subprocess.run([*ALONE, "node", SCRIPT, "--exact", *group], env=env, cwd=HERE.parents[1], text=True,
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT).stdout
        (logs / f"{number}.log").write_text(out)
        green = set(re.findall(r"^ok (\S+ \S+) 1(?: \d+ ms)?$", out, re.M))
        words = dict(re.findall(r"^FAILED (\S+ \S+) 1 (.*)$", out, re.M))
        return [(name, words.get(name, "did not run, see " + str(logs / f"{number}.log"))) for name in group if name not in green]

    with ThreadPoolExecutor(jobs) as pool:
        first = [row for rows in pool.map(run, enumerate(groups)) for row in rows]
    red, unsteady = [], []
    for name, words in first:
        steady = all(not run((f"{name.replace(' ', '-')}-again-{n}", [name])) for n in range(1, AGAIN + 1))
        (unsteady if steady else red).append((name, words))
    return len(todo), red, unsteady


if __name__ == "__main__":
    ask = argparse.ArgumentParser(description=__doc__)
    ask.add_argument("page", type=Path)
    ask.add_argument("before", type=Path)
    ask.add_argument("logs", type=Path)
    ask.add_argument("--jobs", type=int, default=6, help="each needs up to 1 GB of memory")
    ask.add_argument("--all", action="store_true")
    ask.add_argument("parts", nargs="*")
    args = ask.parse_args()
    start = time.time()
    count, red, unsteady = sweep(args.page.resolve(), args.before.resolve(), args.logs.resolve(), args.jobs, args.parts, LAYOUTS if args.all else USED)
    for name, words in red:
        print("FAILED", name, words[:200])
    for name, words in unsteady:
        print("UNSTEADY", name, words[:200])
    print(f"{count - len(red) - len(unsteady)} of {count} green, {len(unsteady)} unsteady in {time.time() - start:.0f} s")
    sys.exit(bool(red))
