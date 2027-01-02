"""Offline: one more provider account, on both Machines of the new Matrix.

Nothing here reaches a service, a Machine or a provider, and no input is a key.
CONFIG is a fresh copy of the live settings. CANDIDATE.from records which ones,
and `service.py accounts` refuses the candidate once anything in them changed.
The result is a candidate. The operator checks it with kit/check_places.py and
`service --check-config` before it replaces anything.

    share.py stage PROVIDER CONFIG CONTENT TARGET --scope S --second T
                   --machines A B [--name N] [--accept-title-request]
    share.py update PROVIDER CONFIG CONTENT TARGET --scope S
    share.py close CONFIG CANDIDATE --scope S
    share.py remove CONFIG CANDIDATE --scope S
    share.py back CONFIG BEFORE CANDIDATE --scope S

`update` moves the account to a newer signed version and keeps its key and its
sessions. `close` stops the account once a session exists: no start and no prompt, while
every session stays readable and the key can still be removed. The account stays
in the settings, and a service that does not know its provider refuses them.
`remove` takes it out and keeps its sessions readable. `back` restores the
settings from before and refuses when anything else changed since.

After `remove` the same package can be staged again. That is a new account: the
sessions of the removed one stay readable and do not go on.

Sign out in Settings before `remove` or `back`. Without the account no service
can remove the key any more, so the release kit refuses the candidate until the
key is gone from the vault and from every Machine that had it.
"""
import argparse
import base64
import copy
import hashlib
import json
import os
import re
import sys
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parents[4]
sys.path.insert(0, str(ROOT / "next/plugins"))
import prepare as definitions
from test_paid_runtime import PI, check

# Claude Code runs only on its own Machine, so Claude DeepSeek is not here.
KINDS = {"matrix-pi-openai": "matrix-pi-openai", "matrix-pi-deepseek": "deepseek",
         "codex-deepseek": "deepseek", "deepseek-harness": "deepseek", "grok": "grok"}
RIGHTS = ["start_worker", "login", "service_login"]
EFFECTS = {"start_worker": "lookup", "login": "never_repeat", "service_login": "never_repeat"}


def need(ok, reason):
    if not ok:
        raise ValueError(reason)


