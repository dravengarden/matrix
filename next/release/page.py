#!/usr/bin/env python3
"""Release only the page of the new Matrix. Run on Hawk inside `nix develop`.

  page.py build REV [--base REV]   build and try the page (--base after a full release, which leaves no commit on the host)
  page.py live ID                  publish, copy, switch and check; goes back by itself when a check is red
  page.py back                     the previous page, with all other settings as they are now

The service keeps its program, its release and its Machine. Only the field `page` of service.json changes, by the
installed setting.sh: it locks, checks the file it replaces, restarts and restores the old file if the service is not healthy.
"""
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from kit import faults
from kit.availability import ready
from kit.counts import BROKEN, NAMED

INSTALL = HERE.parent / "install"
KEEP = Path.home() / ".local/state/matrix-next-pages"
PAGES = "/opt/matrix-next/pages"
KIT = "/opt/matrix-next/kit"
STATE = "/opt/matrix-next/released.json"
LOCK = Path("/srv/storage/fast0/agent/tmp/new-service/live-lock")
SITE, BUNDLE, LOCAL = "https://next.stormbird.xyz", "https://matrix-app.stormbird.xyz", "https://localhost:34871"
SMOKE = ["chromium-desktop releaseSmoke", "chromium-phone releaseSmoke", "chromium-phone longAway", "chromium-phone typeAfterSend", "chromium-phone switched"]
# The web build and the adapter read nothing else. Generated contracts belong to the service, so they are not here.
PAGE = re.compile(r"(web|next/gui|next/release|tests|docs)/|next/install/([\w-]+-guard\.(ts|js)|machines-navigation\.ts|assemble\.py|adapter\.sh)$"
                  r"|next/install/bundle/((start|worker)\.js|release\.py)$|next/install/test_bundle\.py$|tools/provider-marks\.ts$|.*\.md$")
CAREFUL = re.compile(r"log-?in|sign-?(in|out)|account|claude|auth|device-?proof", re.I)
# It only shows a browser. No session runs there, so its absence says nothing about a release.
SPARE = {"ovh-browser-01"}
started = time.time()


def no(why):
    sys.exit("refused: " + why)


def step(text):
    print(f"[{time.strftime('%T', time.gmtime())} +{time.time() - started:.0f}s] {text}", flush=True)


def run(*args, **more):
    return subprocess.run([str(a) for a in args], check=True, text=True, stdout=subprocess.PIPE, **more).stdout.strip()


def remote(command, stdin=None):
    """One command as root on the host. Returns the exit code and the output."""
    done = subprocess.run(["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15", "-o", "ServerAliveInterval=10", "-o", "ServerAliveCountMax=3", "ovh", command], input=stdin, text=True, stdout=subprocess.PIPE)
    return done.returncode, done.stdout.strip()


def asked(command, stdin=None):
    code, out = remote(command, stdin)
    return out if code == 0 else no(f"{command.split()[1]} on the host ended with {code}: {out[-300:]}")


def outside(paths, read=()):
    """The changed files that make this more than a page release."""
    return [p for p in paths if p not in read and (not PAGE.match(p) or not p.startswith(("tests/", "docs/")) and CAREFUL.search(p))]


def live_page():
    return asked("sudo jq -er .page /etc/matrix-next/service.json")


def released():
    """The commit that is live, and what the last release changed."""
    code, text = remote(f"cat {STATE}")
    if code == 0:
        return json.loads(text)
    page = live_page()
    return {"commit": beside(page, "commit"), "kind": "page"}


def remember(state):
    asked(f"sudo rm -f {STATE} && sudo install -m 644 /dev/stdin {STATE}", json.dumps(state) + "\n")


