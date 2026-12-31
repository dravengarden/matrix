"""Restore the saved configuration only while holding the service's ledger lock."""
from contextlib import closing
import fcntl
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile


class Refused(Exception):
    pass


def reads_runs(target):
    # The install kit links bin to the service package. Read the capability
    # beside the actual target binary, independently of its configured offers.
    if target is None:
        return False
    service = (target / "bin/service").resolve()
    marker = service.parent.parent / "share/matrix-next/automation-reader"
    return (service.is_file() and marker.is_file()
            and marker.read_bytes() == b"automation-owner-v1\n")


def check(db, target=None):
    db.execute("BEGIN")
    tables = {row[0] for row in db.execute("SELECT name FROM sqlite_schema WHERE type='table'")}
    # Purging a run keeps its spent slot. A session owner can also outlive
    # the visible history. Either is enough to rule out the older reader.
    if (any(name in tables and db.execute(f"SELECT 1 FROM {name} LIMIT 1").fetchone()
            for name in ("automation_runs", "automation_spent"))
            or ("service_sessions" in tables and db.execute("""
                SELECT 1 FROM service_sessions
                WHERE json_type(CAST(registration AS TEXT), '$.owner.Automation') IS NOT NULL
                LIMIT 1
            """).fetchone())) and not reads_runs(target):
        raise Refused("An automation run exists. The target has no confirmed automation reader. "
                      "Keep a version that supports automations.")
    # Return the names behind the review's count, with the same two exclusions.
    pending = db.execute("""
        SELECT DISTINCT r.session FROM service_replacements r JOIN service_ops o USING(session,id)
        WHERE NOT EXISTS(SELECT 1 FROM service_dropped d WHERE d.session=r.session AND d.id=r.id)
        AND NOT EXISTS(SELECT 1 FROM attempts a WHERE a.attempt_id=o.attempt)
        ORDER BY r.session
    """)
    problems = [f"pending replacement in {name}" for name, in pending]
    # A start can be outstanding before the Machine supplies a worker ID.
    for name, epoch, worker, exited in db.execute("""
        SELECT p.session,r.epoch,r.worker,r.exited
        FROM service_projects p LEFT JOIN service_runs r USING(session)
        WHERE r.exited IS NOT 1 ORDER BY p.session
    """):
        if worker is None and epoch is not None:
            attempts = db.execute(
                "SELECT outcome FROM attempts WHERE destination=? AND epoch=?", (name, epoch)
            )
            if all(not_written(row[0]) for row in attempts):
                continue
        problems.append(f"project worker exit unconfirmed in {name}")
    if problems:
        raise Refused("\n".join(problems))


def not_written(raw):
    if raw is None:
        return False
    outcome = json.loads(raw)
    return (isinstance(outcome, dict) and outcome.get("tag") == "not_written"
            and isinstance(outcome.get("proof"), str) and bool(outcome["proof"]))


def readable(db, cfg, settings, program, label):
    # Each reader can reconcile its copy. Neither gets the other's changes.
    if program is None or not program.is_file():
        raise Refused(f"Missing {label} service reader.")
    with tempfile.TemporaryDirectory(dir=Path(cfg["ledger"]).parent) as folder:
        root = Path(folder)
        (root / "ledger").mkdir(mode=0o700)
        with closing(sqlite3.connect(root / "ledger/ledger.sqlite")) as snapshot:
            db.backup(snapshot)
        (root / "config").write_bytes(settings)
        for suffix in ("", ".lock"):
            source = Path(cfg["witness"] + suffix)
            if source.is_symlink() or not source.is_file():
                raise Refused("Missing generation witness or lock.")
            (root / ("generation" + suffix)).write_bytes(source.read_bytes())
        result = subprocess.run(
            [program.resolve(strict=True), "--check-return", root],
            stdin=subprocess.DEVNULL, capture_output=True, timeout=300,
        )
        if result.returncode or result.stdout.strip() != b"project-ledger-v2 readable":
            raise Refused(f"The {label} service could not verify the stopped ledger and settings. "
                          "Returning could run a message already taken back. Do not delete records.")


def restore(current, saved, target=None, present=None):
    try:
        original = current.read_bytes()
        replacement = saved.read_bytes()
        cfg, previous = map(json.loads, (original, replacement))
        for key in ("service_id", "ledger", "witness"):
            if not cfg[key] or cfg[key] != previous[key]:
                raise Refused("saved configuration belongs to a different service or ledger")
        ledger = Path(cfg["ledger"])
        lock = os.open(ledger, os.O_DIRECTORY)
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            path = ledger / "ledger.sqlite"
            if path.is_symlink() or not path.is_file():
                raise Refused("expected a regular ledger file")
            with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True, timeout=0)) as db:
                check(db, target)
                readable(db, cfg, original, present, "current")
                readable(db, cfg, replacement, target / "bin/service" if target else None, "target")
                if current.read_bytes() != original:
                    raise Refused("configuration changed during check")
                with tempfile.NamedTemporaryFile(dir=current.parent, delete=False) as temp:
                    try:
                        temp.write(replacement)
                        temp.flush()
                        os.fsync(temp.fileno())
                        os.replace(temp.name, current)
                    finally:
                        Path(temp.name).unlink(missing_ok=True)
        finally:
            os.close(lock)
    except (OSError, subprocess.SubprocessError, sqlite3.Error, ValueError, KeyError, TypeError) as error:
        raise Refused("cannot verify stopped ledger or restore configuration") from error


if __name__ == "__main__":
    if len(sys.argv) != 4:
        sys.exit("usage: rollback SAVED_SERVICE_JSON TARGET_INSTALLATION")
    try:
        restore(Path("/etc/matrix-next/service.json"), Path(sys.argv[2]),
                Path(sys.argv[3]), Path(sys.argv[1]))
    except Refused as error:
        sys.exit(f"Rollback refused. Keep the newer installation.\n{error}")
    print("Saved configuration restored. Keep the service stopped until the previous unit is in place.")
