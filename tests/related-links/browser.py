"""Record the links of browser cases. One process per label, inside the pinned shell.

    PAGES=assembled LINKS_OUT=dir python3 -B browser.py LAYOUTS [--jobs 5] [--waits 6] [CASE...]

Run from the instrumented checkout. PAGES is the folder made by
tests/next-release/browser.py assemble() there. A label that already has a file is
kept, so an interrupted recording continues. This is a recording of links, never
a release test: a failed label is reported as a gap and decides nothing.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, "tests/next-release")
from browser import complete  # noqa: E402
SCRIPT = "tests/session-choice/select.mts"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("layouts", help="comma separated, like chromium-desktop,chromium-phone")
    parser.add_argument("cases", nargs="*")
    parser.add_argument("--jobs", type=int, default=5)
    parser.add_argument("--waits", type=int, default=6)
    args = parser.parse_args()
    pages, out = Path(os.environ["PAGES"]).resolve(), Path(os.environ["LINKS_OUT"]).resolve()
    out.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, FONTCONFIG_FILE=os.environ["MATRIX_VISUAL_FONTS"], ROUNDS="1",
               PAGE=str(pages / "current"), LINKS_OUT=str(out))
    inventory = json.loads(subprocess.check_output(["node", SCRIPT, "--inventory"], env=dict(env, BUNDLE_TEST="1")))
    unknown = set(args.cases) - set(inventory)
    if unknown:
        raise SystemExit(f"unknown cases {sorted(unknown)}")
    labels = [f"{layout} {case}" for case in args.cases or inventory for layout in args.layouts.split(",")]
    labels = [label for label in labels if not (out / (label.replace(" ", "--") + ".json")).exists()]

    def run(label):
        case = label.split()[1]
        settings = dict(env)
        if case.startswith("bundle-") or case == "updateInstalled":
            settings.update(BUNDLE_TEST="1", PAGE_BEFORE=str(pages / "installed"), PAGE=str(pages / "offline"))
            if case == "updateInstalled":
                settings["BUNDLE_TRANSITION"] = "offline"
        start = time.monotonic()
        log = out / (label.replace(" ", "--") + ".log")
        with log.open("w") as stream:
            # The preload path is absolute, because the harness runs from the checkout.
            code = subprocess.run(["node", "--import", HERE / "cases.mjs", SCRIPT, "--exact", label],
                                  env=settings, stdout=stream, stderr=subprocess.STDOUT).returncode
        ok = code == 0 and complete(log.read_text(), [label])
        print("ok" if ok else "FAILED", label, round(time.monotonic() - start, 1), flush=True)
        if ok:
            log.unlink()
        else:
            (out / (label.replace(" ", "--") + ".json")).unlink(missing_ok=True)
        return ok

    waits = sorted((x for x in labels if " gap-" in x), key=lambda x: -int(x.split("-")[-2]))
    # The second TLS server has one fixed port.
    edge = [x for x in labels if " bundle-" in x or x.endswith(" updateInstalled")]
    normal = [x for x in labels if x not in waits and x not in edge]
    with ThreadPoolExecutor(args.waits) as a, ThreadPoolExecutor(args.jobs) as b, ThreadPoolExecutor(1) as c:
        lanes = a.map(run, waits), b.map(run, normal), c.map(run, edge)
        results = [ok for lane in lanes for ok in lane]
    print(f"{results.count(True)} recorded, {results.count(False)} failed")


if __name__ == "__main__":
    main()
