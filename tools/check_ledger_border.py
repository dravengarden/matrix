"""Check the reviewed inventory of raw ledger callers during migration."""
from pathlib import Path
import subprocess
import sys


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
    # Review admits an exact path in the same change as the caller.
    # Comparing with an older inventory would veto that review.
    actual = callers()
    problems = [f"{p}: new actor_ledger caller, use the ledger facade" for p in sorted(actual - recorded)]
    problems.extend(f"{p}: remove obsolete actor_ledger allowance"
                    for p in sorted(recorded - actual))
    if problems:
        sys.exit("\n".join(problems))


if __name__ == "__main__":
    check()
