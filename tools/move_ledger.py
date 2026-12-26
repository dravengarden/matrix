#!/usr/bin/env python3
"""Run from a clean, disposable Matrix worktree, once the ledger users agree.

    python3 tools/move_ledger.py
    python3 tools/move_ledger.py --check

Never commits, pushes or changes a database. Re-run on the merged source
rather than applying a patch made against an older directory. Old branches
can merge the move commit with Git rename detection enabled (merge -Xfind-renames).
"""
import argparse
import contextlib
import re
import shutil
import tempfile
import hashlib
import subprocess
import tomllib
from pathlib import Path

STORE = Path("components/store")
DEST = Path("components/ledger")
SRC = STORE / "src"
OUT = DEST / "src"
OLD = "actor_ledger"
BATCH = SRC / "session_commits.rs"
PURGE = SRC / "store/session_lineage/purge_list.rs"
HANDLE = SRC / "store/by_session.rs"
MODEL = SRC / "store/by_session/model_tests.rs"
CHOICE = SRC / "store/by_session/choice_tests.rs"
BIRTH = SRC / "store/session_marks/births/keyed.rs"


def require(ok, detail):
    if not ok:
        raise SystemExit(detail)


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def replace(path, old, new, count=1):
    path = Path(path)
    text = path.read_text()
    require(text.count(old) == count, f"{path}: expected {count} occurrences of {old!r}")
    path.write_text(text.replace(old, new))


def hashes(root):
    return {str(p.relative_to(root)): hashlib.sha256(p.read_bytes()).hexdigest()
            for p in sorted(root.rglob("*.sql"))}


def manifests():
    # Match the versions and feature selections already used in Store.
    store = STORE / "Cargo.toml"
    text = store.read_text()
    deps = "anyhow chrono libc parking_lot rusqlite rustix semver serde serde_json sha2 tempfile tokio tracing".split()
    dev = ["futures", "tokio"]
    manifest = '''[package]
name = "matrix-ledger"
version = "0.1.0"
edition = "2024"
publish = false
license = "MIT"
rust-version = "1.102.0"

[features]
test-support = []

[dependencies]
'''
    dependencies = text.split("[dependencies]\n")[1].split("[dev-dependencies]")[0]
    for name in deps:
        line = next(line for line in dependencies.splitlines() if line.startswith(name + " = "))
        manifest += line.replace(", optional = true", "") + "\n"
    manifest += '\n[dev-dependencies]\nfutures = "0.3"\ntokio = { version = "1", features = ["test-util"] }\n\n'
    manifest += text[text.index("[lints.rust]"):]
    (DEST / "Cargo.toml").write_text(manifest)
    replace(store, "full = [\n", 'full = [\n  "dep:matrix-ledger",\n')
    replace(store, 'test-support = [', 'test-support = ["matrix-ledger?/test-support", ')
    replace(store, '[dependencies]\n', '[dependencies]\nmatrix-ledger = { version = "0.1.0", path = "../ledger", optional = true }\n')
    replace("Cargo.toml", '"components/store", "components/wire",', '"components/ledger", "components/store", "components/wire",')
    lock = Path("Cargo.lock")
    package = next(p for p in tomllib.loads(lock.read_text())["package"] if p["name"] == "matrix-store")
    names = set(deps + dev)
    versions = [x for x in package["dependencies"] if x.split()[0] in names]
    require(len(versions) == len(names), "review dependency selection in Cargo.lock")
    block = '[[package]]\nname = "matrix-ledger"\nversion = "0.1.0"\ndependencies = [\n'
    block += "".join(f' "{v}",\n' for v in versions) + "]\n\n"
    anchor = '[[package]]\nname = "matrix-machine"'
    replace(lock, anchor, block + anchor)
    before, tail = lock.read_text().split('name = "matrix-store"\n')
    lock.write_text(before + 'name = "matrix-store"\n' +
                    tail.replace(' "matrix-wire",', ' "matrix-ledger",\n "matrix-wire",', 1))


