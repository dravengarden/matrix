#!/usr/bin/env python3
"""warm.py run CMD...: run CMD with the build of this worktree, warm from the start.
warm.py seed CHECKOUT: begin with the build of that checkout (landing).
warm.py keep: build this checkout of main and make it the golden one (landing).
warm.py outside CMD...: run CMD outside the mount (nextest, see .config/nextest.toml).
warm.py show: golden builds, worktrees and their own space.

Every landing leaves one golden build of main. A worktree begins with a reflink
copy of it in next/target/warm: the same blocks on the disk, until something changes
them. tools/native.py and tools/bin/cargo call this. Plain cargo starts from nothing.

Nothing is rebuilt after the copy, because nothing that Cargo compares changed:
- each worktree is mounted at the same path before Cargo starts,
- sources are compared by content, not by time (build.fingerprint),
- each dependency has one set of features, whatever packages are chosen.
The last two stand in .cargo/config.toml.

The copy lies in the worktree and goes with it. What the worktrees write on top
is limited: see OWN and ALL."""
import collections
import fcntl
import hashlib
import json
import os
from pathlib import Path
import pwd
import re
import select
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

GB = 10**9
# Own bytes of one worktree, and of all together. Above, a worktree that nobody
# uses starts again from the golden build.
OWN, ALL = 15 * GB, 60 * GB
KEEP = 2
SWEEP = 600
COMPILES = {"build", "b", "check", "c", "clippy", "test", "t", "run", "r", "nextest"}
# Each on the filesystem that holds the worktrees of its host.
HOMES = [Path("/srv/storage/fast0/agent/cache/next-warm"), Path("/srv/storage/work0/matrix-agents/next-warm")]


def git(top, *args):
    return subprocess.run(["git", "-C", str(top), *args], capture_output=True, text=True).stdout.strip()


def home_for(top):
    for home in HOMES:
        if home.parent.is_dir() and home.parent.stat().st_dev == top.stat().st_dev:
            home.mkdir(mode=0o700, exist_ok=True)
            for name in ("golden", "trees", "mount"):
                (home / name).mkdir(exist_ok=True)
            return home


def lock(path, how):
    """An open descriptor that holds the lock, or None when somebody else does."""
    fd = os.open(path, os.O_RDONLY | (0 if path.is_dir() else os.O_CREAT), 0o600)
    try:
        fcntl.flock(fd, how)
        return fd
    except BlockingIOError:
        os.close(fd)


def files(top):
    stack = [str(top)]
    while stack:
        try:
            with os.scandir(stack.pop()) as entries:
                for e in entries:
                    if e.is_dir(follow_symlinks=False):
                        stack.append(e.path)
                    else:
                        yield e.stat(follow_symlinks=False)
        except OSError:
            pass


def build(top):
    """Cargo's build directory. Finished programs stand beside it, in next/target/debug."""
    return top / "next/target/warm"


def own(target):
    """Bytes written since the copy. A copied file keeps its older time."""
    try:
        since = json.loads((target / "warm.json").read_text())["copied"]
    except (OSError, ValueError, KeyError):
        since = 0
    return sum({s.st_ino: s.st_blocks * 512 for s in files(target) if s.st_mtime > since}.values())


def goldens(home):
    return sorted((p for p in (home / "golden").iterdir() if not p.name.startswith(".")), reverse=True)


def best(home, top):
    """The newest golden build whose commit this worktree holds, or the newest."""
    found = goldens(home)
    for golden in found:
        commit = golden.name.split("-")[1]
        if subprocess.run(["git", "-C", str(top), "merge-base", "--is-ancestor", commit, "HEAD"],
                          capture_output=True).returncode == 0:
            return golden, True
    return (found[0], False) if found else (None, False)


def copy(golden, target):
    held = lock(golden, fcntl.LOCK_SH)
    try:
        made = Path(tempfile.mkdtemp(prefix=".warm-", dir=target.parent))
        try:
            subprocess.run(["cp", "-a", "--reflink=always", f"{golden}/.", str(made)], check=True)
            about = json.loads((golden / "warm.json").read_text())
            (made / "warm.json").write_text(json.dumps({"golden": golden.name, **about, "copied": time.time()}))
            old = target.with_name(f".warm-old-{os.getpid()}")
            if target.exists():
                target.rename(old)
            made.rename(target)
            shutil.rmtree(old, ignore_errors=True)
        finally:
            shutil.rmtree(made, ignore_errors=True)
    finally:
        os.close(held)


