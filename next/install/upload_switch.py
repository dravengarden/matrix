"""Switch the hourly uploader under the host release lock without reloading systemd."""
import os
from pathlib import Path
import subprocess
import tempfile

UNIT = "matrix-next-upload.service"
TIMER = "matrix-next-upload.timer"
UNITS = Path("/etc/systemd/system")
ACTIVE = Path("/opt/matrix-next/upload-active")


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def systemctl(*args):
    return subprocess.check_output(["systemctl", *args], text=True, timeout=30).strip()


def field(unit, name):
    return systemctl("show", unit, "-p", name, "--value")


def check(root):
    require(root.parent == Path("/nix/store") and root.resolve(strict=True) == root,
            "expected an approved store output")
    units = root / "lib/systemd/system"
    for name in (TIMER, UNIT):
        require((units / name).read_bytes() == (UNITS / name).read_bytes(), "different upload policy")
    require(os.access(root / "upload", os.X_OK), "missing launcher")


def select(root):
    with tempfile.TemporaryDirectory(dir=ACTIVE.parent) as tmp:
        link = Path(tmp) / "selection"
        link.symlink_to(root)
        os.replace(link, ACTIVE)
    directory = os.open(ACTIVE.parent, os.O_DIRECTORY)
    try:
        os.fsync(directory)
    finally:
        os.close(directory)


def switch(previous, candidate, *, returning=False):
    """Use approved pinned store Paths. A failed job permits an inspected return."""
    check(previous)
    check(candidate)
    require(ACTIVE.readlink() in (previous, candidate), "stale upload selection")
    require(field(UNIT, "LoadState") == "loaded" and
            field(UNIT, "FragmentPath") == str(UNITS / UNIT) and
            f"path={ACTIVE}/upload ;" in field(UNIT, "ExecStart"), "wrong effective upload unit")
    require(field(TIMER, "ActiveState") == "active", "timer not active")
    state = field(UNIT, "ActiveState")
    require((state == "inactive" and field(UNIT, "Result") == "success") or
            (returning and state == "failed"), "upload still running or failed")
    select(candidate)
    require(ACTIVE.readlink() == candidate, "selection changed")
    return (ACTIVE / "upload").resolve(strict=True)
