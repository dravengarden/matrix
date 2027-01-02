#!/usr/bin/env python3
"""Release only the service program of the new Matrix (lane 2). Run on Hawk inside `nix develop`.

  service.py build REV [--plain] [--read FILE...]   build and pack it, and test the same commit beside it (--read: another file, or one with
                                          a name of lane 3, that you have read; --full: every native test, for the careful lane)
    --plain builds the program without the release dependency layer.
  service.py test ID [--full]             the tests alone once more
  service.py repack ID                    built before the release under it was live: pack it again on that one, the tests stay good
  service.py live ID                      stage, rehearse on a copy of the ledger, switch, check; goes back when a check is red

  service.py on NAME=VALUE...             settings that were not there, for the program that runs; `back` takes them out again
  service.py off NAME...                  the same out again, at once
  service.py accounts CANDIDATE           a candidate of install/paid/share-providers/share.py, never by hand with setting.sh: refused
                                          while the service that `back` goes to does not know the provider of a new account,
                                          and when the live settings are not the ones it was made from
  service.py workers                      check the running worker registrations against all account placements
  service.py back                         return any later page first, then the service

`page.py back` is the way back for this too. Pack, unrelated settings, Machine and workers stay.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import page
from kit.check_places import PROVIDERS
from page import KEEP, KIT, asked, no, remote, run, step

HOME = "/opt/matrix-next"
LIST = "bundle-hashes.json"      # beside a page that names only its own files
SERVICE = re.compile(r"next/crates/(service(?:-core|-mcp)?|machine-(wire|link|fake))/(src/|tests/)|(tests|docs|next/release)/|.*\.md$")
CAREFUL = re.compile(r"log-?in|sign|account|claude|auth|access|trust|trash|purge|erase|deliver|dispatch|queue|steer|link|push|migrat|schema|restored", re.I)


def outside(paths, read=()):
    """The changed files that make this more than a release of the service program."""
    return [p for p in paths if p not in read and (not SERVICE.match(p) or (re.match("next/crates/[^/]+/src/", p) and CAREFUL.search(p)))]


def pack_digest(home):
    """The digest of the session Pack inside an installation that is on the host."""
    rows = dict(reversed(line.split()) for line in asked(f"cat {home}/share/matrix-next/digests").splitlines())
    return rows.get("session") or no(f"{home} names no session Pack")


def moved(config, old, new, digest=None):
    """The same settings with the Packs of another installation. The page, a Pack of its own beside the releases and all else stay.
    DIGEST is that of the session Pack there, which can differ from the one before."""
    config = json.loads(json.dumps(config))
    for plugin in config["plugins"]:
        for key in ("directory", "replay"):
            if key in plugin and not plugin[key].startswith(HOME + "/provider/"):
                if not plugin[key].startswith(old + "/"):
                    no(f"{plugin[key]} is not from the release that runs")
                plugin[key] = new + plugin[key][len(old):]
                if digest and key == "directory" and plugin[key].endswith("/session"):
                    plugin["digest"] = digest
    return config


def changed(config, values):
    """The settings with these values, {path: value}, and what stood there. Only a value that is there can be changed."""
    config, before = json.loads(json.dumps(config)), {}
    for path, value in values.items():
        *way, last = path.split(".")
        at = config
        for name in way:
            at = at.get(name) if isinstance(at, dict) else None
        if not isinstance(at, dict) or type(at.get(last)) is not type(value):
            no(f"{path} is not there, or is no {type(value).__name__}")
        before[path], at[last] = at[last], value
    return config, before


def live_config():
    return json.loads(asked("sudo cat /etc/matrix-next/service.json"))


def put(config, name):
    # install on ovh cannot write over a file from its input.
    asked(f"sudo rm -f /etc/matrix-next/{name} && sudo install -m 600 /dev/stdin /etc/matrix-next/{name}", json.dumps(config, indent=1) + "\n")


def manifest(label):
    return json.loads(asked(f"cat {HOME}/releases/{label}/manifest.json"))


def current():
    return Path(asked(f"readlink {HOME}/current")).name


def tested(out, rev, base):
    """The package holds no tests, so this record is what lets a commit go live."""
    record = out / "tested.json"
    made = json.loads(record.read_text()) if record.exists() else {}
    if (made.get("commit"), made.get("base"), made.get("green")) != (rev, base, True):
        no(f"no green tests are recorded for {rev[:12]} since {base[:12]}")


def build(rev, read, base=None, full=False, thin=False, upload=None, plain=False, session=None):
    rev = run("git", "rev-parse", rev + "^{commit}")
    base = run("git", "rev-parse", base + "^{commit}") if base else page.released()["commit"]
    run("git", "merge-base", "--is-ancestor", base, rev)
    changed = run("git", "diff", "--name-only", "--no-renames", base, rev).splitlines()
    if bad := outside(changed, read):
        no("more than the service program changed: " + " ".join(bad))
    step(f"{len(changed)} files changed since {base[:12]}")
    out = KEEP / f"service-{rev[:12]}"
    out.mkdir(parents=True)
    tests = testing(out, rev, base, full)
    try:
        pack(out, rev, base, thin, upload, plain, session)
    except BaseException:
        tests.terminate()
        raise
    prove(tests, out, rev, base, full)


def testing(out, rev, base, full):
    with (out / "tests.log").open("w") as text:
        return subprocess.Popen(["bash", HERE / "tests.sh", rev, base, out / "tests", (KEEP / current()).resolve(), *(["full"] if full else [])],
                                stdout=text, stderr=subprocess.STDOUT)


def prove(tests, out, rev, base, full):
    code, lines = tests.wait(), (out / "tests.log").read_text().splitlines()
    if code or lines[-1:] != [f"GREEN {rev}"]:
        no(f"the tests of {rev[:12]} are not green, see {out}/tests.log\n" + "\n".join(lines[-30:]))
    (out / "tested.json").write_text(json.dumps({"commit": rev, "base": base, "green": True, "full": full, "at": time.time()}))
    step("tested: service.py live " + json.loads((out / "pack/manifest.json").read_text())["id"])


def again(label, full):
    """The tests alone once more, for a release that is packed."""
    out = (KEEP / label).resolve()
    made = json.loads((out / "from.json").read_text())
    (out / "tested.json").unlink(missing_ok=True)
    prove(testing(out, made["commit"], made["base"], full), out, made["commit"], made["base"], full)


def repack(label):
    """Packed while another release ran: once more for the one that runs now. The tests are of the commit and stay good."""
    out = (KEEP / label).resolve()
    made = json.loads((out / "from.json").read_text())
    tested(out, made["commit"], made["base"])
    if page.released()["commit"] != made["base"]:
        no("the release under this one is not live")
    if (KEEP / label).is_symlink():
        (KEEP / label).unlink()
    for name in ("tool", "pack"):
        shutil.rmtree(out / name, ignore_errors=True)
    pack(out, made["commit"], made["base"], made.get("thin", False), made.get("upload"), session=made.get("session"))


def pack(out, rev, base, thin=False, upload=None, plain=False, session=None):
    if session:     # a staged session Pack, kept as it is in the store
        session = run("nix-store", "--add", session) if not str(session).startswith("/nix/store/") else str(session)
        run("nix-store", "-r", session, "--add-root", out / "session")
    run("scp", "-q", HERE / "package.nix", "falcon:/tmp/matrix-next-package.nix")
    nix = "nix build --impure --no-link --print-out-paths --argstr rev " + rev
    program = nix + " --max-jobs 1 --cores 8" + (" --arg plain true" if plain else "")
    made = subprocess.run(["ssh", "falcon", f"cd columbus/matrix && flock .git/release-fetch git fetch -q origin && {program} -f /tmp/matrix-next-package.nix package"],
                          text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    sys.stderr.write(made.stderr)
    if made.returncode:
        crates = sorted(set(re.findall("could not compile `([^`]+)`", made.stderr)))
        no("the program does not build" + "".join(f"\nCRATE {c} does not compile in the release build. If development is green, it uses a feature it does not ask for." for c in crates))
    package = made.stdout.strip()
    run("nix-store", "-r", package, "--add-root", out / "package")
    step("program " + package)
    old = current()
    was = manifest(old)
    thin = thin or not (Path(was["service"]) / "share/matrix-next/page").is_dir()
    if upload and not thin:
        no("standalone upload needs a thin build")
    if thin and not upload and "upload-active" in (Path(was["service"]) / "lib/systemd/system/matrix-next-upload.service").read_text():
        upload = asked(f"sudo readlink {HOME}/upload-active")
    installation = run(*nix.replace("--no-link", "").split(), "--out-link", out / "installation", "--argstr", "service", package,
                       "--argstr", "before", was["service"], "--arg", "thin", str(thin).lower(),
                       *(["--argstr", "upload", upload] if upload else []),
                       *(["--argstr", "session", session] if session else []), "-f", HERE / "package.nix", "installation")
    for kept in sorted((Path(installation) / "share/matrix-next").glob("provider*/manifest.json")):
        here, there = kept.read_text(), run("git", "show", f"{rev}:next/plugins/{json.loads(kept.read_text())['id']}/manifest.json")
        if here.strip() != there.strip():
            step(f"{json.loads(here)['id']} stays the approved {json.loads(here)['version']}, the commit has {json.loads(there)['version']}")
    # Packed with the tool and the edge files of the release that runs, so only the program differs.
    tool = out / "tool"
    tool.mkdir()
    for name in ("release.py", "host/Caddyfile", "host/matrix-next-edge.service", "host/matrix-next.sysusers"):
        (tool / Path(name).name).write_text(asked(f"cat {HOME}/releases/{old}/{name}") + "\n")
    (out / "present").write_text("\n".join(Path(p).name for p in was["paths"]))
    print(run("python3", "-B", tool / "release.py", "pack", "--service", installation, "--edge", was["edge"],
              "--ledger-format", was["ledger_format"], "--present", out / "present", "--output", out / "pack"))
    label = json.loads((out / "pack/manifest.json").read_text())["id"]
    (out / "from.json").write_text(json.dumps({"commit": rev, "old": old, "base": base, "thin": thin, "upload": upload, "session": session}))
    (KEEP / label).symlink_to(out.name)
    step(f"packed {label}, its tests may still run")


def recheck(label, pack):
    """Resuming after staging, possibly after a power cut."""
    if manifest(label) != json.loads((pack / "manifest.json").read_bytes()):
        no("the staged manifest differs")
    digest = hashlib.sha256((pack / "release.py").read_bytes()).hexdigest()
    asked(f"sudo python3 -IB - {HOME}/releases/{label} {digest}", """