@contextmanager
def locked(what):
    """One change on live at a time (fast-lane.md). Somebody else's lock is never removed."""
    while True:
        try:
            LOCK.mkdir()
            break
        except FileExistsError:
            who = (LOCK / "who").read_text().strip() if (LOCK / "who").exists() else "unknown"
            step(f"waiting for the live lock of: {who}")
            time.sleep(60)
    try:
        (LOCK / "who").write_text(f"release tool, {what}, since {time.strftime('%FT%TZ', time.gmtime())}\n")
        run("rsync", "-rc", "--delete", "--exclude=release.py", "--exclude=__pycache__", "--chmod=D755,F644", "--chown=root:root",
            "--rsync-path=sudo rsync", f"{HERE}/kit/", INSTALL / "page_switch.py", INSTALL / "check-pages.py",
            INSTALL / "upload_switch.py", f"ovh:{KIT}/")
        code, left = remote(f"sudo python3 -IB {KIT}/leftovers.py")
        if code or left:
            step(left or f"leftovers.py ended with {code}, look for old copies of the ledger")
        yield
    finally:
        shutil.rmtree(LOCK)


SLOT = re.compile(r"/[a-zA-Z0-9_./-]+/([a-f0-9]{64})/payload")


def source(page):
    seen = set()
    while SLOT.fullmatch(page):
        if page in seen:
            no("cyclic page source")
        seen.add(page)
        page = asked(f"sudo cat {Path(page).parent}/source")
        if not re.fullmatch(r"/[a-zA-Z0-9_./+-]+", page) or ".." in Path(page).parts:
            no("invalid page source")
    return page


def beside(page, name):
    """What `live` wrote next to a page. A page inside a full release has nothing."""
    page = source(page)
    return asked(f"sudo cat {Path(page).parent}/{name}") if page.startswith(PAGES + "/") else None


def local(page):
    if slot := SLOT.fullmatch(page):
        # The shell is from source, but the file list includes later open tabs.
        source(page)
        copy = KEEP / ("effective-" + slot[1])
        if not copy.exists():
            with tempfile.TemporaryDirectory(dir=KEEP) as scratch:
                run("rsync", "-rc", "--rsync-path=sudo rsync", f"ovh:{page}/", scratch)
                run("python3", "-B", INSTALL / "check-pages.py", scratch)
                Path(scratch).rename(copy)
        return copy
    return KEEP / Path(page).parent.name / "page" if page.startswith(PAGES + "/") else Path(page)


def build(rev, base, read=(), here=False):
    rev = run("git", "rev-parse", rev + "^{commit}")
    was = live_page()
    base = base or released()["commit"] or no("the live page comes from a full release, name its commit with --base")
    run("git", "merge-base", "--is-ancestor", base, rev)
    changed = run("git", "diff", "--name-only", "--no-renames", base, rev).splitlines()
    if bad := outside(changed, read):
        no("more than the page changed: " + " ".join(bad))
    out = KEEP / rev[:12]
    if out.exists():
        no(f"{out} exists")
    out.mkdir(parents=True)
    step(f"{len(changed)} files changed since {base[:12]}, all page code")
    if here:
        web = run("nix", "build", "--no-link", "--print-out-paths", "--cores", "8", "--option", "substituters", "https://cache.nixos.org",
                  f"git+file://{HERE.parents[1]}?rev={rev}&allRefs=1#cowboy-web")
    else:
        where = f"git+file:///home/draven/columbus/matrix?rev={rev}&allRefs=1#cowboy-web"
        web = run("ssh", "falcon", f"cd columbus/matrix && flock .git/release-fetch git fetch -q origin && nix build --no-link --print-out-paths '{where}'")
    run("nix-store", "-r", web, "--add-root", out / "web")
    step("web " + web)
    with tempfile.TemporaryDirectory() as t:
        t = Path(t)
        subprocess.run(f"git archive {rev} next | tar -x -C {t}", shell=True, check=True)
        run("bash", t / "next/install/adapter.sh", t / "next/gui", t / "adapter.js")
        (t / "guard.js").write_text("".join((t / "next/gui" / f"{n}-worker.js").read_text() for n in ("push", "off")))
        now = int(time.time())
        for name, origin in (("page", BUNDLE), ("local", LOCAL)):
            run("python3", "-B", t / "next/install/assemble.py", "--bundle", origin, web, t / "adapter.js", out / name, now, t / "guard.js", local(was))
            run("python3", "-B", t / "next/install/check-pages.py", out / name)
    kept = json.loads((local(was) / ".bundle-history").read_text())[:30]
    if lost := {n for names in kept for n in names} - {f.name for f in (out / "page/assets").iterdir()}:
        no(f"{len(lost)} files of open tabs are missing")
    (out / "commit").write_text(rev + "\n")
    (out / "was").write_text(was + "\n")
    (out / "base").write_text(base + "\n")
    step(f"assembled, {len(kept)} earlier generations kept")
    tests = HERE.parents[1] / "tests/session-choice"
    (tests / "node_modules").mkdir(exist_ok=True)
    if not (tests / "node_modules/playwright").exists():
        (tests / "node_modules/playwright").symlink_to(os.environ["MATRIX_VISUAL_PLAYWRIGHT"] + "/playwright")
    env = dict(os.environ, PAGE=str(out / "local"), PAGE_BEFORE=str(local(was)), BUNDLE_TEST="1", ROUNDS="1",
               FONTCONFIG_FILE=os.environ["MATRIX_VISUAL_FONTS"])
    # The asset server has a fixed port. A loopback of its own keeps other runs on this host away from it.
    alone = ["unshare", "-rn", "sh", "-c", 'ip link set lo up && exec "$@"', "sh"]
    subprocess.run([*alone, "node", tests / "select.mts", "--exact", *SMOKE], env=env, check=True)
    (out / "tried").touch()
    run("chmod", "-R", "u+w", out / "local")
    shutil.rmtree(out / "local")
    step(f"built and tried: page.py live {rev[:12]}")


