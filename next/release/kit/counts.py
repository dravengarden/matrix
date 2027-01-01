"""Read only: row counts of every table in the newest ledger copy and prompts per session. Numbers and session names only."""
from pathlib import Path
import json
import sqlite3
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
from faults import broken

# Not a count: this one was broken already, so that a release can tell it from a new one. NAMED is one without a session.
BROKEN, NAMED = "broken", 2


def sessions(db):
    rows = {s: {} for s, in db.execute("SELECT session FROM service_sessions")}
    for table in ("service_begin", "service_end", "service_ops"):
        for session, count in db.execute(f"SELECT session,count(*) FROM {table} GROUP BY session"):
            if session in rows:
                rows[session][table] = count
    for session in broken(db):
        rows.setdefault(session, {BROKEN: NAMED}).setdefault(BROKEN, 1)
    # Same test as join/purge.rs: a reserved name and no registration.
    for name, in db.execute("SELECT name FROM service_tree_names"):
        rows.setdefault(name, None)
    return rows


if __name__ == "__main__":
    from snapshot import latest
    with latest() as (s,p):
        db = sqlite3.connect(f"{p.as_uri()}?mode=ro&immutable=1", uri=True)
        if sys.argv[1:] == ["--sessions"]:
            print(json.dumps(sessions(db)))
            sys.exit(0)
        for n, in db.execute("SELECT name FROM sqlite_master WHERE type='table' ORDER BY 1").fetchall():
            print(n, db.execute(f'SELECT count(*) FROM "{n}"').fetchone()[0])
        for t in ("service_begin", "service_end", "service_ops"):
            for r in db.execute(f"SELECT session,count(*) FROM {t} GROUP BY 1 ORDER BY 1"): print(t, *r)
        print("begun without end", db.execute("SELECT count(*) FROM service_begin WHERE attempt NOT IN (SELECT attempt FROM service_end)").fetchone()[0])
        print("open attempts", db.execute("SELECT count(*) FROM attempts WHERE outcome IS NULL").fetchone()[0])
        import subprocess
        since = subprocess.run(["systemctl", "show", "-p", "ActiveEnterTimestamp", "--value", "matrix-next"], capture_output=True, text=True).stdout.strip()
        lines = lambda *a: len(subprocess.run(["journalctl", "-u", "matrix-next", "--no-pager", "-o", "cat", *a], capture_output=True, text=True).stdout.splitlines())
        print("journal lines since the start", lines("--since", since) if since else "unknown")
        print("journal warnings since the start", lines("--since", since, "-p", "warning") if since else "unknown")
