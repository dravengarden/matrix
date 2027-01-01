#!/usr/bin/env python3
"""limit.py LEDGER.sqlite  (the service is stopped)

Every account has used up its week. It is free again in three hours.
"""
import json
import sqlite3
import sys
import time

db = sqlite3.connect(sys.argv[1])
now = int(time.time() * 1000)
reading = {"read_ms": now, "week": {"used": 100, "reset": now + 3 * 3600 * 1000}}
for (scope,) in db.execute("SELECT scope FROM snapshots").fetchall():
    db.execute("INSERT OR REPLACE INTO settings_quota(scope,generation,at,reading) VALUES(?,0,?,?)", (scope, now, json.dumps(reading)))
db.commit()
