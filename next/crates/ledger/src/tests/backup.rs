use super::*;
use std::os::unix::fs::PermissionsExt;

#[test]
fn only_the_database_is_published_and_success_is_durable() {
    let (dir, path, mut db) = fixture();
    let output = dir.path().join("copies");
    assert_eq!(db.last_backup_ms().unwrap(), None);
    assert!(db.backup(&output).is_err());
    assert_eq!(db.last_backup_ms().unwrap(), None);
    fs::create_dir(&output).unwrap();
    prepared(&mut db);
    let stamp = fs::read(witness(&path)).unwrap();
    let file = db.backup(&output).unwrap();
    assert!(
        file.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("ledger-without-witness-")
    );
    let files: Vec<_> = fs::read_dir(&output)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(files.as_slice(), std::slice::from_ref(&file));
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    let bytes = fs::read(&file).unwrap();
    assert!(bytes.starts_with(b"SQLite format 3\0"));
    assert!(!bytes.windows(stamp.len()).any(|window| window == stamp));
    let completed = db.last_backup_ms().unwrap().unwrap();
    assert!(completed > 0);
    assert!(db.backup(&path).is_err());
    assert_eq!(db.last_backup_ms().unwrap(), Some(completed));
    drop(db);
    let db = Journal::open(&path, &witness(&path)).unwrap();
    assert_eq!(db.last_backup_ms().unwrap(), Some(completed));
    assert_ne!(db.backup(&output).unwrap(), file);
}

#[test]
fn restored_copy_sends_nothing_before_review_and_never_replays_old_work() {
    let (dir, path, mut db) = fixture();
    let output = dir.path().join("copies");
    fs::create_dir(&output).unwrap();
    prepared(&mut db);
    let first = claim(&db);
    let mut next = turn();
    next.actor = "other".into();
    next.proposal.messages.clear();
    next.proposal.effects[0].effect_id = "pending".into();
    db.accept("other", "i", &input()).unwrap();
    db.commit(next).unwrap();
    let copy = db.backup(&output).unwrap();
    db.settle("s", &first, &written()).unwrap();
    let sent = db
        .claim("s", "other", None, &reference("pending"))
        .unwrap()
        .0;
    db.settle("s", &sent, &written()).unwrap();
    drop(db);

    fs::rename(&path, dir.path().join("original")).unwrap();
    fs::create_dir(&path).unwrap();
    fs::copy(copy, path.join("ledger.sqlite")).unwrap();
    let mut calls = Vec::new();
    let mut send = |db: &Journal, actor: &str, key: &str| {
        if let Ok((attempt, _)) = db.claim("s", actor, None, &reference(key)) {
            calls.push(attempt.attempt_id);
        }
    };
    for _ in 0..2 {
        let db = Journal::open(&path, &witness(&path)).unwrap();
        assert!(
            db.blocked_message()
                .unwrap()
                .contains("Nothing will be sent")
        );
        assert!(db.unclaimed(0, 10).is_err());
        assert_eq!(db.attempt("e").unwrap().unwrap().2, Some(unknown()));
        assert_eq!(db.last_backup_ms().unwrap(), None);
        send(&db, "other", "pending");
    }
    let mut db = Journal::open(&path, &witness(&path)).unwrap();
    db.release("reviewer", sent.number).unwrap();
    assert_eq!(db.blocked_message(), None);
    send(&db, "other", "pending");
    let mut fresh = turn();
    fresh.actor = "fresh".into();
    fresh.proposal.messages.clear();
    fresh.proposal.effects[0].effect_id = "new".into();
    db.accept("fresh", "i", &input()).unwrap();
    db.commit(fresh).unwrap();
    send(&db, "fresh", "new");
    assert_eq!(calls, ["new"]);
}

