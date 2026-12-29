"""Only completed ledger copies leave this directory, and only as ciphertext."""
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import stat
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlencode
import xml.etree.ElementTree as ET

BACKUPS = Path("/var/lib/matrix-next/backups")
FINAL = re.compile(r"ledger-without-witness-([0-9]+)-\.tmp[A-Za-z0-9]+(?:\.zst1P[0-9]{20})?\.sqlite")
TEMP = re.compile(r"\.tmp[A-Za-z0-9]*")
KEEP = 48
RECENT = 12
ABANDONED = 7200 * 1_000_000_000
SPACE = 2 << 30
# Sampled headroom for running turns. Other writers can race the check.
RESERVE = 1 << 30
CHUNK = 1 << 20


def inventory():
    copies, partial = [], []
    for path in BACKUPS.iterdir():
        match = FINAL.fullmatch(path.name)
        if not match and not TEMP.fullmatch(path.name):
            continue
        try:
            info = path.lstat()
        except FileNotFoundError:  # The writer just published its temporary file.
            continue
        if stat.S_ISREG(info.st_mode):
            if match:
                copies.append((int(match[1]), path, info))
            else:
                partial.append((path, info))
    copies.sort(key=lambda row: (row[0], row[2].st_mtime_ns, row[1]), reverse=True)
    return publication_order(copies), partial


def surplus(copies):
    """Newest first: a dozen recent copies, before them the last one of each hour.

    Restarts and updates ask for many copies in one hour. They must not push out
    the days before. A large ledger keeps fewer copies, but never under three.
    What is over goes only after this very copy is in remote storage."""
    kept, size, hours, rest = 0, 0, set(), []
    for copy in copies:
        hour = copy[0] // 3_600_000
        wanted = kept < RECENT or hour not in hours
        fits = kept < KEEP and size + copy[2].st_size <= SPACE
        if kept < 3 or wanted and fits:
            kept, size = kept + 1, size + copy[2].st_size
            hours.add(hour)
        else:
            rest.append(copy)
    return rest


FORMAT = "Matrix zstd v1 (use a newer Matrix release to restore this backup)"


def check_packed(db):
    """Recompute the writer's raw ledger digest without staging another ledger."""
    from compression import zstd

    db.setlimit(sqlite3.SQLITE_LIMIT_LENGTH, 2 * CHUNK)
    if db.execute("SELECT type,name FROM sqlite_schema").fetchall() != [("table", FORMAT)]:
        raise RuntimeError("unknown compressed backup format")
    rows = db.execute(f'SELECT part,data FROM "{FORMAT}" ORDER BY part')
    header = rows.fetchone()
    if not header or header[0] != 0:
        raise RuntimeError("missing backup header")
    digest = hashlib.sha256()
    count = 0
    for part, data in rows:
        count += 1
        decoder = zstd.ZstdDecompressor(options={zstd.DecompressionParameter.window_log_max: 20})
        try:
            raw = decoder.decompress(data, CHUNK + 1)
        except zstd.ZstdError as error:
            raise RuntimeError("damaged zstd backup") from error
        if (part != count or not decoder.eof or decoder.unused_data or not 0 < len(raw) <= CHUNK
                or count == 1 and not raw.startswith(b"SQLite format 3\0")):
            raise RuntimeError("invalid backup block")
        digest.update(raw)
    if not count or digest.digest() != header[1]:
        raise RuntimeError("ledger read-back mismatch")


def valid(path):
    """False is reserved for corruption reported by SQLite itself."""
    try:
        with closing(sqlite3.connect(path.as_uri() + "?mode=ro&immutable=1", uri=True)) as db:
            if ".zst1P" in path.name:
                check_packed(db)
            elif db.execute("SELECT blocked FROM home WHERE singleton=1").fetchone() != (1,):
                raise RuntimeError("missing restore block")
            if db.execute("PRAGMA quick_check(1)").fetchone() != ("ok",):
                # A diagnostic string can also report a failed page read.
                raise RuntimeError("inconclusive SQLite check")
            return True
    except sqlite3.DatabaseError as error:
        code = getattr(error, "sqlite_errorcode", None)
        if ".zst1P" not in path.name and code in (sqlite3.SQLITE_CORRUPT, sqlite3.SQLITE_NOTADB):
            return False
        raise


PUBLICATION = re.compile(r"P([0-9]{20})\.sqlite$")


def publication_order(copies):
    """Require independent agreement before giving up any unsent file."""
    ordered, legacy = [], []
    for row in copies:
        match = PUBLICATION.search(row[1].name)
        if match:
            ordered.append((int(match[1]), row))
        else:
            legacy.append(row)
    ordered.sort(key=lambda item: item[0], reverse=True)
    if ordered:
        check_timestamp(max(row[0] for _, row in ordered))
    for (number, newer), (previous, older) in zip(ordered, ordered[1:]):
        if number == previous:
            raise RuntimeError("duplicate backup publication number")
        if newer[0] == older[0]:
            raise RuntimeError("equal backup timestamps")
        if newer[0] < older[0]:
            raise RuntimeError("backup clock went back")
    # A legacy clock cannot outrank a publication number. Within the
    # legacy set timestamps are only a best-effort upload order.
    return [row for _, row in ordered] + legacy


