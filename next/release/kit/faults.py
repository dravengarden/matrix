"""What a release reads to see whether the dispatcher leaves something out: `dispatch_faults` of /healthz, and the log.

/healthz decides: what is still broken at the end of a short time and was not broken before the change is a reason to go
back. What was broken before is told. A line of the log alone is none, because the fault may be over. It only makes
`settled` look for the whole time. What nobody could read is unknown, and never good.

  faults.py BEFORE AFTER < log    two answers of /healthz and the log since the change
                                  0: good, 1: a new fault, 3: unknown or only in the log, so look again
"""
import hashlib
import json
import re
import sys

# service-core/src/join/apart.rs, timers.rs and host/storage.rs write them.
LEFT = re.compile(r"Dispatch left (\S+) out at \w+: (storage|unreadable|refused)$")
ALL = re.compile(r"Dispatch could not finish \w+$|Machine recovery pending$")
PAUSE, LOOKS, READS = 5, 7, 36      # seconds, looks at a doubtful state, looks until every record was read
LASTS = 3       # A dispatcher that stands still says so every second. Once can be the start of a service.


class Before:
    """What was broken before the change. `silent`: that service is too old to tell it, and by its log an account stood still."""
    def __init__(self, health=None, sessions=(), log=()):
        health = health or {}
        found = health.get("dispatch_faults") or {}
        self.marks = {mark(name) for name in sessions} | set(found.get("marks", []))
        # An older one names only the step, not the account.
        self.stopped = set(found.get("stopped", found.get("whole", [])))
        self.silent = "records_checked" not in health and sum(bool(ALL.match(line)) for line in log) >= LASTS

    def stood(self, step):
        return self.silent or not self.stopped.isdisjoint((step, step.split(":")[-1]))


def mark(session):
    """The name of a session in the public answer, as in apart.rs."""
    return hashlib.sha256(session.encode()).hexdigest()[:8]


def kind(line):
    """'session' and its name, 'all' for a stop of a whole account, or None."""
    if found := LEFT.match(line):
        return "session", found[1]
    return ("all", None) if ALL.match(line) else None


def judge(health, before=None):
    """Two lists: new faults, and what was broken before."""
    before, found = before or Before(), health.get("dispatch_faults")
    if found is None:
        return [], []
    if not isinstance(found, dict) or not isinstance(found.get("marks"), list):
        return [f"dispatch faults {found}"], []
    new, old = [], []
    # The steps by account, if the service tells them so.
    for step in found.get("stopped") or found.get("whole", []):
        (old if before.stood(step) else new).append(f"every session of an account: {step} fails")
    for name in found["marks"]:
        (old if name in before.marks else new).append(f"a session is left out: {name}")
    return new, old


def read(lines, before=None):
    """The same for log lines, with how often. These are only hints."""
    before, new, old = before or Before(), {}, {}
    for line in lines:
        match kind(line):
            case "all", _:
                where = old if before.silent or before.stopped else new
                where[line] = where.get(line, 0) + 1
            case "session", name:
                where = old if mark(name) in before.marks else new
                where[line] = where.get(line, 0) + 1
    return [f"{n} times: {line}" for line, n in new.items()], [f"{n} times: {line}" for line, n in old.items()]


def settled(ask, log, before, sleep):
    """New faults, what nobody knows, and what is only told. `ask` gives the answer of /healthz, `log` the lines since the
    change; both give None if that fails. Without a doubt the first look is enough. A fault that only the last one shows gets
    one more."""
    doubt, looks, last, more = False, 0, [], False
    while True:
        looks += 1
        health, lines = ask(), log()
        new, old = judge(health, before) if health else ([], [])
        hints, seen = read(lines or [], before)
        unread = bool(health) and health.get("records_checked") is False
        doubt = doubt or bool(new or hints or not health or lines is None)
        if not (doubt and looks < LOOKS or unread and looks < READS):
            if more or set(new) <= set(last):
                break
            more = True
        last = new
        sleep(PAUSE)
    unknown = [text for text, is_so in (("/healthz does not answer", not health), ("the log cannot be read", lines is None),
                                        ("not every record was read", unread)) if is_so]
    told = [f"since before the change: {line}" for line in old + seen]
    return new, unknown, told + [f"was in the log and is over: {line}" for line in hints if not new]


def broken(db):
    """Names in a ledger copy with a record that the dispatcher cannot read. The release before may not tell them."""
    def good(raw, keys):
        try:
            value = json.loads(raw)
        except ValueError:
            return False
        return not keys or isinstance(value, dict) and keys <= value.keys()
    found = set()
    for sql, keys in (("SELECT session,registration FROM service_sessions", {"owner", "provider", "digest", "creation"}),
                      ("SELECT session,body FROM link_views", {"binding"}),
                      ("SELECT session,caller FROM service_provider_updates", set()),
                      ("SELECT session,caller FROM service_reloads", set()),
                      ("SELECT session,plan FROM automation_runs WHERE state='queued'", {"text"}),
                      ("SELECT 'automation:'||id,every_ms FROM automations WHERE state='active' AND every_ms<1", {"none"})):
        column, table = re.search(r",(\w+) FROM (\w+)", sql).groups()
        if db.execute("SELECT 1 FROM pragma_table_info(?) WHERE name=?", (table, column)).fetchone():
            found |= {name for name, raw in db.execute(sql) if not good(raw if isinstance(raw, (bytes, str)) else str(raw), keys)}
    return found


if __name__ == "__main__":
    def answer(path):
        try:
            with open(path) as file:
                return json.load(file)
        except (OSError, ValueError):
            return None
    was, now = map(answer, sys.argv[1:])
    fresh, unknown, told = settled(lambda: now, lambda lines=[line.rstrip("\n") for line in sys.stdin]: lines, Before(was), lambda _: None)
    unknown += ["/healthz before the change"] * (was is None)
    print(*("FAULT " + line for line in fresh), *("UNKNOWN " + line for line in unknown), *("told " + line for line in told), sep="\n")
    sys.exit(1 if fresh else 3 if unknown or any("is over" in line for line in told) else 0)
