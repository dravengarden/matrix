import fcntl
import json
import os
from pathlib import Path
import shutil
import signal
import time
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
        return check(target, previous)
    finally:
        os.close(held)

def capture(work, *, watchdog=False):
    # In DELETE mode even an ordinary read transaction can block COMMIT.
    # Without BEGIN, sqlite3_backup_step releases its read lock between
    # steps and restarts if a different connection committed meanwhile.
    source = (STATE / "store/ledger/ledger.sqlite").resolve(strict=True)
    witness = STATE / "witness/generation"
    until = time.monotonic() + 10

    def progress(*_):
        if time.monotonic() >= until:
            raise SystemExit("Live ledger copy too busy (10 s)")
        if watchdog:
            # Default SIGALRM terminates the dedicated copy process even
            # inside SQLite. A Python exception handler would wait for C.
            signal.setitimer(signal.ITIMER_REAL, 1.5)

    progress()
    with closing(sqlite3.connect(source.as_uri() + "?mode=ro", uri=True, timeout=.1)) as db, \
            closing(sqlite3.connect(work / "ledger/ledger.sqlite")) as output:
        while True:
            with witness.open("rb") as handle:
                db.backup(output, pages=64, progress=progress, sleep=.025)
                if os.path.samestat(os.fstat(handle.fileno()), witness.stat()):
                    stamp = handle.read()
                    break
            # SQLite may have restarted the copy after a commit. Accept
            # only a separately published witness matching the final copy.
            # If a writer has moved ahead again, use the original deadline.
            stamp = witness.read_bytes()
            if len(stamp) == 32 and output.execute(
                "SELECT generation FROM home WHERE singleton=1"
            ).fetchone() == (stamp,):
                break
            progress()
        (work / "generation").write_bytes(stamp)


def live_copy(work):
    try:
        result = subprocess.run(["runuser", "-u", "matrix-next", "--", sys.executable, "-IB",
                                 Path(__file__).resolve(), "--capture", work], timeout=300)
        if not result.returncode:
            return True
    except subprocess.TimeoutExpired:
        pass
    print("未能复制运行中的账本，已停止切换。复制总限时 10 秒，单步限时 1.5 秒。"
          "升级前保留原版本，回退时保留新版本。请先检查服务状态，再在写入较少时重试。", file=sys.stderr)
    return False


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
        if online and not live_copy(work):
            return 1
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
        signal.signal(signal.SIGALRM, signal.SIG_DFL)
        capture(Path(sys.argv[2]), watchdog=True)
    elif sys.argv[1] == "--before":
        sys.exit(check(*sys.argv[2:], online=True))
    else:
        sys.exit(main(*sys.argv[1:]))