def inventories():
    replace("justfile", '-p matrix-codeact-runtime -p matrix-store ',
            '-p matrix-codeact-runtime -p matrix-ledger -p matrix-store ')
    replace("tools/check-module-layers.ts", '  matrix_store: "components/store/src",',
            '  matrix_ledger: "components/ledger/src",\n  matrix_store: "components/store/src",')
    replace("flake.nix", '        ./components/sqlite-observe\n',
            '        ./components/ledger\n        ./components/sqlite-observe\n')
    replace("flake.nix", '        ./components/sqlite-observe/Cargo.toml\n',
            '        ./components/ledger/Cargo.toml\n        ./components/ledger/src/lib.rs\n'
            '        ./components/sqlite-observe/Cargo.toml\n', 2)
    replace("flake.nix", '"-p" "matrix-store"', '"-p" "matrix-ledger" "-p" "matrix-store"')
    # Keep the retained-worker comparison. Its pin advances separately.
    for path in Path("tools").glob("*.json"):
        text = path.read_text()
        for part in (OLD, "ledger"):
            text = text.replace(f"{SRC}/{part}/", f"{OUT}/{part}/")
        if text != path.read_text():
            path.write_text(text)
    check = OUT / "ledger/check-api.sh"
    text = check.read_text().replace("components/store/", "components/ledger/")
    check.write_text(text.replace("matrix-store", "matrix-ledger").replace("matrix_store", "matrix_ledger"))


def extract(text, begin, end):
    start = text.index(begin)
    return text[start:text.index(end, start)]


def registration():
    # These constants belong to the host. Preserve the build's exact values,
    # and check them against Store so a later change cannot silently drift.
    engine = OUT / OLD
    origin = (SRC / "file_origin.rs").read_text()
    version = (SRC / "ledger_format.rs").read_text()
    snapshot = extract(origin, "pub const SNAPSHOT_ID:", "\n")
    floor = extract(version, "pub const GUARD:", "\n")
    marker = extract(version, "pub(crate) fn has_table(", "/// Record that this ledger")
    config = SRC / "ledger_registration.rs"
    data = config.read_text().replace("use super::Policy;", "use crate::actor_ledger::Policy;")
    data = data.replace("crate::ledger_format::GUARD", "GUARD").replace(
        "crate::ledger_format::required_reader", "crate::required_reader")
    (DEST / "host.rs").write_text(data + "\n" + snapshot + "\n" + floor + "\n")
    config.unlink()
    replace(engine / "guard.rs", '#[path = "../ledger_registration.rs"]' + "\nmod host;\npub(super) use host::POLICY;", "pub(super) use crate::host::POLICY;")
    replace(engine / "mod.rs", "mod guard;", "mod guard;\npub(crate) use guard::Policy;")
    # Move the marker reader as a unit, sharing the original query.
    replace(SRC / "ledger_format.rs", marker, "pub use matrix_ledger::required_reader;\n"
            "pub(crate) use matrix_ledger::has_table;\n\n")
    marker = marker.replace("pub(crate) fn has_table", "pub fn has_table")
    (SRC / "digest.rs").rename(OUT / "digest.rs")
    replace(SRC / "lib.rs", "pub mod digest;", "pub use matrix_ledger::digest;")
    (OUT / "lib.rs").write_text('''//! Atomic ledger and its host registration.
use anyhow::{Context as _, Result};
use rusqlite::Connection;

pub mod actor_ledger;
pub mod digest;
#[path = "../host.rs"]
mod host;
pub mod ledger;

''' + marker)
    replace(engine / "ledger.rs", "pub use crate::file_origin::SNAPSHOT_ID;\nuse crate::file_origin::{DataFile, Origins, has_table};",
            "use crate::has_table;\npub use crate::host::SNAPSHOT_ID;")
    # This equality belongs to Store. Leave no Store dependency in crate tests.
    test = engine / "tests/guard.rs"
    case = extract(test.read_text(), "#[test]\nfn the_lower_limit_covers", "\n\n")
    replace(test, case + "\n\n", "")
    replace(engine / "mod.rs", "mod alarms;", """mod alarms;
pub const RESTRICTED_KEYS: &[&str] = crate::host::POLICY.restricted;
pub const GUARD_FLOOR: u32 = crate::host::POLICY.guard_floor;""")
    code = case.replace("guard::POLICY.restricted", "crate::actor_ledger::RESTRICTED_KEYS")
    return """const _: () = {
    assert!(crate::ledger_format::GUARD == crate::actor_ledger::GUARD_FLOOR);
    assert!(crate::file_origin::SNAPSHOT_ID == crate::actor_ledger::SNAPSHOT_ID);
};

""" + code


