"""Offline guest only. Exercise the installed timer, systemd credentials and age."""
import hashlib
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import secrets
import shutil
import sqlite3
import ssl
import subprocess
import sys
import threading
import time
from urllib.parse import parse_qs, urlsplit

unit = "matrix-next-upload.service"
backups = Path("/var/lib/matrix-next/backups")
private = Path("/etc/matrix-next")
scratch = Path("/run/upload-test")
objects = {}
requests = []
selected = "hourly/archive/ledger-without-witness-20-" + "a" * 64 + ".sqlite.age"
mode = "offline"
access = secrets.token_hex(12)


class Bucket(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def reply(self, status, data=b""):
        self.send_response(status)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):
        pass

    def do_PUT(self):
        requests.append(("put", self.path))
        assert self.headers["Authorization"].startswith("AWS4-HMAC-SHA256 Credential=" + access + "/")
        assert self.headers["If-None-Match"] == "*"
        body = self.rfile.read(int(self.headers["Content-Length"]))
        assert body.startswith(b"age-encryption.org/v1")
        assert hashlib.sha256(body).hexdigest() == self.headers["x-amz-content-sha256"]
        if mode == "offline":
            return self.reply(503)
        if mode == "exists":
            objects[self.path] = b"previous"
        if self.path in objects:
            return self.reply(412)
        objects[self.path] = body[:len(body) // 2] if mode == "half" else body
        self.reply(200)

    def do_GET(self):
        if self.path.startswith("/fixture?"):
            requests.append(("list", self.path))
            query = parse_qs(urlsplit(self.path).query)
            assert query["list-type"] == ["2"] and query["prefix"] == ["hourly/archive/"]
            if "continuation-token" in query:
                assert query["continuation-token"] == ["page+/2="]
                keys = [selected]
                rest = "<IsTruncated>false</IsTruncated>"
            else:
                # A misbehaving store must not steer recovery to a sibling.
                keys = [selected.replace("hourly/archive/", "hourly/").replace("-20-", "-99-"),
                        selected.replace("-20-", "-10-")]
                rest = ("<IsTruncated>true</IsTruncated>"
                        "<NextContinuationToken>page+/2=</NextContinuationToken>")
            rows = "".join(f"<Contents><Key>{k}</Key></Contents>" for k in keys)
            xml = f'<ListBucketResult xmlns="urn:s3">{rows}{rest}</ListBucketResult>'
            return self.reply(200, xml.encode())
        requests.append(("get", self.path))
        data = objects[self.path]
        if mode == "corrupt":
            data = bytes([data[0] ^ 1]) + data[1:]
        self.reply(200, data)

    def do_DELETE(self):
        requests.append(("delete", self.path))
        self.reply(403)


def run(*args):
    return subprocess.check_output(args, text=True).strip()


def failed():
    before = set(backups.iterdir())
    assert subprocess.call(["systemctl", "start", unit], stderr=subprocess.DEVNULL) != 0
    assert run("systemctl", "show", "-p", "ActiveState", "--value", unit) == "failed"
    assert set(backups.iterdir()) == before


def setup():
    scratch.mkdir()
    cert = scratch / "cert"
    key = scratch / "key"
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                    "-keyout", key, "-out", cert, "-days", "1", "-subj", "/CN=localhost",
                    "-addext", "subjectAltName=IP:127.0.0.1"], check=True, stderr=subprocess.DEVNULL)
    cert.chmod(0o644)
    server = HTTPServer(("127.0.0.1", 0), Bucket)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(cert, key)
    server.socket = context.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()

    identities = [scratch / "first", scratch / "second"]
    for identity in identities:
        subprocess.run(["age-keygen", "-o", identity], check=True, stderr=subprocess.DEVNULL)
    (private / "upload.json").write_text(json.dumps({
        "endpoint": f"https://127.0.0.1:{server.server_port}", "region": "auto",
        "bucket": "fixture", "prefix": "hourly/", "recipients": [run("age-keygen", "-y", i) for i in identities]}))
    (private / "s3.json").write_text(json.dumps({
        "access_key_id": access, "secret_access_key": secrets.token_hex(32)}))
    drop = Path("/run/systemd/system") / (unit + ".d")
    drop.mkdir()
    (drop / "test.conf").write_text("[Unit]\nStartLimitIntervalSec=0\n[Service]\n"
                                    f"Environment=CURL_CA_BUNDLE={cert}\n")
    run("systemctl", "daemon-reload")
    run("systemctl", "start", "matrix-next-upload.timer")
    run("systemctl", "is-active", "matrix-next-upload.timer")
    run("systemctl", "stop", "matrix-next-upload.timer")
    return identities


