"""Offline Store move drill. See README.md. Only this parent prints the report."""
import argparse
from collections import Counter
import contextlib
from datetime import datetime, timezone
import fcntl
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
# Library's fence takes change_catalog while Catalog still accepts Main writes.
# Order the independent roots by migration stage, then visit prerequisites first.
PREREQUISITES = {
    "catalog": ("library",), "portolan": ("catalog",),
    "screens": ("preferences",), "usage": ("machines",),
    "supply": ("registry",), "dispatch": ("registry",),
    **{f"sessions-{kind}": (f"transcripts-{kind}",)
       for kind in ("codex", "antigravity", "other", "claude")},
}


def ordered(stages):
    plan = []
    for domain in stages:
        for prerequisite in PREREQUISITES.get(domain, ()):
            if prerequisite not in plan:
                plan.extend(d for d in ordered([prerequisite]) if d not in plan)
        if domain not in plan:
            plan.append(domain)
    return plan


ORDER = ordered("""
translations preferences screens catalog placement acknowledgements auth library orders
experiments pins incidents resets receipts notifications
transcripts-codex sessions-codex transcripts-antigravity sessions-antigravity
transcripts-other sessions-other transcripts-claude sessions-claude
context observations assignments proofs duplicates births work widgets
machines usage registry holds journals dispatch supply portolan admission images
""".split())
RUNTIME = {"placement", *[s for s in ORDER if s.startswith("sessions-")]}
ONE_WAY = set("translations preferences acknowledgements auth orders notifications machines holds".split())
NOT_REHEARSED = """
registry session-details worker-binding prompt-handoff eval-sources turn-cache-facts
route-receipts notification-outbox managed-subagents native-conversation-purges
""".split()
LATER = set("screens context observations assignments proofs duplicates resets widgets usage journals admission images".split())


# Scope of a failed logical read. Physical comparisons below name exact fields.
SCOPE = {
    "translations": "doc_translation_cache",
    "preferences": "user_preferences user_preference_operations",
    "screens": "core_preferences_documents",
    "catalog": "core_catalog_agents core_catalog_revisions",
    "placement": "project-placement.json",
    "acknowledgements": "task_acknowledgements",
    "auth": "auth.sqlite3",
    "library": "core_library_folders core_library_documents",
    "orders": "core_library_orders",
    "experiments": "core_experiments_definitions",
    "pins": "core_pins_documents core_pins_snapshots",
    "incidents": "runtime_incidents",
    "resets": "core_quota_actions_moved",
    "receipts": "agent_api_operations",
    "notifications": "notification_intents notification_deliveries",
    "transcripts": "events core_transcript_sessions",
    "sessions": "sessions settings",
    "context": "settings",
    "observations": "subagent_events session_worker_task_observations",
    "assignments": "session_experiment_assignments",
    "proofs": "worktree_deletions",
    "duplicates": "session_duplicate_receipts",
    "births": "settings core_birth_receipts",
    "dispatch": "pi_dispatch_reservations",
    "work": "managed_agent_calls core_tasks_moved core_workflows_runs core_notices_rows core_watches_rows",
    "widgets": "core_widgets_documents core_widgets_clicks",
    "machines": "machines machine_enrollment_tokens",
    "usage": "provider_usage_events provider_usage_producers usage_execution_machines",
    "holds": "provider_account_controls provider_account_fences provider_account_restores provider_account_unobserved_files",
    "journals": "plugin_install_operations plugin_install_staging_resolutions plugin_uninstall_operations plugin_uninstall_resolutions telemetry_binding_journal",
    "supply": "core_supply_moved",
    "portolan": "core_portolan_moved",
    "admission": "core_admission_policy_moved",
    "images": "artifacts",
}


def finding(domain, phase, reason):
    report(domain=domain, phase=phase, reason=reason, scope=SCOPE[domain.split("-")[0]].split())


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
    if (len(rows) != 1 or not isinstance(rows[0][0], str)
            or not isinstance(rows[0][1], int) or rows[0][1] <= 0):
        raise ValueError("no single snapshot")
    return rows[0]


