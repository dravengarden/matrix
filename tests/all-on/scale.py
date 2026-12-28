"""Synthetic historical frames for the stopped disposable guest only."""
import json
import os
from pathlib import Path
import sqlite3


def populate(root):
    if not Path("/run/real-program-guest").is_file() or os.getuid() != 1000 or root.resolve() != Path("/run/user/1000/story/codex"):
        raise RuntimeError("offline fixture required")
    db = sqlite3.connect(f"file:{root}/ledger/ledger.sqlite?mode=rw", uri=True)
    db.execute("PRAGMA foreign_keys=ON")
    with db:
        names = [f"n-load-{i}" for i in range(50)]
        assert sorted(names) == sorted(s for s, in db.execute("SELECT session FROM service_sessions")), "sessions"
        assert db.execute("SELECT count(*) FROM transcript_events").fetchone()[0] == 0, "initial frames"
        for session in names:
            epoch = "fixture-worker"
            rows = []
            for position in range(1,401):
                text = f"Benchmark {session} event {position:03d}. " + "Transcript text. " * 5
                event = dict(event="update", update=dict(sessionUpdate="agent_message_chunk",content=dict(type="text",text=text)))
                frame = dict(type="worker_event",session_id=session,worker_epoch=epoch,runtime_seq=position,event=event)
                rows.append((session,epoch,position,json.dumps(dict(type="runtime",frame=frame))))
            db.execute("INSERT INTO transcript_heads VALUES(?,?,400,400,400,?)",(session,epoch,sum(len(r[3]) for r in rows)))
            db.execute("INSERT INTO transcript_streams(session,epoch) VALUES(?,?)",(session,epoch))
            db.executemany("INSERT INTO transcript_events VALUES(?,?,?,?)", rows)
        assert db.execute("SELECT count(*) FROM transcript_events").fetchone()[0] == 20000
    db.close()
