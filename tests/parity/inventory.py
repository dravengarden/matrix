"""Run at the repository root before building the page."""
from pathlib import Path
import re
import subprocess
import sys

OLD_MATRIX = "444e09200ad6c651fee9cdd347ff187a660f1a10"
INDEX = "web/PARITY.md"
INITIAL_LIMIT = 162
# The approved kept-session warning spans these two files only. Both
# still need listed reasons. Neither slot can be reused by another file.
KEPT = {"protocol.ts", "TrashItemDetails.tsx"}


def git(*args):
    return subprocess.check_output(["git", *args], text=True)


def entries(text):
    rows = re.findall(r"^\| `([^`\n]+)` \| (\S[^|\n]*) \|$", text, re.M)
    paths = {name for name, _ in rows}
    if len(rows) != len(paths):
        sys.exit("Duplicate Web exception")
    return paths


def views(paths):
    return sum(path.endswith(".tsx") for path in paths)


def verify(changed, listed, limit):
    problems = []
    if len(changed - KEPT) > 25:
        problems.append("More than 25 Web exceptions")
    for path in sorted(changed - listed):
        problems.append("Missing reason for " + path)
    for path in sorted(listed - changed):
        problems.append("Remove obsolete exception for " + path)
    if views(changed - KEPT) > limit:
        problems.append(f"Changed views grew from {limit} to {views(changed - KEPT)}")
    if problems:
        sys.exit("\n".join(problems))


def check(base):
    tracked = git("diff", "--no-renames", "--name-only", "-z", base, "--", "web/src")
    new = git("ls-files", "--others", "--exclude-standard", "-z", "--", "web/src")
    changed = {p.removeprefix("web/src/") for p in (tracked + new).split("\0") if p}
    # A restoration lowers the ceiling even if a later commit edits the table.
    limit = INITIAL_LIMIT
    for rev in git("log", "--first-parent", "--format=%H", "--diff-filter=AM", "--", INDEX).splitlines():
        limit = min(limit, views(entries(git("show", rev + ":" + INDEX)) - KEPT))
    verify(changed, entries(Path(INDEX).read_text()), limit)
    print(f"{len(changed)} Web exceptions, {views(changed)} changed views (limit {limit} plus the approved Trash warning)")


if __name__ == "__main__":
    check(OLD_MATRIX)
