"""Print the Markdown table of gaps from an inventory and three probes.

usage: table.py INVENTORY LEGACY_GETS NEW_GETS NEW_WRITES

A probe with the id "x" or an empty body proves only what the router knows.
CHECKED holds what a second request with a real id, or reading the adapter,
showed; such rows end with "checked".
"""
import json
import re
import sys

inv, old, new, writes = (json.load(open(p)) for p in sys.argv[1:5])
CHECKED = {
    "GET /api/provider-accounts/{}/cache-metrics": "real",
    "GET /api/provider-accounts/{}/identity-usage": "real",
    "GET /api/provider-accounts/{}/login": "real",
    "GET /api/provider-accounts/{}/logins": "real",
    "GET /api/provider-accounts/{}/browser": "real",
    "GET /api/provider-accounts/{}/usage": "refused",
    "GET /api/provider-accounts/{}/controls": "refused",
    "GET /api/provider-accounts/{}/credentials": "refused",
    "GET /api/provider-accounts/{}/revocation": "refused",
    "GET /api/project-placements": "refused",
    "GET /api/sessions/{}/watches": "refused",
    "GET /api/sessions/{}/config-revert": "refused",
    "GET /api/sessions/{}/cache-metrics": "refused",
    "POST /api/sessions/{}/queue/{}/wrap-up": "refused",
}
GENERAL = ("Only the copy on this device", "This action is unavailable for new")


def answer(key, route):
    if key in CHECKED:
        return CHECKED[key], "checked"
    n = new.get(key) or writes.get(key)
    if n is None:
        return "not asked", ""
    method, path = key.split(" ", 1)
    status, text = n["status"], n["text"]
    if text.startswith("This Matrix runs no experiments"):
        return "refused", f"{status}, dropped"
    if method != "GET":
        if text.startswith(GENERAL):
            return ("refused?" if "{}" in path else "refused"), f"{status}, empty body"
        return "handled", f"{status} for an empty body"
    o = old.get(key)
    if status == 200:
        if o is None or o["status"] != 200:
            return "real", f"legacy {o['status'] if o else '-'}"
        gone = sorted({re.sub(r":.*| \(empty\)", "", s) for s in o["shape"]}
                      - {re.sub(r":.*| \(empty\)", "", s) for s in n["shape"]})
        if not gone:
            return "real", ""
        names = ", ".join(f"`{g}`" for g in gone[:4])
        return "reduced", f"{len(gone)} fields not seen: {names}"
    other = len(re.findall(r"\{\}", re.sub(r"sessions?/\{\}", "", path)))
    if text.startswith(GENERAL):
        return ("refused?" if other else "refused"), f"{status}, legacy {o['status'] if o else '-'}"
    return "handled", f"{status}, legacy {o['status'] if o else '-'}"


def grade(c):
    here = c["gui"] + c["overlay"]
    return "absent" if not here else "mentioned"


rows, count, unasked = [], {}, []
for path, route in sorted(inv["routes"].items()):
    for method in route["methods"]:
        key = f"{method} {path}"
        kind, note = answer(key, route)
        count[kind] = count.get(kind, 0) + 1
        if kind == "not asked":
            unasked.append(key)
            continue
        by = "+".join(n for n in ("page", "cli") if route[n])
        rows.append(f"| `{key}` | {by} | {kind} | {note} |")
print("Counts:", ", ".join(f"{k} {v}" for k, v in sorted(count.items())), "\n")
print("| Request | Used by | New | Note |\n|---|---|---|---|")
print("\n".join(rows))
print("\n### Not asked\n\n" + ", ".join(f"`{k}`" for k in unasked))
for part, title in (("inbound", "Messages to the page"), ("session_fields", "Fields of a session row"),
                    ("update_kinds", "Update kinds")):
    print(f"\n### {title}\n\n| Name | Adapter | Mentions: adapter, service, legacy page |\n|---|---|---|")
    for name, c in inv[part].items():
        print(f"| `{name}` | {grade(c)} | {c['gui'] + c['overlay']}, {c['service']}, {c['legacy_page']} |")
print("\n### CLI commands of legacy\n")
for where, names in inv["cli"].items():
    print(f"- `{where.rsplit('/', 1)[-1]}`: {', '.join(names)}")
