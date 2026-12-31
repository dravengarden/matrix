"""Score recorded links on the past faults and commits of tests/related/replay.py.

    python3 -B score.py LINKS OUT_DIRECTORY

Four plans per commit: both sides of the diff or only what the base had, with or
without the edited test files. The witnesses are read only for scoring.
"""
import json
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "related")]
from links import choose, exact_revision, git, load  # noqa: E402
from replay import FAULTS  # noqa: E402

MODES = {"both, tests": (True, True), "both, no tests": (True, False),
         "base, tests": (False, True), "base, no tests": (False, False)}


def met(store, chosen, witness):
    """True, False, or None when the witness itself was never recorded."""
    if "#" in witness:
        file, prefix = witness.split("#")
        names = [c for c in store.cases if c.startswith(f"bun:next/gui/{file}#{prefix}")]
    elif witness.startswith("stand:"):
        names = [c for c in store.cases if c.startswith(witness + "@")]
    else:
        name = witness.split(":")[-1]
        names = [c for c in store.cases if c.split(":")[-1] == name and not c.startswith(("bun:", "stand:"))]
    return bool(set(names) & set(chosen)) if names else None


def count(chosen):
    kinds = dict(browser=set(), rust=set(), unit=set())
    for case in chosen:
        kind = "browser" if case.startswith("stand:") else "unit" if case.startswith("bun:") else "rust"
        kinds[kind].add(case.split("@")[0])
    return {k: len(v) for k, v in kinds.items()}


def main():
    store, out = load(sys.argv[1]), Path(sys.argv[2])
    out.mkdir(exist_ok=True)
    cache = {}

    def plan(rev, mode):
        rev = exact_revision(rev)
        if (rev, mode) not in cache:
            both, tests = MODES[mode]
            cache[rev, mode] = choose(store, exact_revision(rev + "^1"), rev, tests, both)
        return cache[rev, mode]

    seconds = {c: f.get("seconds", 0) for c, f in store.facts.items()}
    faults = []
    for number, (title, revisions, witness) in enumerate(FAULTS, 1):
        for rev in revisions.split():
            row = dict(number=number, fault=title, revision=rev, witness=witness)
            for mode in MODES:
                chosen = plan(rev, mode)
                reasons = [r for c, r in chosen.why.items() if met(store, [c], witness)]
                few = chosen.compact()
                row[mode] = dict(met=met(store, chosen.why, witness), compact=met(store, few, witness),
                                 linked=count(chosen.why), run=count(few), gaps=len(chosen.gaps), why=sorted(set().union(*reasons))[:4])
            faults.append(row)
            print(number, rev, witness, *(f"{m}: {row[m]['met']}/{row[m]['compact']} {'/'.join(map(str, row[m]['linked'].values()))} run {'/'.join(map(str, row[m]['run'].values()))}" for m in MODES), sep=" | ", flush=True)
    for mode in MODES:
        for key in ("met", "compact"):
            by = {}
            for row in faults:
                by.setdefault(row["number"], []).append(row[mode][key])
            print(mode, key, sum(all(v) for v in by.values()), "of", len(by), "faults,", sum(None in v for v in by.values()), "without a recorded witness")
    commits = []
    for line in git("log", "-60", "--format=%H %s", store.revision).splitlines():
        rev, title = line.split(" ", 1)
        row = dict(revision=rev, title=title)
        for mode in MODES:
            chosen = plan(rev, mode)
            few = chosen.compact()
            row[mode] = dict(linked=count(chosen.why), linked_seconds=round(sum(seconds.get(c, 0) for c in chosen.why)),
                             run=count(few), run_seconds=round(sum(seconds.get(c, 0) for c in few)), gaps=len(chosen.gaps))
        commits.append(row)
        print(rev[:10], *(f"{'/'.join(map(str, row[m]['linked'].values()))} run {'/'.join(map(str, row[m]['run'].values()))} {row[m]['run_seconds']}s g{row[m]['gaps']}" for m in MODES), title[:60], sep=" | ", flush=True)
    (out / "replay.json").write_text(json.dumps(dict(recorded=store.revision, faults=faults, commits=commits), indent=1))


if __name__ == "__main__":
    main()
