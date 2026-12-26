#!/usr/bin/env python3
"""What every turn of a copied ledger paid for, for `a_recorded_load_causes_no_hold`.

Usage: guard-replay.py <copy of home.sqlite3>  > turns.tsv

Reads the copy only and writes numbers only: the time since the first turn, a
number for each actor, the source of the input, the points and whether a message
made the actor. No names, IDs or contents. Never give it the file of a running
Controller.
"""
import sqlite3
import sys
from collections import defaultdict

PAGE = 16 * 1024


def main() -> None:
    db = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro&immutable=1", uri=True)
    costs: dict[int, int] = defaultdict(int)
    for table in ("messages", "wakes", "effects"):
        query = f"SELECT receipt, sum(1+length(payload)/{PAGE}) FROM {table} GROUP BY receipt"
        for receipt, cost in db.execute(query):
            costs[receipt] += cost
    # Messages to one actor get rising numbers, so the last ones belong together.
    senders = defaultdict(list)
    for to, sender in db.execute(
        "SELECT recipient, actor FROM messages JOIN log USING(receipt) ORDER BY messages.rowid"
    ):
        senders[to].append(sender)
    turns = db.execute(
        "SELECT receipt, actor, revision, op_id, created_at_ms"
        " FROM seen_ops JOIN log USING(receipt) ORDER BY receipt"
    ).fetchall()
    taken = defaultdict(list)
    for _, actor, _, op, _ in turns:
        if op.startswith("matrix.message."):
            taken[actor].append(int(op.rsplit(".", 1)[1]))
    for to, number in db.execute("SELECT recipient, id FROM deliveries WHERE kind='message'"):
        taken[to].append(number)
    sender_of = {}
    for to, numbers in taken.items():
        for number, sender in zip(sorted(numbers)[::-1], senders[to][::-1]):
            sender_of[to, number] = sender
    names: dict[str, int] = {}
    first = turns[0][4] if turns else 0
    for receipt, actor, revision, op, at in turns:
        kind = op.split(".")[1] if op.startswith("matrix.") and op.count(".") == 3 else ""
        me = names.setdefault(actor, len(names))
        points, source = costs[receipt], "host"
        if kind == "message":
            sender = sender_of.get((actor, int(op.rsplit(".", 1)[1])), "")
            core = sender.startswith("matrix.core/")
            source = "core" if core else f"actor:{names.setdefault(sender, len(names))}"
        elif kind == "wake":
            source = "wakes"
        elif kind == "effect":
            # Its report was paid when the effect ended, shortly before.
            source, points = "effects", points + 1
        else:
            points += 1
        new = int(kind == "message" and revision == 1)
        print(max(0, at - first), me, source, points, new, sep="\t")


main()