def exercise():
    global mode
    identities = setup()
    config = private / "upload.json"
    valid = json.loads(config.read_text())
    for prefix in (None, "", "/", "hourly", "hourly/../", "hourly//", "hourly/%2e/"):
        bad = valid.copy()
        if prefix is None:
            del bad["prefix"]
        else:
            bad["prefix"] = prefix
        config.write_text(json.dumps(bad))
        failed()
        assert not requests, "invalid prefix reached storage"
    config.write_text(json.dumps(valid))
    actual = sorted(backups.glob("ledger-without-witness-*.sqlite"))
    newest = actual[-1]
    stamp = int(newest.name.split("-")[3])
    original = newest.read_bytes()
    # Use a different SQLite image for earlier copies to prove newest selection.
    old = scratch / "old"
    shutil.copyfile(newest, old)
    with sqlite3.connect(old) as db:
        db.execute("pragma user_version=42")
    stale = backups / ".tmpAbCd12"
    fresh = backups / ".tmpRecent"
    for path in (stale, fresh):
        path.touch()
    os.utime(stale, (time.time() - 9000,) * 2)
    unrelated = backups / "other.sqlite"
    unrelated.touch()
    copies = []
    # Simulate one failed hourly run per hour over a full day.
    for hour in range(50, 0, -1):
        copy = backups / f"ledger-without-witness-{stamp - hour * 3600000}-.tmpOld123.sqlite"
        shutil.copyfile(old, copy)
        copies.append(copy)
        if hour <= 24:
            failed()
    assert len(requests) == 24 and not objects, requests
    print("24 missed uploads retained every copy", flush=True)

    damaged = backups / f"ledger-without-witness-{stamp + 1}-.tmpBroken.sqlite"
    damaged.write_bytes(b"truncated")
    mode = "ok"
    failed()
    assert len(requests) == 24
    damaged.unlink()

    mode = "exists"
    failed()
    occupied = requests[-1][1]
    assert objects[occupied] == b"previous"
    mode = "half"
    failed()
    assert requests[-1][0] == "get"
    mode = "corrupt"
    failed()
    assert requests[-1][0] == "get"
    unchanged = objects.copy()

    cache = "/var/cache/matrix-next-upload"
    run("mount", "-t", "tmpfs", "-o", "size=32M,mode=0700", "tmpfs", cache)
    try:
        run("fallocate", "-l", "31M", cache + "/filler")
        mode = "ok"
        before = len(requests)
        failed()
        assert len(requests) == before
        assert "insufficient space" in run("journalctl", "-u", unit, "-n", "12")
    finally:
        run("umount", cache)
    print("conflict, half upload, changed byte and nearly full disk retained all copies", flush=True)

    run("systemctl", "start", unit)
    method, name = requests[-1]
    assert method == "get" and requests[-2] == ("put", name)
    assert all(objects[k] == v for k, v in unchanged.items())
    assert all(verb != "delete" for verb, _ in requests)
    digest = hashlib.sha256(objects[name]).hexdigest()
    assert all(path.startswith("/fixture/hourly/") for _, path in requests)
    assert name == f"/fixture/hourly/ledger-without-witness-{stamp}-{digest}.sqlite.age"
    assert set(backups.iterdir()) == set((copies + actual)[-48:] + [fresh, unrelated])
    config.write_text(json.dumps({**valid, "prefix": "hourly/archive/"}))
    listing = run("systemd-run", "--pipe", "--wait", "--quiet", "--collect",
                  "-p", "User=matrix-next", "-p", f"Environment=CURL_CA_BUNDLE={scratch}/cert",
                  "-p", f"LoadCredential=upload.json:{private}/upload.json",
                  "-p", f"LoadCredential=s3.json:{private}/s3.json", sys.argv[1], "--newest")
    assert listing == selected and [v for v, _ in requests[-2:]] == ["list", "list"]
    config.write_text(json.dumps(valid))
    print("prefix required for upload and read-back, newest lookup scoped across pages", flush=True)
    for identity in identities:
        restored = scratch / (identity.name + ".sqlite")
        subprocess.run(["age", "-d", "-i", identity, "-o", restored],
                       input=objects[name], check=True)
        assert restored.read_bytes() == original
        with sqlite3.connect(restored) as db:
            assert db.execute("pragma integrity_check").fetchone() == ("ok",)
            assert db.execute("select blocked from home").fetchone() == (1,)
    print("48 retained, both recipients restored the exact blocked SQLite image", flush=True)

    # A valid upload cannot retire an abandoned file newer than that copy.
    for path in actual:
        path.unlink()
    for path in copies[-4:]:
        path.unlink()
    recent = backups / f"ledger-without-witness-{stamp - 9000000}-.tmpRecent.sqlite"
    shutil.copyfile(old, recent)
    os.utime(fresh, (time.time() - 8100,) * 2)
    run("systemctl", "start", unit)
    assert fresh.exists()
    recent.unlink()

    # A fast clock leaves one future copy. Even after 60 subsequent hourly
    # copies, that one would keep winning and displace real backups.
    future = backups / f"ledger-without-witness-{stamp + 30 * 86400000}-.tmpFuture.sqlite"
    shutil.copyfile(old, future)
    for hour in range(62, 2, -1):
        path = backups / f"ledger-without-witness-{stamp - hour * 3600000}-.tmpLater.sqlite"
        shutil.copyfile(old, path)
    os.utime(fresh, (time.time() - 86400,) * 2)
    for problem in ("future", "stale"):
        before = len(requests)
        for _ in range(3):
            failed()
            assert len(requests) == before, problem
        print(problem, "timestamp: three failures without requests or cleanup", flush=True)
        if problem == "future":
            future.unlink()


if __name__ == "__main__":
    exercise()
