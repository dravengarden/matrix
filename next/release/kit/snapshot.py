"""Open only a completed copy, using the active release's packaged uploader and Python."""
from contextlib import contextmanager, closing
import os
from pathlib import Path
import re
import runpy
import sqlite3
import subprocess
import sys
import tempfile

def need(ok, message):
    if not ok:
        raise RuntimeError(message)

def package(release):
    wrapper = release/"service/share/matrix-next/upload"
    unit = release/"host/matrix-next-upload.service"
    if unit.exists() and "ExecStart=/opt/matrix-next/upload-active/upload" in unit.read_text():
        wrapper = Path("/opt/matrix-next/upload-active/upload")
    python, source = re.findall(r'^exec (/nix/store/[\w.-]+/bin/python3) -I (/nix/store/[\w.-]+-upload\.py) "\$@"$', wrapper.read_text(), re.M)[0]
    if not os.path.samefile(sys.executable, python):
        os.execv(python, [python, "-IB", str(Path(sys.argv[0]).resolve()), *sys.argv[1:]])
    return runpy.run_path(source)

@contextmanager
def expanded(path, reader, program, parent):
    if ".zst1P" not in path.name:
        yield path
        return
    expected = reader["FINAL"].fullmatch(path.name)[2]
    digest = reader["file_digest"](path)
    need(not expected or digest == expected, "published backup digest differs")
    with tempfile.TemporaryDirectory(dir=parent, prefix=".read-") as directory:
        raw = Path(directory)/"ledger.sqlite"
        with closing(sqlite3.connect(path.as_uri()+"?mode=ro&immutable=1", uri=True)) as db:
            with raw.open("xb") as output:
                reader["check_packed"](db, output)
                output.flush()
                os.fsync(output.fileno())
            inner, = db.execute(f'SELECT data FROM "{reader["FORMAT"]}" WHERE part=0').fetchone()
            need(reader["file_digest"](raw) == inner.hex(), "expanded backup digest differs")
        need(reader["file_digest"](path) == digest, "backup changed during expansion")
        subprocess.run([program, "--check-backup", raw], check=True)
        yield raw

@contextmanager
def latest(include_source=False):
    os.umask(0o077)
    release = Path("/opt/matrix-next/current").resolve(strict=True)
    reader = package(release)
    rows, _ = reader["inventory"]()
    need(rows, "no completed copy for current release")
    stamp, path, info = rows[0]
    with expanded(path, reader, release/"service/bin/service", release.parents[1]) as raw:
        need(reader["identity"](info) == reader["identity"](path.lstat()), "backup changed")
        yield (stamp,raw,path) if include_source else (stamp,raw)

if __name__ == "__main__":
    with latest() as (stamp, path):
        with closing(sqlite3.connect(path.as_uri()+"?mode=ro&immutable=1",uri=True)) as db:
            print("backup timestamp",stamp)
            print("narrower access modes", db.execute("SELECT count(*) FROM service_modes WHERE desired<>?", ('"agent-full-access"',)).fetchone()[0])
            print("sessions in Trash",db.execute("SELECT count(*) FROM service_trash").fetchone()[0])