def check_run(main, home, auth=None):
    # The daily service issues a single UTC stamp before sequential copies.
    # Each copy samples its own clock. The whole service has a 75 minute limit.
    stamp, started = main
    if home[0] != stamp or (auth and auth[0] != stamp):
        raise ValueError("different snapshots")
    if re.fullmatch(r"[0-9]{8}T[0-9]{6}Z", stamp):
        run = datetime.strptime(stamp, "%Y%m%dT%H%M%SZ").replace(tzinfo=timezone.utc)
        first = int(run.timestamp()) * 1000
        end = first + 75 * 60_000 + 999  # the stamp has second precision
        if first <= started <= home[1] <= end and (not auth or first <= auth[1] <= end):
            return
    # A coordinated rehearsal instead uses a fresh UUID and one barrier time.
    elif (re.fullmatch(r"rehearsal-[0-9a-f]{12}4[0-9a-f]{3}[89ab][0-9a-f]{15}", stamp)
          and main == home and (not auth or main == auth)):
        return
    raise ValueError("unproven backup run")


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
            try:
                fcntl.ioctl(dst.fileno(), 0x40049409, src.fileno())  # Linux FICLONE
            except OSError:
                shutil.copyfileobj(src, dst, 1 << 20)


def seed(source, dest):
    # No writer is given an input path, even if both assertions pass.
    if source.resolve(strict=True) != source or dest.is_relative_to(source) or (source / "ledger").is_symlink():
        raise ValueError("indirect input")
    private(source)
    with reader(source / MAIN, True) as main, reader(source / HOME, True) as home:
        stamps = {MAIN: origin(main), HOME: origin(home)}
        auth = Path("auth.sqlite3")
        if os.path.lexists(source / auth):
            with reader(source / auth, True) as db:
                stamps[auth] = origin(db)
        check_run(stamps[MAIN], stamps[HOME], stamps.get(auth))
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
    # Each file must retain its own exact pair throughout the copy.
    for name, expected in stamps.items():
        with reader(source / name, True) as original, reader(dest / name, True) as saved:
            if origin(original) != expected or origin(saved) != expected:
                raise ValueError("snapshot changed")


class Text(bytes):
    """Keep sqlite TEXT different from BLOB even for malformed UTF-8."""


def schemas(db):
    return {name: tuple((c[1], c[5]) for c in db.execute("SELECT * FROM pragma_table_xinfo(?)", (name,)))
            for (name,) in db.execute("SELECT name FROM sqlite_schema WHERE type='table'")}


def quote(name):
    return '"' + name.replace('"', '""') + '"'


def records(db, table, columns, aliases=None):
    # Sort by primary key, then by the entire typed row. No EXCEPT or set
    # comparison: duplicate multiplicity, NULs, bytes and storage classes matter.
    aliases = aliases or {}
    keys = [n for n, k in sorted(columns, key=lambda c: c[1]) if k]
    names = [n for n, _ in columns]
    order = keys + [n for n in names if n not in keys]
    indices = [names.index(n) for n in (keys or order)]
    fields = ",".join(quote(aliases.get(n, n)) for n, _ in columns)
    sorting = ",".join(f'typeof({quote(n)}),{quote(n)} COLLATE BINARY' for n in (aliases.get(col, col) for col in order))
    ranks = {bytes: 0, int: 1, type(None): 2, float: 3, Text: 4}
    db.text_factory = Text
    for row in db.execute(f"SELECT {fields} FROM {quote(table)} ORDER BY {sorting}"):
        # SQLite sorts by the spelling of typeof() first in this query.
        key = tuple((ranks[type(row[i])], row[i]) for i in indices)
        values = tuple((type(v), struct.pack(">d", v) if isinstance(v, float) else v) for v in row)
        yield key, values


# Only public key families can appear in reports, never an arbitrary prefix.
SETTING_KEYS = set((Path(__file__).resolve().parents[4] / "src/portolan/settings.txt")
                   .read_text().splitlines()) | {
    "session_ledger:session:", "session_ledger:state:", "session_ledger:begin:",
    "session_ledger:purged:", "session_ledger:pause_actor:", "session_ledger:decision:",
    "session_ledger:hold", "transcript_ledger:session:", "transcript_ledger:in_use",
    "transcript_ledger:restore:", "transcript_ledger:returned:", "transcript_ledger:held:",
    "transcript_ledger:abandoned:", "transcript_ledger:clear:", "work_ledger:clear:",
    "notification_ledger:in_use", "session-create:",
    "matrix.preferences", "matrix.library", "images_directory",
}
PREFIXES = sorted((k for k in SETTING_KEYS if k.endswith(":")), key=len, reverse=True)


