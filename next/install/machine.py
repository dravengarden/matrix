"""Run from the dedicated private Machine directory under the user manager."""
import json
import os
import sys
from pathlib import Path


def refuse(reason):
    print(reason, file=sys.stderr)
    sys.exit(78)


def enrollment(machine):
    receipt = Path("state/machine-id")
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


home, user, runtime = sys.argv[1:]
root = Path.cwd()
resident = root / "pins/machine/bin/next-machine-copy"
workspaces = root / "config/workspaces.json"
machine = os.environ["NEXT_MACHINE_ID"]
worker = os.environ["NEXT_WORKER"]
if not all((machine, os.environ["NEXT_SERVICE_ID"], os.environ["NEXT_URL"],
            os.environ["NEXT_GENERATION"], Path(worker).is_absolute())):
    refuse("incomplete resident configuration")
if not os.access(resident, os.X_OK) or not os.access(worker, os.X_OK):
    refuse("missing Machine or worker executable")
if not (root / "state").is_dir() or not (root / "worktrees").is_dir():
    refuse("missing dedicated Machine directories")
if not json.loads(workspaces.read_bytes())["workspaces"]:
    refuse("empty Machine workspace list")
env = dict(HOME=home, USER=user, LOGNAME=user, LANG="C.UTF-8", PATH="/run/current-system/sw/bin",
           XDG_RUNTIME_DIR=runtime, DBUS_SESSION_BUS_ADDRESS=f"unix:path={runtime}/bus",
           SSL_CERT_FILE="/etc/ssl/certs/ca-certificates.crt")
args = [str(resident), "--no-browser", "--spawn-mode", "systemd-user", "--max-sessions", "2",
        "--draining=false", "--controller-url=" + os.environ["NEXT_URL"],
        "--service-id=" + os.environ["NEXT_SERVICE_ID"], "--machine-id=" + machine,
        "--display-name=next-01", "--worker-command=" + worker,
        "--desired-generation=" + os.environ["NEXT_GENERATION"],
        f"--state-dir={root}/state", f"--worktree-root={root}/worktrees",
        f"--workspace-config={workspaces}", f"--socket={runtime}/matrix-next-01/broker.sock",
        f"--provider-usage-socket={runtime}/matrix-next-01/usage.sock"]
os.execve(resident, args + enrollment(machine), env)
