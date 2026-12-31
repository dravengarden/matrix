#!/usr/bin/env python3
"""Who is working in the new service? Reads only the newest ledger COPY, never the ledger itself.

  quiet.py

Prints session names and counts, no text. Exit 0: quiet. 3: something runs, waits to be sent or is
asked. 4: a write to a worker is under way, never change the version now. 1: cannot tell.
"""
import json
from pathlib import Path
import sqlite3
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from snapshot import latest
from availability import sleeping
try:
    with latest() as (stamp,path):
        db = sqlite3.connect(f"{path.as_uri()}?mode=ro&immutable=1", uri=True)
        away = sleeping(db, sys.argv[1], json.loads(sys.argv[2])) if len(sys.argv) == 3 else set()
        writing = 0
        busy = False
        print(f"copy of {time.time() - stamp / 1000:.0f} s ago")
        active = dict(db.execute("SELECT session,active FROM service_cursor"))
        unsettled = dict(db.execute("SELECT destination,count(*) FROM attempts WHERE outcome IS NULL GROUP BY 1"))
        ending = {name for name, in db.execute(
            "SELECT r.session FROM service_runs r JOIN service_ends e USING(session,epoch) WHERE r.exited IS NOT 1")}
        known, ended = set(), set()
        for actor, body in db.execute("SELECT actor,body FROM log WHERE (actor,revision) IN "
                                      "(SELECT actor,max(revision) FROM log GROUP BY actor) ORDER BY actor"):
            kind, name = actor.split(":", 1)
            state = json.loads(json.loads(body)["proposal"]["state"])
            if kind == "end":
                # The End decisions of a session that was trashed or hibernated: always an empty state. Whether an End
                # is unsettled is in service_ends and attempts, told below with the session itself.
                if state:
                    raise ValueError("an End with a state")
                ended.add(name)
                continue
            if kind == "steer":
                # The Steers of a session: always an empty state. One that is under way is an unsettled attempt of the session
                # inside a running turn, both told with the session itself.
                if state:
                    raise ValueError("a Steer with a state")
                ended.add(name)
                continue
            if kind != "session":
                raise ValueError("another kind of row")
            known.add(name)
            c, says = state["cursor"], []
            if unsettled.get(name):
                says.append("WRITE UNDER WAY")
                writing += 1
            questions = sum("option" not in d and "answer_id" not in d for d in state["decisions"])
            if c.get("current") or active.get(name) or c["phase"] in ("starting", "writing", "running"):
                says.append("turn or start in progress")
            if questions:
                says.append(f"{questions} open question(s)")
            if name in ending:
                says.append("End requested")
            waits = [p for p in c["queue"]]
            if waits and not c["stopped"]:
                says.append(f"{len(waits)} prompt(s) wait")
            if name in away and says and not unsettled.get(name):
                says.append("portable offline, retain its version")
            else:
                busy |= bool(says)
            if waits and c["stopped"]:
                says.append(f"{len(waits)} prompt(s) kept until a person presses Resume (no reason to wait)")
            if c["phase"] == "uncertain":
                says.append("an unclear prompt, a person must look (no reason to wait)")
            print(f"  {name}: {', '.join(says) or 'idle'}")
        if (ended | ending | set(unsettled)) - known:
            raise ValueError("an End, a Steer or a write without its session")
except (OSError, ValueError, KeyError, TypeError, sqlite3.Error) as error:
    print(f"cannot tell: {type(error).__name__}")
    sys.exit(1)
print("WRITE UNDER WAY" if writing else "busy" if busy else "quiet")
sys.exit(4 if writing else 3 if busy else 0)
