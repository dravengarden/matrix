#!/usr/bin/env python3
"""Native lane of related, also usable from next/ at the desk."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import platform
import pwd
import re
import resource
import shutil
import subprocess
import sys
import tempfile
import time

import build_log

SOURCE = ["every_table_is_named_once", "every_table_of_the_service_is_known",
          "every_route_says_what_it_does_in_the_trash"]
THREADS = "24" if platform.node().split(".")[0] == "hawk" else "8"
# One switch back to scratch files on disk.
PLAIN = bool(os.environ.get("NEXT_TESTS_PLAIN"))
RAM = Path("/dev/shm/next-tests")


def output(*args):
    return subprocess.check_output(args, text=True).rstrip("\n")


def git(*args):
    return output("git", "-C", "..", *args)


def select(packages, files, desk):
    homes = {p["name"]: str(Path(p["manifest_path"]).parent.relative_to(Path.cwd().parent)) + "/"
             for p in packages}
    changed = {name for name, home in homes.items() if any(f.startswith(home) for f in files)}
    if any(f.startswith("components/config/") for f in files):
        changed.add("matrix-config")
    # A removed edge or member need not exist in the current graph.
    global_change = any(
        f.startswith(("next/contract/", "next/Cargo.", "next/.cargo/", ".cargo/",
                      "flake.", "rust-toolchain", ".config/nextest", "next/.config/nextest"))
        or (f.startswith("next/crates/") and (f.endswith("/Cargo.toml")
            or not f.startswith(tuple(homes.values())))) for f in files)
    if global_change:
        return changed, set(homes)
    if desk and "matrix-config" not in changed:
        return changed, changed.copy()
    reached = changed.copy()
    while more := {p["name"] for p in packages
                   if any(d["name"] in reached for d in p["dependencies"])} - reached:
        reached |= more
    return changed, reached.intersection(homes)


SERVICE_LIBS = {"service-core", "service-mcp"}
HOST = "next/crates/service-core/src/host/"
MCP = "next/crates/service-mcp/src/host/"
HOSTS = (HOST, MCP)
# These files also define storage read by join, or wire the whole service.
SHARED = {"mod.rs", "config.rs", "storage.rs", "translation/erase.rs",
          "translation/settings.rs", "blocks/cache.rs", "login/records.rs",
          "extension/history.rs"}


def host_scope(files, base):
    """Narrow only edits to existing implementation files, never a new layout."""
    local = {f.removeprefix(root) for root in HOSTS for f in files if f.startswith(root)}
    if not local or len(local) != len(files) or SHARED & local or not all(
            f.endswith(".rs") for f in local):
        return None
    if set(git("diff", "--diff-filter=M", "--name-only", "-z", "--no-renames",
               base, "--", *HOSTS).rstrip("\0").split("\0")) != files:
        return None
    patch = git("diff", "--unified=0", base, "--", *HOSTS)
    if re.search(r"^[+-].*(?:feature\s*=|CREATE\s+(?:TABLE|INDEX)|ALTER\s+TABLE|"
                 r"SCHEMA|include_str!|\bpub(?:\s|\())", patch, re.I | re.M):
        return None
    return "mcp" if all(f.startswith("mcp/") for f in local) else "host"


def host_groups(scope):
    groups = [f"(?:^|::){name}$" for name in SOURCE]
    if scope == "mcp":
        return groups + ["^host::mcp::", "^host::[^:]+$"]
    return groups + ["^host::", "^join::person_send::browser_tests::"]


def host_tests(scope):
    return " | ".join(f"test(/{pattern}/)" for pattern in host_groups(scope))


def verify_groups(scope, lines):
    # nextest only checks the union. A moved module must not disappear silently.
    names = [line.split()[-1] for line in lines if line.lstrip().startswith("PASS ")]
    for pattern in host_groups(scope):
        if not any(re.search(pattern, name) for name in names):
            raise SystemExit(f"Missing desk test group: {pattern}")


def key(tree, selection):
    # All tracked inputs, not Cargo's freshness estimate. Include shell settings
    # that affect compilation, without storing their values in a receipt.
    h = hashlib.sha256()
    settings = sorted((k, v) for k, v in os.environ.items()
                      if k.startswith(("RUST", "CARGO_", "NEXTEST_", "CC", "CFLAGS")))
    for item in [tree, sorted(selection), settings, THREADS, platform.machine(),
                 output("rustc", "-vV"), output("cargo", "nextest", "--version")]:
        h.update(json.dumps(item).encode())
    return h.hexdigest()


def clean_tree():
    if git("status", "--porcelain", "--untracked-files=normal"):
        return None
    return git("rev-parse", "HEAD^{tree}")


def green(token, save=False):
    if not token:
        return False
    directory = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache")) / "next-green"
    path = directory / token
    try:
        if save:
            directory.mkdir(mode=0o700, parents=True, exist_ok=True)
            tmp = path.with_suffix(f".{os.getpid()}")
            tmp.write_text(token)
            tmp.replace(path)
        return path.read_bytes() == token.encode()
    except OSError:
        return False


def ram_scratch(root):
    """A directory in RAM and the lock that keeps it, or None when memory is short."""
    import fcntl
    try:
        root.mkdir(mode=0o700, exist_ok=True)
        gate = os.open(root, os.O_RDONLY)
        try:
            # Nobody sweeps between the birth of a directory and its lock.
            fcntl.flock(gate, fcntl.LOCK_EX)
            # A killed run cannot remove its own. Its lock is gone, whatever
            # PID namespace it ran in. This comes first: it gives memory back.
            for old in root.iterdir():
                held = os.open(old, os.O_RDONLY)
                try:
                    fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    shutil.rmtree(old, ignore_errors=True)
                except BlockingIOError:
                    pass
                finally:
                    os.close(held)
            memory = re.search(r"MemAvailable:\s+(\d+)", Path("/proc/meminfo").read_text())
            room = min(int(memory[1]) * 1024, shutil.disk_usage(root.parent).free)
            if PLAIN or room < 12 * 1024**3:
                return None
            own = Path(tempfile.mkdtemp(dir=root))
            held = os.open(own, os.O_RDONLY)
            fcntl.flock(held, fcntl.LOCK_EX)
            return own, held
        finally:
            os.close(gate)
    except (OSError, TypeError):
        return None


@contextmanager
def scratch(root=RAM):
    """Private test ledgers sync thousands of times. In RAM that waits for nobody.
    Tests end processes, never the host, so they read back the same bytes."""
    ram = ram_scratch(root)
    if ram is None:
        yield "disk"
        return
    own, held = ram
    before = os.environ.get("TMPDIR")
    os.environ["TMPDIR"] = str(own)
    try:
        yield "ram"
    finally:
        if before is None:
            del os.environ["TMPDIR"]
        else:
            os.environ["TMPDIR"] = before
        shutil.rmtree(own, ignore_errors=True)
        os.close(held)


def run(lines, *args, on_start=None):
    if args[0] == "cargo" and args[1] != "fmt":
        args = ("bash", "tools/with-c-cache", *args)
    with subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                          text=True, errors="replace") as proc:
        for line in proc.stdout:
            lines.append(line)
            if on_start and line.lstrip().startswith("Starting "):
                on_start()
                on_start = None
            if not line.lstrip().startswith("PASS "):
                print(line, end="", flush=True)
        if code := proc.wait():
            raise SystemExit(code)


def test_and_lint(lines, record, test, flags):
    # Let nextest take Cargo's build lock first. Start Clippy when binaries
    # are running, or after nextest exits if it printed no start marker.
    with ThreadPoolExecutor(max_workers=2) as pool:
        fmt = pool.submit(run, lines, "cargo", "fmt", "--check", *flags)
        lint = None

        def start_lint():
            nonlocal lint
            record.setdefault("build_s", round(time.monotonic() - record["start"], 3))
            lint = pool.submit(run, lines, "cargo", "clippy", "--locked", "--timings",
                               *flags, "--all-targets", "--", "-D", "warnings")

        result = "FAILED"
        try:
            run(lines, *test, on_start=start_lint)
            if scope := record.get("scope"):
                verify_groups(scope, lines)
            result = "passed"
        finally:
            record["feedback_s"] = round(time.monotonic() - record["start"], 3)
            print(f"Tests {result} in {record['feedback_s']:.2f}s", flush=True)
        if lint is None:
            start_lint()
        fmt.result()
        lint.result()


def check(mode, base, record, lines):
    files = set(git("diff", "--name-only", "-z", "--no-renames", base).split("\0"))
    files.update(git("ls-files", "--others", "--exclude-standard", "-z").split("\0"))
    packages = json.loads(output("cargo", "metadata", "--offline", "--locked",
                                 "--no-deps", "--format-version=1"))["packages"]
    files.discard("")
    desk = mode == "desk"
    host_edit = desk and any(f.startswith(HOSTS) for f in files)
    scope = host_scope(files, base) if host_edit else None
    host_library = host_edit and all(f.startswith(HOSTS) and f.endswith(".rs") for f in files)
    changed, picked = select(packages, files, desk and (not host_edit or host_library))
    # Before the split these libraries and the facade shared one test suite.
    if picked & (SERVICE_LIBS | {"service"}):
        picked.update(SERVICE_LIBS)
    if scope:
        record["scope"] = scope
    if mode in ("staged", "full"):
        picked = {p["name"] for p in packages}
    tree = clean_tree()
    record.update(changed=sorted(changed), selected=sorted(picked), tree=tree)
    token = key(tree, picked) if tree and picked and mode == "related" else None
    reused = green(token)
    record["reused"] = reused
    print(f"{mode}: {sorted(picked)}, reused={reused}", flush=True)
    flags = [arg for name in sorted(picked) for arg in ("-p", name)]
    test = ["cargo", "nextest", "run", "--locked", "--timings", "--test-threads", THREADS,
            "--no-fail-fast", "--retries", "0", "--status-level", "pass", "--failure-output", "final"]
    if mode != "full":
        test += ["--tool-config-file", f"matrix:{Path(__file__).resolve().with_name('priority.toml')}"]
    def built():
        record["build_s"] = round(time.monotonic() - record["start"], 3)

    if mode == "staged":
        expression = " ".join(line for line in Path(__file__).with_name("staged-filter").read_text().splitlines()
                              if not line.startswith("#"))
        # One of them runs the translator beside the service.
        run(lines, "translator/build.sh")
        os.environ["TRANSLATOR_FIXTURE"] = str(Path("translator/.test").resolve())
        with tempfile.NamedTemporaryFile("r", prefix="slow-waits-") as slow:
            os.environ["SLOW_WAITS"] = slow.name
            try:
                run(lines, *test, "--workspace", "--run-ignored", "only", "-E", expression, on_start=built)
            finally:
                for line in sorted(slow):
                    print(f"WARNING slow wait: {line}", end="", flush=True)
        return
    if mode == "full":
        run(lines, *test, "--workspace", on_start=built)
        return
    if mode == "desk":
        run(lines, "bash", "crates/service/generate-reader.sh", "--check")
    # Rehearsal settings must cover new offers, including on a cached Rust run.
    if files & {HOST + "config.rs", "tests/all-on-2/choice.json", "tests/all-on-2/rehearsal.test.js"}:
        run(lines, "bun", "test", "--cwd", "..", "./tests/all-on-2/rehearsal.test.js")
    # Even a page edit or receipt hit must exercise the source readers.
    if reused or "service-core" not in picked:
        # Reuse the exact Cargo feature graph that produced the success.
        source_flags = flags if "service-core" in picked else ["-p", "service-core", "--lib"]
        run(lines, *test, *source_flags, *SOURCE)
    if not picked or reused:
        return
    if scope:
        test += [*flags, "--lib", "-E", host_tests(scope)]
    elif (not host_edit or host_library) and desk and picked <= (SERVICE_LIBS | {"service"}) and all(
            f.startswith(("next/crates/service/src/", "next/crates/service-core/src/",
                          "next/crates/service-mcp/src/")) and not f.endswith("/main.rs") and "/bin/" not in f
            for f in files if f.startswith("next/crates/")):
        test += [*flags, "--lib"]
    else:
        test += [*flags, "--no-tests", "pass"]
    test_and_lint(lines, record, test, flags)
    if token and tree == clean_tree():
        green(token, save=True)


def main(mode, base):
    record = dict(mode=mode, commit=git("rev-parse", "HEAD"), start=time.monotonic(),
                  load=os.getloadavg()[0], threads=int(THREADS), result=1)
    lines = []
    try:
        with scratch() as record["scratch"]:
            check(mode, base, record, lines)
        record["result"] = 0
    finally:
        record["seconds"] = round(time.monotonic() - record.pop("start"), 3)
        used = resource.getrusage(resource.RUSAGE_CHILDREN)
        record["cpu_s"] = round(used.ru_utime + used.ru_stime, 1)
        record["peak_gib"] = round(used.ru_maxrss / 2**20, 2)
        build_log.publish(record, lines)


# Use a stable path for Cargo's incremental units, never a shared test result.
# The caller's Git checkout and its tests see the same files inside this mount.
POOL = Path("/srv/storage/fast0/agent/cache/next-related-v1")
LIMIT = 12 * 1024**3


def mirror(source, dest, previous, workspace=False, verify=False):
    """Preserve timestamps only on byte-identical inputs, even across old checkouts."""
    dest.mkdir(exist_ok=True, parents=True)
    skip = {"target", "node_modules"} if workspace else set()
    old = {p.name for p in dest.iterdir()} - skip
    reset = False
    for path in source.iterdir():
        if path.name in skip:
            continue
        copy = dest / path.name
        old.discard(path.name)
        if path.is_symlink() or copy.is_symlink():
            raise OSError("unsupported source link")
        if path.is_dir():
            reset |= mirror(path, copy, previous, verify=verify)
            continue
        if not path.is_file():
            raise OSError("unsupported input")
        data = path.read_bytes()
        if copy.exists() and copy.read_bytes() == data and copy.stat().st_mode == path.stat().st_mode:
            continue
        if verify:
            sys.exit("Inputs changed while testing")
        reset |= not copy.exists() or path.name in ("Cargo.toml", "Cargo.lock", "build.rs")
        copy.write_bytes(data)
        shutil.copymode(path, copy)
        reset |= copy.stat().st_mtime_ns <= previous
    if verify and old:
        sys.exit("Inputs removed while testing")
    for name in old:
        path = dest / name
        if path.is_dir():
            shutil.rmtree(path)
        else:
            path.unlink()
    return reset or bool(old)


def trim(target, limit=LIMIT):
    if target.exists() and int(output("du", "-sb", str(target)).split()[0]) > limit:
        shutil.rmtree(target)


def shared(base, directory=POOL):
    import fcntl
    start = time.monotonic()
    directory.mkdir(mode=0o700, exist_ok=True)
    with (directory / "lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        done = directory / "complete"
        previous = done.stat().st_mtime_ns if done.exists() else 0
        done.unlink(missing_ok=True)
        slot = directory / "work"
        slot.mkdir(exist_ok=True)
        inputs = directory / "inputs"
        target = directory / "target"
        reset = mirror(Path.cwd(), inputs / "next", previous, workspace=True)
        reset |= mirror(Path("../components/config"), inputs / "config", previous)
        if target.exists() and (reset or not previous):
            shutil.rmtree(target)
        target.mkdir(exist_ok=True)
        (inputs / "next/target").mkdir(exist_ok=True)
        args = ["bwrap", "--die-with-parent", "--dev-bind", "/", "/",
                "--bind", Path.cwd().parent, slot,
                "--ro-bind", inputs / "next", slot / "next",
                "--ro-bind", inputs / "config", slot / "components/config",
                "--bind", target, slot / "next/target"]
        if Path("node_modules").is_dir():
            (inputs / "next/node_modules").mkdir(exist_ok=True)
            args += ["--ro-bind", Path.cwd() / "node_modules", slot / "next/node_modules"]
        print(f"Shared target ready in {time.monotonic() - start:.3f}s", flush=True)
        code = subprocess.call([*args, "--chdir", slot / "next",
                                "--setenv", "CARGO_BUILD_BUILD_DIR", "{workspace-root}/target",
                                "--setenv", "GIT_OPTIONAL_LOCKS", "0",
                                # The slot serves every caller too. A caller that
                                # finds it busy keeps its own Cargo home.
                                *(["--setenv", "CARGO_HOME", home] if (home := account_registry()) else []),
                                sys.executable, "-B", "tools/native.py", "inside", base],
                               pass_fds=(lock.fileno(),))
        # Never retry a failed check as a cache miss.
        try:
            trim(target)
            if not code:
                mirror(Path.cwd(), inputs / "next", previous, workspace=True, verify=True)
                mirror(Path("../components/config"), inputs / "config", previous, verify=True)
                done.touch()
        except OSError as error:
            sys.exit(f"Cannot verify shared inputs: {error}")
        raise SystemExit(code)


# Checkouts that land and release keep warm for every caller.
KEPT = Path("/srv/storage/fast0/agent/worktrees/matrix")


def account_registry():
    account = Path(pwd.getpwuid(os.getuid()).pw_dir) / ".cargo"
    return str(account) if os.access(account / "registry/src", os.W_OK) else None


def one_registry(checkout):
    """Registry paths are part of Cargo's freshness. A session with its own HOME
    or CARGO_HOME made a kept build stale for itself and for the next caller."""
    if any(checkout.is_relative_to(KEPT / name) for name in ("land", "release-tests")):
        if home := account_registry():
            os.environ["CARGO_HOME"] = home


def use_shared(mode):
    # Keep existing warm checkouts (including the landing checkout) on
    # their own incremental history. A shared run writes timings only in
    # the mount, so a new checkout continues to use the same slot.
    return (mode == "related" and THREADS == "24" and not os.environ.get("CARGO_TARGET_DIR")
            and not Path("target/cargo-timings").is_dir() and shutil.which("bwrap"))


if __name__ == "__main__":
    mode, base = sys.argv[1:]
    if mode == "inside":
        main("related", base)
        sys.exit(0)
    one_registry(Path.cwd())
    if use_shared(mode):
        try:
            shared(base)
        except OSError as error:
            print(f"Local target ({error.strerror or error})", flush=True)
    if mode not in ("desk", "related", "staged", "full"):
        sys.exit("expected desk, related, staged or full and a base revision")
    main(mode, base)
