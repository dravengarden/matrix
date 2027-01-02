#!/usr/bin/env python3
"""Who is working in the new service? Reads only the newest ledger COPY, never the ledger itself.

  quiet.py

Prints session names and counts, no text. Exit 0: quiet. 3: work, an open login, a waiting prompt or a question. 4: a write to a worker is under way, never change the version now. 1: cannot tell.
"""
from contextlib import closing
import json
from pathlib import Path
import sqlite3
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from snapshot import latest
from availability import sleeping


def unsent(db, name, state):
    """Every waiting prompt is known not to be sent, and the service has settled its start as not done. Nothing runs and
    nothing starts by itself. An unclear start always counts as work, also when the Machine knows no worker: it says that
    too while it still launches one."""
    c = state["cursor"]
    if (c["phase"] not in ("cold", "uncertain") or c.get("current") or state["decisions"] or not c["queue"]
            or any(prompt.startswith("notice:") for prompt in c["queue"])):
        return False
    run = db.execute("SELECT epoch FROM service_runs WHERE session=? AND worker IS NULL AND exited=0", (name,)).fetchone()
    if run is None or run[0] != c["epoch"]:
        return False
    for prompt in c["queue"]:
        if db.execute("SELECT attempt FROM service_ops WHERE session=? AND id=?",
                      (name, "command:" + prompt)).fetchone() != (None,):
            return False
    start = db.execute("SELECT outcome FROM attempts JOIN link_targets ON id=attempt_id WHERE destination=? AND epoch=? "
                       "AND action=? ORDER BY number DESC LIMIT 1", (name, run[0], b'"Start"')).fetchone()
    return bool(start and start[0]) and json.loads(start[0])["tag"] == "not_written"


def waits_for_place(db, c):
    """Its start was decided and never taken for sending: the account has no free place, or another rule holds starts back.
    It is sent without a person as soon as it may, so the session is busy."""
    return (c["phase"] in ("starting", "uncertain") and not c.get("current") and bool(c.get("attempt_id"))
            and db.execute("SELECT 1 FROM attempts WHERE attempt_id=?", (c["attempt_id"],)).fetchone() is None)


try:
    with latest() as (stamp, path), closing(
        sqlite3.connect(f"{path.as_uri()}?mode=ro&immutable=1", uri=True)
    ) as db:
        away = sleeping(db, sys.argv[1], json.loads(sys.argv[2])) if len(sys.argv) == 3 else set()
        writing = 0
        busy = False
        print(f"copy of {time.time() - stamp / 1000:.0f} s ago")
        # No table until a provider login route has been installed. Sign-in
        # includes shared accounts, even on a currently sleeping Machine.
        if db.execute("SELECT 1 FROM sqlite_schema WHERE name='native_logins'").fetchone():
            busy = db.execute(
                "SELECT 1 FROM native_logins WHERE state IN ('sending','sent') AND created > ? LIMIT 1",
                (int(time.time() * 1000) - 900_000,),
            ).fetchone() is not None
            if busy:
                print("  provider sign-in in progress")
        # What a decided deletion has left is no session any more. The service goes on with it by itself.
        deleting = set()
        if db.execute("SELECT 1 FROM pragma_table_info('service_deletions') WHERE name='cleaned'").fetchone():
            deleting = {name for name, in db.execute("SELECT session FROM service_deletions WHERE cleaned<0")}
        if deleting:
            busy = True
            print(f"  {len(deleting)} permanent deletion(s) not finished")
        active = dict(db.execute("SELECT session,active FROM service_cursor"))
        unsettled = dict(db.execute("SELECT destination,count(*) FROM attempts WHERE outcome IS NULL GROUP BY 1"))
        ending = {name for name, in db.execute(
            "SELECT r.session FROM service_runs r JOIN service_ends e USING(session,epoch) WHERE r.exited IS NOT 1")}
        known, ended = set(), set()
        for actor, body in db.execute("SELECT actor,body FROM log WHERE (actor,revision) IN "
                                      "(SELECT actor,max(revision) FROM log GROUP BY actor) ORDER BY actor"):
            kind, name = actor.split(":", 1)
            if name in deleting and name not in active and name not in unsettled:
                continue
            turn = json.loads(body)
            proposal = turn["proposal"]
            # ledger/erase.rs keeps empty receipts for references that survive
            # erasure. Require the exact empty shape and join/purge.rs proof.
            if (kind in ("session", "end", "steer", "aside") and name and turn.get("actor") == actor
                    and proposal == dict(state="", log=[], messages=[], timers=[], effects=[])
                    and name not in active and name not in unsettled and name not in ending
                    and db.execute("SELECT 1 FROM service_tree_names WHERE name=?1 "
                                   "AND NOT EXISTS(SELECT 1 FROM service_sessions WHERE session=?1)",
                                   (name,)).fetchone()):
                continue
            state = json.loads(proposal["state"])
            if kind == "end":
                # The End decisions of a session that was trashed or hibernated: always an empty state. Whether an End
                # is unsettled is in service_ends and attempts, told below with the session itself.
                if state:
                    raise ValueError("an End with a state")
                ended.add(name)
                continue
            if kind in ("steer", "aside"):
                # Both use {}. Pending writes are counted by session in attempts.
                if state != {}:
                    raise ValueError("unexpected steer or aside state")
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
            held_start = waits_for_place(db, c)
            if held_start:
                says.append("start not sent, waits for a place")
            waits = [p for p in c["queue"]]
            kept = not says and not c["stopped"] and unsent(db, name, state)
            if name in ending and not kept:
                says.append("End requested")
            if waits and not c["stopped"] and not kept:
                says.append(f"{len(waits)} prompt(s) wait")
            if name in away and says and not unsettled.get(name):
                says.append("portable offline, retain its version")
            else:
                busy |= bool(says)
            if waits and c["stopped"]:
                says.append(f"{len(waits)} prompt(s) kept until a person presses Resume (no reason to wait)")
            if kept:
                says.append(f"{len(waits)} prompt(s) not sent, no worker, kept until a person presses Reload (no reason to wait)")
            elif c["phase"] == "uncertain" and not held_start:
                says.append("an unclear prompt, a person must look (no reason to wait)")
            print(f"  {name}: {', '.join(says) or 'idle'}")
        if (ended | ending | set(unsettled)) - known:
            raise ValueError("an End, a Steer, an aside or a write without its session")
except (OSError, ValueError, KeyError, TypeError, sqlite3.Error) as error:
    print(f"cannot tell: {type(error).__name__}")
    sys.exit(1)
print("WRITE UNDER WAY" if writing else "busy" if busy else "quiet")
sys.exit(4 if writing else 3 if busy else 0)
