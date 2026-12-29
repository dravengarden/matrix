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
metadata = {}
requests = []
selected = "hourly/archive/ledger-without-witness-20-" + "a" * 64 + ".sqlite.age"
mode = "offline"
newest_name = "none"
access = secrets.token_hex(12)


class Bucket(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def reply(self, status, data=b""):
        self.send_response(status)
        self.send_header("Content-Length", str(len(data)))
        if self.path in metadata:
            self.send_header("x-amz-meta-sha256", metadata[self.path])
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
        if self.path.startswith("/fixture/daily/"):
            if mode == "daily-down":
                return self.reply(503)
        elif mode == "surplus-down" and newest_name not in self.path:
            return self.reply(503)
        metadata[self.path] = self.headers["x-amz-meta-sha256"]
        assert metadata[self.path] == hashlib.sha256(body).hexdigest()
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
        if self.path not in objects:
            return self.reply(404)
        data = objects[self.path]
        if mode == "daily-corrupt" and self.path.startswith("/fixture/daily/"):
            data = data[:-1]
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
        "bucket": "fixture", "prefix": "hourly/", "daily_prefix": "daily/",
        "recipients": [run("age-keygen", "-y", i) for i in identities]}))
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


def ledger_bytes(path):
    from compression import zstd

    with sqlite3.connect(path) as db:
        rows = db.execute('SELECT part,data FROM "Matrix zstd v1 (use a newer Matrix release to restore this backup)" ORDER BY part')
        part, digest = next(rows)
        raw = b"".join(zstd.decompress(data) for _, data in rows)
        assert part == 0 and hashlib.sha256(raw).digest() == digest
        return raw