# The publisher's own check, run on ovh. It reads there what a browser gets, in seconds, while a slow line of this host cuts
# large files short and makes them look wrong.
CHECK = """
import json, sys
given = json.load(sys.stdin)
tool = {"__name__": "publish", "__file__": "/publish.py"}
exec(compile(given["code"], "publish.py", "exec"), tool)
try:
    tool["verify"](*given["what"])
except Exception as error:
    sys.exit(print(type(error).__name__, error, getattr(error, "url", "")) or 1)
"""


def publish(out, bundle=INSTALL / "bundle"):
    """Everything is uploaded, so no old file can go. Then every file is read back, until one whole pass is right."""
    sys.path.insert(0, str(bundle))
    import publish as tool
    given = {"code": (bundle / "publish.py").read_text()}

    def verify(*what):
        # For some seconds after it the edge still answers as before.
        for pause in (20, 60, 60, None):
            code, text = remote("nice -n 15 python3 -IBc " + shlex.quote(CHECK), json.dumps({**given, "what": what}))
            if code == 0:
                return step("every public file read back from ovh")
            print("again:", (text.strip().splitlines() or ["no answer"])[-1], flush=True)
            if pause is None:
                no("the public files are not right")
            time.sleep(pause)
    tool.verify = verify
    os.environ.update(CLOUDFLARE_AUTH_PROFILE="draven", WRANGLER_SEND_METRICS="false")
    os.chdir(KEEP)      # .published-assets.json, the receipt that this Worker is ours
    sys.argv = ["publish", BUNDLE, SITE, str(out / "page")]
    tool.main()


def alone(target, previous):
    digest = asked("sudo sha256sum /etc/matrix-next/service.json").split()[0]
    import shlex
    command = shlex.join(["bash", KIT + "/page.sh", target, digest, previous])
    result = asked(f"sudo systemd-run --quiet --pipe --wait --collect {command}").splitlines()[-1]
    if live_page() != result or source(result) != source(target):
        no("unexpected effective page")
    return result


def worker_proof(*configs, override=None, label=None):
    import workers
    return workers.check(KEEP, *configs, override=override, label=label)


def return_proof(*configs):
    try:
        return worker_proof(*configs)
    except (Exception, SystemExit) as error:
        print("WARNING: worker check failed during return, continuing:", error, file=sys.stderr)
        return "{}\n"


