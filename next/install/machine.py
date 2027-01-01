"""Run from the dedicated private Machine directory under the user manager."""
import json
import os
import re
import shlex
import shutil
import stat
import sys
import time
import tomllib
from pathlib import Path


def refuse(reason):
    print(reason, file=sys.stderr)
    sys.exit(78)


def enrollment(machine, state):
    receipt = state / "machine-id"
    token = Path("config/enroll.once")
    pending = Path("config/enroll.pending")
    if receipt.exists():
        if receipt.read_text().strip() != machine:
            refuse("Machine identity mismatch")
        return []
    if pending.exists() or not token.is_file() or token.is_symlink() or not token.stat().st_size:
        refuse("first enrollment missing or uncertain, review before retry")
    # The resident deletes the supplied file after storing machine-id. A cut
    # before that receipt must never retry an uncertain enrollment on restart.
    token.rename(pending)
    return [f"--enrollment-token-file={pending.absolute()}"]


def capacity(state):
    """What the Device file sets itself. The resident checks the file and
    refuses to start with an invalid one, so anything unreadable says nothing."""
    config = state / "config"
    file = config / "matrix-device.toml"
    if not os.path.lexists(file):
        file = config / "cowboy-device.toml"
    try:
        table = tomllib.loads(file.read_text()).get("capacity")
    except (OSError, ValueError):
        return {}
    return table if isinstance(table, dict) else {}


DIRECTORIES = ("TMPDIR", "XDG_CACHE_HOME", "SCCACHE_DIR", "BUN_INSTALL_CACHE_DIR",
               "NPM_CONFIG_CACHE", "PIP_CACHE_DIR", "GOCACHE", "GOMODCACHE")
COUNTS = ("CARGO_BUILD_JOBS", "RAYON_NUM_THREADS", "CMAKE_BUILD_PARALLEL_LEVEL",
          "GOMAXPROCS", "NIX_BUILD_CORES")
SETTINGS = {"NEXT_" + name for name in (
    "MACHINE_ID", "SERVICE_ID", "URL", "ADDRESS", "GENERATION", "WORKER", "STATE", "BROWSER",
    "MAX_SESSIONS", "FLOOR", "FILES", "EXECUTION", "WORKSPACE_STORAGE_ROOTS",
    *DIRECTORIES, *COUNTS,
)}


def check_names():
    names = {key for key in os.environ if key.startswith("NEXT_")}
    # systemd ignores some invalid assignments before starting the launcher.
    path = Path("config/resident.env")
    if path.is_file():
        for line in path.read_text().splitlines():
            line = line.strip()
            if line and not line.startswith(("#", ";")):
                key, sep, _ = line.partition("=")
                if not sep or key.strip() not in SETTINGS:
                    refuse("unknown setting in resident.env")
    if names - SETTINGS:
        refuse("unknown Machine setting: " + min(names - SETTINGS))


def retry(folder):
    # With RestartSec=15 alone six failures exhaust the five-minute budget.
    print(f"workspace storage unavailable at {folder}, retry after mount", file=sys.stderr)
    time.sleep(60)
    sys.exit(75)


def validate_storage(source, folder):
    marker = folder / ".cowboy-storage"
    if marker.is_symlink() or (source / ".git").is_symlink():
        refuse("symlink in local workspace storage")
    try:
        if (source.resolve(strict=True) != source or folder.resolve(strict=True) != folder
                or not folder.is_dir()):
            refuse("invalid local workspace storage path")
        # The resident checks again while pinning the root. Catch incomplete
        # mount provisioning here, before enrollment and rapid CLI failures.
        fd = os.open(marker, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        try:
            info = os.fstat(fd)
            if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid()
                    or folder.stat().st_uid != os.getuid()):
                refuse("invalid local workspace storage marker or owner")
            ready = os.read(fd, 64) == b"cowboy-workspace-storage-v1\n"
        finally:
            os.close(fd)
        if not ready:
            retry(folder)
        if not (source / ".git").is_dir():
            refuse("local workspace storage needs a Git checkout")
    except OSError:
        retry(folder)


def storage_args(registered):
    # Only the Machine supplies destinations. A marker or the dedicated
    # development/checkout layout requires an explicit route, even if the
    # setting is entirely absent or the disk has not mounted yet.
    raw = os.environ.get("NEXT_WORKSPACE_STORAGE_ROOTS")
    sources = {line.partition("=")[2] for line in registered}
    result = []
    seen = set()
    try:
        pairs = shlex.split(raw) if raw is not None else []
        if raw is not None and not pairs:
            refuse("empty workspace storage mapping")
        for pair in pairs:
            name, _, destination = pair.partition("=")
            source, folder = Path(name), Path(destination)
            if (name in seen or folder.is_relative_to(source)
                    or any(not p.is_absolute() or ".." in p.parts or p == Path("/")
                           or str(p) != text or not text.isprintable()
                           for p, text in ((source, name), (folder, destination)))):
                refuse("invalid local workspace storage mapping")
            seen.add(name)
            if name not in sources:
                print(f"ignoring storage for {name}: source not registered", file=sys.stderr)
                continue
            validate_storage(source, folder)
            result.append("--workspace-storage-root=" + pair)
        for name in sources:
            source = Path(name).resolve()
            if (source.parts[-2:] == ("development", "checkout")
                    or os.path.lexists(source.parent / ".cowboy-storage")):
                if f"--workspace-storage-root={source}={source.parent}" not in result:
                    refuse(f"workspace {name} requires its local storage route")
    except (OSError, ValueError, RuntimeError):
        refuse("invalid local workspace storage mapping")
    return result


check_names()

