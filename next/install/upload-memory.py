"""Opt-in Linux probe. Run in an empty private disk directory with Python 3.14,
age, curl, openssl and a systemd user manager. Allow 16 GiB of scratch space.
Only the local uploader and its children are in the measured cgroup.
Example (from the repository root, with these tools already on PATH):
    set -eu
    scratch=$(mktemp -d)
    trap 'rm -rf -- "$scratch"' EXIT
    probe=$PWD/next/install/upload-memory.py
    (cd "$scratch" && python3 -IBu "$probe" --large)
Omit --large for just the 30 MiB cases. Keep scratch on disk, outside tmpfs.
"""

from compression import zstd
from contextlib import closing
import hashlib
from http.server import BaseHTTPRequestHandler, HTTPServer
import importlib.util
import json
import os
from pathlib import Path
import signal
import sqlite3
import ssl
import subprocess as sp
import sys
import threading
import time

MIB = 1 << 20
ROOT = Path.cwd()
SCRIPT = Path(__file__).resolve()
spec = importlib.util.spec_from_file_location("upload", SCRIPT.with_name("upload.py"))
upload = importlib.util.module_from_spec(spec)
spec.loader.exec_module(upload)
upload.BACKUPS = ROOT / "copies"


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def publish(mib, number):
    """Like a checked2 writer, publish only after checking the expanded bytes."""
    raw = Path("synthetic")
    with closing(sqlite3.connect(raw)) as db:
        db.executescript(
            "CREATE TABLE home(blocked); INSERT INTO home VALUES(1);"
            "CREATE TABLE data(body BLOB); PRAGMA journal_mode=OFF;"
        )
        # Leave space for the container at the two-copy emergency boundary.
        blocks, padding = {30: (29, 1), 2048: (2028, 18)}[mib]
        db.executemany("INSERT INTO data VALUES(randomblob(1048576))", [()] * blocks)
        db.execute("INSERT INTO data VALUES(zeroblob(?))", (padding * MIB,))
        db.commit()
    packed = Path("packed")
    table = '"' + upload.FORMAT + '"'
    with closing(sqlite3.connect(packed)) as db, raw.open("rb") as f:
        db.execute(f"CREATE TABLE {table}(part INTEGER PRIMARY KEY, data BLOB NOT NULL) STRICT")
        db.execute(f"INSERT INTO {table} VALUES(0,?)", (bytes.fromhex(digest(raw)),))
        for i, block in enumerate(iter(lambda: f.read(MIB), b""), 1):
            db.execute(f"INSERT INTO {table} VALUES(?,?)", (i, zstd.compress(block, level=1)))
        db.commit()
        with open("expanded", "wb") as out:
            upload.check_packed(db, out)
    assert digest(raw) == digest(Path("expanded"))
    sha = digest(packed)
    stamp = time.time_ns() // 1_000_000
    name = f"ledger-without-witness-{stamp}-.tmpTest.checked2-{sha}.zst1P{number:020}.sqlite"
    print("published", stamp, raw.stat().st_size, packed.stat().st_size, flush=True)
    raw.unlink()
    Path("expanded").unlink()
    return packed.rename(upload.BACKUPS / name)