def intact(row):
    _, path, info = row
    try:
        good = valid(path)
        if not unchanged(info, path.lstat()):
            raise RuntimeError("changed during inspection")
        return good
    except (OSError, sqlite3.Error, RuntimeError) as error:
        raise RuntimeError(f"cannot inspect {path.name} ({error})") from error


def make_room():
    """While the store does not answer, unsent copies pile up. Before they take the
    room of the next copy the oldest go, never the two newest good ones.

    Runs before the transfer: one that hangs until the unit is ended comes after it."""
    copies, partial = inventory()
    try:
        needed = int((BACKUPS / "room").read_text())
    except (FileNotFoundError, ValueError):  # An older service, or one that is writing it.
        needed = 0

    def short():
        return shutil.disk_usage(BACKUPS).free < needed

    def many():
        return len(copies) > 2 * KEEP or sum(row[2].st_size for row in copies) > 2 * SPACE

    if short():
        for path, info in partial:
            if info.st_mtime_ns < time.time_ns() - ABANDONED:
                remove(path, info)
    if not short() and not many():
        return []
    good = []
    for row in copies:
        if intact(row):
            good.append(row)
            if len(good) == 2:
                break
    state = Path(os.environ["STATE_DIRECTORY"])

    def sent(row):
        return proven(row[1], row[2]) and not (state / row[1].name).exists()

    given_up = 0
    for row in sorted((r for r in reversed(copies) if good and r not in good),
                      key=lambda r: not sent(r)):
        if not short() and not many():
            break
        _, path, info = row
        verified = sent(row)
        if not verified and not PUBLICATION.search(path.name):
            continue
        # An unreadable file is never a disposal candidate, even if older.
        intact(row)
        if verified:
            print("Removed", path.name, "- it is in remote storage")
        else:
            print("Given up", path.name, "- it never fully reached remote storage", flush=True)
            given_up += 1
        remove(path, info)
        copies.remove(row)
        proof(path).unlink(missing_ok=True)
        (state / path.name).unlink(missing_ok=True)
    problems = [f"{given_up} local copies were given up before they were sent"] if given_up else []
    if many():
        problems.append("too many local copies remain")
    if short():
        problems.append("no room for the next local copy")
    return problems


def settings():
    root = Path(os.environ["CREDENTIALS_DIRECTORY"])
    config = json.loads((root / "upload.json").read_bytes())
    token = json.loads((root / "s3.json").read_bytes())
    endpoint, bucket, region = (config[k] for k in ("endpoint", "bucket", "region"))
    prefix, daily = config.get("prefix"), config.get("daily_prefix")
    for name, value in (("prefix", prefix), ("daily_prefix", daily)):
        if not isinstance(value, str) or not re.fullmatch(r"(?:[A-Za-z0-9_-]+/)+", value):
            raise RuntimeError(f"upload.json requires a relative {name} ending in /")
    if prefix.startswith(daily) or daily.startswith(prefix):
        raise RuntimeError("hourly and daily prefixes must be disjoint")
    recipients = config["recipients"]
    if not (re.fullmatch(r"https://[a-zA-Z0-9.-]+(:[0-9]+)?", endpoint)
            and re.fullmatch(r"[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]", bucket)
            and re.fullmatch(r"[a-z0-9-]+", region)
            and isinstance(recipients, list) and 1 <= len(recipients) <= 32
            and all(re.fullmatch(r"age1([a-z0-9]{58}|pq1[a-z0-9]{1952})", r) for r in recipients)):
        raise ValueError
    # Give curl only fixed directives on stdin. Never put the secret in argv.
    key, secret = token["access_key_id"], token["secret_access_key"]
    if not all(re.fullmatch(r"[A-Za-z0-9/+=_-]+", val) for val in (key, secret)):
        raise ValueError
    auth = f'user = "{key}:{secret}"\n'.encode()
    return recipients, f"{endpoint}/{bucket}", prefix, daily, region, auth


def signed_request(url, region):
    return ["curl", "-q", "--silent", "--fail", "--proto", "=https", "--globoff",
            "--connect-timeout", "30", "--max-time", "1200", "--config", "-",
            "--aws-sigv4", f"aws:amz:{region}:s3", url]