#[test]
fn a_commit_between_pages_is_copied_whole() {
    let (dir, _, db) = fixture();
    let output = dir.path().join("copies");
    fs::create_dir(&output).unwrap();
    db.write_with(|tx| {
        tx.execute_batch(
            "CREATE TABLE large(data BLOB); INSERT INTO large VALUES(zeroblob(3145728));",
        )?;
        Ok(())
    })
    .unwrap();
    db.accept("a", "i", &input()).unwrap();
    let mut writer = db.clone();
    let mut committed = false;
    let file = db
        .backup_while(&output, || {
            if !committed {
                assert!(db.backup(&output).is_err());
                assert_eq!(writer.commit(turn()).unwrap(), Commit::Committed);
                committed = true;
            }
            true
        })
        .unwrap();
    assert!(committed);
    let copy = rusqlite::Connection::open(file).unwrap();
    let rows: (i64, i64, i64) = copy
        .query_row(
            "SELECT count(*), (SELECT blocked FROM home), (SELECT length(data) FROM large)
         FROM log l JOIN effects e ON l.receipt=e.receipt
         JOIN deliveries d ON d.id=e.item AND d.consumed=l.receipt WHERE e.effect_id='e'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(rows, (1, 1, 3145728));
}

#[test]
fn commits_during_a_copy_never_start_it_again() {
    let (dir, _, db) = fixture();
    let output = dir.path().join("copies");
    fs::create_dir(&output).unwrap();
    db.write_with(|tx| {
        tx.execute_batch(
            "CREATE TABLE large(data BLOB); INSERT INTO large VALUES(randomblob(10485760));
             CREATE TABLE rows(n INTEGER PRIMARY KEY, data BLOB);",
        )?;
        Ok(())
    })
    .unwrap();
    let mut steps = 0;
    let file = db
        .backup_while(&output, || {
            steps += 1;
            assert!(steps < 100, "the copy started again");
            db.write_with(|tx| {
                tx.execute(
                    "INSERT INTO rows VALUES(?,randomblob(20000))",
                    [i64::from(steps)],
                )?;
                // Pages at the front of the file, copied long before.
                tx.execute("UPDATE rows SET data=randomblob(20000) WHERE n=1", [])?;
                Ok(())
            })
            .unwrap();
            // Also a change that went to the file and was taken back.
            let refused = db.write_with(|tx| -> anyhow::Result<()> {
                tx.execute_batch("PRAGMA cache_size=5; DELETE FROM rows; DELETE FROM large;")?;
                anyhow::bail!("refused")
            });
            assert!(refused.is_err());
            true
        })
        .unwrap();
    assert!(steps > 9, "{steps}");
    let all = |db: &rusqlite::Connection| -> Vec<(i64, Vec<u8>)> {
        let mut rows = db
            .prepare("SELECT n,data FROM rows UNION ALL SELECT 0,data FROM large ORDER BY n")
            .unwrap();
        rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    let copy = rusqlite::Connection::open(file).unwrap();
    let whole: String = copy
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(whole, "ok");
    let kept = all(&copy);
    assert_eq!(kept.len(), usize::try_from(steps).unwrap() + 1);
    db.read_with(|tx| {
        assert!(kept == all(tx));
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_restore_on_a_new_host_opens_for_review() {
    let (old, _, mut db) = fixture();
    prepared(&mut db);
    let output = old.path().join("copies");
    fs::create_dir(&output).unwrap();
    let backup = db.backup(&output).unwrap();
    drop(db);

    let new = tempdir().unwrap();
    let path = new.path().join("data");
    fs::create_dir(&path).unwrap();
    fs::copy(backup, path.join("ledger.sqlite")).unwrap();
    let stamp = witness(&path);
    let counter = stamp.with_extension("lock");
    assert!(Journal::open(&path, &stamp).is_err());
    assert!(!counter.exists());
    let db = Journal::restore(&path, &stamp).unwrap();
    assert!(db.needs_review());
    assert!(!stamp.exists());
    assert_eq!(counter.metadata().unwrap().len(), 0);
    assert_eq!(
        counter.metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(db.take("s").is_err());
    assert!(db.claim("s", "a", None, &reference("e")).is_err());
    drop(db);

    assert!(Journal::restore(&path, &stamp).is_err());
    let db = Journal::open(&path, &stamp).unwrap();
    assert!(db.needs_review());
    db.release("reviewer", 9).unwrap();
    drop(db);
    let db = Journal::open(&path, &stamp).unwrap();
    assert!(!db.needs_review());
    assert_eq!(db.older("s").unwrap(), Some(9));
    assert_eq!(db.take("s").unwrap().owner, 1);
    assert!(db.claim("s", "a", None, &reference("e")).is_err());
}

#[test]
fn restore_never_repairs_a_live_copy_or_replaces_external_files() {
    let (dir, path, db) = fixture();
    let output = dir.path().join("copies");
    fs::create_dir(&output).unwrap();
    let backup = db.backup(&output).unwrap();
    drop(db);
    let stamp = witness(&path);
    let counter = stamp.with_extension("lock");
    fs::remove_file(&stamp).unwrap();
    fs::remove_file(&counter).unwrap();
    assert!(Journal::restore(&path, &stamp).is_err());
    assert!(!counter.exists());
    fs::copy(backup, path.join("ledger.sqlite")).unwrap();
    fs::write(&stamp, [7; 32]).unwrap();
    assert!(Journal::restore(&path, &stamp).is_err());
    assert!(!counter.exists());
    assert_eq!(fs::read(&stamp).unwrap(), [7; 32]);
    fs::write(&counter, b"kept").unwrap();
    assert!(Journal::restore(&path, &stamp).is_err());
    fs::remove_file(&stamp).unwrap();
    assert!(Journal::restore(&path, &stamp).is_err());
    assert_eq!(fs::read(&counter).unwrap(), b"kept");
}

#[test]
fn a_copy_that_may_not_go_on_leaves_nothing() {
    let (dir, _, db) = fixture();
    let output = dir.path().join("copies");
    fs::create_dir(&output).unwrap();
    db.write_with(|tx| {
        tx.execute_batch(
            "CREATE TABLE large(data BLOB); INSERT INTO large VALUES(zeroblob(8388608));",
        )?;
        Ok(())
    })
    .unwrap();
    let mut steps = 0;
    let stopped = db.backup_while(&output, || {
        steps += 1;
        assert_eq!(fs::read_dir(&output).unwrap().count(), 1);
        steps < 3
    });
    assert_eq!(stopped.unwrap_err().to_string(), "backup stopped");
    assert_eq!((steps, fs::read_dir(&output).unwrap().count()), (3, 0));
    assert_eq!(db.last_backup_ms().unwrap(), None);
    db.backup(&output).unwrap();
}

#[test]
fn publication_order_survives_restart_and_gaps_without_using_clock_names() {
    let (dir, path, db) = fixture();
    let output = dir.path().join("copies");
    fs::create_dir(&output).unwrap();
    let first = db.backup(&output).unwrap();
    let name = |file: &Path| file.file_name().unwrap().to_str().unwrap().to_owned();
    assert!(name(&first).ends_with("P00000000000000000001.sqlite"));
    drop(db);
    let db = Journal::open(&path, &witness(&path)).unwrap();
    let suffix = name(&first);
    let (_, suffix) = suffix.split_once("-.tmp").unwrap();
    let renamed = output.join(format!("ledger-without-witness-1-.tmp{suffix}"));
    fs::rename(first, &renamed).unwrap();
    fs::write(
        output.join("ledger-without-witness-2-.tmpABCDEF.sqlite"),
        [],
    )
    .unwrap();
    let second = db.backup(&output).unwrap();
    assert!(name(&second).ends_with("P00000000000000000002.sqlite"));
    fs::remove_file(renamed).unwrap();
    let third = db.backup(&output).unwrap();
    assert!(name(&third).ends_with("P00000000000000000003.sqlite"));
}