def prepare(home, top):
    """Give this worktree a build, and return the lock that protects it."""
    target = build(top)
    target.parent.mkdir(exist_ok=True)
    gate = target.with_name(".warm.lock")
    golden, holds = best(home, top)
    if golden:
        try:
            now = json.loads((target / "warm.json").read_text()).get("golden")
        except (OSError, ValueError):
            now = None
        # Also after a merge of main: then only the own changes are compiled.
        if (now is None or (holds and golden.name > now)) and (held := lock(gate, fcntl.LOCK_EX | fcntl.LOCK_NB)):
            start = time.monotonic()
            try:
                copy(golden, target)
                print(f"warm: build of main {golden.name.split('-')[1]} in {time.monotonic() - start:.1f} s", file=sys.stderr)
            except (OSError, ValueError, subprocess.SubprocessError) as error:
                print(f"warm: no copy ({error}), this build starts as it is", file=sys.stderr)
            finally:
                os.close(held)
    target.mkdir(exist_ok=True)
    name = home / "trees" / hashlib.sha256(str(top).encode()).hexdigest()[:16]
    if not name.is_symlink():
        name.symlink_to(top)
    os.utime(name, follow_symlinks=False)
    # Shared by all commands of this worktree, also while tests run and Cargo's
    # own lock is free. Nobody removes a build below them.
    return lock(gate, fcntl.LOCK_SH)


def sweep(home):
    """Keep the limits. A build in use stays; the one unused for longest goes first."""
    gate = lock(home / "sweep.lock", fcntl.LOCK_EX | fcntl.LOCK_NB)
    if gate is None:
        return
    try:
        rows = []
        for name in (home / "trees").iterdir():
            top = Path(os.readlink(name))
            if not build(top).is_dir():
                name.unlink()
                continue
            rows.append((name.lstat().st_mtime, top, own(build(top))))
        total = sum(size for _, _, size in rows)
        for _, top, size in sorted(rows):
            if size <= OWN and total <= ALL:
                continue
            held = lock(build(top).with_name(".warm.lock"), fcntl.LOCK_EX | fcntl.LOCK_NB)
            if held is None:
                continue
            shutil.rmtree(build(top), ignore_errors=True)
            os.close(held)
            total -= size
            print(f"warm: {top}, {size / GB:.0f} GB, starts again from the golden build")
        for golden in goldens(home)[KEEP:]:
            if held := lock(golden, fcntl.LOCK_EX | fcntl.LOCK_NB):
                gone = golden.with_name("." + golden.name)
                golden.rename(gone)
                shutil.rmtree(gone, ignore_errors=True)
                os.close(held)
    finally:
        os.close(gate)


def cargo_home():
    """Registry paths are part of Cargo's freshness, so one registry serves all."""
    account = Path(pwd.getpwuid(os.getuid()).pw_dir) / ".cargo"
    if os.access(account / "registry/src", os.W_OK):
        return account.resolve()
    return Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()


def serve(door, home, top):
    """Run tests outside the mount, for the clients inside. In the mount files
    of root belong to nobody, because an ordinary user can only map itself."""
    def real(text):
        return text.replace(str(home / "mount"), str(top))

    while True:
        line, _ = door.accept()
        if os.fork():
            line.close()
            continue
        signal.signal(signal.SIGCHLD, signal.SIG_DFL)
        asked, fds, _, _ = socket.recv_fds(line, 1 << 20, 3)
        while not asked.endswith(b"\n"):
            asked += line.recv(1 << 20) or sys.exit(1)
        cmd, at, env = json.loads(asked)
        env = {name: real(value) for name, value in env.items() if name != "NEXT_OUTSIDE"}
        cmd = [real(a) for a in cmd]
        proc = subprocess.Popen(cmd, cwd=real(at), env=env, stdin=fds[0], stdout=fds[1], stderr=fds[2],
                                start_new_session=True)
        # Our copies would look like a leak of the test.
        for fd in fds:
            os.close(fd)
        done = os.pidfd_open(proc.pid)
        ready, _, _ = select.select([done, line], [], [])
        if done in ready:
            line.sendall(str(proc.wait()).encode())
        else:
            # The client is gone: nextest ended it, or the whole run ended.
            os.killpg(proc.pid, signal.SIGKILL)
        os._exit(0)


def helper(home, top):
    """Start the process that stays outside, and return the way to it. It ends with this one."""
    (home / "outside").mkdir(mode=0o700, exist_ok=True)
    name = home / "outside" / str(os.getpid())
    name.unlink(missing_ok=True)
    door = socket.socket(socket.AF_UNIX)
    door.bind(str(name))
    door.listen(64)
    parent = os.pidfd_open(os.getpid())
    if os.fork():
        door.close()
        os.close(parent)
        return name
    null = os.open(os.devnull, os.O_RDWR)
    for fd in range(3):
        os.dup2(null, fd)
    os.setsid()
    signal.signal(signal.SIGCHLD, signal.SIG_IGN)
    server = os.fork()
    if server == 0:
        serve(door, home, top)
    select.select([parent], [], [])
    os.kill(server, signal.SIGKILL)
    name.unlink(missing_ok=True)
    os._exit(0)


