from pathlib import Path
import sqlite3
import sys

only = sys.argv[1] if sys.argv[1] in ("--uploads", "--steer") else ""
sys.path.insert(0, str(Path(__file__).resolve().parent))
if only: from snapshot import latest
from contextlib import nullcontext
source = latest() if only else nullcontext((None, Path(sys.argv[-1])))
with source as (_, where):
    db = sqlite3.connect(f"{(where if only else where / 'ledger.sqlite').resolve().as_uri()}?mode=ro" + ("&immutable=1" if only else ""), uri=True)
    why, seen = [], []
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
        "a side question is still open":
            ("side_questions", "SELECT DISTINCT session FROM side_questions WHERE state IN ('waiting','pending')"),
        # As the service's own older check has it: no attempt yet, or one whose outcome is open or unknown and not reviewed. With the offer off
        # such a message can neither be sent nor sent again. A text over 8192 characters is kept the same way, with content null.
        UPLOADS:
            ("service_prompt_more", f"""SELECT DISTINCT m.session FROM service_prompt_more m LEFT JOIN service_ops o ON o.session=m.session AND o.id=m.id
              LEFT JOIN attempts a ON a.attempt_id=o.attempt LEFT JOIN link_targets t ON t.id=o.attempt WHERE NOT EXISTS({UNDER_WAY})
              AND (a.attempt_id IS NULL OR ((a.outcome IS NULL OR json_extract(CAST(a.outcome AS TEXT),'$.tag')='unknown') AND coalesce(t.reviewed,0)=0))"""),
        "a scheduled draft (never offered by this kit)": ("draft_timers", "SELECT DISTINCT session FROM draft_timers"),
        "sessions were deleted for good (never offered by this kit)": ("service_deletions", "SELECT 'n-'||count(*) FROM service_deletions HAVING count(*)>0"),
    }
    for text, (table, sql) in WAIT.items():
        names = [r[0] for r in one(sql)] if table in tables else []
        if names:
            why.append(f"{text}: {' '.join(sorted(names)[:9])}")
    if only:
        why = [w for w in why if w.startswith(UPLOADS if only == "--uploads" else STEER)]
        print(*(f"NO: {w}" for w in why), sep="\n") if why else print("none is under way")
        sys.exit(bool(why))
    why = [w for w in why if not w.startswith(UPLOADS)]      # stays on in the version before, which knows it
    kinds = [f"{s} ({p})" for s, p in one("SELECT session,json_extract(CAST(registration AS TEXT),'$.provider') FROM service_sessions") if p not in ("codex", "antigravity", None)]
    if kinds:
        why.append("a session of another provider: take its account out first and ask the coordinator: " + " ".join(kinds[:9]))
    for w in why:
        print("NO:", w)
    sys.exit(bool(why))