def setting_prefix(value):
    if not isinstance(value, Text):
        return "other"
    key = value.decode(errors="replace")
    if key in SETTING_KEYS:
        return key
    return next((prefix for prefix in PREFIXES if key.startswith(prefix)), "other")


def delta(old_rows, new_rows, columns, public, additions=None):
    changed, missing, extra, fields = 0, 0, 0, set()
    if additions is not None:
        index = [name for name, _ in columns].index("key")
    before, after = next(old_rows, None), next(new_rows, None)
    while before is not None or after is not None:
        if before is None or (after is not None and after[0] < before[0]):
            extra += 1
            if additions is not None:
                additions[setting_prefix(after[1][index][1])] += 1
            after = next(new_rows, None)
        elif after is None or before[0] < after[0]:
            missing += 1
            before = next(old_rows, None)
        else:
            if before[1] != after[1]:
                changed += 1
                fields.update(n if n in public else "unrecognized-field"
                              for (n, _), x, y in zip(columns, before[1], after[1]) if x != y)
            before, after = next(old_rows, None), next(new_rows, None)
    return changed, missing, extra, fields


# Independent field diagnostics for tables whose columns correspond directly.
# The Rust workers also use the movers' typed decoders for reshaped rows.
PROJECTIONS = [
    ("translations", "doc_translation_cache", "core_translations_entries", {}),
    ("preferences", "user_preferences", "core_preferences_documents", {"owner_user_id": "owner"}),
    ("preferences", "user_preference_operations", "core_preferences_operations",
     {"owner_user_id": "owner", "operation_id": "operation"}),
    ("acknowledgements", "task_acknowledgements", "core_acknowledgements_seen",
     {"owner_user_id": "owner", "session_id": "session", "acknowledged_at_ms": "at_ms"}),
    ("incidents", "runtime_incidents", "core_signal_incidents", {}),
    ("dispatch", "pi_dispatch_reservations", "core_dispatch_holds", {}),
    ("machines", "machines", "core_machines_rows", {}),
    ("machines", "machine_enrollment_tokens", "core_machines_tokens", {}),
]


def projections(main, home, moved, public):
    failed = False
    with reader(main) as a, reader(home) as b:
        left, right = schemas(a), schemas(b)
        for domain, table, target, aliases in PROJECTIONS:
            if domain not in moved:
                continue
            columns = left.get(table, ())
            names = dict(right.get(target, ()))
            if not columns or any(aliases.get(n, n) not in names for n, _ in columns):
                report(phase="projection", table=table, reason="missing table or column", target=target)
                failed = True
                continue
            changed, missing, extra, fields = delta(records(a, table, columns),
                                                   records(b, target, columns, aliases), columns, public)
            if changed or missing or extra:
                failed = True
                report(phase="projection", table=table, target=target, changed=changed,
                       missing=missing, extra=extra, fields=sorted(fields), reason="Home differs from input")
    return failed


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
            additions = Counter() if table == "settings" and "key" in dict(columns) else None
            changed, missing, extra, fields = delta(records(a, table, columns), records(b, table, columns),
                                                   columns, public if table in public else set(), additions)
            if changed or missing or extra:
                differences += 1
                report(phase=phase, side=side, table=show, reason="typed values differ" if changed else "row multiplicity differs",
                       changed=changed, missing=missing, extra=extra, fields=sorted(fields),
                       **({"added_by_prefix": additions} if additions is not None else {}))
        report(phase=phase, side=side, tables=len(left.keys() | right.keys()), differences=differences)
    return differences


def snapshot(run, dest):
    dest.mkdir(mode=0o700)
    (dest / "ledger").mkdir()
    for name in (MAIN, HOME):
        with reader(run / name) as db, contextlib.closing(sqlite3.connect(dest / name)) as out:
            db.backup(out)


