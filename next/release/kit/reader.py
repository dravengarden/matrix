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
ONLY_DELETIONS = 4   # exit code: everything else is fine


def main(current, config, target, previous):
    held = os.open(STATE / "store/ledger", os.O_DIRECTORY)
    try:
        fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return check(target, previous)
    finally:
        os.close(held)

def capture(work, *, watchdog=False):
    # Releases up to 40 run the ledger in DELETE mode, where even an ordinary
    # read transaction can block COMMIT. Later ones keep a log beside it (WAL).
    # Without BEGIN, sqlite3_backup_step releases its read lock between
    # steps and restarts if a different connection committed meanwhile.
    source = (STATE / "store/ledger/ledger.sqlite").resolve(strict=True)
    witness = STATE / "witness/generation"
    until = time.monotonic() + 10

    destination = (work / "ledger/ledger.sqlite").absolute()
    steps = restarts = 0
    remaining = None

    def limit():
        if time.monotonic() >= until:
            raise SystemExit(f"Live ledger copy too busy (10 s): {steps} steps, "
                             f"{restarts} restarts observed, {remaining} pages left")

    def progress(status, left, total):
        nonlocal steps, restarts, remaining, pages
        if remaining is not None and left > remaining:
            restarts += 1
        steps += 1
        remaining = left
        if status == sqlite3.SQLITE_DONE and not left:
            pages = total
        limit()
        if watchdog and status != sqlite3.SQLITE_DONE:
            signal.setitimer(signal.ITIMER_REAL, 1.5)

    while True:
        pages = None
        before = witness.stat()
        limit()
        with closing(sqlite3.connect(destination)) as output:
            # Only this disposable file. The last step can otherwise sync
            # the whole destination while a live COMMIT waits for our lock.
            output.executescript("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF;")
            with closing(sqlite3.connect(source.as_uri() + "?mode=ro", uri=True, timeout=.1)) as db:
                limit()
                if watchdog:
                    signal.setitimer(signal.ITIMER_REAL, 1.5)
                try:
                    db.backup(output, pages=64, progress=progress, sleep=.025)
                finally:
                    if watchdog:
                        signal.setitimer(signal.ITIMER_REAL, 0)
            if not pages:
                raise SystemExit("Incomplete ledger copy")
        # A successful backup must reopen from disk. Always compare the
        # generation, even when the witness path did not change during copy.
        with closing(sqlite3.connect(destination.as_uri() + "?mode=ro", uri=True)) as copy:
            copy.execute("PRAGMA trusted_schema=OFF")
            if copy.execute("PRAGMA page_count").fetchone() != (pages,):
                raise SystemExit("Incomplete ledger copy on reopen")
            generation = copy.execute("SELECT generation FROM home WHERE singleton=1").fetchone()
        stamp = witness.read_bytes()
        limit()
        if len(stamp) == 32 and generation == (stamp,):
            (work / "generation").write_bytes(stamp)
            limit()
            return
        if os.path.samestat(before, witness.stat()):
            raise SystemExit("Ledger copy does not match generation witness")
        time.sleep(.025)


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


# The running release takes the rest of a deletion in short turns. An older one
# does not know that something is left, so it never starts over it. Once the
# service is stopped, `finish_deletions` in common.sh takes the rest.
DELETION_WAIT, DELETION_PAUSE = 180, 10


def unfinished(ledger):
    """Permanent deletions that are decided and still have rows. LEDGER is a disposable copy."""
    with closing(sqlite3.connect(ledger)) as db:
        db.execute("PRAGMA trusted_schema=OFF")
        if not db.execute("SELECT 1 FROM pragma_table_info('service_deletions') WHERE name='cleaned'").fetchone():
            return 0
        return db.execute("SELECT count(*) FROM service_deletions WHERE cleaned<0").fetchone()[0]


def serving():
    return subprocess.run(["systemctl", "is-active", "--quiet", "matrix-next.service"]).returncode == 0


def check(label, configuration, online=False, answers=True):
    """ANSWERS: the release that runs does, so it can be waited for. Otherwise nothing would ever finish here."""
    until = time.monotonic() + DELETION_WAIT
    while True:
        left = look(label, configuration, online)
        if left is None:
            return 1
        if not left:
            return 0
        if not online:
            print(f"{left} permanent deletion(s) not finished")
            return ONLY_DELETIONS
        if not answers or not serving():
            print(f"{left} permanent deletion(s) not finished, they are finished once the service is stopped")
            return 0
        if time.monotonic() >= until:
            print(f"NO: {left} permanent deletion(s) not finished, and {label} would leave the rest. "
                  "The release that runs finishes them by itself, so repeat this in a few minutes")
            return 1
        print(f"waiting for {left} permanent deletion(s)", flush=True)
        time.sleep(DELETION_PAUSE)


def look(label, configuration, online):
    """None when LABEL cannot read the ledger, otherwise how many deletions are not finished."""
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
            return None
        run = subprocess.run([
            "systemd-run", "--quiet", "--wait", "--pipe", "--collect", "-p", "User=matrix-next", "-p", "NoNewPrivileges=yes",
            "-p", "PrivateNetwork=yes", "-p", "PrivateTmp=yes", "-p", "PrivateDevices=yes", "-p", "ProtectSystem=strict", "-p", "ProtectHome=yes",
            "-p", "InaccessiblePaths=/etc/matrix-next /var/lib/matrix-next", "-p", f"ReadWritePaths={work}", "-p", "RuntimeMaxSec=300",
            "-p", "MemoryMax=1G", program, "--check-return", work], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=320)
        if run.returncode or run.stdout.strip() != "project-ledger-v2 readable":
            print(f"NO: {label} cannot read this ledger: {run.stderr.strip()[-400:]}")
            return None
        left = unfinished(work / "ledger/ledger.sqlite")
    print(label, "read a consistent live copy" if online else "read a copy of the stopped ledger")
    return left


if __name__ == "__main__":
    if sys.argv[1] == "--capture":
        signal.signal(signal.SIGALRM, signal.SIG_DFL)
        capture(Path(sys.argv[2]), watchdog=True)
    elif sys.argv[1] in ("--before", "--before-down"):
        sys.exit(check(*sys.argv[2:], online=True, answers=sys.argv[1] == "--before"))
    else:
        sys.exit(main(*sys.argv[1:]))
