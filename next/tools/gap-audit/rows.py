#!/usr/bin/env python3
"""rows.py LEDGER.sqlite  (the service is stopped)

Owes the seeded sessions the notices that only other agents cause: session 0
hears of a watched message and of a call, session 3 works on its first notice
without an end, so two more are owed until a person stops it. Session 3 must run:
SLOW_RESUME=3. The search needs SLOW_CONFIG='{"transcript_search":true}'. The service sends them itself.
"""
import hashlib
import sqlite3
import sys
import time

db = sqlite3.connect(sys.argv[1])
now = int(time.time() * 1000)
name = "n-t{:07}".format


def first(session):
    row = db.execute("SELECT id FROM service_ops WHERE session=? AND id LIKE 'command:%' ORDER BY rowid LIMIT 1", (session,))
    return row.fetchone()[0].removeprefix("command:")


def watch(n, caller, child, title, at):
    text = (f"[Matrix] Session {name(child)} ({title}) finished the turn for your message {first(name(child))}: EndTurn. "
            f"Its last reply ends:\n\nThe module is ready.\n\nRead it with matrix_read: matrix.sessions.history(\"{name(child)}\",{{limit:6,chars:2000}}).")
    db.execute("INSERT INTO agent_watches(call,caller,child,prompt,created_ms,state,notice_text,notice) VALUES(?,?,?,?,?,'ended',?,'owed')",
               (f"w-{n}", name(caller), name(child), first(name(child)), now + at, text))


def call(n, caller, child, title, at, state="finished", prompt=None):
    key = "c-" + hashlib.sha256(str(n).encode()).hexdigest()
    text = f'Call {key}{title} ended: {state}. Read it with matrix_execute, action calls.result and arguments {{"call":"{key}"}}.'
    db.execute("""INSERT INTO agent_calls(call,caller,operation,input_digest,purpose,account,child,prompt,text_digest,created_ms,state,ended_ms,notice_text,notice)
                  VALUES(?,?,?,?,'review','one',?,?,?,?,?,?,?,'owed')""",
               (key, name(caller), f"o-{n}", "d", name(child), prompt or first(name(child)), f"t-{n}", now + at, state, now + at, text))


db.execute("PRAGMA foreign_keys=ON")
watch(1, 0, 1, "Build the module", 0)
call(1, 0, 2, " (Look at the module)", 1)
call(2, 3, 4, " (keep working)", 2)
call(3, 3, 5, " (Look at the tests)", 3, "failed")
watch(2, 3, 1, "Build the module", 4)
db.commit()
