"""Entry point for a short, isolated macOS Machine check."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

parser = argparse.ArgumentParser()
parser.add_argument("--suite", choices=["machine"], required=True)
parser.add_argument("--out", type=Path, required=True)
parser.add_argument("--cache", type=Path, required=True)
parser.add_argument("--budget-s", type=int, required=True)
args = parser.parse_args()
os.umask(0o077)
target = args.cache.resolve() / "machine-arm64"
target.mkdir(exist_ok=True)
# The project runner owns and reaps this run's process group. Never manage other jobs.
with tempfile.TemporaryDirectory() as tmp:
    try:
        result = subprocess.run(
            ["/bin/bash", "nix/next-machine-copy/mac/probe.sh", "mac-matrix"],
            env=dict(os.environ, TMPDIR=tmp, CARGO_TARGET_DIR=str(target)),
            timeout=max(1, min(120, args.budget_s - 5)),
        )
        code = result.returncode if result.returncode in (0, 2) else 1
    except subprocess.TimeoutExpired:
        code = 2
report = dict(step="machine-registration", ok=code == 0, complete=code != 2,
              tests_passed=int(code == 0), tests_failed=int(code == 1), tests_skipped=0)
(args.out / "gate.json").write_text(json.dumps(report))
raise SystemExit(code)
