#!/usr/bin/env python3
"""Release only the page of the new Matrix. Run on Hawk inside `nix develop`.

  page.py build REV [--base REV]   build and try the page (--base after a full release, which leaves no commit on the host)
  page.py live ID                  publish, copy, switch and check; goes back by itself when a check is red
  page.py back                     the previous page, with all other settings as they are now

The service keeps its program, its release and its Machine. Only the field `page` of service.json changes, by the
installed setting.sh: it locks, checks the file it replaces, restarts and restores the old file if the service is not healthy.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
INSTALL = HERE.parent / "install"
KEEP = Path.home() / ".local/state/matrix-next-pages"
PAGES = "/opt/matrix-next/pages"
KIT = "/var/tmp/matrix-next-sixteenth-tools"
SITE, BUNDLE, LOCAL = "https://next.stormbird.xyz", "https://matrix-app.stormbird.xyz", "https://localhost:34871"
SMOKE = ["chromium-desktop releaseSmoke", "chromium-phone releaseSmoke", "chromium-phone longAway", "chromium-phone typeAfterSend", "chromium-phone switched"]
# The web build and the adapter read nothing else. Generated contracts belong to the service, so they are not here.
PAGE = re.compile(r"(web|next/gui|next/release|tests|docs)/|next/install/([\w-]+-guard\.(ts|js)|machines-navigation\.ts|assemble\.py|adapter\.sh)$"
                  r"|next/install/bundle/(start|worker)\.js$|tools/provider-marks\.ts$|.*\.md$")
CAREFUL = re.compile(r"log-?in|sign-?(in|out)|account|claude|auth|device-?proof", re.I)
GROWS = ("log ", "attempts ", "service_begin ", "service_end ", "service_ops ")
started = time.time()


def no(why):
    sys.exit("refused: " + why)


def step(text):
    print(f"[{time.strftime('%T', time.gmtime())} +{time.time() - started:.0f}s] {text}", flush=True)


def run(*args, **more):
    return subprocess.run([str(a) for a in args], check=True, text=True, stdout=subprocess.PIPE, **more).stdout.strip()


def remote(command, stdin=None):
    """One command as root on the host. Returns the exit code and the output."""
    done = subprocess.run(["ssh", "-o", "BatchMode=yes", "ovh", command], input=stdin, text=True, stdout=subprocess.PIPE)
    return done.returncode, done.stdout.strip()


def asked(command, stdin=None):
    code, out = remote(command, stdin)
    return out if code == 0 else no(f"{command.split()[1]} on the host ended with {code}: {out[-300:]}")


def outside(paths):
    """The changed files that make this more than a page release."""
    return [p for p in paths if not PAGE.match(p) or (not p.startswith(("tests/", "docs/")) and CAREFUL.search(p))]


def live_page():
    return asked("sudo jq -er .page /etc/matrix-next/service.json")


def beside(page, name):
    """What `live` wrote next to a page. A page inside a full release has nothing."""
    return asked(f"sudo cat {Path(page).parent}/{name}") if page.startswith(PAGES + "/") else None


def local(page):
    return KEEP / Path(page).parent.name / "page" if page.startswith(PAGES + "/") else Path(page)


def build(rev, base):
    rev = run("git", "rev-parse", rev + "^{commit}")
    was = live_page()
    base = beside(was, "commit") or base or no("the live page comes from a full release, name its commit with --base")
    run("git", "merge-base", "--is-ancestor", base, rev)
    changed = run("git", "diff", "--name-only", "--no-renames", base, rev).splitlines()
    if bad := outside(changed):
        no("more than the page changed: " + " ".join(bad))
    out = KEEP / rev[:12]
    if out.exists():
        no(f"{out} exists")
    out.mkdir(parents=True)
    step(f"{len(changed)} files changed since {base[:12]}, all page code")
    where = f"git+file:///home/draven/columbus/matrix?rev={rev}&allRefs=1#cowboy-web"
    web = run("ssh", "falcon", f"cd columbus/matrix && git fetch -q origin && nix build --no-link --print-out-paths '{where}'")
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
    step(f"assembled, {len(kept)} earlier generations kept")
    tests = HERE.parents[1] / "tests/session-choice"
    (tests / "node_modules").mkdir(exist_ok=True)
    if not (tests / "node_modules/playwright").exists():
        (tests / "node_modules/playwright").symlink_to(os.environ["MATRIX_VISUAL_PLAYWRIGHT"] + "/playwright")
    env = dict(os.environ, PAGE=str(out / "local"), PAGE_BEFORE=str(local(was)), BUNDLE_TEST="1", ROUNDS="1",
               FONTCONFIG_FILE=os.environ["MATRIX_VISUAL_FONTS"])
    subprocess.run(["node", tests / "select.mts", "--exact", *SMOKE], env=env, check=True)
    (out / "tried").touch()
    run("chmod", "-R", "u+w", out / "local")
    shutil.rmtree(out / "local")
    step(f"built and tried: page.py live {rev[:12]}")


def publish(out, old):
    """Everything is uploaded, so no old file can go. Read back what is new and some of what was there."""
    sys.path.insert(0, str(INSTALL / "bundle"))
    import publish as tool
    from urllib.error import HTTPError
    look = tool.verify

    def verify(origin, site, hashes):
        have = {"assets/" + f.name for f in (old / "assets").iterdir()}
        some = {k: v for i, (k, v) in enumerate(sorted(hashes.items())) if k not in have or i % 50 == 0}
        for pause in (0, 20, 60, None):
            try:
                time.sleep(pause or 0)
                look(origin, site, some)
                return step(f"{len(some)} of {len(hashes)} public files read back")
            except (HTTPError, TimeoutError) as error:
                if pause is None:
                    raise
                print("again:", error, flush=True)
    tool.verify = verify
    os.environ.update(CLOUDFLARE_AUTH_PROFILE="draven", WRANGLER_SEND_METRICS="false")
    os.chdir(KEEP)      # .published-assets.json, the receipt that this Worker is ours
    sys.argv = ["publish", BUNDLE, SITE, str(out / "page")]
    tool.main()


def switch(page, name, busy=False):
    """Name another page in the file that is live now. Every other value stays."""
    was = asked(f"sudo python3 -I - {page} /etc/matrix-next/service.set-{name}.json", """
