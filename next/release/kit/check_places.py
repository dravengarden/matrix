"""Only the operator supplies approved-provider-machines.json, outside the release."""
import json
from pathlib import Path
import sys

PROVIDERS = {"grok", "deepseek-harness", "claude-deepseek", "codex-deepseek", "matrix-pi-openai", "matrix-pi-deepseek"}


def machines(names):
    if not isinstance(names, list) or not all(isinstance(n, str) and n.strip() for n in names):
        raise ValueError("invalid Machine list")
    return set(names)


def check(cfg, approval):
    selected = machines(cfg.get("shared_provider_machines", []))
    if selected and not selected <= machines(json.loads(approval.read_text())):
        raise ValueError("unapproved Machine")
    if cfg.get("translation_blocks") is not None:
        target = cfg["translation_blocks"]["machine_id"]
        if target not in machines(json.loads(approval.read_text())):
            raise ValueError("unapproved translation Machine")
    for account in [cfg.get("account") or {}, *cfg.get("accounts", {}).values()]:
        if account.get("provider") not in PROVIDERS and not (
                account.get("provider") == "antigravity" and account.get("one_sign_in")):
            continue
        if not account.get("one_sign_in"):
            raise ValueError("shared sign-in required")
        for place in [account["place"], *(account["policy"].get("places") or []),
                      *(account["plugin"].get("places") or [])]:
            if place["machine"] not in selected:
                raise ValueError("unapproved placement")


if __name__ == "__main__":
    try:
        check(json.loads(Path(sys.argv[1]).read_text()), Path(sys.argv[2]))
    except (KeyError, TypeError, AttributeError, ValueError, OSError):
        sys.exit("provider placement or Machine approval missing or invalid")
