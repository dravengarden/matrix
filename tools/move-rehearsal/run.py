"""Offline Store move drill. See README.md. Only this parent prints the report."""
import argparse
import contextlib
import json
import os
from pathlib import Path
import re
import resource
import struct
import secrets
import shutil
import signal
import sqlite3
import stat
import subprocess
import sys
import tempfile
import time

MAIN = Path("main.sqlite")
HOME = Path("ledger/home.sqlite3")
SNAPSHOT_ID = 0x4D48534E
# The two directions share the very same plan. Keep the provider groups separate.
ORDER = """
translations preferences screens catalog placement acknowledgements auth library orders
experiments pins incidents resets receipts notifications
transcripts-codex sessions-codex transcripts-antigravity sessions-antigravity
transcripts-other sessions-other transcripts-claude sessions-claude
context observations assignments proofs duplicates births dispatch work widgets
machines usage registry holds journals supply portolan admission images
""".split()
RUNTIME = {"placement", *[s for s in ORDER if s.startswith("sessions-")]}
ONE_WAY = set("translations preferences acknowledgements auth orders notifications machines holds".split())
ABSENT = "registry session-details worker-binding prompt-handoff eval-sources turn-cache-facts".split()
LATER = set("screens context observations assignments proofs duplicates resets widgets usage journals admission images".split())


def report(**record):
    print(json.dumps(record, sort_keys=True), flush=True)


def private(path):
    info = path.lstat()
    if info.st_uid != os.geteuid() or info.st_mode & 0o077 or not stat.S_ISDIR(info.st_mode):
        raise ValueError("private directory required")


def plain(path):
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
        raise ValueError("plain files only")


@contextlib.contextmanager
def reader(path, sealed=False):
    plain(path)
    if sealed:
        for suffix in ("-wal", "-shm", "-journal"):
            if os.path.lexists(str(path) + suffix):
                raise ValueError("offline snapshots only")
    uri = path.as_uri() + "?mode=ro" + ("&immutable=1" if sealed else "")
    with contextlib.closing(sqlite3.connect(uri, uri=True)) as db:
        db.execute("PRAGMA trusted_schema=OFF")
        db.execute("PRAGMA temp_store=MEMORY")
        yield db


def origin(db):
    if db.execute("PRAGMA application_id").fetchone() != (SNAPSHOT_ID,):
        raise ValueError("not a backup")
    rows = db.execute("SELECT id,taken_at_ms FROM snapshot_origin LIMIT 2").fetchall()
    if len(rows) != 1 or not rows[0][0] or not isinstance(rows[0][1], int):
        raise ValueError("no single snapshot")
    return rows[0]


def copy_files(source, target):
    if not os.path.lexists(source):
        return
    if stat.S_ISDIR(source.lstat().st_mode):
        target.mkdir(mode=0o700)
        for item in source.iterdir():
            copy_files(item, target / item.name)
    else:
        plain(source)
        with source.open("rb") as src, target.open("xb") as dst:
            shutil.copyfileobj(src, dst, 1 << 20)


def seed(source, dest):
    # No writer is given an input path, even if both assertions pass.
    if source.resolve(strict=True) != source or dest.is_relative_to(source) or (source / "ledger").is_symlink():
        raise ValueError("indirect input")
    private(source)
    with reader(source / MAIN, True) as main, reader(source / HOME, True) as home:
        if origin(main) != origin(home):
            raise ValueError("different snapshots")
        for db, name in ((main, MAIN), (home, HOME)):
            if db.execute("PRAGMA quick_check").fetchone() != ("ok",):
                raise ValueError("damaged snapshot")
            with contextlib.closing(sqlite3.connect(dest / name)) as out:
                db.backup(out)
        for name in ("ledger/objects", "ledger/packs", "artifacts",
                     "project-placement.json", "project-placement.place", "auth.sqlite3"):
            copy_files(source / name, dest / name)
        for directory in source.glob("images-*"):
            copy_files(directory, dest / directory.name)
    # A replaced or modified offline source is not a consistent input.
    with reader(source / MAIN, True) as main, reader(source / HOME, True) as home:
        with reader(dest / MAIN) as saved:
            if origin(main) != origin(home) or origin(main) != origin(saved):
                raise ValueError("snapshot changed")


class Text(bytes):
    """Keep sqlite TEXT different from BLOB even for malformed UTF-8."""


def schemas(db):
    return {name: tuple((c[1], c[5]) for c in db.execute("SELECT * FROM pragma_table_xinfo(?)", (name,)))
            for (name,) in db.execute("SELECT name FROM sqlite_schema WHERE type='table'")}


def quote(name):
    return '"' + name.replace('"', '""') + '"'