def observer():
    # Preserve observation inside the transaction and publication only after
    # COMMIT. The observation and its owner never need to cross into the crate.
    ledger = OUT / OLD / "ledger.rs"
    replace(ledger, 'impl HomeWriter {', '''pub trait Observer {
    fn observe<'a>(&'a self, db: &Connection, marked: bool, empty: bool) -> Option<Box<dyn FnOnce() + 'a>>;
}

impl Observer for () {
    fn observe<'a>(&'a self, _: &Connection, _: bool, _: bool) -> Option<Box<dyn FnOnce() + 'a>> {
        None
    }
}

impl HomeWriter {''')
    replace(ledger, "startup, evidence, None)", "startup, evidence, None::<&()>)")
    replace(ledger, "origins: Option<&Origins>", "origins: Option<&impl Observer>")
    replace(ledger, "origins.and_then(|it| Some((it, it.observe_ledger(&tx, marked, empty)?)))",
            "origins.and_then(|it| it.observe(&tx, marked, empty))")
    replace(ledger, "if let Some((origins, observed)) = observed {\n            origins.committed(DataFile::Ledger, observed);",
            "if let Some(committed) = observed {\n            committed();")
    replace(OUT / OLD / "mod.rs", "LedgerOrigin, Message,", "LedgerOrigin, Message, Observer,")
    return """impl crate::actor_ledger::Observer for crate::file_origin::Origins {
    fn observe<'a>(&'a self, db: &rusqlite::Connection, marked: bool, empty: bool) -> Option<Box<dyn FnOnce() + 'a>> {
        let observed = self.observe_ledger(db, marked, empty)?;
        Some(Box::new(move || self.committed(crate::file_origin::DataFile::Ledger, observed)))
    }
}
"""


def callers():
    # Only Store retains the blocking legacy reader. The object-only caller
    # needs the path, never the writer's CAS operations.
    (SRC / "ledger").mkdir()
    (OUT / "ledger/readers.rs").rename(SRC / "ledger/readers.rs")
    replace(OUT / "ledger/mod.rs", "pub(crate) mod readers;\n", "")
    replace(SRC / "lib.rs", "pub mod actor_ledger;", "pub use matrix_ledger::actor_ledger;")
    store = SRC / "store"
    place = store / "ledger_place.rs"
    replace(place, "Ledger, LocalCas, ObjectRef", "Ledger, ObjectRef")
    replace(place, "LocalCas::reader(&home.path).read(&digest)", "crate::ledger::read_object(&home.path, &digest)")
    transcript = store / "transcripts.rs"
    replace(transcript, "use crate::actor_ledger::LocalCas;\n", "")
    replace(transcript, "LocalCas::reader(&home)", "home")
    replace(transcript, "LocalCas", "PathBuf", 3)
    replace(transcript, "objects.read(&digest)", "crate::ledger::read_object(&objects, &digest)")
    # Loan the target domain to a closure. Do not export CoreTx::of or
    # permit the borrowed transaction to escape through its result.
    core = OUT / OLD / "core_rows.rs"
    replace(core, "pub(crate) const fn of<E: CoreTables>(&self) -> CoreTx<'a, E> {\n        CoreTx {",
            """pub fn with_tables<E: CoreTables, T>(&self, work: impl FnOnce(&CoreTx<'_, E>) -> Result<T>) -> Result<T> {
        work(&CoreTx {""")
    replace(core, "tables: PhantomData,\n        }\n    }", "tables: PhantomData,\n        })\n    }")
    for path, start, stop, target in [
        (place, "let tx = tx.of::<D>();", "\n        };", "D"),
        (store / "ledger_place/together_back.rs", "let tx = tx.of::<D>();", "\n    });", "D"),
        (store / "runtime_incidents/with_rows.rs", "let tx = &tx.of::<SignalTables>();", "\n}", "SignalTables"),
    ]:
        block = extract(path.read_text(), start, stop)
        body = block[len(start):].replace("&tx", "tx")
        replace(path, block, f"tx.with_tables::<{target}, _>(|tx| {{" + body + "\n})")


