#!/usr/bin/env python3
"""rest.py ROOT HOURS: everything in this ledger happened that much earlier (service stopped)."""
import sqlite3
import sys

with sqlite3.connect(f"{sys.argv[1]}/ledger/ledger.sqlite") as db:
    db.execute("UPDATE service_frames SET changed=changed-?", [int(sys.argv[2]) * 3_600_000])
    db.executescript("DELETE FROM service_cache_facts; DELETE FROM service_cache_turns;")
