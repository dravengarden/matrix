"""The laptop's Machine beside the previous one: install, check and way back.

Everything lives under one private directory and one launchd label of its own.
Nothing here reads, stops or edits another program, a login or a keychain.
"""
import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import secrets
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
    try:
        done = subprocess.run(command, text=True, capture_output=True, timeout=60)
    except subprocess.TimeoutExpired:
        raise SystemExit("no answer within 60 s: " + " ".join(map(str, command[:3])))
    if check and done.returncode:
        raise SystemExit("failed: " + " ".join(map(str, command[:3])) + "\n" + done.stderr.strip())
    return done


def write(path, data, mode=0o600):
    data = data if isinstance(data, bytes) else data.encode()
    if path.is_file() and path.read_bytes() == data and path.stat().st_mode & 0o777 == mode:
        return  # nothing to write, so nothing a full disk could refuse
    part = path.with_name(path.name + ".part")
    part.unlink(missing_ok=True)
    with os.fdopen(os.open(part, os.O_WRONLY | os.O_CREAT | os.O_EXCL, mode), "wb") as out:
        os.fchmod(out.fileno(), mode)  # whatever the umask
        out.write(data)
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


def executable(pid):
    """The file the kernel runs for a process. Arguments can name anything."""
    if sys.platform != "darwin":
        try:
            return os.readlink("/proc/%d/exe" % pid)
        except OSError:
            return ""
    found = ctypes.create_string_buffer(4096)
    size = ctypes.CDLL("/usr/lib/libproc.dylib").proc_pidpath(pid, found, len(found))
    return os.fsdecode(found.value) if size > 0 else ""


def table():
    """{(pid, start time): (parent, group)} of this user. A reused number has another start."""
    rows = {}
    for row in run("env", "LC_ALL=C", "ps", "-axww", "-o", "pid=,ppid=,pgid=,uid=,lstart=").stdout.splitlines():
        pid, parent, group, uid, started = row.split(None, 4)
        if int(uid) == os.getuid():
            rows[int(pid), started.strip()] = int(parent), int(group)
    return rows


class Laptop:
    def __init__(self, home):
        self.home = home.resolve(strict=True)
        # The kernel reports real paths, and ~/.local may be a link.
        self.root = (self.home / ".local/state/matrix-next").resolve()
        self.legacy = (self.home / ".local/state/cowboy-machine").resolve()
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

    def standing(self):
        """{(pid, start time): name} of what must outlive our commands: the earlier
        Machine with its helpers, found by program file, and launchd's other jobs.
        Its session workers may end by themselves."""
        jobs = {pid: label for label, pid in self.neighbours().items()}
        found = {}
        for key in table():
            path = Path(executable(key[0]))
            if self.legacy in path.parents and "worker" not in path.name:
                found[key] = str(path.relative_to(self.legacy))
            elif str(key[0]) in jobs:
                found[key] = jobs[str(key[0])]
        return found

    def own(self, name):
        """Processes whose program file is ours. Nothing else counts."""
        programs = self.root / "programs"
        return {key for key in table() if (path := Path(executable(key[0]))).name == name
                and path.parent.parent == programs}

    def workers(self):
        return self.own("matrix-acp-worker")

    def machines(self):
        return self.own("next-machine-copy")

    def running(self):
        """The versions whose Machine runs now, by program file."""
        return {Path(executable(pid)).parent.name for pid, _ in self.machines()} - {""}

    def families(self):
        """The workers with their groups and children, each with its start time."""
        rows, family = table(), set(self.workers())
        groups = {pid for pid, _ in family}  # the Machine makes each worker a group leader
        while True:
            pids = {pid for pid, _ in family}
            more = {key for key, (parent, group) in rows.items() if parent in pids or group in groups}
            if more <= family:
                return family
            family |= more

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

    def idle(self):
        if busy := self.workers():
            raise SystemExit("%d session workers are running. Wait, or add --end-sessions" % len(busy))

    def stop(self, end_sessions):
        """End the Machine, and with end_sessions its workers. Never anything else."""
        if not end_sessions:
            self.idle()
        family = self.families()
        if os.getpid() in {pid for pid, _ in family}:
            raise SystemExit("run this outside a session of this Machine")
        self.unload()
        if not until(lambda: not self.loaded() and not self.machines(), 30):
            raise SystemExit("the Machine did not stop")
        left = lambda: (family & set(table())) | self.workers()
        until(lambda: not left(), 15)
        for sign in (signal.SIGTERM, signal.SIGKILL) if end_sessions else ():
            family |= self.families()
            for pid, _ in left():
                try:
                    os.kill(pid, sign)
                except ProcessLookupError:
                    pass
            until(lambda: not left(), 5)
        if left():
            raise SystemExit("left over: " + str(sorted(pid for pid, _ in left())))

    def unload(self):
        if self.loaded():
            run("launchctl", "bootout", self.domain + "/" + LABEL, check=False)

    def start(self):
        self.plist.parent.mkdir(parents=True, exist_ok=True)
        job = plistlib.loads((self.root / "current/template.plist").read_bytes())
        job.update(Label=LABEL, ProgramArguments=[str(self.root / "matrix-next-machine")],
                   ThrottleInterval=15, StandardErrorPath=str(self.root / "logs/machine.log"))
        write(self.plist, plistlib.dumps(job), 0o644)
        # launchd can refuse for a moment after the job went away.
        if not until(lambda: not run("launchctl", "bootstrap", self.domain, str(self.plist),
                                     check=False).returncode, 6):
            return False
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
            codex=codex_release(self.root / "state/plugins"),
            session_workers=len(self.workers()), others=self.neighbours())