def newest():
    # Listing is an explicit read-only operation. Routine uploads need no list grant.
    _, bucket, prefix, _, region, auth = settings()
    pattern = re.compile(re.escape(prefix) + r"ledger-without-witness-([0-9]+)-[0-9a-f]{64}\.sqlite\.age")
    query = {"list-type": "2", "prefix": prefix}
    seen = set()
    best = None
    while True:
        url = bucket + "?" + urlencode(sorted(query.items()))
        page = subprocess.run(signed_request(url, region) + [
            "--max-filesize", "8388608", "--write-out", "%{stderr}%{response_code}"],
            input=auth, capture_output=True)
        if page.returncode or page.stderr != b"200":
            raise RuntimeError("listing backup prefix failed")
        root = ET.fromstring(page.stdout)
        for key in root.findall("{*}Contents/{*}Key"):
            match = pattern.fullmatch(key.text or "")
            if match:
                candidate = (int(match[1]), match[0])
                if best is None or candidate > best:
                    best = candidate
        truncated = root.findtext("{*}IsTruncated")
        if truncated == "false":
            break
        token = root.findtext("{*}NextContinuationToken")
        if truncated != "true" or not token or token in seen:
            raise RuntimeError("incomplete backup listing")
        seen.add(token)
        query["continuation-token"] = token
    if best is None:
        raise RuntimeError("no backup found under configured prefix")
    print(best[1])


