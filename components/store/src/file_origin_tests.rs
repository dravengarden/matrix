use super::*;
use crate::actor_ledger::{HomeWriter, LedgerOrigin, RecoveryEvidence, Startup};
use crate::ledger_format::LedgerState;

const FILES: [DataFile; 2] = [DataFile::Main, DataFile::Ledger];

/// A Home with both files, driven like the Controller: main first.
struct World {
    root: tempfile::TempDir,
}

impl World {
    fn new() -> Self {
        let world = Self {
            root: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir(world.home()).unwrap();
        world
    }

    /// In use since before this mechanism.
    fn in_use() -> Self {
        let world = Self::new();
        for (file, table) in FILES.into_iter().zip(["_sqlx_migrations", "home"]) {
            let db = Connection::open(world.path(file)).unwrap();
            db.execute_batch(&format!("CREATE TABLE {table}(x)"))
                .unwrap();
        }
        std::fs::write(world.home().join("home-epoch.json"), "{}").unwrap();
        world
    }

    fn home(&self) -> PathBuf {
        self.root.path().join("home")
    }

    fn path(&self, file: DataFile) -> PathBuf {
        match file {
            DataFile::Main => self.root.path().join("main.sqlite3"),
            DataFile::Ledger => self.home().join("home.sqlite3"),
            DataFile::Auth => self.root.path().join("auth.sqlite3"),
        }
    }

    /// One start of the Controller. `crash` stops it before the ledger commits.
    fn start_with(&self, crash: bool) -> Origins {
        let origins = Origins::default();
        origins.locate(self.home());
        origins.observe_main(&self.path(DataFile::Main));
        let mut db = Connection::open(self.path(DataFile::Ledger)).unwrap();
        let tx = db.transaction().unwrap();
        let marked = is_marked(&tx).unwrap();
        let empty = !has_table(&tx, "home").unwrap();
        let observed = origins.observe_ledger(&tx, marked, empty).unwrap();
        if !crash {
            tx.commit().unwrap();
            origins.committed(DataFile::Ledger, observed);
        }
        origins
    }

    fn start(&self) -> Origins {
        self.start_with(false)
    }

    fn copy(&self, file: DataFile, name: &str) -> PathBuf {
        let to = self.root.path().join(name);
        let db = Connection::open(self.path(file)).unwrap();
        db.execute("VACUUM INTO ?", [to.to_str().unwrap()]).unwrap();
        to
    }

    /// Marked the way `home-backup.py` in Columbus does it.
    fn snapshot(&self, file: DataFile, id: &str) -> PathBuf {
        let to = self.copy(file, id);
        let db = Connection::open(&to).unwrap();
        db.execute_batch(&format!(
            "BEGIN IMMEDIATE;
             CREATE TABLE IF NOT EXISTS snapshot_origin (id TEXT NOT NULL, taken_at_ms INTEGER NOT NULL);
             DELETE FROM snapshot_origin;
             INSERT INTO snapshot_origin VALUES ('{id}', 1766505600000);
             PRAGMA application_id={SNAPSHOT_ID};
             COMMIT;"
        ))
        .unwrap();
        to
    }

    /// One start with the real Store and ledger. Without `origins` it is a
    /// start of the release before this mechanism: that release runs the same
    /// code and does not call the observer.
    async fn serve(&self, origins: Option<&Origins>) {
        let main = self.path(DataFile::Main);
        let url = format!("sqlite://{}", main.display());
        let store =
            crate::store::Store::connect_without_template(&url, self.root.path().join("artifacts"))
                .await
                .unwrap();
        if let Some(origins) = origins {
            origins.locate(self.home());
            origins.observe_main(&main);
        }
        store.migrate().await.unwrap();
        assert!(!matches!(
            crate::ledger_format::inspect(&self.home()),
            LedgerState::TooNew(_) | LedgerState::Unreadable(_)
        ));
        let restored = LedgerOrigin::read(&self.home())
            .unwrap()
            .is_some_and(|origin| origin.snapshot);
        let startup = if restored {
            Startup::Restore { epoch_floor: 1 }
        } else {
            Startup::Live
        };
        let evidence = RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        };
        HomeWriter::open_observed(&self.home(), 10, 100, startup, evidence, origins).unwrap();
        // The Controller keeps this record beside the ledger.
        std::fs::write(self.home().join("home-epoch.json"), "{}").unwrap();
    }

    async fn serve_new(&self) -> Origins {
        let origins = Origins::default();
        self.serve(Some(&origins)).await;
        origins
    }

    fn put_back(&self, file: DataFile, from: &Path) {
        for suffix in ["-wal", "-shm"] {
            let mut name = self.path(file).into_os_string();
            name.push(suffix);
            let _ = std::fs::remove_file(name);
        }
        std::fs::copy(from, self.path(file)).unwrap();
    }

    fn witness(&self) -> PathBuf {
        self.home().join(WITNESS)
    }
}

fn found(origins: &Origins, file: DataFile) -> Finding {
    origins.files.lock()[&file].finding
}