def version(release):
    """What a Codex release calls itself, or None for an incomplete one."""
    try:
        return json.loads((release / "content/plugin-release.json").read_bytes())["plugin_version"]
    except (OSError, ValueError, KeyError):
        return None


def codex_release(plugins):
    """Digest and version of the Codex that new sessions get, or None."""
    active = plugins / "codex/active"
    if not active.is_symlink() and not active.exists():
        return None
    active = active.resolve()
    return dict(digest=active.name, version=version(active))


def discard(tree):
    """Releases hold read-only directories, which rmtree alone cannot empty."""
    for folder, _, _ in os.walk(tree):
        os.chmod(folder, 0o700)
    shutil.rmtree(tree, ignore_errors=True)


def copy_codex(source, plugins):
    """The same signed release the other Machines run. No login is in it.
    The Machine checks the publisher's signature again before each use."""
    active = (source / "codex/active").resolve(strict=True)
    kept = plugins / "codex/generations"
    kept.mkdir(mode=0o700, parents=True, exist_ok=True)
    for left in kept.glob("*.part"):
        discard(left)
    target = kept / active.name
    if not version(target):
        # A name of its own: cp would copy into a directory that is there.
        part = kept / ("%s.%s.part" % (active.name, secrets.token_hex(4)))
        run("cp", "-cRp", str(active), str(part))
        if not version(part):
            raise SystemExit("the Codex copy is incomplete")
        if target.exists():  # the remains of an earlier interrupted copy
            target.replace(kept / ("%s.%s.part" % (active.name, secrets.token_hex(4))))
        part.replace(target)
    for path in (source / "trust").rglob("*"):
        if path.is_file():  # write replaces; copying into a read-only file would fail
            name = plugins / "trust" / path.relative_to(source / "trust")
            name.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            write(name, path.read_bytes(), path.stat().st_mode & 0o777)
    return "generations/" + active.name


class Change:
    """Everything a change may touch, put back together if the start fails."""

    def __init__(self, laptop):
        self.laptop, root = laptop, laptop.root
        self.links = {p: os.readlink(p) if p.is_symlink() else None for p in (
            root / "current", root / "previous", root / "state/plugins/codex/active")}
        # Second names for the files of now. Going back to them needs no space.
        self.files, self.bytes = {}, {}
        for number, path in enumerate((root / "config/projects.json", root / "matrix-next-machine", laptop.plist)):
            kept = root / "config" / ("before-%d" % number)
            kept.unlink(missing_ok=True)
            self.files[path] = kept if path.exists() else None
            self.bytes[path] = path.read_bytes() if path.exists() else None
            if path.exists():
                os.link(path, kept)
        self.before = laptop.program()
        self.ran = laptop.loaded()

    def apply(self, end_sessions, edit):
        why, tried = "it did not start", False
        try:
            self.laptop.stop(end_sessions)  # refuses before anything is touched
            tried = True
            edit()
            if self.laptop.start():
                return self.forget()
        except (Exception, SystemExit) as error:
            why = str(error) or type(error).__name__
        failed = self.back(tried)
        raise SystemExit("not changed (%s). %s. See %s" % (
            "; ".join([why, *failed]), self.verdict(), self.laptop.root / "logs/machine.log"))

    def forget(self):
        for kept in self.files.values():
            if kept:
                kept.unlink(missing_ok=True)

    def back(self, tried):
        """Each step by itself: one that fails must not keep the others from running."""
        failed = []

        def step(action, *args):
            try:
                return action(*args)
            except (Exception, SystemExit) as error:
                failed.append(str(error) or type(error).__name__)

        def link(path, target):
            if not target:
                path.unlink(missing_ok=True)
            elif not path.is_symlink() or os.readlink(path) != target:
                point(path, target)

        def file(path, kept):
            if kept:
                os.replace(kept, path)
            else:
                path.unlink(missing_ok=True)

        if tried:  # every worker that runs now belongs to the failed attempt
            step(self.laptop.stop, True)
            for path, target in self.links.items():
                step(link, path, target)
            for path, kept in self.files.items():
                step(file, path, kept)
            step((self.laptop.root / "config/enroll.once").unlink, True)
        step(self.forget)
        self.whole = all(
            (os.readlink(path) if path.is_symlink() else None) == target for path, target in self.links.items()
        ) and all(path.exists() and path.read_bytes() == kept if kept is not None else not path.exists()
                  for path, kept in self.bytes.items())
        if self.ran and not step(self.laptop.running):
            step(self.laptop.unload)
            if step(self.laptop.start) is False:
                failed.append("the earlier one did not start either")
        return failed

    def verdict(self):
        """What is true now, from the files and the program that really runs."""
        files = "The earlier files are " + ("back" if self.whole else "NOT all back")
        try:
            running, loaded = self.laptop.running(), self.laptop.loaded()
        except (Exception, SystemExit):
            return files + ". Whether the Machine runs is UNKNOWN. Run check"
        if running - {self.before}:
            return files + ", but the new program STILL RUNS. Run off, then start"
        if running and self.whole and loaded:
            return "Everything earlier is back"
        if running:
            return files + ", and the earlier program runs. Run off, then start"
        if self.ran:
            return files + ", but the Machine is OFF. Run start"
        return files + ". The Machine is OFF, as before"


