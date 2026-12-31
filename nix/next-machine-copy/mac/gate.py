"""Entry point for a short, isolated macOS Machine check."""
import argparse
import hashlib
import lzma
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


def package(directory):
    # Only these five public files can leave. No enrollment state, logs or cache.
    names = ["next-machine-copy", "matrix-acp-worker", "template.plist",
             "worker-generation", "SHA256SUMS"]
    manifest = {}
    for name in names:
        path = directory / name
        if not path.is_file() or path.is_symlink():
            raise ValueError("invalid package member")
        data = path.read_bytes()
        archive = lzma.compress(data, preset=6)
        if len(archive) > 10 * 1024 * 1024:
            raise ValueError(f"oversize {name}: {len(archive)}")
        manifest[name] = dict(size=len(data), sha256=hashlib.sha256(data).hexdigest(),
                              archive_size=len(archive), archive_sha256=hashlib.sha256(archive).hexdigest())
        (directory / (name + ".xz")).write_bytes(archive)
    if sum(entry["archive_size"] for entry in manifest.values()) > 15 * 1024 * 1024:
        raise ValueError("package exceeds return budget")
    for name in names:
        (directory / (name + ".xz")).replace(args.out / (name + ".xz"))
    (args.out / "package.json").write_text(json.dumps(dict(
        platform="aarch64-apple-darwin", profile="release", signature="ad-hoc",
        generation=(directory / "worker-generation").read_text().strip(), files=manifest)))


with tempfile.TemporaryDirectory() as tmp:
    try:
        result = subprocess.run(
            ["/bin/bash", "nix/next-machine-copy/mac/probe.sh", "mac-matrix"],
            env=dict(os.environ, PACKAGE_DIR=tmp + "/verified", TMPDIR=tmp, CARGO_TARGET_DIR=str(target)),
            timeout=max(1, min(665, args.budget_s - 5)),
        )
        code = result.returncode if result.returncode in (0, 2) else 1
        if code == 0:
            package(Path(tmp) / "verified")
    except subprocess.TimeoutExpired:
        code = 2
report = dict(step="machine-package", ok=code == 0, complete=code != 2,
              tests_passed=int(code == 0), tests_failed=int(code == 1), tests_skipped=0)
(args.out / "gate.json").write_text(json.dumps(report))
raise SystemExit(code)
