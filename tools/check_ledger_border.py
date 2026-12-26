"""Keep new Rust files on the ledger facade during the legacy migration."""
from pathlib import Path
import subprocess
import sys


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def callers():
    scan = subprocess.run(
        ["git", "grep", "-zlw", "--untracked", "actor_ledger", "--", "*.rs",
         ":!components/store/src/actor_ledger/**", ":!components/store/src/ledger/**",
         ":!components/ledger/src/actor_ledger/**", ":!components/ledger/src/ledger/**"],
        stdout=subprocess.PIPE, text=True,
    )
    if scan.returncode != 1:  # git grep reports no matches with status 1
        scan.check_returncode()
    return set(scan.stdout.split("\0")) - {""}


def check():
    record = Path("components/store/src/ledger/callers.txt")
    if not record.exists():
        record = Path("components/ledger/src/ledger/callers.txt")
    recorded = set(record.read_text().splitlines())
    allowed = recorded
    actual = callers()
    base = git("merge-base", "origin/main", "HEAD")
    if base == git("rev-parse", "HEAD"):
        base = git("rev-parse", "HEAD^1")
    # A branch cannot admit its own new callers by editing the inventory.
    for name in ("store", "ledger"):
        path = f"components/{name}/src/ledger/callers.txt"
        if git("ls-tree", "--name-only", base, "--", path):
            allowed = recorded & set(git("show", f"{base}:{path}").splitlines())
            break
    problems = [f"{p}: new actor_ledger caller, use the ledger facade" for p in sorted(actual - allowed)]
    problems.extend(f"{p}: remove obsolete actor_ledger allowance"
                    for p in sorted(recorded - actual))
    if problems:
        sys.exit("\n".join(problems))


if __name__ == "__main__":
    check()
