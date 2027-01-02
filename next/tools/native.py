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
import tomllib

import build_log

SOURCE = ["every_table_is_named_once", "every_table_of_the_service_is_known",
          "every_route_says_what_it_does_in_the_trash",
          "the_live_release_knows_every_table_or_its_way_back_is_written_down"]
THREADS = "24" if platform.node().split(".")[0] == "hawk" else "8"
# The release gate runs behind tools/with-llvm. Everything else is Cranelift.
CODEGEN = os.environ.get("CARGO_PROFILE_DEV_CODEGEN_BACKEND", "cranelift")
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
                      "flake.", "rust-toolchain", "next/clippy.toml", ".config/nextest", "next/.config/nextest"))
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
SERVICE = SERVICE_LIBS | {"service"}
HOST = "next/crates/service-core/src/host/"
MCP = "next/crates/service-mcp/src/host/"
ROOTS = {"next/crates/service-core/src/": "", "next/crates/service-mcp/src/": "",
         "next/crates/service/tests/": "tests/"}
TABLE = tomllib.loads(Path(__file__).resolve().with_name("areas.toml").read_text())
# The release holds this lock while it tests. See release/tests.sh.
RELEASE = Path("/srv/storage/fast0/agent/worktrees/matrix/release-tests/lock")


def area_of(file):
    """The area and the path that named it, or None for the kernel."""
    for root, prefix in ROOTS.items():
        if file.startswith(root):
            rest = prefix + file.removeprefix(root)
            found = [(len(path), area, path) for area, row in TABLE["area"].items()
                     for path in row["source"] if rest.startswith((path + ".", path + "/"))]
            return max(found)[1:] if found else None
    return None


def areas(files):
    """Areas of the changed files of the service, and the kernel files among them."""
    reached, kernel = {}, []
    for file in sorted(files):
        if not file.startswith(("next/crates/service/", "next/crates/service-core/",
                                "next/crates/service-mcp/")):
            continue
        if found := area_of(file):
            reached.setdefault(found[0], set()).add(found[1])
        elif file.endswith((".rs", ".sql", ".toml", ".txt")):
            kernel.append(file)
    return reached, kernel


def pattern(name):
    return re.escape(name[:-3]) + "::[^:]+$" if name.endswith("::*") else \
        "[^:]+$" if name == "*" else re.escape(name) + "(::|$)"


def program(binary, names):
    """Names of one test program, as a filter of nextest."""
    if not names:
        return "none()"
    start = "^(websocket::)?" if binary == "host" else "^"
    return f"(binary(={binary}) & test(/{start}({'|'.join(pattern(n) for n in names)})/))"


# More tests through the whole service in one run are a regression run.
MOST = 60


def staged_filter():
    """What only its own harness can run, and what only a release can. One list for all."""
    text = Path(__file__).resolve().with_name("staged-filter").read_text().splitlines()
    return " ".join(line for line in text if not line.startswith("#")), \
        " | ".join(line.removeprefix("# release: ") for line in text if line.startswith("# release: "))


def through_service(named, fixed, landed=()):
    """Tests through the whole service: the fixed set, areas that somebody named, and
    what a landing of the changed areas compares with a recording."""
    late, parts = TABLE["late"], []
    for binary in ("host", "joined"):
        names = sorted({n for area in named for n in TABLE["area"][area].get(binary, [])})
        if names:
            parts.append(f"({program(binary, names)} - {program(binary, late[binary])})")
    installed = bool(os.environ.get("ROLLBACK_INSTALL"))
    if fixed:
        parts.append(program("host", TABLE["fixed"]["host"] + (TABLE["fixed"]["rollback"] if installed else [])))
    if recorded := sorted({n for area in landed for n in TABLE["area"][area].get("landing", [])}):
        parts.append(program("host", recorded))
    if not parts:
        return ""
    able, release = staged_filter()
    chosen = f"({' | '.join(parts)}) & {able} - ({release})"
    if not installed:
        chosen += f" - {program('host', TABLE['fixed']['rollback'] + TABLE['way_back']['host'])}"
    return chosen


def quick(reached):
    """The quick tests of these areas: the modules that the changed paths are."""
    paths = sorted({p.replace("/", "::") for found in reached.values() for p in found
                    if not p.startswith("tests/")})
    groups = [f"(?:^|::){name}$" for name in SOURCE] + [f"^{p}::" for p in paths]
    return " | ".join(f"test(/{group}/)" for group in groups)


def size():
    """service-core only shrinks."""
    lines = sum(p.read_bytes().count(b"\n") for p in Path("crates/service-core/src").rglob("*.rs"))
    row = TABLE["size"]
    limit, more = row["service-core"], sum(row["open"].values())
    print(f"service-core: {lines} lines, {limit} and {more} of open branches allowed", flush=True)
    if lines > limit + more:
        raise SystemExit("service-core only shrinks. Put the new code into the crate of its area. See tools/areas.toml")
    if lines < limit - 1000:
        raise SystemExit(f"service-core has shrunk. Lower its number in tools/areas.toml to {lines}")