def exercise():
    global mode, newest_name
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
    for daily in (None, "", "/daily/", "../", "hourly/", "hourly/sub/"):
        bad = valid.copy()
        if daily is None:
            del bad["daily_prefix"]
        else:
            bad["daily_prefix"] = daily
        config.write_text(json.dumps(bad))
        failed()
        assert not requests, "invalid daily prefix reached storage"
    config.write_text(json.dumps(valid))
    actual = sorted(backups.glob("ledger-without-witness-*.sqlite"))
    newest = actual[-1]
    stamp = int(newest.name.split("-")[3])
    newest_name = f"-{stamp}-"
    original = newest.read_bytes()
    # Use a different SQLite image for earlier copies to prove newest selection.
    old = scratch / "old"
    assert ".zst1P" in newest.name
    expected = ledger_bytes(newest)
    if len(sys.argv) > 2:
        assert expected == Path(sys.argv[2]).read_bytes()
    old.write_bytes(expected)
    with sqlite3.connect(old) as db:
        db.execute("UPDATE home SET generation=randomblob(32)")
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

    damaged = backups / f"ledger-without-witness-{stamp + 1}-.tmpBrokenP00000000000000999999.sqlite"
    damaged.write_bytes(b"truncated")
    # The damaged newest file stays apart. The good one still tries storage.
    failed()
    assert len(requests) == 25 and newest_name in requests[-1][1]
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

    assert all(path.startswith("/fixture/hourly/") for _, path in requests)
    day = time.strftime("%Y-%m-%d", time.gmtime(stamp // 1000))
    daily = f"/fixture/daily/ledger-without-witness-{day}.sqlite.age"
    mode = "daily-down"
    failed()
    assert requests[-1] == ("put", daily) and daily not in objects
    pending = Path("/var/lib/matrix-next-upload")
    assert (pending / newest.name).exists()
    mode = "daily-corrupt"
    failed()
    assert requests[-1] == ("get", daily)
    first = objects[daily]
    name = next(path for verb, path in reversed(requests) if verb == "put" and path != daily)
    assert first == objects[name]
    # Some copies are over and none of them ever reached the store.
    backlog = len(copies + actual) - 1
    everything = set(backups.iterdir())
    mode = "surplus-down"
    failed()
    run("journalctl", "--sync")
    said = run("journalctl", "-u", unit, "-n", "12")
    assert f"{backlog} local copies are not in remote storage" in said, said
    mode = "ok"
    run("systemctl", "start", unit)
    for gone in everything - set(backups.iterdir()) - {stale}:
        verified = f"/fixture/hourly/ledger-without-witness-{gone.name.split('-')[3]}-"
        assert any(p.startswith(verified) for p in objects), gone

    def newest_requests():
        return [row for row in requests if newest_name in row[1] or row[1] == daily]
    assert newest_requests()[-1] == ("get", daily) and objects[daily] == first
    assert requests.count(("put", daily)) == 2
    del objects[daily], metadata[daily]
    run("systemctl", "start", unit)
    assert requests[-2:] == [("put", daily), ("get", daily)]
    assert objects[daily] == objects[requests[-4][1]]
    print("daily failure holds cleanup, first copy survives retry, missing copy repaired", flush=True)
    assert all(objects[k] == v for k, v in unchanged.items())
    assert all(verb != "delete" for verb, _ in requests)
    digest = hashlib.sha256(objects[name]).hexdigest()
    assert all(path.startswith("/fixture/hourly/") or path == daily for _, path in requests)
    assert name == f"/fixture/hourly/ledger-without-witness-{stamp}-{digest}.sqlite.age"
    assert set(backups.iterdir()) - {backups / "growth.json", backups / "backup-result"} == set((copies + actual)[-48:] + [fresh, unrelated, backups / "room"])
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
        assert ledger_bytes(restored) == expected
        restored.write_bytes(expected)
        with sqlite3.connect(restored) as db:
            assert db.execute("pragma integrity_check").fetchone() == ("ok",)
            assert db.execute("select blocked from home").fetchone() == (1,)
    print("48 retained, both recipients restored the exact blocked SQLite image", flush=True)

    # A failure before UTC midnight leaves the source pending on the next day.
    assert not [p for p in pending.iterdir() if not p.name.startswith("remote-")]
    previous = next(p for p in copies if p.name.startswith(f"ledger-without-witness-{stamp - 86400000}-"))
    yesterday = time.strftime("%Y-%m-%d", time.gmtime(stamp // 1000 - 86400))
    marker = pending / previous.name
    marker.touch()
    current = objects[daily]
    run("systemctl", "start", unit)
    prior = daily.replace(day, yesterday)
    assert objects[daily] == current and not marker.exists()
    assert requests[-2:] == [("put", prior), ("get", prior)]
    restored = subprocess.check_output(["age", "-d", "-i", identities[0]], input=objects[prior])
    assert restored == old.read_bytes()
    print("missed UTC day repaired from its own ledger without replacing today", flush=True)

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

    # A future numbered copy still stops transfer and cleanup.
    future = backups / f"ledger-without-witness-{stamp + 30 * 86400000}-.tmpFutureP{1:020}.sqlite"
    shutil.copyfile(old, future)
    before = len(requests)
    for _ in range(3):
        failed()
        assert len(requests) == before
    future.unlink()
    for path in backups.glob("ledger-without-witness-*.sqlite"):
        path.unlink()

    # One unverified legacy name alongside 42 numbered publications.
    legacy = backups / f"ledger-without-witness-{stamp - 50 * 3600000}-.tmpLegacy.sqlite"
    shutil.copyfile(old, legacy)
    mode = "offline"
    for number in range(1, 43):
        made = stamp - (45 - number) * 3600000
        shutil.copyfile(old, backups / f"ledger-without-witness-{made}-.tmpLater1P{number:020}.sqlite")

    # The store stays away and the copies take the room of the next one. The
    # newest is already stale. The uploader still tries the store.
    piled = sorted(backups.glob("ledger-without-witness-*.tmpLater1P*.sqlite"))
    size = old.stat().st_size
    needed = shutil.disk_usage(backups).free + 5 * size
    (backups / "room").write_text(str(needed))
    assert subprocess.call(["systemctl", "start", unit], stderr=subprocess.DEVNULL) != 0
    left = set(backups.glob("ledger-without-witness-*.sqlite"))
    left.remove(legacy)
    assert shutil.disk_usage(backups).free >= needed and set(piled[-2:]) <= left < set(piled)
    assert left == set(piled[-len(left):])
    run("journalctl", "--sync")
    said = run("journalctl", "-u", unit, "-n", "40")
    assert "local copies were given up before they were sent" in said, said
    assert f"Removed {piled[0].name}" in said or f"Given up {piled[0].name}" in said, said
    # There is never enough: the two newest stay, and the unit says why.
    (backups / "room").write_text(str(1 << 50))
    assert subprocess.call(["systemctl", "start", unit], stderr=subprocess.DEVNULL) != 0
    assert set(backups.glob("ledger-without-witness-*.sqlite")) == set(piled[-2:] + [legacy])
    run("journalctl", "--sync")
    assert "no room for the next local copy" in run("journalctl", "-u", unit, "-n", "12")
    # The store recovers before a fresh copy exists. The unit stays red
    # but all three retained images have their own verified hourly PUT.
    (backups / "room").write_text(str(needed))
    mode = "ok"
    before = len(requests)
    failed()
    sent = [key.split("-")[3] for verb, key in requests[before:]
            if verb == "put" and "/hourly/" in key]
    assert sent == [p.name.split("-")[3] for p in (piled[-1], piled[-2], legacy)], sent
    run("journalctl", "--sync")
    assert "over three hours old" in run("journalctl", "-u", unit, "-n", "12")
    print("stale recovery uploaded every survivor newest first, legacy last", flush=True)
    # The next copy of the service goes out by itself.
    renewed = backups / f"ledger-without-witness-{time.time_ns() // 1000000}-.tmpNext01P00000000000000000043.sqlite"
    shutil.copyfile(old, renewed)
    run("systemctl", "start", unit)
    assert any(f"-{renewed.name.split('-')[3]}-" in path for path in objects)
    print("outage: old copies gave up their room, two stayed, the next one was sent", flush=True)


if __name__ == "__main__":
    exercise()