import hashlib, json, runpy, sys
from pathlib import Path
folder = Path(sys.argv[1])
tool = folder / "release.py"
if hashlib.sha256(tool.read_bytes()).hexdigest() != sys.argv[2]:
    sys.exit("staged tool differs")
digest = runpy.run_path(str(tool))["tree_digest"]
data = json.loads((folder / "manifest.json").read_bytes())
for name in ("service", "edge"):
    if str((folder / name).readlink()) != data[name]:
        sys.exit("staged link differs: " + name)
for name, wanted in {**data["paths"], str(folder / "host"): data["host"]}.items():
    if digest(Path(name)) != wanted:
        sys.exit("staged files differ: " + name)
""")


def switchable(state):
    record = state.get("under") or state
    return set(record.get("switches", ())) | set(record.get("added", ()))


def next_state(state, **fields):
    # A new release inherits permission to remove settings opened by this
    # tool, but none of those settings is new to its predecessor.
    return {"kind": "service", "switches": sorted(switchable(state)), **fields}


def live(label, minutes, hidden=None, values=None, unit=None, rolling=False, override=None):
    if rolling and (hidden or values or unit):
        no("rolling is only for a service program with unchanged settings and units")
    out = KEEP / label
    made = json.loads((out / "from.json").read_text())
    old, pack = made["old"], f"/var/tmp/matrix-next-{label}"
    tested(out, made["commit"], made["base"])
    previous = page.released()
    if current() != old or previous["commit"] != made["base"]:
        no("something else was released since this was built; if that is the release under it: service.py repack " + label)
    def evidence(*configs):
        return page.worker_proof(*configs, override=override, label=label) if override else page.worker_proof(*configs)

    initial = live_config()
    evidence(initial, changed(initial, values or {})[0])
    can_return(old, initial, values or {})
    keeps_return(initial, changed(initial, values or {})[0], made["base"])
    if remote(f"test -d {HOME}/releases/{label}")[0]:
        run("rsync", "-r", f"{out}/pack/", f"ovh:{pack}/")
        print(asked(f"sudo nice -n 15 ionice -c3 python3 {pack}/release.py stage {pack} --apply"))
        step("staged")
    else:
        recheck(label, out / "pack")
    # The tool of this release drives the switch, as before.
    asked(f"sudo install -m 644 {HOME}/releases/{label}/release.py {KIT}/release.py")
    old_home, new_home = manifest(old)["service"], manifest(label)["service"]
    new_pack = pack_digest(new_home)

    def wanted():
        config = moved(live_config(), old_home, new_home, new_pack)
        if hidden:
            config["projects"] = [p for p in config["projects"] if p["machine"] != hidden]
        return changed(config, values or {})[0]
    were = changed(live_config(), values or {})[1]
    for path, was in were.items():
        step(f"{path}: {was} -> {values[path]}")
    candidate = wanted()
    put(candidate, f"service.to-{label}.json")
    before = page.before_change()
    proof = evidence(live_config(), candidate)
    print(asked(f"sudo python3 -IB {KIT}/rehearse.py {label} {old} /etc/matrix-next/service.to-{label}.json /etc/matrix-next/service.json", proof))
    step("rehearsed forward and back" if rolling else "rehearsed forward and back, waiting for a moment without a running turn")

    def switch():
        candidate = wanted()
        proof = evidence(live_config(), candidate)
        put(candidate, f"service.to-{label}.json")
        before.again()
        code, text = remote(f"sudo systemd-run --quiet --pipe --wait --collect bash {KIT}/switch.sh {old} {label}" + (" --rolling" if rolling else f" --unit={unit}" if unit else ""), proof)
        print(text)
        return code
    if rolling:
        if code := switch():
            no(f"rolling switch ended with {code}, see its last line")
    else:
        page.when_quiet(switch, minutes)
    page.remember(next_state(previous, commit=made["commit"], new=label, old=old,
                             before=made["base"], page=live_config()["page"], **({"values": were} if were else {})))
    page.check_or_back(page.local(live_config()["page"]), before, rolling=rolling)
    remote(f"rm -r {pack}")      # this run's own upload; the release is staged and healthy


# Once on, the ledger gets rows that a program without the code refuses to go back to.
NO_RETURN = {"cache_renewal"}


def can_return(label, config, values):
    """Ask the release that `back` goes to, before a setting goes on that could close the way there. CONFIG is its own."""
    wanted = {name: True for name in NO_RETURN if values.get(name) is True}
    if not wanted:
        return
    file = f"service.ask-{label}.json"
    put({**config, **wanted}, file)
    code, text = remote(f"sudo bash -c '. {KIT}/common.sh; check_config \"$1\" \"$2\"' ask {label} /etc/matrix-next/{file}")
    remote(f"sudo rm -f /etc/matrix-next/{file}")
    if code:
        no(f"{label} does not take {' '.join(wanted)}, so there would be no way back: {text[-300:]}")


def host_source(rev, name):
    # Rollback can cross the move of the host into service-core.
    new = "next/crates/service-core/src/host/" + name
    old = "next/crates/service/src/host/" + name
    path = run("git", "ls-tree", "--full-tree", "--name-only", rev, "--", new, old)
    if path not in (new, old):
        no(f"cannot locate {name} of the previous service")
    return run("git", "show", f"{rev}:{path}")


def page_reader(rev):
    return host_source(rev, "page.rs")


def unknown(config, rev):
    """{scope: provider} of the accounts that the service of this commit refuses."""
    paid = {a["one_sign_in"]: a["provider"] for a in config.get("accounts", {}).values()
            if a.get("provider") in PROVIDERS and a.get("one_sign_in")}
    source = host_source(rev, "login/shared.rs") if paid else ""
    return {scope: provider for scope, provider in sorted(paid.items()) if f'"{provider}"' not in source}


def sharing():
    sys.path.insert(0, str(page.HERE.parent / "install/paid/share-providers"))
    import share
    return share


def known(config, rev):
    """The settings without these accounts. back.sh takes them only once each of
    the accounts is signed out."""
    for scope, provider in unknown(config, rev).items():
        config = sharing().remove(config, scope)
        step(f"the service before does not know {provider}, without the account {scope}")
    return config


def keeps_return(config, wanted, rev):
    """A new account with a key needs a service before that knows its provider.
    Otherwise nothing could go back when the new service does not start."""
    if new := {s: p for s, p in unknown(wanted, rev).items() if s not in config.get("accounts", {})}:
        no(f"the service before does not know {' '.join(sorted(set(new.values())))}. Add the account one service release later")


def returned(state):
    """The settings for the release before, and the same with its own values."""
    home = manifest(state["old"])["service"]
    config = moved(live_config(), manifest(state["new"])["service"], home, pack_digest(home))
    # Files of sessions that are already deleted are still removed only with this setting on.
    config = closed(config, sorted(set(state.get("added", [])) - {"delete_permanently"}))
    return config, known(changed(config, state.get("values", {}))[0], state["before"])


def back(state):
    old, new = state["old"], state["new"]
    if current() != new:
        no(f"{new} is not the release that runs")
    # The page before may not offer the sign-out that is still missing, so this
    # is asked while the new page is there.
    candidate = returned(state)[1]
    if live_config().get("accounts", {}).keys() - candidate.get("accounts", {}).keys():
        file = f"service.ask-{old}.json"
        put(candidate, file)
        code, text = remote(f"sudo bash -c '. {KIT}/common.sh; signed_out $E/service.json \"$1\"' ask /etc/matrix-next/{file}")
        remote(f"sudo rm -f /etc/matrix-next/{file}")
        if code:
            no(f"nothing changed: {text[-300:]}")
    target = state.get("page")
    if not target and page.released().get("kind") == "page":
        target = json.loads(asked(f"sudo cat /etc/matrix-next/service.of-{old}.json"))["page"]
    if target and page.source(target) != page.source(page.live_page()):
        if live_config().get("component_updates"):
            page.alone(target, page.live_page())
        elif page.switch(target, "back-page-" + time.strftime("%m%d%H%M%S"), busy=True):
            no("page return failed")
        page.remember(state)
    config, candidate = returned(state)
    if not remote(f"sudo test -e {config['page']}/{LIST}")[0] and LIST not in page_reader(state["before"]):
        no("the service before does not start with the page that is live: page.py back first")
    proof = page.return_proof(config, candidate)
    put(candidate, f"service.of-{old}.json")
    code, text = remote(f"sudo systemd-run --quiet --pipe --wait --collect bash {KIT}/back.sh {old} {new} --busy", proof)
    print(text)
    if code:
        no(f"back.sh ended with {code}; 9 means an upload is near, repeat in three minutes")
    remaining = switchable(state).intersection(config)
    page.remember({"commit": state["before"], **({"switches": sorted(remaining)} if remaining else {})})
    step("BACK on " + old)


def setting(name, change, minutes, busy=False, near=lambda: None):
    """One changed service.json for the program that runs. The host refuses it when the file changed meanwhile.
    BUSY does not wait for running turns, only, for these minutes, for what the host refuses and what then changed nothing."""
    was = asked("sudo sha256sum /etc/matrix-next/service.json").split()[0]
    current = live_config()
    candidate = change(current)
    prove = page.return_proof if busy and name.startswith(("off-", "undo-")) else page.worker_proof
    prove(current, candidate)
    put(candidate, f"service.set-{name}.json")

    def switch():
        near()
        code, text = remote(f"sudo systemd-run --quiet --pipe --wait --collect bash {KIT}/setting.sh {name} {was}" + " --busy" * busy, prove(current, candidate))
        print(text)
        return code
    if not busy:
        return page.when_quiet(switch, minutes)
    end = time.time() + minutes * 60
    while (code := switch()) in (2, 9) and time.time() < end:
        time.sleep(15)
    if code:
        no(f"setting.sh ended with {code}; 9 means an upload is near, repeat in three minutes")


def opened(config, values):
    if there := sorted(set(values) & set(config)):
        no(f"already in the settings: {there}")
    return {**config, **values}


def closed(config, names):
    if missing := sorted(set(names) - set(config)):
        no(f"not in the settings: {missing}")
    return {k: v for k, v in config.items() if k not in names}


def note(state, names):
    """The release before may not know these settings, so the way back takes them out."""
    of = state if state.get("kind") == "service" else state.get("under") or no("no service release is known that these settings belong to")
    of["added"] = sorted(names)
    page.remember(state)


def turn_on(values, minutes):
    state = page.released()
    if NO_RETURN & set(values):
        can_return(under()["old"], returned(under())[1], values)
    before, old = page.before_change(), under().get("added", [])
    stamp = time.strftime("%m%d%H%M%S")
    setting(f"on-{stamp}", lambda config: opened(config, values), minutes, near=before.again)
    note(state, {*old, *values})
    try:
        bad = page.healthy(page.local(live_config()["page"]), before)
    except (Exception, SystemExit) as error:      # a check that cannot be made is red too
        bad = [f"check failed: {error!r}"]
    page.unproven(bad)
    if bad:
        print("FAULTS", *bad, sep="\n  ")
        turn_off(list(values))
        no("the settings are as before")
    step("on and healthy: " + " ".join(values))


def turn_off(names):
    state = page.released()
    if strange := sorted(set(names) - switchable(state)):
        no(f"not turned on with this tool: {strange}")
    setting(f"off-{time.strftime('%m%d%H%M%S')}", lambda config: closed(config, names), 0, busy=True)
    record = state.get("under") or state
    for key in ("added", "switches"):
        if key in record:
            record[key] = sorted(set(record[key]) - set(names))
    page.remember(state)
    step("off: " + " ".join(names))


# What a candidate of share.py can change.
ACCOUNTS = {"accounts", "plugins", "provider_kinds", "shared_provider_machines", "pi_openai", "display_names"}


def accounts(wanted, made, minutes):
    """A candidate of install/paid/share-providers/share.py, made from the settings that are live. MADE is its record of them."""
    was = live_config()
    if made != sharing().made_from(was, wanted):
        no("this candidate was not made from the settings that are live now. Copy those and run share.py again")
    if other := sorted(name for name in was.keys() | wanted.keys() if name not in ACCOUNTS and was.get(name) != wanted.get(name)):
        no(f"more than accounts would change: {other}")
    keeps_return(was, wanted, under()["before"])

    def replaced(new, old):
        return lambda config: new if config == old else no("the settings changed meanwhile")
    before, stamp = page.before_change(), time.strftime("%m%d%H%M%S")
    setting(f"accounts-{stamp}", replaced(wanted, was), minutes, near=before.again)
    try:
        bad = page.healthy(page.local(was["page"]), before)
    except (Exception, SystemExit) as error:      # a check that cannot be made is red too
        bad = [f"check failed: {error!r}"]
    page.unproven(bad)
    if bad:
        print("FAULTS", *bad, sep="\n  ")
        undo_accounts(stamp, was, wanted, minutes)
        no("the accounts are as before")
    step("the accounts are live")


def undo_accounts(stamp, was, wanted, minutes):
    """Back to WAS, also while somebody works. As with `off`, a running turn goes on in its worker and a waiting prompt
    stays in the ledger. The kind of a new package stays, so that a session started meanwhile is still known."""
    old = {**was, "provider_kinds": {**wanted["provider_kinds"], **was["provider_kinds"]}}
    name = f"undo-accounts-{stamp}"
    try:
        setting(name, lambda config: old if config == wanted else no("the settings changed meanwhile"), minutes, busy=True)
    except (Exception, SystemExit) as error:
        try:
            now = live_config()
        except (Exception, SystemExit):
            now = None
        state = ("THE FAULTY ACCOUNTS ARE STILL LIVE" if now == wanted else
                 "the settings from before are in place, but not known to be healthy" if now == old else
                 "NOT KNOWN WHICH SETTINGS ARE LIVE")
        no(f"{state}: the way back failed ({error}). See setting.sh above. A cut step needs recover.sh on the host, "
           f"and service.set-{name}.json there holds the settings from before")


def under():
    state = page.released()
    return state if state.get("kind") == "service" else state.get("under") or no("no service release is known that can be taken back")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    does = parser.add_subparsers(dest="do", required=True)
    one = does.add_parser("build")
    one.add_argument("rev")
    one.add_argument("--plain", action="store_true", help="build without the release dependency layer")
    one.add_argument("--thin", action="store_true")
    one.add_argument("--upload", help="pinned standalone uploader store output")
    one.add_argument("--session", metavar="DIRECTORY", help="a staged session Pack of this commit; without it the Pack that runs stays")
    one.add_argument("--base", metavar="REV", help="the page that goes live before this, so that both can be built at once")
    one.add_argument("--read", nargs="*", default=[])
    one.add_argument("--full", action="store_true", help="careful lane: every native test too")
    more = does.add_parser("test")
    more.add_argument("id")
    more.add_argument("--full", action="store_true")
    does.add_parser("repack").add_argument("id")
    does.add_parser("back")
    does.add_parser("workers", help="verify workers and print fresh observations for the host kit")
    on = does.add_parser("on")
    on.add_argument("--wait", type=int, default=15, help="minutes")
    on.add_argument("values", nargs="+", metavar="NAME=VALUE")
    does.add_parser("off").add_argument("names", nargs="+")
    rows = does.add_parser("accounts", help="put a candidate of share.py live")
    rows.add_argument("candidate", type=Path)
    rows.add_argument("--wait", type=int, default=15, help="minutes")
    two = does.add_parser("live")
    two.add_argument("id")
    two.add_argument("--wait", type=int, default=15, help="minutes")
    two.add_argument("--hide-projects", metavar="MACHINE", help="take the projects of this Machine out of the settings with the same restart")
    two.add_argument("--set", nargs="*", default=[], metavar="PATH=VALUE", help="other values with the same restart; the way back restores them")
    two.add_argument("--worker-override", metavar="MACHINE=GENERATION",
                     help="log and allow only this specific worker shortfall for this service release")
    two.add_argument("--rolling", action="store_true", help="only after independent acceptance and coordinator approval")
    two.add_argument("--unit", choices=["matrix-next-upload.service"], help="this unit differs from the one that runs, and you have read the difference")
    a = parser.parse_args()
    if a.do == "workers":
        import workers
        try:
            workers.pins(KEEP)
        except ValueError as error:
            no(str(error))
        print(page.worker_proof(live_config()), end="")
    elif a.do == "build":
        build(a.rev, a.read, a.base, a.full, a.thin, a.upload, a.plain, a.session)
    elif a.do == "back":
        with page.locked("back to the service before"):
            back(under())
    elif a.do == "on":
        with page.locked("new settings"):
            turn_on({n: json.loads(v) for n, v in (x.split("=", 1) for x in a.values)}, a.wait)
    elif a.do == "accounts":
        with page.locked("new accounts"):
            made = Path(f"{a.candidate}.from")
            accounts(json.loads(a.candidate.read_text()), json.loads(made.read_text()) if made.exists() else None, a.wait)
    elif a.do == "off":
        with page.locked("settings off"):
            turn_off(a.names)
    elif a.do == "repack":
        repack(a.id)
    elif a.do == "test":
        again(a.id, a.full)
    else:
        with page.locked(f"service release {a.id}"):
            live(a.id, a.wait, a.hide_projects, {p: json.loads(v) for p, v in (x.split("=", 1) for x in a.set)}, a.unit, a.rolling, a.worker_override)
