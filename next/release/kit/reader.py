import fcntl
import json
import os
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile

HOME, STATE = Path("/opt/matrix-next"), Path("/var/lib/matrix-next")
def main(current, config, target, previous):
    held = os.open(STATE / "store/ledger", os.O_DIRECTORY)
    try:
        fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return check(current, config) or check(target, previous)
    finally:
        os.close(held)

def check(label, configuration):
    program = (HOME / "releases" / label / "service/bin/service").resolve(strict=True)
    os.umask(0o077)
    with tempfile.TemporaryDirectory(dir=HOME, prefix=".sixteenth-check-") as scratch:
        work = Path(scratch)
        (work / "ledger").mkdir()
        for name in ("ledger.sqlite", "ledger.sqlite-wal", "ledger.sqlite-journal"):
            if (STATE / "store/ledger" / name).exists():
                shutil.copyfile(STATE / "store/ledger" / name, work / "ledger" / name)
        shutil.copyfile(STATE / "witness/generation", work / "generation")
        (work / "generation.lock").touch(mode=0o600)
        shutil.copyfile(configuration, work / "config")
        for path in [*work.rglob("*"), work]:
            shutil.chown(path, "matrix-next", "matrix-next")
        run = subprocess.run([
            "systemd-run", "--quiet", "--wait", "--pipe", "--collect", "-p", "User=matrix-next", "-p", "NoNewPrivileges=yes",
            "-p", "PrivateNetwork=yes", "-p", "PrivateTmp=yes", "-p", "PrivateDevices=yes", "-p", "ProtectSystem=strict", "-p", "ProtectHome=yes",
            "-p", "InaccessiblePaths=/etc/matrix-next /var/lib/matrix-next", "-p", f"ReadWritePaths={work}", "-p", "RuntimeMaxSec=300",
            "-p", "MemoryMax=1G", program, "--check-return", work], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=320)
    if run.returncode or run.stdout.strip() != "project-ledger-v2 readable":
        print(f"NO: {label} cannot read this ledger: {run.stderr.strip()[-400:]}")
        return 1
    print(f"{label} read a copy of the stopped ledger")
    return 0


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:]))
