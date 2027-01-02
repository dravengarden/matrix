"""On ovh, as root: start the new program on a restored copy of the ledger, then the present one on the same copy.

  rehearse.py NEW_ID OLD_ID NEW_CONFIGURATION OLD_CONFIGURATION

No network, no real state: a private folder below /opt/matrix-next, gone at the end. Prints counts only.
"""
import json
import os
from pathlib import Path
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time
import urllib.request

HOME = Path("/opt/matrix-next")


def inside(program, config, uploader=None):
    """In the closed unit: healthy within a minute, and it ends by itself when asked."""
    listen, name = (json.loads(Path(config).read_text())[k] for k in ("listen", "public_name"))
    if uploader:
        copies = Path(json.loads(Path(config).read_text())["backup"])
        if any(copies.iterdir()):
            raise ValueError("expected empty rehearsal copies")
    service = subprocess.Popen([program, "--config", config])
    try:
        for _ in range(60):
            time.sleep(1)
            if service.poll() is not None:
                sys.exit(f"it ended with {service.returncode}")
            try:
                request = urllib.request.Request(f"http://{listen}/healthz", headers={"Host": name})
                health = json.load(urllib.request.urlopen(request, timeout=5))
            except (OSError, ValueError):
                continue
            if health["blocked"] is False:
                if uploader:
                    if not any(p.suffix == ".sqlite" for p in copies.iterdir()):
                        service.send_signal(signal.SIGUSR1)
                    for _ in range(180):
                        time.sleep(1)
                        if any(p.suffix == ".sqlite" for p in copies.iterdir()):
                            break
                    subprocess.run([sys.executable, "-IB", Path(__file__).with_name("read_copy.py"),
                                    uploader, copies], check=True)
                return
        sys.exit("not healthy after a minute")
    finally:
        service.terminate()
        service.wait(30)


def prepare_signin(settings, work, unit):
    protocol = settings.get("protocol", "v4")
    if protocol == "v4":
        field, name = "client_secret_file", "signin-key.json"
    elif protocol == "v1":
        field, name = "v1_seed_file", "signin-v1-seed"
    else:
        raise ValueError("unknown sign-in protocol")
    settings["state_dir"] = str(work / "signin")
    settings[field] = f"/run/credentials/{unit}.service/{name}"
    return name


def main(new, old, *configurations):
    from snapshot import latest
    from check_places import check
    from worker_guard import verify
    verify(json.loads(sys.stdin.readline()), *(json.loads(Path(name).read_text()) for name in reversed(configurations)))
    check(json.loads(Path(configurations[0]).read_text()), Path("/etc/matrix-next/approved-provider-machines.json"))
    os.umask(0o077)
    unit = f"matrix-next-rehearsal-{os.getpid()}"
    with latest() as (_, raw), tempfile.TemporaryDirectory(dir=HOME, prefix=".rehearsal-") as scratch:
        work, db = Path(scratch), Path(scratch) / "ledger/ledger.sqlite"
        for name in ("ledger", "witness", "copies", "signin"):
            (work / name).mkdir()
        shutil.copyfile(raw, db)
        credentials = {}
        for label, source in zip((new, old), configurations):
            config = json.loads(Path(source).read_text())
            # A copy must not ask the translator that runs here.
            config.pop("settings_translation", None)
            config.update(ledger=str(work / "ledger"), witness=str(work / "witness/generation"), backup=str(work / "copies"))
            credentials[label] = prepare_signin(config["signin"], work, unit)
            (work / label).write_text(json.dumps(config))
        for path in [work, *work.rglob("*")]:
            shutil.chown(path, "matrix-next", "matrix-next")

        def closed(label, *command):
            name = credentials[label]
            done = subprocess.run(["systemd-run", "--quiet", "--wait", "--pipe", "--collect", "--unit", unit, "-p", "User=matrix-next",
                                   "-p", f"LoadCredential={name}:/etc/matrix-next/{name}",
                                   "-p", "PrivateNetwork=yes", "-p", "PrivateTmp=yes", "-p", "ProtectSystem=strict", "-p", "ProtectHome=yes",
                                   "-p", "NoNewPrivileges=yes", "-p", "MemoryMax=1G", "-p", "RuntimeMaxSec=300", "-p", f"ReadWritePaths={work}",
                                   *map(str, command)], capture_output=True, text=True, timeout=320)
            if done.returncode:
                sys.exit(f"refused: {Path(command[0]).name} ended with {done.returncode}: {done.stderr.strip()[-600:]}")

        def rows():
            with sqlite3.connect(f"{db.as_uri()}?mode=ro", uri=True) as c:
                if c.execute("PRAGMA quick_check").fetchone() != ("ok",):
                    sys.exit("refused: the copy is damaged")
                return [c.execute(f"SELECT count(*) FROM {t}").fetchone()[0] for t in ("log", "attempts", "service_ops", "service_activity")]
        program = lambda label: (HOME / "releases" / label / "service/bin/service").resolve(strict=True)
        closed(new, program(new), "--restore", work / new)
        closed(new, program(new), "--release-restored", work / new)
        # A copy from the middle of a deletion still has rows that the start takes.
        closed(new, program(new), "--finish-deletions", work / new)
        before = rows()
        staged = HOME / "releases" / new
        unit_text = (staged / "host/matrix-next-upload.service").read_text()
        upload = (HOME / "upload-active/upload" if "ExecStart=/opt/matrix-next/upload-active/upload" in unit_text
                  else staged / "service/share/matrix-next/upload")
        upload = upload.resolve(strict=True)
        for label in (new, old):
            closed(label, sys.executable, "-IB", Path(__file__).resolve(), "--inside", program(label), work / label, *([upload] if label == new else []))
            after = rows()
            print(f"{label} started on the copy, healthy, ended; log, attempts, operations, sessions {after}")
            if any(b < a for a, b in zip(before, after)):
                sys.exit(f"refused: rows are gone, before {before}")
        if "ExecStart=/opt/matrix-next/upload-active/upload" in unit_text:
            Path("/run/matrix-next-rehearsed-upload").write_text(f"{new} {upload}\n")


if __name__ == "__main__":
    if sys.argv[1] == "--inside":
        inside(*sys.argv[2:])
    else:
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        main(*sys.argv[1:])