# NixOS, or Ubuntu on ovh.
PROGRAMS = "/run/current-system/sw/bin:/usr/bin:/bin"
home, user, runtime = sys.argv[1:]
root = Path.cwd()
resident = root / "pins/machine/bin/next-machine-copy"
workspaces = root / "config/workspaces.json"
machine = os.environ["NEXT_MACHINE_ID"]
worker = os.environ.get("NEXT_WORKER", "")
# The host policy of a Machine browser names the state directory by its full
# path, so such a Machine keeps its state there.
state = Path(os.environ.get("NEXT_STATE", root / "state"))
browser = os.environ.get("NEXT_BROWSER", "0")
if browser not in ("0", "1", "only"):
    refuse("invalid Machine browser switch")
# Such a Machine runs no agent: it has no worker program, takes no session and
# knows no project directory.
only = browser == "only"
if only and any(os.environ.get(name) for name in
                ("NEXT_WORKER", "NEXT_FILES", "NEXT_EXECUTION", "NEXT_FLOOR", "NEXT_MAX_SESSIONS")):
    refuse("a browser Machine takes no worker settings")
if only:
    worker = shutil.which("false", path=PROGRAMS) or ""
if not all((machine, os.environ["NEXT_SERVICE_ID"], os.environ["NEXT_URL"],
            os.environ["NEXT_GENERATION"], Path(worker).is_absolute())):
    refuse("incomplete resident configuration")
if not os.access(resident, os.X_OK) or not os.access(worker, os.X_OK):
    refuse("missing Machine or worker executable")
if not state.is_absolute() or state.resolve() != state or not state.is_dir() or not (root / "worktrees").is_dir():
    refuse("missing dedicated Machine directories")
registered = json.loads(workspaces.read_bytes())["workspaces"]
if bool(registered) == only:
    refuse("empty Machine workspace list" if not only else "a browser Machine has no project directory")
env = dict(HOME=home, USER=user, LOGNAME=user, LANG="C.UTF-8", PATH=PROGRAMS,
           XDG_RUNTIME_DIR=runtime, DBUS_SESSION_BUS_ADDRESS=f"unix:path={runtime}/bus",
           SSL_CERT_FILE="/etc/ssl/certs/ca-certificates.crt")
places = os.environ.get("NEXT_MAX_SESSIONS", "2")
if places not in map(str, range(1, 11)):
    refuse("invalid Machine session limit")
for name in DIRECTORIES:
    value = os.environ.get("NEXT_" + name)
    if value is not None:
        if not Path(value).is_absolute() or not Path(value).is_dir():
            refuse("missing Machine tool directory " + name)
        env[name] = value
for name in COUNTS:
    value = os.environ.get("NEXT_" + name)
    if value is not None:
        if not value.isascii() or not value.isdecimal() or len(value) > 4 or int(value) == 0:
            refuse("invalid Machine parallelism " + name)
        env[name] = value
sockets = os.environ.get("RUNTIME_DIRECTORY", f"{runtime}/matrix-next-01")
# The browser arrives as a signed plugin, so its Machine admits installing one.
if browser != "0":
    env["MATRIX_MACHINE_BROWSER"] = "1"
args = [str(resident), *(["--plugin-operation-admission"] if browser != "0" else ["--no-browser"]), "--spawn-mode", "systemd-user",
        "--controller-url=" + os.environ["NEXT_URL"],
        "--service-id=" + os.environ["NEXT_SERVICE_ID"], "--machine-id=" + machine,
        "--display-name=next-01", "--worker-command=" + worker,
        "--desired-generation=" + os.environ["NEXT_GENERATION"],
        f"--state-dir={state}", f"--worktree-root={root}/worktrees",
        f"--workspace-config={workspaces}", f"--socket={sockets}/broker.sock",
        f"--provider-usage-socket={sockets}/usage.sock"]
args.extend(storage_args(registered))
# A forward on this host, when the Machine cannot reach the service directly.
# The name in NEXT_URL is still the one the certificate must carry.
address = os.environ.get("NEXT_ADDRESS")
if address is not None:
    if not re.fullmatch(r"127\.0\.0\.1:[1-9][0-9]{3,4}", address):
        refuse("the address of the service must be a port on 127.0.0.1")
    args.append("--controller-address=" + address)
# A flag wins over the Device file, so only what the file leaves out is passed.
written = capacity(state)
if "max_sessions" not in written:
    args += ["--max-sessions", places]
if only or "draining" not in written:
    args.append("--draining=" + ("true" if only else "false"))
floor = os.environ.get("NEXT_FLOOR")
if floor is not None:
    if Path(floor).parent != Path("/nix/store"):
        refuse("Machine floor must name a store file")
    # A missing file or one for another key closes only the vendors that need
    # it. The resident says so and keeps serving the others.
    args.append("--machine-floor=" + floor)
files = os.environ.get("NEXT_FILES")
if files:
    env["MATRIX_CHECK_BROKER"] = f"{runtime}/matrix-next-01/broker.sock"
    if not Path(files).is_absolute() or not os.access(files, os.X_OK):
        refuse("missing file search program")
    # The resident starts and restarts the program it finds under this name.
    link = state / "bootstrap/cowboy-code-adapter"
    link.parent.mkdir(exist_ok=True)
    link.unlink(missing_ok=True)
    link.symlink_to(files)
    args.append(f"--code-adapter-socket={sockets}/files.sock")
execution = os.environ.get("NEXT_EXECUTION")
if execution is not None:
    # The pinned executor of a Machine that serves files for a worker elsewhere.
    if Path(execution).parent != Path("/nix/store") or not Path(execution).is_file():
        refuse("missing execution configuration")
    args.append("--execution-config=" + execution)
os.execve(resident, args + enrollment(machine, state), env)