# A test on the real clock, and a wait or a clock that no test can move. Those of
# product code are refused by Clippy.
REAL_TEST = re.compile(r"#\[tokio::test(?![^\]]*start_paused)")
REAL = re.compile(r"(?<!clock::)\b(?:sleep|sleep_until|timeout|timeout_at|interval|interval_at|recv_timeout|park_timeout|block|"
                  r"wait_timeout\w*)\(|\bInstant::now\(|\bSystemTime::now\(")


def real_time():
    """No test waits for real time. The old tests and places only become fewer."""
    found = {"tests": 0, "places": 0}
    for file in Path("crates").rglob("*.rs"):
        if "clock" in file.parts[1:2] or "target" in file.parts:
            continue
        text = file.read_text()
        if file.parts[2] != "tests" and not file.stem.endswith("tests") and "tests" not in file.parts:
            # Below the product code of a file stand its tests.
            at = text.find("#[cfg(test)]\nmod ")
            text = text[at:] if at >= 0 else ""
        found["tests"] += len(REAL_TEST.findall(text))
        found["places"] += len(REAL.findall(text))
    for what, count in found.items():
        limit = TABLE["time"][what]
        print(f"real time: {count} {what}, {limit} allowed", flush=True)
        if count > limit:
            raise SystemExit("A test runs on the real clock. Use #[tasks::test], see AGENTS.md. "
                             "A limit that only ends a broken test is awaited() or NEVER")
        if count < limit - 50:
            raise SystemExit(f"Less runs on the real clock. Lower {what} in tools/areas.toml to {count}")


def release_only(mode):
    """A full run is hard to start: the release names its candidate and holds the lock."""
    import fcntl
    if os.environ.get("NEXT_CANDIDATE") == git("rev-parse", "HEAD"):
        try:
            with RELEASE.open() as lock:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return
        except OSError:
            pass
    raise SystemExit(f"refused: {mode} is the full regression. Only release/tests.sh runs it, once for a release "
                     "candidate. Use desk or related, they choose by area. See tools/areas.toml")


PACKS = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache")) / "next-pack"
WASM = Path("/nix/store/2yhb985pk1li9ixgd26kcybcj95m33is-rust-minimal-1.99.1")


def staged_pack(lines):
    """The session Pack of this checkout, built only when its sources changed."""
    if os.environ.get("SESSION_FIXTURE"):
        return
    inputs = output("git", "ls-files", "packs/session", "crates/session-core", "crates/actor-contract",
                    "Cargo.lock").split("\n")
    h = hashlib.sha256()
    for file in inputs:
        if Path(file).is_file():
            h.update(f"{file}\0".encode() + Path(file).read_bytes())
    pack = PACKS / h.hexdigest()[:24]
    if not pack.is_dir():
        PACKS.mkdir(mode=0o700, parents=True, exist_ok=True)
        if "WASM_TOOLCHAIN" not in os.environ and WASM.is_dir():
            os.environ["WASM_TOOLCHAIN"] = str(WASM)
        own = []
        run(own, "bash", "crates/session-core/build-wasm.sh")
        lines += own
        made = Path(tempfile.mkdtemp(dir=PACKS)) / "pack"
        run(lines, "bash", "packs/session/stage.sh", own[-1].strip(), str(made))
        try:
            made.rename(pack)
        except OSError:
            if not pack.is_dir():
                raise
        shutil.rmtree(made.parent, ignore_errors=True)
    os.environ["SESSION_FIXTURE"] = str(pack)


def translator(lines, reached):
    if "translation" in reached:
        run(lines, "translator/build.sh")
        os.environ["TRANSLATOR_FIXTURE"] = str(Path("translator/.test").resolve())


def service_tests(lines, test, flags, chosen, named):
    """Only these tests start the whole service."""
    staged_pack(lines)
    translator(lines, named)
    which = [*flags, "--test", "host", "--test", "joined", "--run-ignored", "only", "-E", chosen]
    found = output("bash", "tools/with-c-cache", "cargo", "nextest", "list", "--locked",
                   "--message-format", "json", *which)
    count = matches(found)
    print(f"Tests through the whole service: {count} chosen, at most {MOST}", flush=True)
    if count > MOST:
        raise SystemExit(f"refused: {count} tests through the whole service are a regression run, which only a "
                         f"release candidate makes. Name fewer areas, or single tests with cargo nextest. "
                         "See tools/native.md")
    run(lines, *test, "--no-tests", "pass", *which)


def matches(listed):
    """with-c-cache adds its own lines, also right behind the last brace."""
    listed, _ = json.JSONDecoder().raw_decode(listed, listed.index('{"'))
    return sum(case["filter-match"]["status"] == "matches"
               for suite in listed["rust-suites"].values()
               for case in suite["testcases"].values())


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


def test_and_lint(lines, record, test, flags, then=None):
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
            # With more to compile for the tests, they go before Clippy.
            run(lines, *test, on_start=None if then else start_lint)
            if then:
                then()
            result = "passed"
        finally:
            record["feedback_s"] = round(time.monotonic() - record["start"], 3)
            print(f"Tests {result} in {record['feedback_s']:.2f}s", flush=True)
        if lint is None:
            start_lint()
        fmt.result()
        lint.result()


