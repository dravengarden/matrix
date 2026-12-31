"""The optional portable slot is updated separately. Never infer it from a label or a prefix."""
import json
import sys

PORTABLE = "portable"


def ready(health):
    rows = health.get("machine_away_since_ms")
    return (health.get("blocked") is False and isinstance(rows, dict) and bool(rows.keys() - {PORTABLE})
            and all(value is None or (name == PORTABLE and type(value) is int and value > 0)
                    for name, value in rows.items()))


def sleeping(db, config, health):
    rows = health.get("machine_away_since_ms", {})
    if not ready(health) or rows.get(PORTABLE) is None:
        return set()
    with open(config) as f:
        cfg = json.load(f)
    if set(cfg["machines"]) != set(rows):
        raise ValueError("Machine inventory changed")
    scopes = {scope for scope, account in cfg.get("accounts", {}).items()
              if scope != cfg["scope"] and account["place"]["machine"] == PORTABLE}
    return {name for name, registration in db.execute("SELECT session,registration FROM service_sessions")
            if json.loads(registration).get("scope") in scopes}


if __name__ == "__main__":
    sys.exit(0 if ready(json.load(sys.stdin)) else 1)