def grouped_calls():
    if BATCH.exists():
        replace(BATCH, "    let rows = tx.of::<SessionTables>();\n", "")
        replace(BATCH, "take(&rows, session, report, commit.at_ms)?",
                "tx.with_tables::<SessionTables, _>(|rows| take(rows, session, report, commit.at_ms))?")
    if PURGE.exists():
        replace(PURGE, "D::forget(&tx.of::<D>(), session)?;",
                "tx.with_tables::<D, _>(|rows| D::forget(rows, session))?;")
        replace(PURGE, "(domain.forget)(&tx.of::<SessionTables>(), session)?;",
                "tx.with_tables::<SessionTables, _>(|rows| (domain.forget)(rows, session))?;")
        if HANDLE.exists():
            replace(PURGE, "by_session::forget(&tx.of::<D>(), session)",
                    "tx.with_tables::<D, _>(|rows| by_session::forget(rows, session))")
    if HANDLE.exists():
        # Validate this generation on the joining transaction before lending its rows.
        replace(HANDLE, """fn within<'a, T: CoreTables>(
        &self,
        tx: &CoreTx<'a, T>,
    ) -> Result<CoreTx<'a, D>> {
        self.at.check::<D>(tx)?;
        Ok(tx.of::<D>())""", """fn within<T: CoreTables, R>(
        &self,
        tx: &CoreTx<'_, T>,
        write: impl FnOnce(&CoreTx<'_, D>) -> Result<R>,
    ) -> Result<R> {
        self.at.check::<D>(tx)?;
        tx.with_tables::<D, _>(write)""")
        replace(MODEL, "here.within(tx).map(drop)", "here.within(tx, |_| Ok(()))")
        # The source scan must still catch attempts to go around Here.
        replace(CHOICE, '".of::<",', '".with_tables(", ".with_tables::<",')
        replace(CHOICE, 'format!("<{part}>"),', 'format!("<{part}>"), format!("<{part},"),')
        replace(CHOICE, "let notes = here.within(tx)?;", "here.within(tx, end)?;")
        replace(CHOICE, "end(&tx.of::<NoteTables>())", "tx.with_tables::<NoteTables, _>(end)")
    if BIRTH.exists():
        # Keep the SQL and affected-row check in the original transaction.
        text = BIRTH.read_text()
        call = extract(text, "tx.of::<Keys>().execute(", "?;")
        query = call.removeprefix("tx.of::<Keys>().")
        replace(BIRTH, call, f"tx.with_tables::<Keys, _>(|rows| Ok(rows.{query}?))")


def separate():
    host = registration()
    binding = observer()
    callers()
    grouped_calls()
    (SRC / "ledger/mod.rs").write_text("pub use matrix_ledger::ledger::*;\npub(crate) mod readers;\n\n" +
                                       binding + "\n" + host + "\n")


def check_caller(source, text):
    require(".of::<" not in text and "LocalCas::reader(" not in text,
            f"unconverted ledger caller in {source}")


def check():
    require(not (SRC / OLD / "ledger.rs").exists(), "old implementation still present")
    require((OUT / OLD / "mod.rs").is_file(), "missing implementation")
    for directory in (DEST, STORE, Path(".")):
        tomllib.loads((directory / "Cargo.toml").read_text())
    tomllib.loads(Path("Cargo.lock").read_text())
    require('matrix-ledger' in Path("justfile").read_text(), "test graph missing ledger")
    subprocess.run(["sha256sum", "--check", "../ledger/schema.sha256"], cwd=OUT / OLD, check=True)
    require(len((OUT / "ledger/api.txt").read_text().splitlines()) <= 300, "review ledger API")
    for source in SRC.rglob("*.rs"):
        check_caller(source, source.read_text())
    print("SQL", hashes(OUT / OLD), flush=True)


def host_records():
    # These tests import the preference domain and must keep the original
    # test binary, including the crash child's exact module path.
    engine = OUT / OLD
    if not (engine / "records.rs").exists():
        return
    require((engine / "records/tests.rs").is_file(), "review new record layout")
    replace(engine / "mod.rs", "pub mod records;\n", "")
    retained = SRC / OLD
    retained.mkdir()
    (engine / "records.rs").rename(retained / "records.rs")
    (engine / "records").rename(retained / "records")
    test = retained / "records/tests.rs"
    text = test.read_text().replace("use super::*;", "use super::*;\nuse crate::actor_ledger::LedgerReads as _;")
    text = re.sub(r"&?(home|stale)\s*\.db\b(?!\()", r"\1.db()", text)
    test.write_text(text)
    (retained / "mod.rs").write_text("pub use matrix_ledger::actor_ledger::*;\npub mod records;\n")
    replace(SRC / "lib.rs", "pub use matrix_ledger::actor_ledger;", "pub mod actor_ledger;")


