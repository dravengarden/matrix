//! Readers and the writer beside each other, and what the log file may keep.
use super::*;
use std::sync::mpsc;

const SECRET: &[u8] = b"a text that a person deleted";

fn notes(db: &Journal) {
    db.write_with(|tx| {
        Ok(tx.execute_batch(
            "CREATE TABLE notes(id INTEGER PRIMARY KEY, body BLOB); INSERT INTO notes VALUES(1,x'00')",
        )?)
    })
    .unwrap();
}

fn count(db: &Journal) -> i64 {
    db.read_with(|tx| Ok(tx.query_row("SELECT count(*) FROM notes", [], |r| r.get(0))?))
        .unwrap()
}

fn add(db: &Journal, body: &[u8]) {
    db.write_with(|tx| {
        tx.execute("INSERT INTO notes(body) VALUES(?)", [body])?;
        Ok(())
    })
    .unwrap();
}

fn holds(path: &Path) -> bool {
    let file = path.join("ledger.sqlite");
    [crate::upkeep::log_file(&file), file].iter().any(|file| {
        fs::read(file).is_ok_and(|bytes| bytes.windows(SECRET.len()).any(|w| w == SECRET))
    })
}

fn plain(file: &Path) {
    let bytes = fs::read(file).unwrap();
    assert_eq!(bytes[18..20], [1, 1], "{} names a log", file.display());
}

#[test]
fn a_writer_does_not_wait_for_a_read_and_the_read_stays_at_one_state() {
    let (_dir, _, db) = fixture();
    notes(&db);
    db.read_with(|tx| {
        let seen = || tx.query_row("SELECT count(*) FROM notes", [], |r| r.get::<_, i64>(0));
        assert_eq!(seen()?, 1);
        let (tell, told) = mpsc::channel();
        let other = db.clone();
        std::thread::spawn(move || {
            add(&other, b"new");
            // What was committed is in every read that begins later.
            let _ = tell.send(count(&other));
        });
        assert_eq!(told.recv().unwrap(), 2);
        assert_eq!(seen()?, 1);
        Ok(())
    })
    .unwrap();
}

