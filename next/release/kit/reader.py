import fcntl
import json
import os
from pathlib import Path
import shutil
import sqlite3
from contextlib import closing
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

def capture(work):
    # A read transaction pins the WAL snapshot. Pin its matching witness
    # first, then verify that it was not replaced during the first read.
    source = (STATE / "store/ledger/ledger.sqlite").resolve(strict=True)
    witness = STATE / "witness/generation"
    with closing(sqlite3.connect(source.as_uri() + "?mode=ro", uri=True)) as db:
        for _ in range(10):
            with witness.open("rb") as handle:
                db.execute("BEGIN")
                db.execute("SELECT count(*) FROM sqlite_schema").fetchone()
                if os.path.samestat(os.fstat(handle.fileno()), witness.stat()):
                    (work / "generation").write_bytes(handle.read())
                    break
            db.rollback()
        else:
            sys.exit("ledger moving too quickly for a consistent copy")
        with closing(sqlite3.connect(work / "ledger/ledger.sqlite")) as output:
            db.backup(output)


def check(label, configuration, online=False):
    program = (HOME / "releases" / label / "service/bin/service").resolve(strict=True)
    os.umask(0o077)
    with tempfile.TemporaryDirectory(dir=HOME, prefix=".sixteenth-check-") as scratch:
        work = Path(scratch)
        (work / "ledger").mkdir()
        if not online:
            for name in ("ledger.sqlite", "ledger.sqlite-wal", "ledger.sqlite-journal"):
                if (STATE / "store/ledger" / name).exists():
                    shutil.copyfile(STATE / "store/ledger" / name, work / "ledger" / name)
            shutil.copyfile(STATE / "witness/generation", work / "generation")
        (work / "generation.lock").touch(mode=0o600)
        shutil.copyfile(configuration, work / "config")
        for path in [*work.rglob("*"), work]:
            shutil.chown(path, "matrix-next", "matrix-next")
        if online:
            subprocess.run(["runuser", "-u", "matrix-next", "--", sys.executable, "-IB",
                            Path(__file__).resolve(), "--capture", work], check=True, timeout=300)
        run = subprocess.run([
            "systemd-run", "--quiet", "--wait", "--pipe", "--collect", "-p", "User=matrix-next", "-p", "NoNewPrivileges=yes",
            "-p", "PrivateNetwork=yes", "-p", "PrivateTmp=yes", "-p", "PrivateDevices=yes", "-p", "ProtectSystem=strict", "-p", "ProtectHome=yes",
            "-p", "InaccessiblePaths=/etc/matrix-next /var/lib/matrix-next", "-p", f"ReadWritePaths={work}", "-p", "RuntimeMaxSec=300",
            "-p", "MemoryMax=1G", program, "--check-return", work], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=320)
    if run.returncode or run.stdout.strip() != "project-ledger-v2 readable":
        print(f"NO: {label} cannot read this ledger: {run.stderr.strip()[-400:]}")
        return 1
    print(label, "read a consistent live copy" if online else "read a copy of the stopped ledger")
    return 0


if __name__ == "__main__":
    if sys.argv[1] == "--capture":
        capture(Path(sys.argv[2]))
    elif sys.argv[1] == "--before":
        sys.exit(check(*sys.argv[2:], online=True))
    else:
        sys.exit(main(*sys.argv[1:]))
