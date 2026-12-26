"""Refresh only the Rust turns from successful Rust tests in a focused or grouped log."""

import json
from pathlib import Path
import sys
import tempfile


def collect(lines):
    records = {}
    for line in lines:
        _, marker, payload = line.partition("CALLS_VECTOR ")
        if not marker:
            continue
        name, fact, answer = json.loads(payload)
        key = "rust-" + fact["tag"] + "-" + name
        if key in records or fact["tag"] != answer["tag"]:
            raise ValueError(f"duplicate or mismatched case {key}")
        records[key] = (fact, answer)
    return records


def update(path, records):
    sample = json.loads(path.read_text())
    turns = [t for t in sample["turns"] if not t["opId"].startswith("rust-")]
    now = max(t["nowMs"] for t in turns)
    for key, (fact, answer) in sorted(records.items()):
        now += 1
        turns.append(
            {
                "nowMs": now,
                "opId": key,
                "input": {"facts": [fact]},
                "expect": {"state": None, "events": [answer]},
            }
        )
    sample["turns"] = turns
    with tempfile.NamedTemporaryFile("w", dir=path.parent, delete=False) as output:
        json.dump(sample, output, indent=2, ensure_ascii=False)
        output.write("\n")
    tmp = Path(output.name)
    tmp.chmod(path.stat().st_mode)
    tmp.replace(path)


if __name__ == "__main__":
    with Path(sys.argv[1]).open() as stream:
        lines = stream.readlines()
    records = collect(lines)
    required = {
        "rank": 2,
        "preferences": 3,
        "routing": 2,
        "tasks": 5,
        "display": 3,
        "review_line": 6,
        "rounds": 3,
        "outcome": 6,
    }
    # Grouped runs also contain unrelated tests. Require a passing result
    # for each recorder, even if a failing test printed all its vectors.
    if not any(line.startswith("focus: passed, 8 tests ") for line in lines):
        results = [
            (line.split()[0], line.rsplit("::calls_vector_", 1)[1].strip())
            for line in lines
            if "::calls_vector_" in line and "] (" in line and ") matrix-" in line
        ]
        if sorted(results) != sorted(("PASS", tag) for tag in required):
            sys.exit("Expected eight successful Calls vector tests.")
    if len(records) != sum(required.values()) or any(
        sum(fact["tag"] == tag for fact, _ in records.values()) != count
        for tag, count in required.items()
    ):
        sys.exit("Incomplete Rust recording. Leave the previous replay in place.")
    update(Path(__file__).with_name("replay.json"), records)
