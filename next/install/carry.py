#!/usr/bin/env python3
"""The named agents, folder defaults and usage bar order of the old Matrix, as a plan for `service carry`.

  carry.py OLD_LEDGER [--machine OLD=NEW]... > plan.json

It only reads, and prints to stderr what it leaves out. Run it where the old ledger is. With the service of the new
Matrix stopped, as its user:

  service carry service.json check|apply|back plan.json

`apply` can be repeated, and `back` takes only what nobody changed or used since.
"""
import argparse
import json
import sqlite3
import sys

# Claude is not opened here, and the older providers have their own step.
PROVIDERS = {"codex.openai": "codex", "antigravity.google": "antigravity"}
SAME = ("project", "review_directory", "language_servers")


def plan(db, machines, leave):
    accounts, agents, names = {}, [], {}
    for id, name, archived, payload in db.execute(
            """SELECT a.id,a.name,a.archived,r.payload FROM agents a JOIN agent_revisions r ON r.owner_user_id=a.owner_user_id
               AND r.agent_id=a.id AND r.revision=a.current_revision ORDER BY a.rowid"""):
        agent = json.loads(payload)
        provider = PROVIDERS.get(agent["backend_id"])
        if provider:
            accounts[agent["account_id"]] = provider
        if archived or not provider:
            leave(f"agent {name}")
            continue
        names[id] = name
        # The old Matrix takes an absent choice as no.
        agents.append({"name": name, "provider": provider, "model": agent["model"],
                       "effort": agent["effort"] if agent["model"] else None,
                       "allow_session_override": agent["override_policy"].get("allow_session_override") is True})
    folders = []
    for name, raw in db.execute("SELECT name,defaults_json FROM session_folders WHERE trashed_at_ms IS NULL ORDER BY position"):
        old = {k: v for k, v in json.loads(raw or "{}").items() if v is not None}
        if not old:
            continue
        if old.get("provider", "codex") not in PROVIDERS.values():
            leave(f"folder {name}: {old['provider']}")
            continue
        new = {k: old.pop(k) for k in (*SAME, "provider", "preset") if k in old}
        for field in ("machine", "runtime_machine"):
            if (host := old.pop(field, None)) in machines:
                new[field] = machines[host]
            elif host:
                leave(f"folder {name}: {field} {host}")
        agent = names.get(old.pop("default_agent_id", None))
        for field in old:
            leave(f"folder {name}: {field}")
        folders.append({"name": name, "agent": agent, "defaults": [{"field": k, "value": v} for k, v in new.items()]})
    row = db.execute("SELECT value FROM user_preferences WHERE scope='about'").fetchone()
    values = json.loads(row[0])["values"] if row else {}

    def usage(key):
        found = []
        for id in values.get(key, []):
            account, *group = id.split("::")
            if account in accounts:
                found.append("::".join([accounts[account], *group]))
            else:
                leave(f"{key}: an account of another provider")
        return found
    return {"agents": agents, "folders": folders, "usage_order": usage("usage_order"),
            "usage_top_bar_hidden": usage("usage_top_bar_hidden")}


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    args.add_argument("ledger")
    args.add_argument("--machine", action="append", default=[], metavar="OLD=NEW")
    args = args.parse_args()
    with sqlite3.connect(f"file:{args.ledger}?mode=ro", uri=True, timeout=5) as old:
        made = plan(old, dict(m.split("=", 1) for m in args.machine), lambda what: print("left out:", what, file=sys.stderr))
    json.dump(made, sys.stdout, indent=1)
    print()