class Bucket(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def reply(self, status, size=0, sha=None):
        self.send_response(status)
        self.send_header("Content-Length", str(size))
        if sha:
            self.send_header("x-amz-meta-sha256", sha)
        self.end_headers()

    def do_PUT(self):
        assert self.headers["If-None-Match"] == "*"
        if self.path in self.server.objects:
            return self.reply(412)
        left = int(self.headers["Content-Length"])
        target = ROOT / f"object-{len(self.server.objects)}"
        with target.open("xb") as out:
            while left:
                data = self.rfile.read(min(left, MIB))
                assert data
                out.write(data)
                left -= len(data)
        sha = digest(target)
        assert sha == self.headers["x-amz-meta-sha256"] == self.headers["x-amz-content-sha256"]
        self.server.objects[self.path] = target, sha
        if len(self.server.objects) == self.server.cut:
            # Durable PUT, no reply or local receipt yet. Kill only our own test process.
            signal.pidfd_send_signal(self.server.pidfd, signal.SIGKILL)
            self.close_connection = True
            return
        self.reply(200)

    def do_GET(self):
        if self.path not in self.server.objects:
            return self.reply(404)
        path, sha = self.server.objects[self.path]
        self.reply(200, path.stat().st_size, sha)
        with path.open("rb") as f:
            while data := f.read(MIB):
                self.wfile.write(data)


def counters(path):
    return {k: int(v) for k, v in (line.split() for line in path.read_text().splitlines())}


def measure(server, label, cut=0, cold=True):
    if cold:
        for p in upload.BACKUPS.iterdir():
            with p.open("rb") as f:
                os.fsync(f.fileno())
                os.posix_fadvise(f.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)
    props = ("MemoryMax=256M MemorySwapMax=64M CPUWeight=10 CPUQuota=100% "
             "TasksMax=32 OOMPolicy=stop Nice=10").split()
    before = len(server.objects)
    server.cut = cut
    command = ["systemd-run", "--user", "--quiet", "--wait", "--pipe", "--collect", "--same-dir",
               *["-p" + p for p in props], "--setenv=PATH=" + os.environ["PATH"],
               sys.executable, "-IBu", str(SCRIPT), "child"]
    with sp.Popen(command, stdin=sp.PIPE, stdout=sp.PIPE, text=True) as job:
        pid = int(job.stdout.readline())
        server.pidfd = os.pidfd_open(pid)
        cg = Path("/sys/fs/cgroup") / Path(f"/proc/{pid}/cgroup").read_text().split("::/")[1].strip()
        assert int((cg / "memory.max").read_text()) == 256 * MIB
        peaks = {}
        sample = {}
        start = time.monotonic()
        job.stdin.write("go\n")
        job.stdin.flush()
        while job.poll() is None:
            try:
                stat = counters(cg / "memory.stat")
                current = int((cg / "memory.current").read_text())
                events = counters(cg / "memory.events")
                peak = int((cg / "memory.peak").read_text())
                swap = int((cg / "memory.swap.peak").read_text())
            except FileNotFoundError:
                break
            fields = {k: stat[k] for k in ("anon", "file", "file_dirty", "file_writeback",
                                            "shmem", "kernel", "inactive_file", "pgsteal")}
            if current > sample.get("current", -1):
                sample = dict(current=current, **fields)
            for k, value in fields.items():
                peaks[k] = max(peaks.get(k, 0), value)
            time.sleep(0.01)
        output = job.stdout.read()
        code = job.wait()
        os.close(server.pidfd)
    result = dict(label=label, seconds=round(time.monotonic() - start, 2), code=code,
                  peak=peak, swap=swap, maxima=peaks, near_peak=sample, events=events,
                  puts=len(server.objects) - before)
    print(json.dumps(result), flush=True)
    assert (code != 0) == bool(cut) and not events["oom"] and not events["oom_kill"], output
    if not cut:
        for p in upload.BACKUPS.iterdir():
            assert upload.proven(p, p.stat())


def verify(server):
    expected = {p.name.split("-")[3]: digest(p) for p in upload.BACKUPS.iterdir()}
    counts = dict.fromkeys(expected, 0)
    daily = 0
    for key, (path, sha) in server.objects.items():
        with sp.Popen(["age", "-d", "-i", "identity", path], stdout=sp.PIPE) as job:
            actual = hashlib.file_digest(job.stdout, "sha256").hexdigest()
            assert job.wait() == 0
        if "/hourly/" in key:
            stamp = key.split("-")[3]
            assert key.endswith(sha + ".sqlite.age") and actual == expected[stamp]
            counts[stamp] += 1
        else:
            assert "/daily/" in key and actual in expected.values()
            daily += 1
    assert daily and all(counts.values())
    print(
        "decrypted hourly counts newest first",
        list(reversed(sorted(counts.items()))),
        "daily",
        daily,
        flush=True,
    )
    return [counts[k] for k in sorted(counts, reverse=True)]


def exercise(server):
    recipients = []
    for key in ("identity", "second"):
        sp.run(["age-keygen", "-o", key], stderr=sp.DEVNULL, check=True)
        recipients.append(sp.check_output(["age-keygen", "-y", key], text=True).strip())
    settings = dict(endpoint=f"https://127.0.0.1:{server.server_port}", bucket="fake",
                    region="auto", prefix="hourly/", daily_prefix="daily/", recipients=recipients)
    Path("upload.json").write_text(json.dumps(settings))
    Path("s3.json").write_text(json.dumps(dict(access_key_id="fake", secret_access_key="fake")))
    cases = [("one", 30, 1), ("five", 30, 5), ("twelve", 30, 12), ("kill", 30, 5)]
    if sys.argv[1:] == ["--large"]:
        cases.extend([("one-large", 2048, 1), ("two-large", 2048, 2)])
    for label, amount, count in cases:
        for d in (upload.BACKUPS, ROOT / "cache", ROOT / "state"):
            d.mkdir(exist_ok=True)
            for p in d.iterdir():
                p.unlink()
        for path in ROOT.glob("object-*"):
            path.unlink()
        server.objects = {}
        for i in range(count):
            publish(amount, i + 1)
        assert sum(p.stat().st_size for p in upload.BACKUPS.iterdir()) <= 4 << 30
        if label == "five":
            measure(server, "five")
            assert verify(server) == [1] * 5
            publish(30, 6)
            measure(server, "next", cold=False)
            assert verify(server) == [1] * 6
        elif label == "kill":
            measure(server, "interrupted", cut=4)
            rows = upload.inventory()[0]
            assert [upload.proven(p, info) for _, p, info in rows] == [True, True, False, False, False]
            measure(server, "recovery")
            # The newest is always sent. PUT number four was accepted but unconfirmed.
            # The older confirmed hourly copy and the single daily must be reused.
            assert verify(server) == [2, 1, 2, 1, 1]
            assert sum("/daily/" in key for key in server.objects) == 1
        else:
            measure(server, label)
            assert verify(server) == [1] * count


if __name__ == "__main__":
    os.environ["TMPDIR"] = str(ROOT)
    os.environ.update(
        STATE_DIRECTORY=str(ROOT / "state"),
        CACHE_DIRECTORY=str(ROOT / "cache"),
        CREDENTIALS_DIRECTORY=str(ROOT),
        CURL_CA_BUNDLE=str(ROOT / "cert"),
        NO_PROXY="*",
        no_proxy="*",
    )
    if sys.argv[1:] == ["child"]:
        print(os.getpid())
        if input() != "go":
            sys.exit("Missing sampler")
        upload.main()
        time.sleep(0.1)
    else:
        if sys.argv[1:] not in ([], ["--large"]) or not __debug__:
            sys.exit("Run without optimizations, optionally with --large")
        if any(ROOT.iterdir()) or ROOT.stat().st_mode & 0o077:
            sys.exit("Use a new empty private directory")
        os.umask(0o077)
        sp.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "key",
                "-out", "cert", "-days", "1", "-subj", "/CN=localhost", "-addext",
                "subjectAltName=IP:127.0.0.1"], check=True, stderr=sp.DEVNULL)
        with HTTPServer(("127.0.0.1", 0), Bucket) as server:
            ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            ctx.load_cert_chain("cert", "key")
            server.socket = ctx.wrap_socket(server.socket, server_side=True)
            threading.Thread(target=server.serve_forever, daemon=True).start()
            exercise(server)