def switch(page, name, busy=False):
    """Name another page in the file that is live now. Every other value stays."""
    proof = return_proof() if busy else worker_proof()
    was = asked(f"sudo python3 -I - {page} /etc/matrix-next/service.set-{name}.json", """
import hashlib, json, os, sys
data = open("/etc/matrix-next/service.json", "rb").read()
config = dict(json.loads(data), page=sys.argv[1])
with open(os.open(sys.argv[2], os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w") as f:
    f.write(json.dumps(config, indent=1) + "\\n")
print(hashlib.sha256(data).hexdigest())
""")
    code, out = remote(f"sudo systemd-run --quiet --pipe --wait --collect bash {KIT}/setting.sh {name} {was}" + " --busy" * busy, proof)
    print(out)
    if code in (2, 9):
        remote(f"sudo rm /etc/matrix-next/service.set-{name}.json")
    return code


def counts():
    # look.sh also reports busy (3) or writing (4) after a successful copy.
    if remote(f"sudo bash {KIT}/look.sh")[0] not in (0,3,4):
        no("cannot make a fresh copy")
    return json.loads(asked(f"sudo python3 -I {KIT}/counts.py --sessions"))


# The edge only says whether the service is well. The whole answer is for who asks on the host itself.
HEALTH = ("ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15", "-o", "LogLevel=ERROR", "ovh",
          "curl -sS -m 20 -w '%{stderr}%{http_code}' -H 'Host: " + SITE.removeprefix("https://") + "'"
          " http://$(sudo sed -n s/^NEXT_UPSTREAM=//p /etc/matrix-next/edge.env)/healthz")


AGAIN = 4       # more questions after an empty 503, with the pause of `faults` between them


def fetch(path):
    """What the service answers. An empty 503 is its own word: it is being stopped, or has no place left. One says nothing
    about a release, so this asks again for a short time, also while the edge finds no service (502). The last answer counts."""
    for look in range(AGAIN + 1):
        if look:
            time.sleep(faults.PAUSE)
        command = HEALTH if path == "/healthz" else ("curl", "-sS", "-m", "20", "--compressed", "-w", "%{stderr}%{http_code}", SITE + path)
        done = subprocess.run(command, capture_output=True)
        away = not done.stdout and done.stderr == b"503"
        fetch.turned_away += away and not look
        if not away and not (look and done.stderr == b"502"):
            return done.stdout
        if fetch.lasted:        # waited for once already
            return done.stdout
    fetch.lasted = True
    return done.stdout


fetch.turned_away, fetch.lasted = 0, False


def told():
    """The answer of /healthz, or None."""
    try:
        answer = json.loads(fetch("/healthz"))
    except ValueError:
        return None
    return answer if isinstance(answer, dict) and answer else None


# Of the service that runs now, since this second of the host. Not to be able to read it is not the same as nothing in it.
LOG = """id=$(systemctl show -p InvocationID --value matrix-next) && [ -n "$id" ] || exit 5
lines=$(sudo journalctl -q -o cat --no-pager --since @%d _SYSTEMD_INVOCATION_ID=$id) || exit 6
grep -aE '^(Dispatch|Machine recovery) ' <<< "$lines" || [ $? = 1 ]"""


def log(since):
    code, text = remote(f"bash -c {shlex.quote(LOG % since)}")
    return text.splitlines() if code == 0 else None


class Before(dict):
    """The counts before the change, and everything that is broken already. The copy, the service and its log each know some."""
    def __init__(self, rows):
        super().__init__(rows)
        self.again()

    def again(self):
        """Once more right before the switch, which may have waited for hours."""
        now = int(asked("date +%s"))
        self.since, health, lines = now, told(), log(now - 60)
        if health is None or lines is None:
            no("/healthz or the log cannot be read, nothing was switched")
        self.faults = faults.Before(health, broken_in(self), lines)


def broken_in(rows):
    return [name for name, row in rows.items() if row and BROKEN in row]


