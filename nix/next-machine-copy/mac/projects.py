"""The laptop's Machine beside the previous one: install, check and way back.

Everything lives under one private directory and one launchd label of its own.
Nothing here reads, stops or edits another program, a login or a keychain.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shlex
import shutil
import signal
import subprocess
import sys
import time

LABEL = "xyz.stormbird.matrix-next-machine"
MEMBERS = ("matrix-acp-worker", "next-machine-copy", "template.plist", "worker-generation")
PATH = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"


def document(old, registered, home):
    if (old.get("version") != 1 or not isinstance(old.get("workspaces"), list)
            or not isinstance(registered, list)):
        raise ValueError("expected a workspace export and a list of registered paths")
    offered = set()
    for item in old["workspaces"]:
        name, sep, path = item.partition("=")
        if not name.strip() or not sep or not path.startswith("/") or "/" in name:
            raise ValueError("invalid previous workspace")
        offered.add(path)
    entries = []
    home = home.resolve(strict=True)
    for path in sorted(registered):
        if path not in offered or not path.isprintable() or len(path.encode()) > 4096:
            raise ValueError("project absent from previous Machine")
        root = Path(path)
        if (not root.is_absolute() or str(root.resolve(strict=True)) != path
                or not root.is_dir() or root == home or root in home.parents
                or root.parent == Path("/") or root.parent == home.parent):
            raise ValueError("expected a canonical project directory")
        entries.append("root-" + hashlib.sha256(path.encode()).hexdigest()[:24] + "=" + path)
    if len(set(entries)) != len(entries):
        raise ValueError("duplicate project")
    revision = hashlib.sha256(json.dumps(entries).encode()).hexdigest()
    return dict(version=1, revision=revision, workspaces=entries)


def listed(paths, home):
    """The explicit start list. Each entry is one existing Git project."""
    for path in paths:
        if not (Path(path) / ".git").exists():
            raise ValueError("not a Git project: " + path)
    return document(dict(version=1, workspaces=["p=" + p for p in paths]), list(paths), home)


# launchd does not remove socket files after a crash or a power cut, and the
# Machine refuses names that exist. Remove one only when nobody answers on it.
LAUNCHER = r"""#!/bin/bash
set -euo pipefail
umask 077
root=@ROOT@
cd "$root"
program=$(cd current && pwd -P)
log=logs/machine.log
if [[ -f $log && $(stat -f %z "$log") -gt 5000000 ]]; then
    tail -c 500000 "$log" >logs/previous.log
    : >"$log"
fi
for socket in run/broker run/usage; do
    [[ -e $socket || -L $socket ]] || continue
    if [[ ! -S $socket || -L $socket ]] || /usr/bin/nc -zU "$root/$socket" 2>/dev/null; then
        echo "refused: $socket is in use" >&2
        exit 0
    fi
    rm -- "$socket"
done
token=()
if [[ ! -s state/machine-id ]]; then
    if [[ ! -s config/enroll.once ]]; then
        echo "refused: not registered" >&2
        exit 0
    fi
    token=(--enrollment-token-file "$root/config/enroll.once")
fi
export HOME=@HOME@ PATH=@PATH@ RUST_LOG=warn @EXTRA@
exec "$program/next-machine-copy" --no-browser --spawn-mode direct --max-sessions 4 \
    --controller-url @URL@ --service-id @SERVICE@ --machine-id @MACHINE@ \
    --worker-command "$program/matrix-acp-worker" \
    --desired-generation "$(cat "$program/worker-generation")" \
    --state-dir "$root/state" --worktree-root "$root/worktrees" \
    --workspace-config "$root/config/projects.json" \
    --socket "$root/run/broker" --provider-usage-socket "$root/run/usage" \
    ${token[@]+"${token[@]}"}
