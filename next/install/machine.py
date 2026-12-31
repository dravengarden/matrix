"""Run from the dedicated private Machine directory under the user manager."""
import json
import os
import sys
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


def capacity():
    """What the Device file sets itself. The resident checks the file and
    refuses to start with an invalid one, so anything unreadable says nothing."""
    config = Path("state/config")
    file = config / "matrix-device.toml"
    if not os.path.lexists(file):
        file = config / "cowboy-device.toml"
    try:
        table = tomllib.loads(file.read_text()).get("capacity")
    except (OSError, ValueError):
        return {}
    return table if isinstance(table, dict) else {}


home, user, runtime = sys.argv[1:]
root = Path.cwd()
resident = root / "pins/machine/bin/next-machine-copy"
workspaces = root / "config/workspaces.json"
machine = os.environ["NEXT_MACHINE_ID"]
worker = os.environ["NEXT_WORKER"]
# The host policy of a Machine browser names the state directory by its full
# path, so such a Machine keeps its state there.
state = Path(os.environ.get("NEXT_STATE", root / "state"))
browser = os.environ.get("NEXT_BROWSER", "0")
if browser not in ("0", "1"):
    refuse("invalid Machine browser switch")
if not all((machine, os.environ["NEXT_SERVICE_ID"], os.environ["NEXT_URL"],
            os.environ["NEXT_GENERATION"], Path(worker).is_absolute())):
    refuse("incomplete resident configuration")
if not os.access(resident, os.X_OK) or not os.access(worker, os.X_OK):
    refuse("missing Machine or worker executable")
if not state.is_absolute() or state.resolve() != state or not state.is_dir() or not (root / "worktrees").is_dir():
    refuse("missing dedicated Machine directories")
if not json.loads(workspaces.read_bytes())["workspaces"]:
    refuse("empty Machine workspace list")
env = dict(HOME=home, USER=user, LOGNAME=user, LANG="C.UTF-8", PATH="/run/current-system/sw/bin",
           XDG_RUNTIME_DIR=runtime, DBUS_SESSION_BUS_ADDRESS=f"unix:path={runtime}/bus",
           SSL_CERT_FILE="/etc/ssl/certs/ca-certificates.crt")
places = os.environ.get("NEXT_MAX_SESSIONS", "2")
if places not in map(str, range(1, 11)):
    refuse("invalid Machine session limit")
for name in ("TMPDIR", "XDG_CACHE_HOME", "SCCACHE_DIR", "BUN_INSTALL_CACHE_DIR",
             "NPM_CONFIG_CACHE", "PIP_CACHE_DIR", "GOCACHE", "GOMODCACHE"):
    value = os.environ.get("NEXT_" + name)
    if value is not None:
        if not Path(value).is_absolute() or not Path(value).is_dir():
            refuse("missing Machine tool directory " + name)
        env[name] = value
for name in ("CARGO_BUILD_JOBS", "RAYON_NUM_THREADS", "CMAKE_BUILD_PARALLEL_LEVEL",
             "GOMAXPROCS", "NIX_BUILD_CORES"):
    value = os.environ.get("NEXT_" + name)
    if value is not None:
        if not value.isascii() or not value.isdecimal() or len(value) > 4 or int(value) == 0:
            refuse("invalid Machine parallelism " + name)
        env[name] = value
sockets = os.environ.get("RUNTIME_DIRECTORY", f"{runtime}/matrix-next-01")
# The browser arrives as a signed plugin, so its Machine admits installing one.
if browser == "1":
    env["MATRIX_MACHINE_BROWSER"] = "1"
args = [str(resident), *(["--plugin-operation-admission"] if browser == "1" else ["--no-browser"]), "--spawn-mode", "systemd-user",
        "--controller-url=" + os.environ["NEXT_URL"],
        "--service-id=" + os.environ["NEXT_SERVICE_ID"], "--machine-id=" + machine,
        "--display-name=next-01", "--worker-command=" + worker,
        "--desired-generation=" + os.environ["NEXT_GENERATION"],
        f"--state-dir={state}", f"--worktree-root={root}/worktrees",
        f"--workspace-config={workspaces}", f"--socket={sockets}/broker.sock",
        f"--provider-usage-socket={sockets}/usage.sock"]
# A flag wins over the Device file, so only what the file leaves out is passed.
written = capacity()
if "max_sessions" not in written:
    args += ["--max-sessions", places]
if "draining" not in written:
    args.append("--draining=false")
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