def transform():
    OUT.mkdir(parents=True)
    for part in (OLD, "ledger"):
        (SRC / part).rename(OUT / part)
    manifests()
    inventories()
    separate()
    host_records()
    replace(OUT / "ledger/README.md", "components/store/src/ledger/", "components/ledger/src/ledger/")
    subprocess.run(["rustfmt", "--edition", "2024", str(OUT / "lib.rs")], check=True)
    files = [SRC / "lib.rs", SRC / "ledger/mod.rs", SRC / "ledger_format.rs",
             *(SRC / "store" / name for name in (
                 "ledger_place.rs", "ledger_place/together_back.rs", "runtime_incidents/with_rows.rs",
                 "transcripts.rs"))]
    files.extend(p for p in (BATCH, PURGE, HANDLE, MODEL, CHOICE, BIRTH) if p.exists())
    if (SRC / OLD).exists():
        files.append(SRC / OLD / "records/tests.rs")
    subprocess.run(["rustfmt", "--edition", "2024", "--config", "skip_children=true", *files],
                   check=True)


@contextlib.contextmanager
def rehearsal():
    # Match all edit anchors and check the complete result before touching
    # the worktree. Do not copy build output, ignored files or other work.
    paths = ["Cargo.toml", "Cargo.lock", "justfile", "flake.nix", "tools/check-module-layers.ts",
             str(STORE / "Cargo.toml"), str(SRC / OLD), str(SRC / "ledger")]
    # Only stage inventories containing paths we actually relocate. TS
    # config symlinks belong to the shared compiler and must stay untouched.
    for path in Path("tools").glob("*.json"):
        if not path.is_symlink() and path.is_file():
            data = path.read_text()
            if any(f"{SRC}/{part}/" in data for part in (OLD, "ledger")):
                paths.append(str(path))
    paths.extend(str(SRC / path) for path in (
        "digest.rs", "lib.rs", "ledger_format.rs", "ledger_registration.rs", "file_origin.rs",
        "store/ledger_place.rs", "store/ledger_place/together_back.rs", "store/transcripts.rs",
        "store/runtime_incidents/with_rows.rs"))
    paths.extend([str(MODEL), str(CHOICE)])
    # New callers need a reviewed scoped equivalent before the move.
    for source in SRC.rglob("*.rs"):
        if any(token in source.read_text() for token in (".of::<", "LocalCas::reader(")):
            paths.append(str(source))
    original = {Path(p) for p in git("ls-files", "-z", "--", *paths).split("\0") if p}
    before = hashes(SRC / OLD)
    scratch = subprocess.check_output(["bash", "tools/gate-tmpdir.sh"], text=True).strip()
    with tempfile.TemporaryDirectory(dir=scratch) as directory:
        root = Path(directory)
        for path in original:
            require(not path.is_symlink(), f"review symlink {path}")
            (root / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(path, root / path)
        with contextlib.chdir(root):
            transform()
            require(hashes(OUT / OLD) == before, "SQL changed")
            check()
        yield root, original


def stage():
    with rehearsal() as (root, original):
        require(not git("status", "--porcelain"), "worktree changed during dry run")
        result = {p.relative_to(root) for p in root.rglob("*") if p.is_file()}
        for path in sorted(result):
            if path not in original or path.read_bytes() != (root / path).read_bytes():
                path.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(root / path, path)
        for path in sorted(original - result):
            path.unlink()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args()
    if args.check or DEST.exists():
        check()
        return
    if args.dry_run:
        with rehearsal():
            return
    require(not git("status", "--porcelain"), "use a clean, disposable worktree")
    require(Path(".git").is_file() and Path(".git").read_text().startswith("gitdir:"),
            "use a linked worktree")
    require(git("branch", "--show-current") not in ("main", "master"), "use a trial branch")
    stage()


if __name__ == "__main__":
    main()
