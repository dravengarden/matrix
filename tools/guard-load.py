#!/usr/bin/env python3
"""The load that the sessions of a main Store would put on session actors, for
`a_recorded_load_causes_no_hold`.

Usage: guard-load.py <main Store> as-it-was|at-once [days]  > turns.tsv

Opens the Store read-only, with short bounded queries, and writes numbers only:
times, numbers for the sessions, the source of each input and its points. No
names, IDs, titles or contents. What it found is summed up on stderr.

`as-it-was` keeps the times. `at-once` takes the 50 sessions with the busiest
hours and moves each one in time, so that these hours are the same one. Both
restart the Controller in the middle of the busiest hour.

A main Store does not record what an actor pays, so the costs below stand for the
handlers. They are rounded up. A test measures those of a prompt and a restart:
`a_prompt_and_a_restart_cost_no_more_than_the_derived_load_says`.
"""
import bisect
import collections
import sqlite3
import sys
import time
from pathlib import Path

HOUR = 3_600_000
SESSIONS = 50
# A status of the worker is one report. The start and the end of a turn, what frees
# its place and the turn that is seen are one each.
TURN_END = 4
# The queue goes on, and the prompt leaves.
DRAIN = 2
# A person writes, edits and sends. A program only sends.
PERSON, AGENT = 5, 2
# The report that a prompt arrived, and a word to the notices.
EFFECT = 2
# Lease, its wake, keep and end, in each session that the work concerns.
LEASE = 4
# The steps of a call, and what it tells its session and the notices.
CALL = 9
# Begin, offer, settle, three reminders, and what they send.
WATCH = 13
RESTART = 15