fn both(origins: &Origins) -> [Finding; 2] {
    FILES.map(|file| found(origins, file))
}

fn epoch(origins: &Origins, file: DataFile) -> Option<i64> {
    let files = origins.files.lock();
    files[&file]
        .last_restore
        .as_ref()
        .map(|restore| restore.epoch)
}

use Finding::{Continued, Introduced, Restored};

#[test]
fn a_healthy_home_is_never_taken_for_a_restored_one() {
    let world = World::in_use();
    let first = world.start();
    assert_eq!(both(&first), [Introduced; 2]);
    for file in FILES {
        assert!(!first.restored_since(file, None));
    }
    for _ in 0..3 {
        let next = world.start();
        assert_eq!(both(&next), [Continued; 2]);
        assert!(FILES.iter().all(|file| !next.restored_since(*file, None)));
    }
    let witness = std::fs::metadata(world.witness()).unwrap();
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&witness.permissions()) & 0o777,
        0o600
    );
}

/// The first start of a new Home, and of a Home that is added to a main Store.
#[test]
fn a_new_home_is_introduced() {
    let world = World::new();
    assert_eq!(both(&world.start()), [Introduced; 2]);
    let world = World::in_use();
    std::fs::remove_file(world.home().join("home-epoch.json")).unwrap();
    std::fs::remove_file(world.path(DataFile::Ledger)).unwrap();
    assert_eq!(both(&world.start()), [Introduced; 2]);
    assert_eq!(both(&world.start()), [Continued; 2]);
}

#[test]
fn a_marked_copy_is_a_restore_also_alone_and_from_the_running_start() {
    for file in FILES {
        let world = World::in_use();
        world.start();
        let copy = world.snapshot(file, "20261223T160000Z");
        world.put_back(file, &copy);
        let origins = world.start();
        let other = FILES.into_iter().find(|other| *other != file).unwrap();
        assert_eq!(found(&origins, file), Restored(Cause::Snapshot));
        assert_eq!(found(&origins, other), Continued);
        assert!(origins.restored_since(file, None));
        assert!(!origins.restored_since(other, None));
        let restore = origins.files.lock()[&file].last_restore.clone().unwrap();
        assert_eq!(restore.snapshot_id.as_deref(), Some("20261223T160000Z"));
        assert_eq!(restore.snapshot_taken_at_ms, Some(1_766_505_600_000));

        // The mark is gone, the record stays until the domain has dealt with it.
        let db = Connection::open(world.path(file)).unwrap();
        assert!(!is_marked(&db).unwrap() && !has_table(&db, "snapshot_origin").unwrap());
        drop(db);
        let next = world.start();
        assert_eq!(found(&next, file), Continued);
        assert!(next.restored_since(file, None));
        assert!(!next.restored_since(file, epoch(&next, file)));
    }
}

#[test]
fn a_copy_without_a_mark_is_a_restore_once_there_was_another_start() {
    for file in FILES {
        let world = World::in_use();
        let before = world.copy(file, "before");
        world.start();
        let during = world.copy(file, "during");
        world.start();
        for copy in [before, during] {
            world.put_back(file, &copy);
            let origins = world.start();
            assert_eq!(found(&origins, file), Restored(Cause::OtherRun));
            assert!(origins.restored_since(file, None));
        }
    }
}

#[test]
fn a_missing_or_damaged_witness_counts_as_a_restore_of_all() {
    let world = World::in_use();
    world.start();
    std::fs::remove_file(world.witness()).unwrap();
    assert_eq!(both(&world.start()), [Restored(Cause::NoWitness); 2]);
    assert_eq!(both(&world.start()), [Continued; 2]);
    for damaged in ["", "{", r#"{"schema":"other","files":{}}"#] {
        std::fs::write(world.witness(), damaged).unwrap();
        assert_eq!(both(&world.start()), [Restored(Cause::NoWitness); 2]);
    }
}

/// The file observed first makes the new witness. That must not answer for the
/// second one.
#[test]
fn in_doubt_both_files_count_as_restored() {
    let world = World::in_use();
    std::fs::remove_file(world.home().join("home-epoch.json")).unwrap();
    assert_eq!(both(&world.start()), [Restored(Cause::NoWitness); 2]);
    assert_eq!(both(&world.start()), [Continued; 2]);
    let world = World::in_use();
    std::fs::write(world.witness(), "{").unwrap();
    assert_eq!(both(&world.start()), [Restored(Cause::NoWitness); 2]);
}

