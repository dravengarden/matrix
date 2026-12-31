"""Prepare only stand.sh's private copy of the stopped slow-line ledger."""

import json
import sqlite3
from pathlib import Path
import os

root = Path(os.environ["STAND"]) / "root"
s = "n-t0000001"
actor = "session:" + s
with sqlite3.connect(root / "ledger/ledger.sqlite") as db:

    def encoded(data):
        return json.dumps(data, separators=(",", ":")).encode()

    receipt, body = db.execute(
        "SELECT receipt,body FROM log WHERE actor=? ORDER BY receipt DESC LIMIT 1",
        (actor,),
    ).fetchone()
    record = json.loads(body)
    state = json.loads(record["proposal"]["state"])
    assert state["cursor"]["queue"] == []
    # A completed prompt with a taken steer, and an uncertain delivery.
    db.execute(
        """INSERT INTO service_steers
        (session,operation,scope,person,prompt,epoch,worker,turn,effect,text,google,state)
        SELECT session,'advice','fixture',principal,'p-0000001-0001',1,'worker','turn',
               'effect-advice','steered instructions',0,'taken' FROM service_ops
        WHERE session=? AND id='command:p-0000001-0001'""",
        (s,),
    )
    db.execute(
        """UPDATE attempts SET outcome=? WHERE attempt_id=(
        SELECT attempt FROM service_ops WHERE session=? AND id='command:p-0000001-0002')""",
        (encoded(dict(tag="unknown")), s),
    )
    for key, text in [
        ("waiting", "waiting for delivery"),
        ("following", "queued follow-up"),
        ("removed", "withdrawn text"),
        ("unreadable", ""),
    ]:
        prompt = dict(by="person", id=key, text=text)
        message = encoded(
            dict(tag="message", payload=json.dumps(dict(tag="submit", prompt=prompt)))
        )
        db.execute(
            """INSERT INTO deliveries(recipient,input_id,payload,due_at_ms,consumed,answer)
                      VALUES(?,?,?,0,?,?)""",
            (actor, "command:" + key, message, receipt, encoded(dict(tag="accepted"))),
        )
        db.execute(
            "INSERT INTO service_ops VALUES(?,?,?,NULL)",
            (s, "command:" + key, encoded(dict(Person="person"))),
        )
        if key == "removed":
            db.execute(
                "INSERT INTO service_dropped VALUES(?,?,?)",
                (s, "command:" + key, "command:withdraw"),
            )
        else:
            state["cursor"]["queue"].append(key)
            state["prompts"].append(dict(id=key))
    record["proposal"]["state"] = encoded(state).decode()
    db.execute("UPDATE log SET body=? WHERE receipt=?", (encoded(record), receipt))