def main() -> None:
    uri = Path(sys.argv[1]).resolve().as_uri() + "?mode=ro"
    db = sqlite3.connect(uri, uri=True, timeout=5)
    db.execute("PRAGMA query_only=1")
    # Keep the move check and every page of the input in one snapshot.
    db.execute("BEGIN")
    moved = db.execute("""
        SELECT EXISTS (
            SELECT 1 FROM settings
            WHERE key GLOB 'transcript_ledger:session:*' OR key GLOB 'session_ledger:session:*'
        ) OR EXISTS (
            SELECT 1 FROM agent_api_operations WHERE owner_user_id='matrix.moved'
        )
    """).fetchone()[0]
    if moved:
        raise SystemExit("transcript_unavailable: guard load requires all rows in the main Store")
    at_once = {"as-it-was": False, "at-once": True}[sys.argv[2]]
    days = int(sys.argv[3]) if len(sys.argv) > 3 else 7
    since = int(time.time() * 1000) - days * 24 * HOUR
    numbers: dict[str, int] = {}

    def number(session: str) -> int:
        return numbers.setdefault(session, len(numbers))

    prompts = db.execute(
        "SELECT session_id, dispatched_at_ms, origin FROM prompt_dispatches"
        " WHERE dispatched_at_ms>? ORDER BY 2",
        (since,),
    ).fetchall()
    turns = db.execute(
        "SELECT session_id, occurred_at_ms, provider, provider_account_id"
        " FROM turn_cache_facts WHERE occurred_at_ms>? ORDER BY 2",
        (since,),
    ).fetchall()
    calls = db.execute(
        "SELECT parent_session_id, child_session_id,"
        " json_extract(document,'$.created_at_ms') FROM managed_agent_calls"
        " WHERE json_extract(document,'$.created_at_ms')>?",
        (since,),
    ).fetchall()
    latest = {
        row[0]: row[1:]
        for row in db.execute(
            "SELECT session_id, provider, provider_account_id FROM session_agents ORDER BY agent_no"
        )
    }
    seen_accounts = collections.defaultdict(list)
    for session, at, provider, account in turns:
        seen_accounts[session].append((at, provider, account))
    accounts: dict[tuple, int] = {}

    def account(session: str, at: int) -> str | None:
        """That of the turn that follows the prompt."""
        seen = seen_accounts.get(session)
        if seen:
            found = seen[min(bisect.bisect_left(seen, (at, "", "")), len(seen) - 1)][1:]
        else:
            found = latest.get(session)
        return found and f"account:{found[0]}/{accounts.setdefault(found, len(accounts))}"

    # Of each session: time, actor, source, points.
    load = collections.defaultdict(list)
    told = collections.Counter()

    def add(session: str, at: int, actor: str, source: str, points: int) -> None:
        load[session].append((at, f"{actor}:{number(session)}", source, points))

    def lease(session: str, at: int) -> None:
        add(session, at, "session", "host", LEASE)

    for session, at, origin in prompts:
        me = number(session)
        person, peer = '"owner"' in origin, '"peer"' in origin
        kind = "person" if person else "peer" if peer else "program"
        told[f"prompts of a {kind}"] += 1
        add(session, at, "session", "host", DRAIN)
        add(session, at, "session", "effects", EFFECT)
        if person:
            add(session, at, "session", "person", PERSON)
            continue
        if peer:
            sender = origin.split('"from_session":"')[1].split('"')[0]
            add(session, at, "session", "agent", AGENT)
            lease(session, at)
            lease(sender, at)
            add(sender, at, "notices", "host", WATCH)
        else:
            add(session, at, "notices", "actor:call:0", 2)
            add(session, at, "session", f"actor:notices:{me}", 3)
            add(session, at, "notices", f"actor:session:{me}", 3)
        for payer in (f"session:{me}", account(session, at)):
            if payer:
                load[session].append((at, payer, "prompts", 1))
    for call, (parent, child, at) in enumerate(calls):
        told["calls"] += 1
        lease(parent, at)
        lease(child, at)
        load[parent].append((at, f"call:{call}", "host", CALL))
    began: dict[str, int] = {}
    longest = []
    for session in {row[0] for row in prompts} | {row[0] for row in turns}:
        before = None
        while True:
            rows = db.execute(
                "SELECT seq, ts_ms, json_extract(payload,'$.kind'),"
                " json_extract(payload,'$.update.sessionUpdate'),"
                " json_extract(payload,'$.status') FROM events"
                " WHERE session_id=? AND seq<? ORDER BY seq DESC LIMIT 4000",
                (session, before if before is not None else 1 << 62),
            ).fetchall()
            for _, at, kind, update, status in rows:
                if at <= since:
                    continue
                if kind == "lifecycle":
                    told["statuses"] += 1
                    add(session, at, "session", "host", 1)
                    if status in ("exited", "crashed", "interrupted"):
                        add(session, at, "notices", "host", 1)
                elif kind == "turn_end":
                    told["turns"] += 1
                    add(session, at, "session", "host", TURN_END)
                    add(session, at, "notices", "host", 2)
                    began[session] = at
                elif kind in ("permission_request", "permission_resolved"):
                    told["steps of approvals"] += 1
                    add(session, at, "session", "host", 1)
                elif update == "user_message_chunk":
                    add(session, at, "notices", "host", 1)
                    # The rows come backwards, so this is where that turn began.
                    if session in began:
                        longest.append(began.pop(session) - at)
                elif update == "available_commands_update":
                    add(session, at, "session", "host", 1)
            if not rows or rows[-1][1] <= since:
                break
            before = rows[-1][0]

    db.close()

    def busiest(entries: list) -> tuple[int, int]:
        """The hour with the most points, and those."""
        best, points, window = (0, 0), 0, collections.deque()
        for at, _, source, cost in sorted(entries):
            if source == "prompts":
                continue
            window.append((at, cost))
            points += cost
            while window[0][0] <= at - HOUR:
                points -= window.popleft()[1]
            best = max(best, (points, at - HOUR))
        return best

    peaks = {session: busiest(entries) for session, entries in load.items()}
    top = sorted(peaks, key=peaks.get, reverse=True)
    if at_once:
        noon = since + days * 24 * HOUR
        load = {
            session: [(at - peaks[session][1] + noon, *rest) for at, *rest in load[session]]
            for session in top[:SESSIONS]
        }
        numbers = {session: numbers[session] for session in load}
    everything = sorted(entry for entries in load.values() for entry in entries)
    points, begin = busiest(everything)
    restart = begin + HOUR // 2
    for session, entries in load.items():
        if any(restart - 24 * HOUR < entry[0] < restart for entry in entries):
            told["sessions at the restart"] += 1
            me = numbers[session]
            everything.append((restart, f"session:{me}", "host", RESTART))
            everything.append((restart, f"notices:{me}", "host", 3))
    everything.sort()
    first = everything[0][0]
    for at, actor, source, cost in everything:
        print(at - first, actor, source, cost, 0, sep="\t")
    longest.sort(reverse=True)
    print(f"{days} days, {len(peaks)} sessions, {dict(told)}", file=sys.stderr)
    print(f"most points in an hour: Home {points},", file=sys.stderr, end=" ")
    print(f"sessions {[peaks[session][0] for session in top[:5]]}", file=sys.stderr)
    minutes = [round(it / 60_000) for it in longest[:5]]
    print(f"longest turns, in minutes: {minutes}", file=sys.stderr)


main()
