#!/usr/bin/env python3
"""answers.py REPO [OBSERVED]

Every request, message, session field and kind of update which the legacy page
knows has one answer in answers.json:

  real     The new service answers it. `shown` says how far the stand could
           show it: route (only the refusal of that very action), empty (the
           stand has nothing to list), code (the adapter names it, no session
           was in that state), worker (handed on as the worker sends it).
           `instead` names the other way the page gets it.
  refused  Left out on purpose. `decision` names an entry of `decisions`. One
           with `each` covers many things, so every use says why in `note`.
  gap      Missing. `note` says what a person lacks. With a `decision` it is to
           be built; without one nobody decided it yet.

Without OBSERVED this compares the list with the source of the legacy page.
OBSERVED is what answers.mts saw in the page of the real new service. Then a
refusal without an answer fails, and so does an answer that is no longer true.
"""
import collections
import json
from pathlib import Path
import re
import subprocess
import sys

HERE = Path(__file__).parent
PARTS = {"requests": "routes", "messages": "inbound", "session_fields": "session_fields", "update_kinds": "update_kinds"}
SHOWN = {"requests": {"route", "empty"}, "messages": {"code"}, "session_fields": {"code"}, "update_kinds": {"worker"}}
# What the page says when nothing handles a request, whatever it asked for.
GENERAL = ("Only the copy on this device is", "This action is unavailable for new", "Not available in the new Matrix yet", "This Matrix runs no experiments")


def known(inventory):
    names = {part: set(inventory[source]) for part, source in PARTS.items()}
    names["requests"] = {f"{m} {path}" for path, r in inventory["routes"].items() for m in r["methods"]}
    return names


def listed(answers, names, adapter):
    """Faults of the list itself."""
    used = set()
    for part, want in names.items():
        have = answers[part]
        for name in sorted(want - have.keys()):
            yield f"{part}: no answer for {name}"
        for name in sorted(have.keys() - want):
            yield f"{part}: legacy has no {name}"
        for name, row in have.items():
            kind, extra = row["answer"], row.keys() - {"answer"}
            decision = answers["decisions"].get(row.get("decision"))
            if "decision" in row:
                used.add(row["decision"])
                if decision is None:
                    yield f"{part}: {name} names an unknown decision"
                    continue
            if kind == "refused":
                if decision is None or extra - {"decision", "note"}:
                    yield f"{part}: {name} is refused without a decision"
                elif decision.get("each") and not row.get("note", "").strip():
                    yield f"{part}: {name} is refused without its own reason"
            elif kind == "gap":
                if extra - {"decision", "note"} or not row.get("note", "").strip():
                    yield f"{part}: the gap {name} does not say what is missing"
            elif kind != "real" or extra - {"shown", "instead"} or len(extra) > 1:
                yield f"{part}: {name} has no clear answer"
            elif row.get("shown", "route") not in SHOWN[part] | {"route"}:
                yield f"{part}: {name} is shown in an unknown way"
            elif row.get("shown") == "code" and not re.search(rf"\b{re.escape(name)}\b", adapter):
                yield f"{part}: {name} is called real, but the adapter never names it"
    for decision in sorted(answers["decisions"].keys() - used):
        yield f"decisions: nothing uses {decision}"


def refusal(reply):
    """Nothing handles it, or the page made up an empty list without asking the service."""
    if reply["text"].startswith(GENERAL) or reply["status"] == 0:
        return "refused"
    return "made up" if reply["bare"] and not reply["asked"] else ""


def contradicted(answers, observed):
    """What the running service says against the list."""
    for name, row in answers["requests"].items():
        reply = observed["requests"].get(name)
        if reply is None:
            if row["answer"] == "real" and "instead" not in row:
                yield f"requests: {name} is called real and was never asked"
            continue
        no = refusal(reply)
        if row["answer"] != "real":
            if not no:
                yield f"requests: {name} is a {row['answer']} in the list, but answers {reply['status']}"
        elif no and "instead" not in row and not (no == "made up" and row.get("shown") == "empty"):
            yield f"requests: {name} is {no} ({reply['status']}) without a decision"
        elif not no and not 200 <= reply["status"] < 300 and row.get("shown") != "route":
            yield f"requests: {name} only refuses ({reply['status']}), the list does not say so"
        elif not no and 200 <= reply["status"] < 300 and "shown" in row:
            yield f"requests: {name} answers now, take its `shown` away"
    for part in ("messages", "session_fields", "update_kinds"):
        seen = set(observed[part])
        for name, row in answers[part].items():
            if name in seen and (row["answer"] != "real" or "shown" in row):
                yield f"{part}: {name} arrives, the list says otherwise"
            if name not in seen and row.keys() == {"answer"} and row["answer"] == "real":
                yield f"{part}: {name} is called real and did not arrive"


def main(repo, observed=None):
    answers = json.loads((HERE / "answers.json").read_text())
    inventory = json.loads(subprocess.check_output([sys.executable, "-B", HERE / "inventory.py", repo]))
    adapter = "\n".join(p.read_text() for p in (HERE.parents[1] / "gui").glob("*.ts") if not p.name.endswith(".test.ts"))
    faults = list(listed(answers, known(inventory), adapter))
    if observed:
        faults += contradicted(answers, json.loads(Path(observed).read_text()))
    if faults:
        sys.exit("\n".join(faults))
    for part in PARTS:
        count = collections.Counter(row["answer"] + (" (" + row["shown"] + ")" if "shown" in row else "") for row in answers[part].values())
        print(f"{part}: " + ", ".join(f"{n} {kind}" for kind, n in sorted(count.items())))


if __name__ == "__main__":
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    main(*sys.argv[1:])