import hashlib, json, os, sys
data = open("/etc/matrix-next/service.json", "rb").read()
config = dict(json.loads(data), page=sys.argv[1])
with open(os.open(sys.argv[2], os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w") as f:
    f.write(json.dumps(config, indent=1) + "\\n")
print(hashlib.sha256(data).hexdigest())
""")
    code, out = remote(f"sudo systemd-run --quiet --pipe --wait --collect bash {KIT}/setting.sh {name} {was}" + " --busy" * busy)
    print(out)
    if code in (2, 9):
        remote(f"sudo rm /etc/matrix-next/service.set-{name}.json")
    return code


def counts():
    remote(f"sudo bash {KIT}/look.sh")      # a fresh copy to count
    rows = asked(f"sudo python3 -I {KIT}/counts.py").splitlines()
    return {k: int(v) for k, v in (r.rsplit(" ", 1) for r in rows if r.startswith(GROWS))}


def healthy(page, before):
    """What a person would notice. Returns the faults."""
    curl = lambda path: subprocess.run(["curl", "-sS", "-m", "20", "--compressed", SITE + path], capture_output=True).stdout
    bad = [f"{path} is another file" for path, file in (("/", "index.html"), ("/sw.js", "sw.js")) if curl(path) != (page / file).read_bytes()]
    health = json.loads(curl("/healthz") or "{}")
    if health.get("blocked") is not False or any(health.get("machine_away_since_ms", {"?": 1}).values()):
        bad.append(f"health {health}")
    after = counts()
    bad += [f"{k}: {v} before, {after.get(k)} now" for k, v in before.items() if after.get(k, 0) < v]
    if subprocess.run(["node", HERE / "look.mts", SITE]).returncode:
        bad.append("the page does not open")
    return bad


def live(name, minutes):
    out = KEEP / name
    if not (out / "tried").exists():
        no("this page was not built and tried")
    was = (out / "was").read_text().strip()
    if live_page() != was:
        no("another page is live than the one this was built on")
    publish(out, local(was))
    there = f"{PAGES}/{name}"
    asked(f"sudo mkdir -p {there}")
    old = was if was.startswith("/opt/") else asked(f"sudo readlink -f {was}")
    run("rsync", "-rc", "--chmod=D755,F644", "--chown=root:root", "--rsync-path=sudo rsync", f"--copy-dest={Path(old).parent}",
        out / "page", out / "commit", out / "was", f"ovh:{there}/")
    sums = "".join(f"{hashlib.sha256(f.read_bytes()).hexdigest()}  {f.relative_to(out)}\n" for f in (out / "page").rglob("*") if f.is_file())
    asked(f"cd {there} && sudo sha256sum -c --quiet -", sums)
    before = counts()
    step("page is on the host, waiting for a moment without a running turn")
    end = time.time() + minutes * 60
    while True:
        code, text = remote(f"sudo python3 -IB {KIT}/window.py")
        # Leave room before the hourly upload for a way back.
        if code == 0 and int(text.split()[-2]) > 600 and remote(f"sudo bash {KIT}/look.sh")[0] == 0:
            code = switch(f"{there}/page", f"page-{name}-{time.strftime('%H%M%S')}")
            if code == 0:
                break
            if code not in (2, 9):
                no(f"setting.sh ended with {code}, see its last line for what is live")
        if time.time() > end:
            no("no quiet moment, nothing was switched")
        time.sleep(15)
    step("LIVE, checking")
    try:
        bad = healthy(out / "page", before)
    except (Exception, SystemExit) as error:      # a check that cannot be made is red too
        bad = [f"check failed: {error!r}"]
    if bad:
        print("FAULTS", *bad, sep="\n  ")
        back()
        sys.exit(1)
    step("live and healthy")


def back():
    page = live_page()
    was = beside(page, "was") or no("the live page comes from a full release, use its own way back")
    if code := switch(was, "back-" + time.strftime("%m%d%H%M%S"), busy=True):
        no(f"setting.sh ended with {code}; 9 means an upload is near, repeat in three minutes")
    if live_page() != was:
        no("the host names another page")
    step("BACK on " + was)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    does = parser.add_subparsers(dest="do", required=True)
    one = does.add_parser("build")
    one.add_argument("rev")
    one.add_argument("--base")
    two = does.add_parser("live")
    two.add_argument("id")
    two.add_argument("--wait", type=int, default=15, help="minutes")
    does.add_parser("back")
    a = parser.parse_args()
    build(a.rev, a.base) if a.do == "build" else live(a.id, a.wait) if a.do == "live" else back()