def check(mode, base, record, lines, named=()):
    if mode in ("staged", "full"):
        release_only(mode)
    # Its tests refuse a long run that nobody chose. See tests/join/awaited.rs.
    os.environ["NEXT_TESTS"] = mode
    files = set(git("diff", "--name-only", "-z", "--no-renames", base).split("\0"))
    files.update(git("ls-files", "--others", "--exclude-standard", "-z").split("\0"))
    packages = json.loads(output("cargo", "metadata", "--offline", "--locked",
                                 "--no-deps", "--format-version=1"))["packages"]
    files.discard("")
    desk = mode == "desk"
    changed, picked = select(packages, files, desk)
    reached, kernel = areas(files)
    if picked & SERVICE:
        picked.update(SERVICE_LIBS)
    if mode in ("staged", "full"):
        picked = {p["name"] for p in packages}
    tree = clean_tree()
    record.update(changed=sorted(changed), selected=sorted(picked), tree=tree, areas=sorted(reached))
    token = key(tree, picked) if tree and picked and mode == "related" else None
    reused = green(token)
    record["reused"] = reused
    print(f"{mode}: {sorted(picked)}, areas={sorted(reached)}, reused={reused}", flush=True)
    for file in kernel:
        print(f"  kernel: {file}", flush=True)
    if mode in ("desk", "related") and picked:
        size()
        real_time()
    # The fixed set runs at a landing, or for what every area stands on.
    whole = bool(picked & SERVICE) and (bool(kernel) or not reached)
    if whole or named:
        picked.update(SERVICE)
    flags = [arg for name in sorted(picked) for arg in ("-p", name)]
    test = ["cargo", "nextest", "run", "--locked", "--timings", "--test-threads", THREADS,
            "--no-fail-fast", "--retries", "0", "--status-level", "pass", "--failure-output", "final"]
    if mode != "full":
        test += ["--tool-config-file", f"matrix:{Path(__file__).resolve().with_name('priority.toml')}"]
    def built():
        record["build_s"] = round(time.monotonic() - record["start"], 3)

    if mode == "staged":
        expression, _ = staged_filter()
        # One of them runs the translator beside the service.
        run(lines, "translator/build.sh")
        os.environ["TRANSLATOR_FIXTURE"] = str(Path("translator/.test").resolve())
        run(lines, *test, "--workspace", "--run-ignored", "only", "-E", expression, on_start=built)
        return
    if mode == "full":
        run(lines, *test, "--workspace", on_start=built)
        return
    if desk:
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
    # The release runs every test through the service itself, after related.
    chosen = "" if os.environ.get("NEXT_CANDIDATE") or not picked & SERVICE else \
        through_service(named, whole or not desk, () if desk else reached)
    then = (lambda: service_tests(lines, test, flags, chosen, named)) if chosen else None
    quick_test = test + [*flags, "--no-tests", "pass"]
    if desk and picked <= SERVICE and not whole:
        staged_pack(lines)
        translator(lines, reached)
        quick_test = [*test, *(f for name in sorted(SERVICE) for f in ("-p", name)), "--lib",
                      "--no-tests", "pass", "--run-ignored", "all", "-E", quick(reached)]
    test_and_lint(lines, record, quick_test, flags, then)
    if token and tree == clean_tree():
        green(token, save=True)


def main(mode, base, named=()):
    record = dict(mode=mode, codegen=CODEGEN, commit=git("rev-parse", "HEAD"), start=time.monotonic(),
                  load=os.getloadavg()[0], threads=int(THREADS), result=1)
    lines = []
    try:
        with scratch() as record["scratch"]:
            check(mode, base, record, lines, named)
        record["result"] = 0
    finally:
        record["seconds"] = round(time.monotonic() - record.pop("start"), 3)
        used = resource.getrusage(resource.RUSAGE_CHILDREN)
        record["cpu_s"] = round(used.ru_utime + used.ru_stime, 1)
        record["peak_gib"] = round(used.ru_maxrss / 2**20, 2)
        build_log.publish(record, lines)


# Use a stable path for Cargo's incremental units, never a shared test result.
# The caller's Git checkout and its tests see the same files inside this mount.
# Only Cranelift builds use it. v1 holds what LLVM built before.
POOL = Path("/srv/storage/fast0/agent/cache/next-related-v2")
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
    return (mode == "related" and THREADS == "24" and CODEGEN != "llvm" and not os.environ.get("CARGO_TARGET_DIR")
            and not Path("target/cargo-timings").is_dir() and shutil.which("bwrap"))


if __name__ == "__main__":
    mode, base, *named = sys.argv[1:]
    if named and (mode != "desk" or not set(named) <= set(TABLE["area"])):
        sys.exit("only desk takes areas, and only these: " + " ".join(sorted(TABLE["area"])))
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
    main(mode, base, named)