def outside(cmd):
    way = os.environ.get("NEXT_OUTSIDE")
    if not way:
        os.execvp(cmd[0], cmd)
    line = socket.socket(socket.AF_UNIX)
    line.connect(way)
    asked = json.dumps([cmd, os.getcwd(), dict(os.environ)]).encode() + b"\n"
    sent = socket.send_fds(line, [asked], [0, 1, 2])
    line.sendall(asked[sent:])
    code = int(line.recv(64) or 1)
    if code < 0:
        signal.signal(-code, signal.SIG_DFL)
        os.kill(os.getpid(), -code)
    sys.exit(code)


def enter(home, top, held, cmd):
    """Replace this process by CMD inside the mount."""
    inside = home / "mount"
    env = dict(os.environ)
    for name in ("RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER", "CARGO_TARGET_DIR"):
        env.pop(name, None)
    # A compiler cache in front of cc would look like another compiler.
    env["CC"] = env.get("CC", "cc").removeprefix("sccache ")
    registry = cargo_home()
    env.update(NEXT_WARM=str(top), CARGO_HOME=str(registry), CARGO_BUILD_BUILD_DIR=f"{inside}/next/target/warm",
               GIT_OPTIONAL_LOCKS="0")
    args = ["bwrap", "--die-with-parent", "--dev-bind", "/", "/", "--bind", str(top), str(inside)]
    # Cargo locks the package cache of the account even when all is there, and
    # waited half a build for others. With the lock file of the golden build all
    # is there, so the lock is private.
    try:
        known = json.loads((build(top) / "warm.json").read_text())["lock"]
        if known == hashlib.sha256((top / "next/Cargo.lock").read_bytes()).hexdigest():
            private = build(top) / ".package-cache"
            private.touch()
            args += ["--bind", str(private), str(registry / ".package-cache")]
            env["CARGO_NET_OFFLINE"] = "true"
    except (OSError, ValueError, KeyError):
        pass
    at = Path.cwd().resolve()
    at = inside / at.relative_to(top) if at.is_relative_to(top) else at
    env["NEXT_OUTSIDE"] = str(helper(home, top))
    os.set_inheritable(held, True)
    os.execvpe("bwrap", [*args, "--chdir", str(at), *cmd], env)


def usable(top):
    """Only the workspace of next/. Other ones beside it keep their own build."""
    at = Path.cwd().resolve()
    ours = at == top / "next" or any(at.is_relative_to(top / "next" / d) for d in ("crates", "contract"))
    return (ours and not os.environ.get("NEXT_WARM") and shutil.which("bwrap")
            # LLVM builds the release gate. It keeps its own directory.
            and os.environ.get("CARGO_PROFILE_DEV_CODEGEN_BACKEND", "cranelift") == "cranelift"
            and not os.environ.get("CARGO_TARGET_DIR") and (top / "next/.cargo/config.toml").is_file()
            # Some sandboxes allow no mount.
            and subprocess.run(["bwrap", "--dev-bind", "/", "/", "true"], capture_output=True).returncode == 0)