def sha(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def made_from(cfg, candidate):
    """Binds a candidate to the exact settings it was made from."""
    return {name: sha(json.dumps(item, sort_keys=True, allow_nan=False).encode())
            for name, item in (("from", cfg), ("candidate", candidate))}


def text(item):
    return (json.dumps(item, indent=2) + "\n").encode()


def pack_digest(manifest):
    parts = (b"manifest.json", manifest)
    return hashlib.sha256(b"".join(len(p).to_bytes(8, "big") + p for p in parts)).hexdigest()


def prepare(provider, content, target):
    """The wrapper of a signed package that sends nothing twice, and its facts."""
    need(provider in KINDS, "this provider cannot be shared on these Machines")
    content, target = Path(content), Path(target)
    plugin = ROOT / "next/plugins" / provider
    release = json.loads((content / "plugin-release.json").read_bytes())
    package = (content / "package.cowboy-plugin").read_bytes()
    bundle = (content / "plugin-hostbundle.json").read_bytes()
    contract = json.loads((content / "package.cowboy-provider").read_bytes())
    signed = contract["manifest"]
    need(release["plugin_id"] == signed["id"] == provider and release["signature"]
         and release["plugin_version"] == signed["version"], "another provider or version")
    need(sha(package) == release["package_digest"] and sha(bundle) == release["host_bundle_digest"]
         and json.loads(package)["payload"]["contract"] == contract, "damaged package")
    # A Machine with one package that it refuses does not connect at all.
    def platforms(items):
        return sorted((p["os"], p["architecture"]) for p in items)
    need(platforms(release["supported_platforms"]) == platforms(release["runtime_artifacts"])
         == platforms(signed["runtime"]["platforms"]), "other platforms than the contract")
    need(all(url.startswith("https://") for url in [release["artifact_url"], *(
        c["artifact_url"] for p in release["runtime_artifacts"] for c in p["components"])]), "package address")
    if provider in ("codex-deepseek", "grok"):
        definitions.verify(provider, signed)
    elif provider in PI:
        check(provider, content / "runtime/provider_adapter-matrix-pi/content")
    else:
        check(provider, content / "runtime/provider_cli-deepseek-harness/content")
    program = json.loads((plugin / "program.json").read_bytes())
    auth = signed["authentication"]
    need(program["publisher"] == release["publisher"]
         and program["portable_schema"] == auth["portable_schema"]
         and program["projection_schema"] == auth["projection_schema"]
         and program["method"] in [m["id"] for m in auth["methods"]], "another sign-in contract")
    manifest = json.loads((plugin / "manifest.json").read_bytes())
    need(manifest["id"] == provider and manifest["requested_rights"] == RIGHTS, "unexpected rights")
    manifest["version"] = release["plugin_version"]
    key = " ".join((content / "publisher.pub").read_text().split()[:2])
    files = dict(manifest=text(manifest), program=text(program), release=text(dict(
        release=release, publisher_public_key=key, package_base64=base64.b64encode(package).decode(),
        host_bundle_base64=base64.b64encode(bundle).decode())))
    grant = dict(id=provider, publisher=release["publisher"], public_key=key, rights=RIGHTS,
                 **{name + "_sha256": sha(data) for name, data in files.items()})
    target.mkdir(mode=0o700)
    for folder in ("wrapper", "pack"):
        (target / folder).mkdir()
    for name, data in files.items():
        (target / "wrapper" / (name + ".json")).write_bytes(data)
    (target / "pack/manifest.json").write_bytes(files["manifest"])
    (target / "grant.json").write_bytes(text(grant))
    return dict(digest=pack_digest(files["manifest"]), version=release["plugin_version"],
                artifact=release["artifact_digest"],
                fingerprint=signed["compatibility"]["auth_contract_fingerprint"])


def home(cfg, machine):
    """The Codex placement of a Machine knows its route, folder and worker."""
    rows = [cfg["account"], *cfg.get("accounts", {}).values()]
    row, = [a for a in rows if a["provider"] == "codex" and a["place"]["machine"] == machine
            and a.get("one_sign_in") == cfg["scope"]]
    return row


def unused(cfg, provider, digest):
    """No account has this pack. A removed one left its kind for its sessions."""
    return digest not in [p["digest"] for p in cfg["plugins"]] and cfg["provider_kinds"].get(digest) in (None, KINDS[provider])


def switch(cfg, provider, scope, second, machines, account, target, facts, *, name=None, title_request=False):
    """Pure. Adds one account with two places and changes no other account."""
    need(provider in KINDS, "this provider cannot be shared on these Machines")
    # Its client asks for a session title with the text of the first prompt.
    need(provider != "grok" or title_request, "Grok sends a title request of its own, not accepted")
    near, far = machines
    result = copy.deepcopy(cfg)
    accounts = result.setdefault("accounts", {})
    taken = [cfg["scope"], *accounts]
    for value in (scope, second):
        need(re.fullmatch("[A-Za-z0-9_-]{1,48}", value) and value not in taken, "scope not available")
    need(scope < second, "the first scope must sort before the second")
    need(near != far and {near, far} <= cfg["machines"].keys(), "unknown Machine")
    need(str(uuid.UUID(account)) == account and account not in
         [a["provider_account_id"] for a in [cfg["account"], *accounts.values()]], "account id not available")
    need(cfg.get("account_vault") and not cfg.get("pi_anthropic"), "unexpected configuration")
    need(all(provider != a["provider"] for a in accounts.values()), "provider already has an account")
    need(unused(cfg, provider, facts["digest"]), "pack already known")
    target = Path(target)
    need(target.is_absolute(), "use an absolute path")
    homes = [home(cfg, machine) for machine in machines]
    places = [row["place"] for row in homes]
    policy = json.loads((ROOT / "next/host/accounts" / (provider + ".json")).read_bytes())
    policy.update(places=copy.deepcopy(places), own_login_allowed=True)
    common = dict(
        provider=provider, policy=policy,
        plugin=json.loads((ROOT / "next/plugins" / provider / "account.json").read_bytes()),
        admitted=True, provider_account_id=account, provider_version=facts["version"],
        provider_generation_digest=facts["artifact"], auth_contract_fingerprint=facts["fingerprint"],
        provider_directory=str(target / "wrapper"), provider_policy=str(target / "grant.json"),
        service_signer=homes[0]["service_signer"], one_sign_in=scope)
    for label, row in zip((scope, second), homes):
        accounts[label] = copy.deepcopy(common) | dict(
            place=copy.deepcopy(row["place"]), cwd=row["cwd"], generation=row["generation"])
    result["plugins"].append(dict(directory=str(target / "pack"), digest=facts["digest"], effects=dict(EFFECTS)))
    result["provider_kinds"][facts["digest"]] = KINDS[provider]
    shared = result.setdefault("shared_provider_machines", [])
    shared += [machine for machine in machines if machine not in shared]
    if provider == "matrix-pi-openai":
        result["pi_openai"] = True
    if name:
        names = result.setdefault("display_names", {}).setdefault("accounts", {})
        names.update({scope: name, second: name})
    return result


def rows(cfg, scope):
    return {k: a for k, a in cfg.get("accounts", {}).items() if a.get("one_sign_in") == scope and a["provider"] in KINDS}


def update(cfg, provider, scope, target, facts):
    """Pure. The same account on a newer version. Only the kind of the old pack
    stays, so that its sessions are still known as sessions of this provider."""
    result = copy.deepcopy(cfg)
    found, target = rows(result, scope), Path(target)
    need(len(found) == 2 and scope in found and found[scope]["provider"] == provider, "no such shared account")
    need(target.is_absolute() and unused(result, provider, facts["digest"]), "not a new version")
    need(all(a["auth_contract_fingerprint"] == facts["fingerprint"] for a in found.values()),
         "another sign-in contract needs a new key")
    old = pack_of(result, found[scope])
    old.update(directory=str(target / "pack"), digest=facts["digest"])
    result["provider_kinds"][facts["digest"]] = KINDS[provider]
    for row in found.values():
        row.update(provider_version=facts["version"], provider_generation_digest=facts["artifact"],
                   provider_directory=str(target / "wrapper"), provider_policy=str(target / "grant.json"))
    return result


def pack_of(cfg, row):
    pack, = [p for p in cfg["plugins"] if Path(p["directory"]) == Path(row["provider_policy"]).parent / "pack"]
    return pack


def close(cfg, scope):
    """Pure. Both places refuse starts and prompts, everything stays readable."""
    result = copy.deepcopy(cfg)
    found = rows(result, scope)
    need(len(found) == 2 and scope in found, "no such shared account")
    for row in found.values():
        row["admitted"] = False
    return result


def remove(cfg, scope):
    """Pure. Takes the account out. The kind of its pack stays, so that its
    sessions are still known as sessions of this provider."""
    result = copy.deepcopy(cfg)
    found = rows(result, scope)
    need(len(found) == 2 and scope in found, "no such shared account")
    result["plugins"].remove(pack_of(result, found[scope]))
    for label in found:
        del result["accounts"][label]
        result.get("display_names", {}).get("accounts", {}).pop(label, None)
    if found[scope]["provider"] == "matrix-pi-openai":
        result.pop("pi_openai", None)
    return result


def back(actual, before, scope):
    """Pure. Only for an account that never had a session."""
    rest = remove(actual, scope)
    gone = rows(actual, scope)
    need(not gone.keys() & before.get("accounts", {}).keys(), "no such shared account")
    digest = pack_of(actual, gone[scope])["digest"]
    if digest not in before["provider_kinds"]:
        del rest["provider_kinds"][digest]
    for key in ("accounts", "shared_provider_machines", "pi_openai"):
        if key in before:
            rest[key] = rest[key] if key == "accounts" else before[key]
        else:
            rest.pop(key, None)
    if "display_names" not in before:
        rest.pop("display_names", None)
    elif "accounts" not in before["display_names"]:
        rest["display_names"].pop("accounts", None)
    need(rest == before, "other settings changed since")
    return copy.deepcopy(before)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    command = parser.add_subparsers(dest="action", required=True)
    stage = command.add_parser("stage")
    stage.add_argument("provider", choices=sorted(KINDS))
    for name in ("config", "content", "target"):
        stage.add_argument(name, type=Path)
    stage.add_argument("--second", required=True)
    stage.add_argument("--machines", nargs=2, required=True)
    stage.add_argument("--name")
    stage.add_argument("--accept-title-request", action="store_true")
    newer = command.add_parser("update")
    newer.add_argument("provider", choices=sorted(KINDS))
    for name in ("config", "content", "target"):
        newer.add_argument(name, type=Path)
    for action, names in (("close", ("config", "candidate")), ("remove", ("config", "candidate")), ("back", ("config", "before", "candidate"))):
        sub = command.add_parser(action)
        for name in names:
            sub.add_argument(name, type=Path)
    for sub in command.choices.values():
        sub.add_argument("--scope", required=True)
    args = parser.parse_args()
    os.umask(0o077)
    cfg = json.loads(args.config.read_bytes())
    if args.action == "stage":
        facts = prepare(args.provider, args.content, args.target)
        result = switch(cfg, args.provider, args.scope, args.second, args.machines, str(uuid.uuid4()),
                        args.target, facts, name=args.name, title_request=args.accept_title_request)
        candidate = args.target / "candidate.json"
    elif args.action == "update":
        facts = prepare(args.provider, args.content, args.target)
        result, candidate = update(cfg, args.provider, args.scope, args.target, facts), args.target / "candidate.json"
    elif args.action in ("close", "remove"):
        result, candidate = (close if args.action == "close" else remove)(cfg, args.scope), args.candidate
    else:
        result, candidate = back(cfg, json.loads(args.before.read_bytes()), args.scope), args.candidate
    with candidate.open("x") as out:
        json.dump(result, out, indent=2)
    with Path(f"{candidate}.from").open("x") as out:
        json.dump(made_from(cfg, result), out)
    print(candidate)


if __name__ == "__main__":
    main()