def records(db, table, columns):
    # Sort by primary key, then by the entire typed row. No EXCEPT or set
    # comparison: duplicate multiplicity, NULs, bytes and storage classes matter.
    keys = [n for n, k in sorted(columns, key=lambda c: c[1]) if k]
    names = [n for n, _ in columns]
    order = keys + [n for n in names if n not in keys]
    indices = [names.index(n) for n in (keys or order)]
    fields = ",".join(quote(n) for n, _ in columns)
    sorting = ",".join(f'typeof({quote(n)}),{quote(n)} COLLATE BINARY' for n in order)
    db.text_factory = Text
    for row in db.execute(f"SELECT {fields} FROM {quote(table)} ORDER BY {sorting}"):
        # SQLite sorts by the spelling of typeof() first in this query.
        ranks = {bytes: 0, int: 1, type(None): 2, float: 3, Text: 4}
        key = tuple((ranks[type(row[i])], row[i]) for i in indices)
        values = tuple((type(v), struct.pack(">d", v) if isinstance(v, float) else v) for v in row)
        yield key, values


def compare(old, new, phase, side, public):
    differences = 0
    with reader(old) as a, reader(new) as b:
        left, right = schemas(a), schemas(b)
        for table in sorted(left.keys() | right.keys()):
            # Even schema names from a snapshot are private unless recognized.
            show = table if table in public else "unrecognized-table"
            if left.get(table) != right.get(table):
                why = ("added table" if table not in left else "missing table"
                       if table not in right else "columns changed")
                existing = b if table in right else a
                count = existing.execute(f"SELECT count(*) FROM {quote(table)}").fetchone()[0]
                report(phase=phase, side=side, table=show, reason=why, rows=count)
                differences += 1
                continue
            columns = left[table]
            changed, missing, extra, fields = 0, 0, 0, set()
            old_rows = records(a, table, columns)
            new_rows = records(b, table, columns)
            before, after = next(old_rows, None), next(new_rows, None)
            while before is not None or after is not None:
                if before is None or (after is not None and after[0] < before[0]):
                    extra += 1
                    after = next(new_rows, None)
                elif after is None or before[0] < after[0]:
                    missing += 1
                    before = next(old_rows, None)
                else:
                    if before[1] != after[1]:
                        changed += 1
                        fields.update(n if n in public and table in public else "unrecognized-field"
                                      for (n, _), x, y in zip(columns, before[1], after[1]) if x != y)
                    before, after = next(old_rows, None), next(new_rows, None)
            if changed or missing or extra:
                differences += 1
                report(phase=phase, side=side, table=show, reason="typed values differ" if changed else "row multiplicity differs",
                       changed=changed, missing=missing, extra=extra, fields=sorted(fields))
        report(phase=phase, side=side, tables=len(left.keys() | right.keys()), differences=differences)
    return differences


def snapshot(run, dest):
    dest.mkdir(mode=0o700)
    (dest / "ledger").mkdir()
    for name in (MAIN, HOME):
        with reader(run / name) as db, contextlib.closing(sqlite3.connect(dest / name)) as out:
            db.backup(out)


def step(root, binary, phase, domain):
    """A private result file is the commit barrier. SIGKILL before normal shutdown."""
    token = secrets.token_hex(32)
    guard = root / ".drill"
    done = root / ".done"
    done.unlink(missing_ok=True)
    guard.write_text(token)
    env = dict(PATH=os.defpath, HOME=str(root), TMPDIR=str(root), SQLITE_TMPDIR=str(root), MATRIX_DRILL=token,
               MATRIX_DRILL_ACTION=phase, MATRIX_DRILL_DOMAIN=domain)
    began = time.monotonic()
    worker = ("server::session_actor::import::tests::drill::step" if domain in RUNTIME
              else "store::move_rehearsal_tests::step")
    with subprocess.Popen([binary, "--ignored", "--exact", worker], env=env, cwd=root,
                          stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                          stderr=subprocess.DEVNULL) as child:
        try:
            while not done.exists():
                pid, status, usage = os.wait4(child.pid, os.WNOHANG)
                if pid:
                    child.returncode = os.waitstatus_to_exitcode(status)
                    break
                if time.monotonic() - began > 3600:
                    child.kill()
                    _, status, usage = os.wait4(child.pid, 0)
                    child.returncode = os.waitstatus_to_exitcode(status)
                    break
                time.sleep(0.01)
            else:
                child.kill()
                _, status, usage = os.wait4(child.pid, 0)
                child.returncode = os.waitstatus_to_exitcode(status)
        finally:
            if child.returncode is None:
                child.kill()
                child.wait()
    result = "worker failed"
    if child.returncode == -signal.SIGKILL and done.exists():
        candidate = done.read_text()
        if candidate in ("ok", "home", "main", "refused", "different", "unavailable",
                         "predecessor missing", "reader floor", "in flight", "ineligible transcript",
                         "ineligible session", "generation mismatch", "operation failed", "partial", "already", "empty", "unsupported", "no return"):
            result = candidate
    report(domain=domain, phase=phase, result=result, killed=child.returncode == -signal.SIGKILL,
           elapsed_ms=round((time.monotonic() - began) * 1000), peak_kib=usage.ru_maxrss)
    return result