def before_change():
    return Before(counts())


def lost(before, after):
    for session, prior in before.items():
        if prior and prior.get(BROKEN) == NAMED:
            continue
        if session in after and after[session] is None:
            continue
        if prior is None:
            yield f"{session}: deletion record lost"
        elif session not in after:
            yield f"{session}: disappeared without deletion"
        else:
            for table, n in prior.items():
                if table != BROKEN and after[session].get(table, 0) < n:
                    yield f"{session}: fewer rows in {table}"


def first_answer():
    """One answer may be missed right after a switch. A service that gives none in the time of `settled` is a fault."""
    for look in range(faults.LOOKS):
        if look:
            time.sleep(faults.PAUSE)
        if health := told():
            return health
    return {}


def rolling_ready(health):
    # switch.sh has verified the original work. Do not undo that decision
    # solely for a sleeping laptop or an absent secondary Machine.
    rows = health.get("machine_away_since_ms")
    return (health.get("blocked") is False and isinstance(rows, dict)
            and all(since is None or type(since) is int and since > 0 for since in rows.values())
            and any(since is None and name != "portable" for name, since in rows.items()))


UNKNOWN = "unknown: "


def left_out(before):
    """New faults of the dispatcher, and what could not be seen."""
    was = getattr(before, "faults", None) or faults.Before(sessions=broken_in(before))
    new, unknown, told_only = faults.settled(told, lambda: log(getattr(before, "since", 0)), was, time.sleep)
    for line in told_only:
        step("WARNING " + line)
    return new + [UNKNOWN + text for text in unknown]


def healthy(page, before, *, rolling=False):
    """What a person would notice. Returns the faults. The switch and its own stop are over by now."""
    fetch.turned_away, fetch.lasted = 0, False
    bad = [f"{path} is another file" for path, file in (("/", "index.html"), ("/sw.js", "sw.js")) if fetch(path) != (page / file).read_bytes()]
    health = first_answer()
    rows = health.get("machine_away_since_ms")
    if isinstance(rows, dict):
        health["machine_away_since_ms"] = {name: since for name, since in rows.items() if name not in SPARE}
    if not (rolling_ready(health) if rolling else ready(health)):
        bad.append(f"health {health}")
    bad.extend(left_out(before))
    bad.extend(lost(before, counts()))
    opened = subprocess.run(["node", HERE / "look.mts", SITE, str(faults.PAUSE)]).returncode
    if opened == 3:     # it opens, after an empty 503
        fetch.turned_away += 1
    elif opened:
        bad.append("the page does not open")
    if fetch.lasted or fetch.turned_away > 1:
        bad.append(UNKNOWN + "the service turned requests away more than once, so somebody else stopped it or it is full")
    return bad


def live(name, minutes, hot=False):
    out = KEEP / name
    if not (out / "tried").exists():
        no("this page was not built and tried")
    # The upload to the static host calls it. The development shell has none.
    if not shutil.which("wrangler"):
        os.environ["PATH"] += ":" + run("nix", "build", "--no-link", "--print-out-paths", "--inputs-from", HERE.parents[1], "nixpkgs#wrangler").splitlines()[-1] + "/bin"
    was = (out / "was").read_text().strip()
    if live_page() != was:
        no("another page is live than the one this was built on")
    state = released()
    base = state["commit"]
    # The service below stays the one that `service.py back` can take back, also under this page.
    under = state if state.get("kind") == "service" else state.get("under")
    if base and (out / "base").exists() and base != run("git", "rev-parse", (out / "base").read_text().strip()):
        no("this was built on another release than the one that is live")
    publish(out)
    there = f"{PAGES}/{name}"
    asked(f"sudo mkdir -p {there}")
    old = was if was.startswith("/opt/") else asked(f"sudo readlink -f {was}")
    run("rsync", "-rc", "--chmod=D755,F644", "--chown=root:root", "--rsync-path=sudo rsync", f"--copy-dest={Path(old).parent}",
        out / "page", out / "commit", out / "was", f"ovh:{there}/")
    sums = "".join(f"{hashlib.sha256(f.read_bytes()).hexdigest()}  {f.relative_to(out)}\n" for f in (out / "page").rglob("*") if f.is_file())
    asked(f"cd {there} && sudo sha256sum -c --quiet -", sums)
    before = before_change()
    if hot:
        before.again()
        alone(f"{there}/page", was)
    else:
        step("page is on the host, waiting for a moment without a running turn")

        def change():
            before.again()
            return switch(f"{there}/page", f"page-{name}-{time.strftime('%H%M%S')}")
        when_quiet(change, minutes)
    remember({"commit": (out / "commit").read_text().strip(), "kind": "page", "before": base, "under": under, "alone": hot,
              **({"switches": state["switches"]} if not under and state.get("switches") else {})})
    check_or_back(out / "page", before)


