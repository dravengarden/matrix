"""Give the same files to the old and the new `matrix config` and compare what
they accept, say and write. Usage: contract.py OLD_MATRIX NEW_MATRIX"""
import subprocess
import sys
import tempfile
from pathlib import Path

HEAD = "schema = 1\n"
FILES = {
    "missing": None,
    "empty": "",
    "schema-only": HEAD,
    "places": HEAD + "[capacity]\nmax_sessions = 5\ndraining = true\n",
    "dotted": HEAD + 'capacity.max_sessions = 0x0a\ndisk.low_watermark = "1.5GiB"\n',
    "lowest": HEAD + "[capacity]\nmax_sessions = 1\n",
    "highest": HEAD + "[capacity]\nmax_sessions = 1024\n",
    "zero": HEAD + "[capacity]\nmax_sessions = 0\n",
    "too-many": HEAD + "[capacity]\nmax_sessions = 1025\n",
    "text": HEAD + '[capacity]\nmax_sessions = "5"\ndraining = "no"\n',
    "typo": HEAD + "[capacity]\nmax_sesions = 5\n",
    "unknown": HEAD + "[limits]\naccounts = 5\n",
    "newer-schema": "schema = 2\n[capacity]\nmax_sessions = 5\n",
    "syntax": HEAD + "[capacity\n",
    "duration": HEAD + '[connection]\ncontroller_probe_timeout = "1w"\n',
    "order": HEAD + '[browser]\nmemory_reserve = "8GiB"\nmemory_max = "1GiB"\n',
    "large": HEAD + "#" * (256 * 1024),
}


def run(program, folder, *args):
    done = subprocess.run([program, "config", *args], cwd=folder, capture_output=True, text=True,
                          env={"PATH": "/usr/bin"}, timeout=30)
    return done.returncode, done.stdout, done.stderr


def session(program, folder):
    """Every answer in order, then every file left behind."""
    said = {}
    for scope in ("device", "service"):
        said[scope, "schema"] = run(program, folder, "schema", "--scope", scope)
        said[scope, "template"] = run(program, folder, "init", "--scope", scope, "--print")
        for form in ("text", "json"):
            said[scope, "explain", form] = run(program, folder, "explain", "--scope", scope, "--format", form)
    for key in ("capacity.max_sessions", "capacity", "capacity.max_sesions", "nothing"):
        said["explain", key] = run(program, folder, "explain", "--scope", "device", key)
    for name, text in FILES.items():
        if text is not None:
            (folder / name).write_text(text)
        for command in ("check", "show"):
            for form in ("text", "json"):
                said[name, command, form] = run(program, folder, command, "--scope", "device", "--file", name,
                                                "--format", form)
    (folder / "link").symlink_to("places")
    said["link"] = run(program, folder, "check", "--scope", "device", "--file", "link")
    target = ("--scope", "device", "--state-dir", "state")
    said["path"] = run(program, folder, "path", *target)
    for command in ("diff", "apply"):
        for name in FILES:
            for form in ("text", "json"):
                said[command, name, form] = run(program, folder, command, *target, "--candidate", name,
                                                "--format", form)
    # The last candidate was too large to be read again once installed.
    (folder / "state/config/matrix-device.toml").unlink()
    for n in range(1, 60):
        (folder / "next").write_text(HEAD + f"[capacity]\nmax_sessions = {n}\n")
        said["apply", n] = run(program, folder, "apply", *target, "--candidate", "next")
    config = folder / "state/config"
    said["installed"] = (config / "matrix-device.toml").read_text()
    said["history"] = [p.read_text() for p in sorted((config / "history").iterdir())]
    said["modes"] = [(p.name, oct(p.stat().st_mode)) for p in sorted(config.iterdir())]
    assert len(said["history"]) == 50, len(said["history"])
    return said


if __name__ == "__main__":
    answers = []
    for program in sys.argv[1:]:
        with tempfile.TemporaryDirectory() as folder:
            answers.append(session(Path(program).resolve(), Path(folder)))
    old, new = answers
    different = [key for key in old if old[key] != new[key]]
    for key in different:
        print(key, "\nold:", str(old[key])[:600], "\nnew:", str(new[key])[:600])
    codes = [answer[0] for answer in old.values() if isinstance(answer, tuple)]
    print(f"{len(old)} answers, {codes.count(0)} accepted, {len(codes) - codes.count(0)} refused, "
          f"{len(different)} different")
    sys.exit(bool(different))