def install(laptop, args, extra):
    root = laptop.root
    digest = laptop.verify(args.package, args.sums)
    projects = listed(args.project, laptop.home)
    plugins = root / "state/plugins"
    now = codex_release(args.codex_from or plugins)
    if args.codex_from and not (now and now["version"]):
        raise SystemExit("there is no complete Codex release in " + str(args.codex_from))
    if (now or {}).get("digest", "none") != args.codex:
        raise SystemExit("Codex here is %s, the service expects %s" % (now, args.codex))
    if now and not now["version"]:
        raise SystemExit("the Codex here is damaged. Add --codex-from")
    token = None
    if not (root / "state/machine-id").exists():
        token = sys.stdin.readline().strip()
        if not re.fullmatch(r"[A-Za-z0-9_-]{32,256}", token):
            raise SystemExit("expected the one-time registration code on standard input")
    if not args.end_sessions:
        laptop.idle()
    # Copies first, while the running Machine goes on undisturbed.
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
    codex = copy_codex(args.codex_from, plugins) if args.codex_from else None
    text = LAUNCHER
    for key, value in dict(ROOT=root, HOME=laptop.home, PATH=PATH, URL=args.url,
                           SERVICE=args.service, MACHINE=args.machine).items():
        text = text.replace("@" + key + "@", shlex.quote(str(value)))
    text = text.replace("@EXTRA@", " ".join(k + "=" + shlex.quote(v) for k, v in extra.items()))
    before = laptop.program()

    def edit():
        write(root / "config/projects.json", json.dumps(projects))
        write(root / "matrix-next-machine", text, 0o700)
        if codex:
            point(plugins / "codex/active", codex)
        if token:
            write(root / "config/enroll.once", token)
        if before and before != name:
            point(root / "previous", "programs/" + before)
        point(root / "current", "programs/" + name)

    Change(laptop).apply(args.end_sessions, edit)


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
    add.add_argument("--codex", required=True, help="digest the service expects, or none")
    add.add_argument("--codex-from", type=Path, help="plugins directory holding that signed release")
    check = commands.add_parser("check", help="read only")
    start = commands.add_parser("start", help="start again after off")
    back = commands.add_parser("previous", help="return to the program before the last update")
    off = commands.add_parser("off", help="way back: stop, keep registration and sessions")
    for command in (check, start, back, off):  # the way back must not fail over a word too much
        command.add_argument("--codex", help="digest the service expects")
    for command in (add, back, off):
        command.add_argument("--end-sessions", action="store_true")
    args = parser.parse_args(argv)
    if sys.platform != "darwin" or os.getuid() == 0:
        raise SystemExit("run as the laptop's own user")
    laptop = Laptop(Path.home())
    others = laptop.standing()
    if args.command == "install":
        install(laptop, args, extra or {})
    elif args.command == "start":
        if not laptop.running():
            laptop.unload()  # a job can be loaded with its program gone
            if not until(lambda: not laptop.loaded(), 30) or not laptop.start():
                raise SystemExit("did not start. See %s" % (laptop.root / "logs/machine.log"))
    elif args.command == "previous":
        old, new = laptop.program("previous"), laptop.program()
        if not old:
            raise SystemExit("there is no earlier program")
        laptop.verify(laptop.root / "previous")

        def swap():
            point(laptop.root / "current", "programs/" + old)
            point(laptop.root / "previous", "programs/" + new)

        Change(laptop).apply(args.end_sessions, swap)
    elif args.command == "off":
        laptop.off(args.end_sessions)
    report = laptop.report()
    # By process ID and start time. New ones may appear, earlier ones must stay.
    now = table()
    report["others_changed"] = sorted(name for key, name in others.items() if key not in now)
    report["legacy"] = sorted([name, *key] for key, name in others.items() if "/" in name)
    healthy = report["running"] and report["registered"] and not report["token_waiting"]
    if args.command == "off":
        healthy = not laptop.loaded() and not laptop.machines() and not laptop.workers()
    if args.codex:
        codex = report["codex"] or dict(digest="none", version="none")
        report["codex_matches"] = codex["digest"] == args.codex and bool(codex["version"])
        if args.command == "check":
            healthy = healthy and report["codex_matches"]
    print(json.dumps(report, indent=1, sort_keys=True))
    return 0 if healthy and not report["others_changed"] else 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