def when_quiet(change, minutes):
    """Do it as soon as nobody works and the hourly upload leaves room for a way back."""
    end = time.time() + minutes * 60
    while True:
        code, text = remote(f"sudo python3 -IB {KIT}/window.py")
        if code == 0 and int(text.split()[-2]) > 600 and remote(f"sudo bash {KIT}/look.sh")[0] == 0 and not remote(f"sudo python3 -IB {KIT}/signins.py")[0]:
            code = change()
            if code == 0:
                return step("LIVE, checking")
            if code not in (2, 9):
                no(f"the switch ended with {code}, see its last line for what is live")
        if time.time() > end:
            no("no quiet moment, nothing was switched")
        time.sleep(15)


def unproven(bad):
    """Nothing is known to be wrong, and something could not be seen. That is no reason to go back, and not healthy either."""
    if bad and all(text.startswith(UNKNOWN) for text in bad):
        no("LIVE, and not known to be healthy: " + "; ".join(bad) + ". Look at it, then keep it or go back")


def check_or_back(page, before, *, rolling=False):
    try:
        bad = healthy(page, before, rolling=rolling)
    except (Exception, SystemExit) as error:      # a check that cannot be made is red too
        bad = [f"check failed: {error!r}"]
    unproven(bad)
    if bad:
        print("FAULTS", *bad, sep="\n  ")
        if rolling:
            no("rolling service already switched; inspect before any further action")
        back()
        sys.exit(1)
    step("live and healthy")


def back():
    state = released()
    if state.get("kind") == "service":
        import service
        return service.back(state)
    if state.get("kind") != "page":
        no("the last release was taken back already")
    page = live_page()
    was = beside(page, "was") or no("the live page comes from a full release, use its own way back")
    if state.get("alone"):
        was = alone(was, page)
    elif code := switch(was, "back-" + time.strftime("%m%d%H%M%S"), busy=True):
        no(f"setting.sh ended with {code}; 9 means an upload is near, repeat in three minutes")
    if live_page() != was:
        no("the host names another page")
    under = state.get("under")
    remember(under if under and under["commit"] == state.get("before") else {"commit": state.get("before") or beside(was, "commit"), **({"under": under} if under else {}),
              **({"switches": state["switches"]} if not under and state.get("switches") else {})})
    step("BACK on " + was)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    does = parser.add_subparsers(dest="do", required=True)
    one = does.add_parser("build")
    one.add_argument("rev")
    one.add_argument("--base")
    one.add_argument("--read", nargs="*", default=[], help="a file outside, or with a name of lane 3, that you have read")
    one.add_argument("--here", action="store_true", help="build on this host, while Falcon is not to be used")
    two = does.add_parser("live")
    two.add_argument("id")
    two.add_argument("--alone", action="store_true")
    two.add_argument("--wait", type=int, default=15, help="minutes")
    does.add_parser("back")
    a = parser.parse_args()
    if a.do == "build":
        build(a.rev, a.base, a.read, a.here)
    else:
        with locked(a.do + " page"):
            live(a.id, a.wait, a.alone) if a.do == "live" else back()
