"""Read only: row counts of every table in the newest ledger copy and prompts per session. Numbers and session names only."""
from pathlib import Path
import sqlite3
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
from snapshot import latest
with latest() as (s,p):
    db = sqlite3.connect(f"{p.as_uri()}?mode=ro&immutable=1", uri=True)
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