REFUSALS = {
    "Home ledger missing or replaced", "Home belongs to another move",
    "restored Home needs review", "account registry must move first",
    "a watch is still open", "database restore history unavailable",
    "restored records need review", "transcript image missing",
}


def worker_peak(pid):
    # wait4 can include the controller's pre-exec high-water mark. At the
    # barrier the worker is still alive and /proc describes the exec'd image.
    try:
        for line in Path(f"/proc/{pid}/status").read_text().splitlines():
            if line.startswith("VmHWM:"):
                return int(line.split()[1])
    except (OSError, ValueError, IndexError):
        pass
    return None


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
    barrier = False
    peak = None
    with subprocess.Popen([binary, "--ignored", "--exact", worker], env=env, cwd=root,
                          stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                          stderr=subprocess.DEVNULL) as child:
        try:
            while not done.exists():
                if child.poll() is not None:
                    break
                if time.monotonic() - began > 3600:
                    break
                time.sleep(0.01)
            else:
                barrier = True
                peak = worker_peak(child.pid)
        finally:
            if child.returncode is None:
                child.kill()
                child.wait()
    result = "worker failed"
    details = {}
    if barrier and child.returncode == -signal.SIGKILL:
        candidate = done.read_text()
        if candidate in REFUSALS:
            result = "refused"
            details["reason"] = candidate
        elif candidate in ("ok", "home", "main", "refused", "different", "unavailable",
                         "predecessor missing", "reader floor", "in flight", "ineligible transcript",
                         "ineligible session", "generation mismatch", "operation failed", "partial", "already", "empty", "unsupported", "no return"):
            result = candidate
    report(domain=domain, phase=phase, result=result, killed=child.returncode == -signal.SIGKILL,
           elapsed_ms=round((time.monotonic() - began) * 1000), peak_kib=peak, **details)
    return result


def run(source, store, runtime, group):
    repo = Path(__file__).resolve().parents[4]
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
        plan = [d for d in ORDER if d not in NOT_REHEARSED and (group or d not in LATER)]
        report(not_rehearsed=sorted(set(NOT_REHEARSED) | (set() if group else LATER)),
               without_return=sorted(ONE_WAY))
        if step(current, store, "initialize", "copy" if source else "fixture") != "ok":
            raise ValueError("initialization failed")
        before = work / "before"
        snapshot(current, before)
        for path in ("ledger/objects", "ledger/packs"):
            copy_files(current / path, before / path)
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
            # Reopen even on an uncertain reply. A transfer may have committed
            # before the worker detected a difference.
            if result != desired:
                finding(name, "forward" if forward else "back", result)
                failed = True
            if result in ("refused", "ineligible transcript", "ineligible session", "unsupported"):
                return
            found = call(current, "verify", name)
            if forward and (result in ("home", "partial") or found == "home"
                            or (current / ("roster-" + name)).exists()):
                moved.append(name)
            if found != desired:
                finding(name, "verify", "expected " + desired + ", found " + found)
                failed = True

        for name in plan:
            transfer(name, True)
        after = work / "forward"
        snapshot(current, after)
        for side in (MAIN, HOME):
            compare(before / side, after / side, "forward", side.name, public)

        failed |= projections(before / MAIN, after / HOME, moved, public)

        # Pair post-move Main with pre-move Home, on a separate tree for each
        # reader. Recovery by one locator must not bless a later probe.
        for name in moved:
            if name == "auth":
                report(domain=name, phase="older", result="separate file")
                continue
            with tempfile.TemporaryDirectory(dir=work) as tmp:
                probe = Path(tmp)
                (probe / "ledger").mkdir()
                for path in (MAIN, HOME):
                    copy_files((after if path == MAIN else before) / path, probe / path)
                for path in ("floor", "project-placement.json", "project-placement.place",
                             "auth.sqlite3", "artifacts", "ledger/objects", "ledger/packs"):
                    origin_dir = before if path.startswith("ledger/") else current
                    copy_files(origin_dir / path, probe / path)
                for directory in current.glob("images-*"):
                    copy_files(directory, probe / directory.name)
                for roster in current.glob("roster-*"):
                    copy_files(roster, probe / roster.name)
                result = call(probe, "older", name)
                if result != "refused":
                    failed = True
                    finding(name, "older", "older ledger returned " + result)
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