def read_back(common, auth, expected=None):
    # A fixed daily key needs the original ciphertext hash even after restart.
    report = "%{stderr}%{response_code}:%header{x-amz-meta-sha256}"
    with subprocess.Popen(common + ["--write-out", report], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as get:
        get.stdin.write(auth)
        get.stdin.close()
        actual = hashlib.file_digest(get.stdout, "sha256").hexdigest().encode()
        status, _, stored = get.stderr.read().partition(b":")
        code = get.wait()
    if expected is None and code == 22 and status in (b"404", b"403"):
        # Without ListBucket a missing key can return 403. Only a conditional
        # create may follow, and it too must pass a full read-back.
        return False
    if code or status != b"200" or stored != actual or (expected and expected.encode() != actual):
        raise RuntimeError("encrypted backup read-back failed")
    return True


def transfer(cipher, url, region, auth, digest, stamp, *, daily=False):
    common = signed_request(url, region)
    if daily and read_back(common, auth):
        return
    cipher.seek(0)
    check_timestamp(stamp)
    fd = cipher.fileno()
    put = subprocess.run(common + [
        "--header", "If-None-Match: *", "--header", "x-amz-content-sha256: " + digest,
        "--header", "x-amz-meta-sha256: " + digest,
        "--upload-file", f"/proc/self/fd/{fd}", "--output", "/dev/null",
        "--write-out", "%{response_code}"],
        input=auth, stdout=subprocess.PIPE, pass_fds=(fd,))
    if put.returncode or put.stdout != b"200":
        raise RuntimeError("conditional upload failed")
    read_back(common, auth, digest)


def unchanged(before, after):
    return (os.path.samestat(before, after) and before.st_size == after.st_size
            and before.st_mtime_ns == after.st_mtime_ns and before.st_ctime_ns == after.st_ctime_ns)


def check_timestamp(stamp):
    # Never create a future key that would mask later backups on restore.
    if stamp > time.time_ns() // 1_000_000:
        raise RuntimeError("newest ledger backup is dated in the future")


def utc_day(stamp):
    return time.strftime("%Y-%m-%d", time.gmtime(stamp // 1000))


def proof(path):
    return Path(os.environ["STATE_DIRECTORY"]) / ("remote-" + path.name)


def proven(path, info):
    """This file passed its own read-back. Another one with its name did not."""
    try:
        return proof(path).read_text() == identity(info)
    except FileNotFoundError:
        return False


def identity(info):
    return f"{info.st_ino} {info.st_size} {info.st_mtime_ns}"


def upload(stamp, path, info, *, newest, extra=False):
    recipients, bucket, prefix, daily, region, auth = settings()
    cache = os.environ["CACHE_DIRECTORY"]

    def space(size):
        if shutil.disk_usage(cache).free < size + RESERVE:
            raise RuntimeError("insufficient space for encrypted backup")

    space(info.st_size + info.st_size // 100 + (16 << 20))
    # A damaged newest copy must never authorize removal of older good ones.
    if not valid(path):
        raise RuntimeError("invalid ledger copy")
    with tempfile.TemporaryFile(dir=cache) as cipher:
        args = ["age", "--encrypt"]
        for recipient in recipients:
            args.extend(["-r", recipient])
        written = hashlib.sha256()
        with path.open("rb") as source:
            if not unchanged(info, os.fstat(source.fileno())):
                raise RuntimeError("backup changed before encryption")
            with subprocess.Popen(args, stdin=source, stdout=subprocess.PIPE,
                                  stderr=subprocess.DEVNULL) as age:
                try:
                    # Others write as well, so ask again before every piece.
                    while piece := age.stdout.read(CHUNK):
                        space(2 * CHUNK)
                        written.update(piece)
                        cipher.write(piece)
                        cipher.flush()
                except BaseException:
                    age.kill()
                    raise
            if source.tell() != info.st_size or not unchanged(info, os.fstat(source.fileno())):
                raise RuntimeError("incomplete or changed backup during encryption")
        if age.returncode:
            raise RuntimeError("backup encryption failed")
        os.fsync(cipher.fileno())
        cipher.seek(0)
        digest = hashlib.file_digest(cipher, "sha256").hexdigest()
        if digest != written.hexdigest():
            raise RuntimeError("ciphertext read-back mismatch")
        name = f"{prefix}ledger-without-witness-{stamp}-{digest}.sqlite.age"
        day = utc_day(stamp)
        daily_name = f"{daily}ledger-without-witness-{day}.sqlite.age"
        if stamp == newest or extra:
            transfer(cipher, f"{bucket}/{name}", region, auth, digest, newest)
            print("Verified", name)
            proof(path).write_text(identity(info))
        if extra:
            return
        if stamp == newest:
            # Remember only the source filename. A failed daily transfer must
            # survive a restart even when the next backup is on a new UTC day.
            marker = Path(os.environ["STATE_DIRECTORY"]) / path.name
            marker.touch(exist_ok=True)
        check_timestamp(newest)
        transfer(cipher, f"{bucket}/{daily_name}", region, auth, digest, newest, daily=True)
    print("Verified", daily_name)


def finish_pending(copies, newest):
    pending = Path(os.environ["STATE_DIRECTORY"])
    sources = {path.name: (stamp, path, info) for stamp, path, info in copies}
    verified = {utc_day(newest)}
    for marker in sorted(pending.iterdir()):
        match = FINAL.fullmatch(marker.name)
        if not match:
            continue
        if int(match[1]) > time.time_ns() // 1_000_000:
            continue  # Keep a future legacy marker with its source.
        day = utc_day(int(match[1]))
        if day not in verified:
            if marker.name not in sources:
                raise RuntimeError("missing local source for pending daily backup")
            upload(*sources[marker.name], newest=newest)
            verified.add(day)
        marker.unlink()


def main():
    problems = make_room()
    try:
        send()
    except RuntimeError as error:
        problems.append(str(error))
    if problems:
        raise RuntimeError("; ".join(problems))


def send():
    copies, partial = inventory()
    if not copies:
        raise RuntimeError("no completed ledger backup")
    now = time.time_ns() // 1_000_000
    # A future legacy name stays local without obstructing other copies.
    eligible = [row for row in copies if row[0] <= now]
    if len(eligible) != len(copies):
        print("Kept future-dated legacy backups for clock review", flush=True)
        if not eligible:
            raise RuntimeError("all ledger backups are dated in the future")
    copies = eligible
    stamp, latest, info = copies[0]
    stale = "newest ledger backup is over three hours old"
    if now - stamp > 3 * 60 * 60 * 1000:
        print(stale, flush=True)
    upload(stamp, latest, info, newest=stamp)
    finish_pending(copies, stamp)
    check_timestamp(stamp)
    if not unchanged(info, latest.lstat()):
        raise RuntimeError("backup changed during upload")
    cutoff = min(stamp * 1_000_000, time.time_ns() - ABANDONED)
    kept = 0
    retire = {path for _, path, _ in surplus(copies)}
    for old, path, info in copies[1:]:
        try:
            if not proven(path, info):
                upload(old, path, info, newest=stamp, extra=True)
            elif path in retire and ".zst1P" in path.name:
                intact((old, path, info))
        except (RuntimeError, OSError, sqlite3.Error) as error:
            reason = error if isinstance(error, RuntimeError) else type(error).__name__
            print("Kept", path.name, "-", reason)
            kept += 1
            continue
        if path in retire:
            remove(path, info)
            proof(path).unlink(missing_ok=True)
    if kept:
        raise RuntimeError(f"{kept} local copies are not in remote storage and were kept")
    for path, info in partial:
        if info.st_mtime_ns < cutoff:
            remove(path, info)
    if time.time_ns() // 1_000_000 - stamp > 3 * 60 * 60 * 1000:
        raise RuntimeError(stale)


def remove(path, old):
    try:
        if unchanged(old, path.lstat()):
            path.unlink()
    except FileNotFoundError:
        pass


if __name__ == "__main__":
    try:
        if sys.argv[1:] == ["--newest"]:
            newest()
        elif len(sys.argv) == 1:
            main()
        else:
            sys.exit("usage: upload [--newest]")
    except RuntimeError as error:
        sys.exit(str(error))
    except Exception as error:
        sys.exit(f"Backup upload failed ({type(error).__name__}). Check credentials, settings and local storage.")