def run(cmd):
    top = Path(git(".", "rev-parse", "--show-toplevel") or "/")
    home = held = None
    try:
        if usable(top) and (home := home_for(top)):
            held = prepare(home, top)
    except Exception as error:
        print(f"warm: {error!r}, an ordinary build", file=sys.stderr)
    if held is None:
        os.execvp(cmd[0], cmd)
    stamp = home / "swept"
    if not stamp.exists() or time.time() - stamp.stat().st_mtime > SWEEP:
        stamp.touch()
        subprocess.Popen([sys.executable, "-B", __file__, "sweep", str(home)], start_new_session=True,
                         stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    enter(home, top, held, cmd)


def cargo(args):
    """tools/bin/cargo: what compiles here goes into the mount, the rest straight on."""
    here = Path(__file__).resolve().parent / "bin"
    path = [p for p in os.environ.get("PATH", "").split(":") if p and Path(p).resolve() != here]
    real = shutil.which("cargo", path=":".join(path))
    if real is None:
        sys.exit("cargo is not here. Use the pinned shell")
    words = [a for a in args if not a.startswith(("-", "+"))]
    explicit = any(a.split("=")[0] in ("--target-dir", "--manifest-path") for a in args)
    if os.environ.get("NEXT_WARM") or explicit or not words or words[0] not in COMPILES:
        os.execv(real, [real, *args])
    run([real, *args])


# What every worktree asks for. Its flags are those of tools/native.py.
WHOLE = [["test", "--locked", "--workspace", "--no-run"],
         ["clippy", "--locked", "--workspace", "--all-targets"]]


def whole(home, top):
    """Build all of it, and name the units that took part: directory -> crate."""
    units, programs = {}, {}
    for args in WHOLE:
        lint = ["--", "-D", "warnings"] if args[0] == "clippy" else []
        cmd = [sys.executable, "-B", __file__, "cargo", *args, "--message-format=json-render-diagnostics", *lint]
        with subprocess.Popen(cmd, stdout=subprocess.PIPE, text=True) as proc:
            for line in proc.stdout:
                said = json.loads(line) if line.startswith("{") else {}
                crate = said["target"]["name"].replace("-", "_") if "target" in said else None
                for file in [*said.get("filenames", []), said.get("out_dir") or ""]:
                    if found := re.search(r"/build/([^/]+/[0-9a-f]+)/", file + "/"):
                        units[found[1]] = crate
                    elif file:
                        # A finished program is a link to the one in its unit.
                        programs[os.stat(file.replace(str(home / "mount"), str(top), 1)).st_ino] = crate
        if proc.returncode:
            sys.exit(proc.returncode)
    for file in build(top).glob("*/build/*/*/out/*"):
        if (crate := programs.get(file.stat().st_ino)) is not None:
            units["/".join(file.parts[-4:-2])] = crate
    return units


def old(target, units):
    """What took no part. Cargo never removes the build of an older dependency or feature."""
    for unit in target.glob("*/build/*/*"):
        if f"{unit.parent.name}/{unit.name}" not in units:
            yield unit
    # The name of an incremental state does not tell its unit. So as many stay
    # as the crate has units, the newest first.
    left = collections.Counter(units.values())
    for state in sorted(target.glob("*/incremental/*"), key=lambda p: p.stat().st_mtime, reverse=True):
        crate = state.name.split("-")[0]
        left[crate] -= 1
        if left[crate] < 0:
            yield state


def seed(source):
    top = Path(git(".", "rev-parse", "--show-toplevel"))
    build(top).parent.mkdir(exist_ok=True)
    held = lock(build(top).with_name(".warm.lock"), fcntl.LOCK_EX)
    copy(build(Path(source)), build(top))
    os.close(held)


def keep():
    top = Path(git(".", "rev-parse", "--show-toplevel"))
    home, target = home_for(top), build(top)
    if home is None:
        sys.exit("warm: no filesystem here that can share a build")
    units = whole(home, top)
    held = lock(target.with_name(".warm.lock"), fcntl.LOCK_EX)
    for unit in list(old(target, units)):
        shutil.rmtree(unit, ignore_errors=True)
    about = dict(commit=git(top, "rev-parse", "HEAD"), lock=hashlib.sha256((top / "next/Cargo.lock").read_bytes()).hexdigest())
    made = Path(tempfile.mkdtemp(prefix=".new-", dir=home / "golden"))
    try:
        subprocess.run(["cp", "-a", "--reflink=always", f"{target}/.", str(made)], check=True)
        (made / "warm.json").write_text(json.dumps(about))
        name = f"{time.strftime('%Y%m%dT%H%M%S', time.gmtime())}-{about['commit']}"
        made.rename(home / "golden" / name)
        # This checkout goes on from here and is not copied over its own build.
        (target / "warm.json").write_text(json.dumps({**about, "golden": name, "copied": time.time()}))
    finally:
        shutil.rmtree(made, ignore_errors=True)
        os.close(held)
    print(f"warm: golden build {name}")
    sweep(home)


def show():
    top = Path(git(".", "rev-parse", "--show-toplevel"))
    home = home_for(top)
    for golden in goldens(home):
        print(f"golden {golden.name} {sum(s.st_blocks * 512 for s in files(golden)) / GB:.1f} GB")
    for name in (home / "trees").iterdir():
        tree = Path(os.readlink(name))
        print(f"tree {tree} own {own(build(tree)) / GB:.2f} GB")


if __name__ == "__main__":
    what, *rest = sys.argv[1:] or ["help"]
    if what == "cargo":
        cargo(rest)
    elif what == "run" and rest:
        run(rest)
    elif what == "outside" and rest:
        outside(rest)
    elif what in ("keep", "show"):
        globals()[what]()
    elif what == "seed" and rest:
        seed(rest[0])
    elif what == "sweep" and rest:
        sweep(Path(rest[0]))
    else:
        sys.exit(__doc__)