#[test]
fn writers_go_in_the_order_they_came() {
    let (_dir, _, db) = fixture();
    notes(&db);
    let mut all = Vec::new();
    db.write_with(|_| {
        for n in 0..8 {
            let other = db.clone();
            all.push(std::thread::spawn(move || add(&other, &[n])));
            while db.0.line.waiting() <= u64::from(n) {
                std::thread::yield_now();
            }
        }
        Ok(())
    })
    .unwrap();
    for thread in all {
        thread.join().unwrap();
    }
    let order: Vec<Vec<u8>> = db
        .read_with(|tx| {
            Ok(tx
                .prepare("SELECT body FROM notes WHERE id>1 ORDER BY id")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        })
        .unwrap();
    assert_eq!(order, (0..8).map(|n| vec![n]).collect::<Vec<_>>());
}

#[test]
fn erased_text_is_in_neither_file_when_the_erasure_returns() {
    let (_dir, path, db) = fixture();
    notes(&db);
    add(&db, SECRET);
    assert!(holds(&path));
    db.erase_with(&[], |tx, _| {
        Ok(tx.execute("DELETE FROM notes WHERE id=2", [])?)
    })
    .unwrap();
    assert!(!holds(&path));
    // A single text that a person takes back goes right after the answer.
    add(&db, SECRET);
    db.secure_write_with(|tx| Ok(tx.execute("DELETE FROM notes WHERE id=2", [])?))
        .unwrap();
    while holds(&path) {
        std::thread::yield_now();
    }
}

#[test]
fn an_older_read_keeps_erased_text_only_until_it_ends() {
    let (_dir, path, db) = fixture();
    notes(&db);
    add(&db, SECRET);
    db.read_with(|tx| {
        let _: i64 = tx.query_row("SELECT count(*) FROM notes", [], |r| r.get(0))?;
        let other = db.clone();
        std::thread::spawn(move || {
            other
                .erase_with(&[], |tx, _| {
                    Ok(tx.execute("DELETE FROM notes WHERE id=2", [])?)
                })
                .unwrap();
        })
        .join()
        .unwrap();
        assert!(holds(&path));
        Ok(())
    })
    .unwrap();
    while holds(&path) {
        std::thread::yield_now();
    }
}

/// Tools, cold copies and releases up to 40 read one file in the old form.
#[test]
fn a_closed_ledger_and_every_copy_is_one_plain_file() {
    let (dir, path, db) = fixture();
    notes(&db);
    let copies = dir.path().join("copies");
    fs::create_dir(&copies).unwrap();
    plain(&db.backup(&copies).unwrap());
    let packed = db.backup_zstd_while(&copies, || true).unwrap();
    plain(&packed);
    let inner = tempdir().unwrap();
    fs::copy(packed, inner.path().join("ledger.sqlite")).unwrap();
    plain(crate::packed::unpack(inner.path()).unwrap().unwrap().path());
    let file = path.join("ledger.sqlite");
    assert_eq!(fs::read(&file).unwrap()[18..20], [2, 2]);
    drop(db);
    plain(&file);
    let names = fs::read_dir(&path).unwrap().count();
    assert_eq!(names, 1, "only the ledger itself");
}

/// The way back after a kill: an older release opens file and log with these
/// flags and turns the log off before it does anything else.
#[test]
fn an_older_release_takes_over_after_a_kill() {
    let (dir, path, db) = fixture();
    notes(&db);
    add(&db, b"accepted before the kill");
    let old = dir.path().join("old");
    fs::create_dir(&old).unwrap();
    for entry in fs::read_dir(&path).unwrap() {
        let from = entry.unwrap().path();
        // A cold copy leaves out the shared memory of the log.
        if !from.to_string_lossy().ends_with("-shm") {
            fs::copy(&from, old.join(from.file_name().unwrap())).unwrap();
        }
    }
    let file = old.join("ledger.sqlite");
    let sees = |db: &rusqlite::Connection| {
        let rows = db.query_row("SELECT count(*) FROM notes", [], |r| r.get::<_, i64>(0));
        let stamp = db.query_row("SELECT generation FROM home", [], |r| {
            r.get::<_, Vec<u8>>(0)
        });
        assert_eq!(rows.unwrap(), 2);
        assert_eq!(stamp.unwrap(), fs::read(witness(&path)).unwrap());
    };
    let older = rusqlite::Connection::open_with_flags(
        &file,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
            | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW
            | rusqlite::OpenFlags::SQLITE_OPEN_SHARED_CACHE,
    )
    .unwrap();
    older
        .execute_batch("PRAGMA synchronous=FULL; PRAGMA journal_mode=DELETE;")
        .unwrap();
    sees(&older);
    drop(older);
    plain(&file);
    assert_eq!(fs::read_dir(&old).unwrap().count(), 1);
}

#[test]
fn a_restored_file_is_not_joined_with_the_log_of_another_ledger() {
    let (dir, _, db) = fixture();
    let copies = dir.path().join("copies");
    fs::create_dir(&copies).unwrap();
    let copy = db.backup(&copies).unwrap();
    let fresh = tempdir().unwrap();
    let file = fresh.path().join("ledger.sqlite");
    fs::copy(copy, &file).unwrap();
    fs::write(crate::upkeep::log_file(&file), b"left here").unwrap();
    let stamp = dir.path().join("fresh-stamp");
    assert!(Journal::restore(fresh.path(), &stamp).is_err());
    fs::remove_file(crate::upkeep::log_file(&file)).unwrap();
    assert!(
        Journal::restore(fresh.path(), &stamp)
            .unwrap()
            .needs_review()
    );
}

#[test]
fn closing_leaves_one_file_although_something_still_holds_the_ledger() {
    let (_dir, path, db) = fixture();
    notes(&db);
    let held = db.clone();
    db.close().unwrap();
    let left: Vec<_> = fs::read_dir(&path)
        .unwrap()
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .filter(|f| f.starts_with("ledger.sqlite"))
        .collect();
    assert_eq!(left, ["ledger.sqlite"]);
    // 2 would be a file that needs its log.
    assert_eq!(fs::read(path.join("ledger.sqlite")).unwrap()[18], 1);
    assert!(held.write_with(|_| Ok(())).is_err());
    assert!(held.read_with(|_| Ok(())).is_err());
    drop((db, held));
    assert!(
        !Journal::open(&path, &witness(&path))
            .unwrap()
            .needs_review()
    );
}
