"""What a release reads to see whether the dispatcher leaves something out: `dispatch_faults` of /healthz, and the log.

A session that was broken before the release is told and is no reason to go back. A new one is, and so is a step that fails
for everybody. Service and edge logs hold other lines too, `kind` answers None for those.

  journalctl -u matrix-next -o cat --since ... | faults.py [MARK...]   tells both, and ends with 1 after a new fault
"""
import hashlib
import json
import re
import sys

# service-core/src/join/apart.rs, timers.rs and host/storage.rs write them.
LEFT = re.compile(r"Dispatch left (\S+) out at \w+: (storage|unreadable|refused)$")
ALL = re.compile(r"Dispatch could not finish \w+$|Machine recovery pending$")


def mark(session):
    """The name of a session in the public answer, as in apart.rs."""
    return hashlib.sha256(session.encode()).hexdigest()[:8]


def kind(line):
    """'session' and its name, 'all' for a stop of a whole account, or None."""
    if found := LEFT.match(line):
        return "session", found[1]
    return ("all", None) if ALL.match(line) else None


def judge(health, known=()):
    """Two lists: new faults, and what was broken before. `known` are marks."""
    found = health.get("dispatch_faults")
    if found is None:
        return [], []
    if not isinstance(found, dict) or not isinstance(found.get("marks"), list):
        return [f"dispatch faults {found}"], []
    new = [f"every session of an account: {step} fails" for step in found.get("whole", [])]
    new += [f"a session is left out: {name}" for name in found["marks"] if name not in known]
    return new, [f"left out since before the release: {name}" for name in found["marks"] if name in known]


LASTS = 3       # A dispatcher that stands still says so every second. Once can be the start of a service.


def read(lines, known=()):
    """The same for log lines, with how often. `known` are marks here too."""
    new, old = {}, {}
    for line in lines:
        match kind(line):
            case "all", _:
                new[line] = new.get(line, 0) + 1
            case "session", name:
                where = old if mark(name) in known else new
                where[line] = where.get(line, 0) + 1
    for line in [line for line, n in new.items() if kind(line)[0] == "all" and n < LASTS]:
        old[line] = new.pop(line)
    return [f"{n} times: {line}" for line, n in new.items()], [f"{n} times: {line}" for line, n in old.items()]


def broken(db):
    """Sessions of a ledger copy with a record that the dispatcher cannot read. The release before may not tell them."""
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
                      ("SELECT 'automation:'||id,every_ms FROM automations WHERE state='active' AND every_ms<1", {"none"})):
        column, table = re.search(r",(\w+) FROM (\w+)", sql).groups()
        if db.execute("SELECT 1 FROM pragma_table_info(?) WHERE name=?", (table, column)).fetchone():
            found |= {name for name, raw in db.execute(sql) if not good(raw if isinstance(raw, (bytes, str)) else str(raw), keys)}
    return found


if __name__ == "__main__":
    fresh, told = read((line.rstrip("\n") for line in sys.stdin), set(sys.argv[1:]))
    print(*("FAULT " + line for line in fresh), *("told " + line for line in told), sep="\n")
    sys.exit(1 if fresh else 0)
