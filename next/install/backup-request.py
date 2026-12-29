"""Wait for a completed writer attempt, not just delivery of SIGUSR1."""
import os
from pathlib import Path
import subprocess
import sys
import time


def result(path):
    try:
        with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)) as source:
            info = os.fstat(source.fileno())
            return (info.st_ino, info.st_mtime_ns), source.read(128).strip()
    except FileNotFoundError:
        return None, None


def recent(directory, cutoff):
    for path in directory.glob("ledger-without-witness-*.checked2-*.sqlite"):
        try:
            if path.stat().st_mtime >= cutoff:
                return True
        except FileNotFoundError:
            continue  # Pruned after the listing.
    return False


def request(directory, systemctl):
    note = directory / "backup-result"
    before, previous = result(note)
    cutoff = time.time() - 65 * 60
    if previous == "ok" and recent(directory, cutoff):
        return
    subprocess.run([systemctl, "kill", "--kill-whom=main", "--signal=USR1",
                    "matrix-next.service"], check=True)
    deadline = time.monotonic() + 1500
    while time.monotonic() < deadline:
        after, status = result(note)
        if after is not None and after != before:
            if status != "ok":
                sys.exit(f"Local ledger backup failed ({status})")
            return
        time.sleep(1)
    sys.exit("No completed ledger backup reported within 25 minutes")


if __name__ == "__main__":
    request(Path("/var/lib/matrix-next/backups"), sys.argv[1])
