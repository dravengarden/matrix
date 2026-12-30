"""Require actual success lines, including the staged tests filtered by Cargo."""
from collections import Counter
from pathlib import Path
import re
import sys

HERE = Path(__file__).parent


def names(kind):
    listed = (HERE / f"claude-{kind}.txt").read_text().splitlines()
    size = {"guards": 39, "extended": 25}[kind]
    if len(listed) != size or len(set(listed)) != size or "" in listed:
        raise ValueError(f"expected {size} distinct {kind} names")
    return listed


def check(kind, output):
    expected = names(kind)
    actual = []
    for line in output.splitlines():
        if match := re.fullmatch(r"test (\S+) \.\.\. ok", line):
            actual.append(match[1])
        elif match := re.fullmatch(r"\(pass\) (.*?)(?: \[[^]]+\])?", line):
            actual.append(match[1])
        elif match := re.fullmatch(r"ok \d+ - (with background work off, .+)", line):
            if not re.search(r" # (SKIP|TODO)\b", line, re.I):
                actual.append(match[1])
        elif line == "the strict package holds":
            actual.append(line)
    if kind == "extended":
        # The full service suite also runs general tests. Require every one
        # of the common Rust service guards again, including the staged ones.
        expected += [name for name in names("guards") if "::" in name and not name.startswith("acp::")]
        actual = [name for name in actual if name in expected]
    missing = Counter(expected) - Counter(actual)
    extra = Counter(actual) - Counter(expected)
    if missing or extra:
        raise ValueError(f"{kind} missing={dict(missing)} unexpected={dict(extra)}")
    return len(expected)


if __name__ == "__main__":
    kind, log = sys.argv[1:]
    print(f"{check(kind, Path(log).read_text())} named {kind} passed")