#[test]
fn a_crash_between_the_witness_and_the_file_changes_no_answer() {
    // During the very first start, and during a later one.
    for starts in [0, 2] {
        let world = World::in_use();
        for _ in 0..starts {
            world.start();
        }
        world.start_with(true);
        let expected = if starts == 0 { Introduced } else { Continued };
        assert_eq!(found(&world.start(), DataFile::Ledger), expected);
        assert_eq!(found(&world.start(), DataFile::Ledger), Continued);
    }
    // While a restore is recorded: it is still one at the next start.
    let world = World::in_use();
    let old = world.copy(DataFile::Ledger, "old");
    world.start();
    world.put_back(DataFile::Ledger, &old);
    world.start_with(true);
    assert_eq!(
        found(&world.start(), DataFile::Ledger),
        Restored(Cause::OtherRun)
    );
    // With no witness either.
    std::fs::remove_file(world.witness()).unwrap();
    world.start_with(true);
    let next = world.start();
    assert!(matches!(found(&next, DataFile::Ledger), Restored(_)));
    // The witness was not settled after the commit.
    let mut witness: Witness =
        serde_json::from_slice(&std::fs::read(world.witness()).unwrap()).unwrap();
    for entry in witness.files.values_mut() {
        entry.pending = entry.last.take();
    }
    write(&world.home(), &witness).unwrap();
    assert_eq!(both(&world.start()), [Continued; 2]);
}

#[test]
fn restore_epochs_are_never_repeated() {
    let world = World::in_use();
    world.start();
    let old = world.copy(DataFile::Main, "old");
    world.start();
    let mut seen = Vec::new();
    for round in 0..6 {
        world.put_back(DataFile::Main, &old);
        if round % 2 == 1 {
            std::fs::remove_file(world.witness()).unwrap();
        }
        let origins = world.start();
        let epoch = epoch(&origins, DataFile::Main).unwrap();
        assert!(
            !seen.contains(&epoch) && origins.restored_since(DataFile::Main, seen.last().copied())
        );
        seen.push(epoch);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

#[test]
fn what_cannot_be_observed_counts_as_restored_and_stops_nothing() {
    let nothing = Origins::default();
    assert!(nothing.restored_since(DataFile::Main, None));
    assert_eq!(nothing.report()["main"]["status"], "unobserved");
    // Without a Home nothing is written into the main Store.
    let world = World::in_use();
    nothing.observe_main(&world.path(DataFile::Main));
    let db = Connection::open(world.path(DataFile::Main)).unwrap();
    assert!(!has_table(&db, "file_start").unwrap());
    drop(db);
    // The witness cannot be read or written: the files stay as they were.
    std::fs::create_dir(world.witness()).unwrap();
    let origins = Origins::default();
    origins.locate(world.home());
    origins.observe_main(&world.path(DataFile::Main));
    let mut db = Connection::open(world.path(DataFile::Ledger)).unwrap();
    let tx = db.transaction().unwrap();
    tx.execute_batch("CREATE TABLE other(x)").unwrap();
    assert!(origins.observe_ledger(&tx, false, false).is_none());
    tx.commit().unwrap();
    assert!(has_table(&db, "other").unwrap() && !has_table(&db, "file_start").unwrap());
    assert!(FILES.iter().all(|file| origins.restored_since(*file, None)));
}

#[tokio::test]
async fn a_rollback_opens_both_files_and_the_way_back_finds_them_continued() {
    let world = World::new();
    world.serve(None).await;
    assert_eq!(both(&world.serve_new().await), [Introduced; 2]);
    for _ in 0..2 {
        for file in FILES {
            let db = Connection::open(world.path(file)).unwrap();
            assert!(has_table(&db, "file_start").unwrap());
            assert!(has_table(&db, "file_restores").unwrap());
        }
        world.serve(None).await;
        world.serve(None).await;
        assert_eq!(both(&world.serve_new().await), [Continued; 2]);
    }
}

/// The release before clears `application_id` in the ledger, and nothing in the
/// main Store. The name of the snapshot stays in both.
#[tokio::test]
async fn a_restore_during_a_rollback_is_found_on_the_way_back() {
    let world = World::new();
    world.serve_new().await;
    let ledger = world.snapshot(DataFile::Ledger, "20261223T160000Z");
    world.put_back(DataFile::Ledger, &ledger);
    // The pool of the Store may still have the main file open, so that one
    // gets the marks of a copy where it is.
    Connection::open(world.path(DataFile::Main))
        .unwrap()
        .execute_batch(&format!(
            "CREATE TABLE snapshot_origin(id TEXT NOT NULL, taken_at_ms INTEGER NOT NULL);
             INSERT INTO snapshot_origin VALUES('20261223T160000Z', 1766505600000);
             PRAGMA application_id={SNAPSHOT_ID};"
        ))
        .unwrap();
    world.serve(None).await;
    let db = Connection::open(world.path(DataFile::Ledger)).unwrap();
    assert!(!is_marked(&db).unwrap() && has_table(&db, "snapshot_origin").unwrap());
    drop(db);
    let origins = world.serve_new().await;
    assert_eq!(both(&origins), [Restored(Cause::Snapshot); 2]);
    for file in FILES {
        let restore = origins.files.lock()[&file].last_restore.clone().unwrap();
        assert_eq!(restore.snapshot_id.as_deref(), Some("20261223T160000Z"));
    }
    assert_eq!(both(&world.serve_new().await), [Continued; 2]);
}