def run(source, store, runtime, group):
    repo = Path(__file__).resolve().parents[2]
    public = set()
    for directory in ("components/store/src", "migrations"):
        for p in (repo / directory).rglob("*"):
            if p.suffix in (".rs", ".sql"):
                public.update(re.findall(r"[a-zA-Z_][a-zA-Z_0-9]*", p.read_text()))
    with tempfile.TemporaryDirectory(prefix="matrix-drill-") as scratch:
        work = Path(scratch).resolve()
        private(work)
        current = work / "current"
        (current / "ledger").mkdir(parents=True)
        if source:
            seed(source, current)
            snapshot(current, work / "input")
        (current / "artifacts").mkdir(exist_ok=True)
        (current / "floor").write_text('{"schema":1,"readerSchema":1040}')
        plan = [d for d in ORDER if d not in ABSENT and (group or d not in LATER)]
        report(without_mover=sorted(set(ABSENT) | (set() if group else LATER)),
               without_return=sorted(ONE_WAY))
        if step(current, store, "initialize", "copy" if source else "fixture") != "ok":
            raise ValueError("initialization failed")
        before = work / "before"
        snapshot(current, before)
        if source:
            for side in (MAIN, HOME):
                compare(work / "input" / side, before / side, "restore", side.name, public)
        failed = False
        moved = []

        def call(root, phase, name):
            return step(root, runtime if name in RUNTIME else store, phase, name)

        def transfer(name, forward):
            nonlocal failed
            desired = "home" if forward else "main"
            result = call(current, "forward" if forward else "back", name)
            if result in ("already", "empty") and forward:
                return
            if result not in (desired, "partial", "different"):
                failed = True
                return
            if forward:
                moved.append(name)
            # A fresh process must locate the owner after the killed writer.
            found = call(current, "verify", name)
            if result != desired or found != desired:
                failed = True

        for name in plan:
            transfer(name, True)
        after = work / "forward"
        snapshot(current, after)
        for side in (MAIN, HOME):
            compare(before / side, after / side, "forward", side.name, public)

        # Pair post-move Main with pre-move Home, on a separate tree for each
        # reader. Recovery by one locator must not bless a later probe.
        for name in moved:
            if name in ("auth",):
                continue
            with tempfile.TemporaryDirectory(dir=work) as tmp:
                probe = Path(tmp)
                (probe / "ledger").mkdir()
                for path in (MAIN, HOME):
                    copy_files((after if path == MAIN else before) / path, probe / path)
                for path in ("floor", "project-placement.json", "project-placement.place",
                             "auth.sqlite3", "artifacts", "ledger/objects", "ledger/packs"):
                    copy_files(current / path, probe / path)
                for roster in current.glob("roster-*"):
                    copy_files(roster, probe / roster.name)
                result = call(probe, "older", name)
                if result != "refused":
                    failed = True
                    report(domain=name, reason="older ledger did not produce a verified refusal")
        for name in reversed(moved):
            if name not in ONE_WAY:
                transfer(name, False)
        for side in (MAIN, HOME):
            if compare(before / side, current / side, "back", side.name, public):
                failed = True
        report(moved=moved, retained=[d for d in moved if d in ONE_WAY],
               status="inspect findings" if failed else "inspect table differences")
        return int(failed)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", help="absolute private snapshot directory or '-' for fake data")
    parser.add_argument("store", type=Path, help="matrix-store test executable")
    parser.add_argument("runtime", type=Path, help="matrix-server-runtime test executable")
    parser.add_argument("--group", action="store_true", help="include the Store group movers")
    args = parser.parse_args()
    os.umask(0o077)
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    for sig in (signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, lambda *_: sys.exit(130))
    try:
        return run(None if args.source == "-" else Path(args.source),
                   args.store.resolve(strict=True), args.runtime.resolve(strict=True), args.group)
    except Exception:  # Never print a path, SQL string, key or value from the input.
        report(status="refused", reason="check private paths, matching sealed snapshots and worker binaries")
        return 2


if __name__ == "__main__":
    sys.exit(main())
