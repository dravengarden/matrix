#!/usr/bin/env python3
"""children.py LEDGER.sqlite  (the service is stopped)

Files the later seeded sessions under the first one, as sessions.delegate does.
Their prompts already name their tasks: SLOW_FAMILY=1.
"""
import json
import sqlite3
import sys

db = sqlite3.connect(sys.argv[1])
key, body = [row[1] for row in db.execute("PRAGMA table_info(service_sessions)")][:2]
rows = db.execute(f"SELECT {key},{body} FROM service_sessions").fetchall()
planner = min(name for name, _ in rows)
for name, raw in rows:
    if name == planner:
        continue
    value = json.loads(raw)
    value["delegation"] = {"planner": planner, "provider": value["provider"], "launch": None, "goal": None}
    db.execute(f"UPDATE service_sessions SET {body}=? WHERE {key}=?", (json.dumps(value).encode(), name))
db.commit()