"""


def run(*command, check=True):
    done = subprocess.run(command, text=True, capture_output=True, timeout=60)
    if check and done.returncode:
        raise SystemExit("failed: " + " ".join(map(str, command[:3])) + "\n" + done.stderr.strip())
    return done


def write(path, data, mode=0o600):
    part = path.with_name(path.name + ".part")
    part.unlink(missing_ok=True)
    with os.fdopen(os.open(part, os.O_WRONLY | os.O_CREAT | os.O_EXCL, mode), "wb") as out:
        out.write(data if isinstance(data, bytes) else data.encode())
    part.replace(path)


def point(link, target):
    part = link.with_name(link.name + ".part")
    part.unlink(missing_ok=True)
    part.symlink_to(target)
    part.replace(link)


def until(test, seconds):
    end = time.monotonic() + seconds
    while not test():
        if time.monotonic() >= end:
            return False
        time.sleep(.2)
    return True


class Laptop:
    def __init__(self, home):
        self.home = home.resolve(strict=True)
        self.root = self.home / ".local/state/matrix-next"
        self.plist = self.home / "Library/LaunchAgents" / (LABEL + ".plist")
        gui = "gui/" + str(os.getuid())
        self.domain = gui if not run("launchctl", "print", gui, check=False).returncode \
            else "user/" + str(os.getuid())

    def pid(self):
        done = run("launchctl", "print", self.domain + "/" + LABEL, check=False)
        found = re.search(r"(?m)^\tpid = (\d+)$", done.stdout)
        return int(found[1]) if found else None

    def loaded(self):
        return not run("launchctl", "print", self.domain + "/" + LABEL, check=False).returncode

    def neighbours(self):
        """PIDs of every other program of ours. None may change through us."""
        rows = (line.split("\t") for line in run("launchctl", "list").stdout.splitlines())
        return {r[2]: r[0] for r in rows
                if len(r) == 3 and r[2].startswith("xyz.stormbird.") and r[2] != LABEL}

    def processes(self):
        """Everything started from this directory, never this command itself."""
        found, skip = {}, {os.getpid(), os.getppid()}
        for row in run("ps", "-axww", "-o", "pid=,uid=,command=").stdout.splitlines():
            pid, uid, command = row.split(None, 2)
            if int(uid) == os.getuid() and int(pid) not in skip and str(self.root) + "/" in command:
                found[int(pid)] = command
        return found

    def workers(self):
        # The Machine names the worker program among its own arguments.
        return [p for p, c in self.processes().items()
                if c.split(" ", 1)[0].endswith("/matrix-acp-worker")]

    def program(self, link="current"):
        path = self.root / link
        return path.resolve(strict=True).name if path.is_symlink() else None

    def verify(self, folder, expected=None):
        sums = (folder / "SHA256SUMS").read_bytes()
        digest = hashlib.sha256(sums).hexdigest()
        if expected and digest != expected:
            raise SystemExit("the package is not the approved one")
        want = dict(reversed(line.split("  ")) for line in sums.decode().splitlines())
        if sorted(want) != sorted(MEMBERS):
            raise SystemExit("unexpected package members")
        for name, sha in want.items():
            path = folder / name
            if path.is_symlink() or hashlib.sha256(path.read_bytes()).hexdigest() != sha:
                raise SystemExit("damaged file: " + name)
        for name in MEMBERS[:2]:
            run("lipo", str(folder / name), "-verify_arch", "arm64")
            run("codesign", "--verify", "--strict", str(folder / name))
        return digest

    def stop(self, end_sessions):
        busy = self.workers()
        if busy and not end_sessions:
            raise SystemExit("%d session workers are running. Wait, or add --end-sessions" % len(busy))
        if self.loaded():
            run("launchctl", "bootout", self.domain + "/" + LABEL, check=False)
        if not until(lambda: not self.loaded(), 30):
            raise SystemExit("launchd still holds the job")
        # Only programs started from our own directory, and only after the Machine.
        for sign, wait in ((None, 15), (signal.SIGTERM, 5), (signal.SIGKILL, 5)):
            for pid in self.processes() if sign else ():
                try:
                    os.kill(pid, sign)
                except ProcessLookupError:
                    pass
            if until(lambda: not self.processes(), wait):
                return
        raise SystemExit("left over: " + str(sorted(self.processes())))

    def start(self):
        self.plist.parent.mkdir(parents=True, exist_ok=True)
        job = plistlib.loads((self.root / "current/template.plist").read_bytes())
        job.update(Label=LABEL, ProgramArguments=[str(self.root / "matrix-next-machine")],
                   ThrottleInterval=15, StandardErrorPath=str(self.root / "logs/machine.log"))
        write(self.plist, plistlib.dumps(job), 0o644)
        run("launchctl", "bootstrap", self.domain, str(self.plist))
        sockets = [self.root / "run" / n for n in ("broker", "usage")]
        ready = lambda: (self.pid() and (self.root / "state/machine-id").exists()
                         and all(s.is_socket() for s in sockets))
        if not until(ready, 45):
            return False
        first = self.pid()
        time.sleep(3)
        return self.pid() == first

    def off(self, end_sessions):
        self.stop(end_sessions)
        self.plist.unlink(missing_ok=True)

    def report(self):
        machine = self.root / "state/machine-id"
        pid = self.pid()
        line = run("lsof", "-nP", "-a", "-p", str(pid), "-iTCP", "-sTCP:ESTABLISHED",
                   check=False).stdout if pid else ""
        config = self.root / "config/projects.json"
        return dict(
            running=bool(pid), connected="ESTABLISHED" in line,
            registered=machine.read_text().strip() if machine.exists() else None,
            token_waiting=(self.root / "config/enroll.once").exists(),
            program=self.program(), previous=self.program("previous"),
            package=self.verify(self.root / "current") if self.program() else None,
            projects=[w.partition("=")[2] for w in json.loads(config.read_text())["workspaces"]]
            if config.exists() else [],
            codex=(self.root / "state/plugins/codex/active").exists(),
            session_workers=len(self.workers()), others=self.neighbours())


def install(laptop, args, extra):
    root = laptop.root
    digest = laptop.verify(args.package, args.sums)
    projects = listed(args.project, laptop.home)
    if not (root / "state/machine-id").exists():
        token = sys.stdin.readline().strip()
        if not re.fullmatch(r"[A-Za-z0-9_-]{32,256}", token):
            raise SystemExit("expected the one-time registration code on standard input")
    else:
        token = None
    before = laptop.program()
    was_loaded = laptop.loaded()
    laptop.stop(args.end_sessions)
    for name in ("", "programs", "state", "worktrees", "run", "config", "logs"):
        (root / name).mkdir(mode=0o700, parents=True, exist_ok=True)
        (root / name).chmod(0o700)
    name = digest[:20]
    target = root / "programs" / name
    if not target.exists():
        part = root / "programs" / (name + ".part")
        shutil.rmtree(part, ignore_errors=True)
        shutil.copytree(args.package, part, ignore=lambda _, n: set(n) - {*MEMBERS, "SHA256SUMS"})
        part.replace(target)
    laptop.verify(target, args.sums)
    if args.codex_from and not (root / "state/plugins/codex/active").exists():
        # The same signed release the other Machines run. No login is in it.
        # The Machine checks the publisher's signature again before each use.
        source = args.codex_from.resolve(strict=True)
        active = (source / "codex/active").resolve(strict=True)
        plugins = root / "state/plugins"
        (plugins / "codex/generations").mkdir(mode=0o700, parents=True, exist_ok=True)
        shutil.rmtree(plugins / "codex/generations" / active.name, ignore_errors=True)
        run("cp", "-cRp", str(active), str(plugins / "codex/generations"))
        run("cp", "-Rp", str(source / "trust"), str(plugins))
        point(plugins / "codex/active", "generations/" + active.name)
    write(root / "config/projects.json", json.dumps(projects))
    text = LAUNCHER
    for key, value in dict(ROOT=root, HOME=laptop.home, PATH=PATH, URL=args.url,
                           SERVICE=args.service, MACHINE=args.machine).items():
        text = text.replace("@" + key + "@", shlex.quote(str(value)))
    write(root / "matrix-next-machine",
          text.replace("@EXTRA@", " ".join(k + "=" + shlex.quote(v) for k, v in extra.items())), 0o700)
    if token:
        write(root / "config/enroll.once", token)
    if before and before != name:
        point(root / "previous", "programs/" + before)
    point(root / "current", "programs/" + name)
    if laptop.start():
        return
    laptop.off(True)
    if before:
        point(root / "current", "programs/" + before)
        if was_loaded:
            laptop.start()
    raise SystemExit("did not start; the earlier state is back. See " + str(root / "logs/machine.log"))


def main(argv, extra=None):
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    add = commands.add_parser("install", help="install or update, then start")
    add.add_argument("--package", type=Path, required=True)
    add.add_argument("--sums", required=True, help="SHA-256 of the approved SHA256SUMS")
    add.add_argument("--url", required=True)
    add.add_argument("--service", required=True)
    add.add_argument("--machine", required=True)
    add.add_argument("--project", action="append", default=[])
    add.add_argument("--codex-from", type=Path, help="plugins directory holding the signed release")
    commands.add_parser("check", help="read only")
    commands.add_parser("start", help="start again after off")
    back = commands.add_parser("previous", help="return to the program before the last update")
    off = commands.add_parser("off", help="way back: stop, keep registration and sessions")
    for command in (add, back, off):
        command.add_argument("--end-sessions", action="store_true")
    args = parser.parse_args(argv)
    if sys.platform != "darwin" or os.getuid() == 0:
        raise SystemExit("run as the laptop's own user")
    laptop = Laptop(Path.home())
    others = laptop.neighbours()
    if args.command == "install":
        install(laptop, args, extra or {})
    elif args.command == "start":
        if not laptop.loaded() and not laptop.start():
            raise SystemExit("did not start")
    elif args.command == "previous":
        old, new = laptop.program("previous"), laptop.program()
        if not old:
            raise SystemExit("there is no earlier program")
        laptop.verify(laptop.root / "previous")
        laptop.stop(args.end_sessions)
        point(laptop.root / "current", "programs/" + old)
        point(laptop.root / "previous", "programs/" + new)
        if not laptop.start():
            raise SystemExit("did not start")
    elif args.command == "off":
        laptop.off(args.end_sessions)
    report = laptop.report()
    # A periodic job may start meanwhile. A running one must keep its process.
    report["others_changed"] = [k for k, pid in others.items()
                                if report["others"].get(k) != pid and pid != "-"]
    print(json.dumps(report, indent=1, sort_keys=True))
    healthy = report["running"] and report["registered"] and not report["token_waiting"]
    if args.command == "off":
        healthy = not laptop.loaded() and not laptop.processes()
    return 0 if healthy and not report["others_changed"] else 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
