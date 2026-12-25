#!/usr/bin/env python3
"""Entry of the offline Claude Code proof: a stub that only starts the CLI for its version.

    entry.py --claude PATH --out DIR --budget-s N

The caller has already cut the network and proved it; see `linux-matrix` in Columbus'
grok-sandbox. This script checks that once more for itself, and writes `gate.json` with exact
counts. Exit 0 is green, 1 is a failure, 2 means the time ran out.
"""
import argparse
import json
import re
import shutil
import socket
import subprocess
import sys
from pathlib import Path


def version_of(command, budget_s):
    done = subprocess.run(
        [command, "--version"], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=budget_s, check=False
    )
    return done.returncode, (done.stdout + done.stderr).strip()


def outside_error():
    try:
        with socket.create_connection(("1.1.1.1", 443), timeout=4):
            return None
    except OSError as err:
        return str(err)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--claude", required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--budget-s", type=int, required=True)
    args = parser.parse_args()
    lock = Path(__file__).resolve().parents[2] / "components/provider-runtime/lock.json"
    pinned = json.loads(lock.read_text(encoding="utf-8"))["components"]["anthropic-claude-code"]["version"]

    refused = outside_error()
    checks, notes, code = [refused is not None], [f"outside from the entry script: {refused}"], 1
    if refused is not None:
        try:
            status, version = version_of(args.claude, min(60, args.budget_s))
            checks.append(status == 0 and re.match(re.escape(pinned) + r"\b", version) is not None)
            notes.append(f"claude --version: exit {status}, {version[:200]}")
            code = 0 if all(checks) else 1
        except subprocess.TimeoutExpired:
            code = 2
            notes.append("claude --version ran out of time")
    node = shutil.which("node")
    notes.append(f"node of this machine: {version_of(node, 20)[1] if node else 'none on PATH'}")
    report = {
        "ok": code == 0, "complete": code != 2, "step": "version", "tests_passed": sum(checks),
        "tests_failed": len(checks) - sum(checks), "tests_skipped": 0, "notes": notes,
    }
    (args.out / "gate.json").write_text(json.dumps(report), encoding="utf-8")
    print("\n".join(notes))
    return code


if __name__ == "__main__":
    sys.exit(main())
