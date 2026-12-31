from pathlib import Path
import sqlite3
import sys

# Only the separate settings path asks this question. A program return
# must be decided by the predecessor's own --check-return, not table names.
only, = sys.argv[1:]
if only not in ("--uploads", "--steer"):
    sys.exit("use reader.py for a service return")
sys.path.insert(0, str(Path(__file__).resolve().parent))
from snapshot import latest
with latest() as (_, where):
    db = sqlite3.connect(where.resolve().as_uri()+"?mode=ro&immutable=1", uri=True)
    why = []
    one = lambda sql, *a: db.execute(sql, a).fetchall()
    tables = {n for n, in one("SELECT name FROM sqlite_master WHERE type='table'")}
    UNDER_WAY = "SELECT 1 FROM service_dropped d WHERE d.session=m.session AND d.id=m.id"
    UPLOADS = "a message with a picture, a file or over 8192 characters is not sent yet, or its delivery is unclear"
    STEER = ("a steer has not said yet whether it was taken", "a steer still keeps the place of its saved message")
    WAIT = {
        "a steer has not said yet whether it was taken":
            ("service_steers", "SELECT DISTINCT session FROM service_steers WHERE state IN ('waiting','sending')"),
        "a steer still keeps the place of its saved message":
            ("steer_reservations", "SELECT DISTINCT session FROM steer_reservations"),
        # As the service's own older check has it: no attempt yet, or one whose outcome is open or unknown and not reviewed. With the offer off
        # such a message can neither be sent nor sent again. A text over 8192 characters is kept the same way, with content null.
        UPLOADS:
            ("service_prompt_more", f"""SELECT DISTINCT m.session FROM service_prompt_more m LEFT JOIN service_ops o ON o.session=m.session AND o.id=m.id
              LEFT JOIN attempts a ON a.attempt_id=o.attempt LEFT JOIN link_targets t ON t.id=o.attempt WHERE NOT EXISTS({UNDER_WAY})
              AND (a.attempt_id IS NULL OR ((a.outcome IS NULL OR json_extract(CAST(a.outcome AS TEXT),'$.tag')='unknown') AND coalesce(t.reviewed,0)=0))"""),
    }
    for text, (table, sql) in WAIT.items():
        names = [r[0] for r in one(sql)] if table in tables else []
        if names:
            why.append(f"{text}: {' '.join(sorted(names)[:9])}")
    why = [w for w in why if w.startswith(UPLOADS if only == "--uploads" else STEER)]
    print(*(f"NO: {w}" for w in why), sep="\n") if why else print("none is under way")
    sys.exit(bool(why))
