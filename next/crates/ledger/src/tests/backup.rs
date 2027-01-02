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
fn a_copy_has_every_commit_from_before_it_and_none_from_during_it() {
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
    assert_eq!(rows, (0, 1, 3145728));
    let before: bool = copy
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM deliveries WHERE recipient='a' AND consumed IS NULL)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(before, "the input waits in the copy");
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
    let all = |db: &rusqlite::Connection| -> Vec<(i64, Vec<u8>)> {
        let mut rows = db
            .prepare("SELECT n,data FROM rows UNION ALL SELECT 0,data FROM large ORDER BY n")
            .unwrap();
        rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    let before = db.read_with(|tx| Ok(all(tx))).unwrap();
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
    let copy = rusqlite::Connection::open(file).unwrap();
    let whole: String = copy
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(whole, "ok");
    assert!(before == all(&copy));
    let now = db.read_with(|tx| Ok(all(tx).len())).unwrap();
    assert_eq!(now, usize::try_from(steps).unwrap() + 1);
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

#[test]
fn packed_ledger_round_trip_and_sizes() -> anyhow::Result<()> {
    let (dir, _, mut db) = fixture();
    prepared(&mut db);
    let output = tempdir()?;
    let measure = |db: &Journal, label: &str| -> anyhow::Result<()> {
        let raw = db.backup(output.path())?;
        let (packed, _) = crate::packed::pack(&raw, dir.path(), &mut || true)?;
        let dest = tempdir()?;
        fs::copy(packed.path(), dest.path().join("ledger.sqlite"))?;
        let decoded = crate::packed::unpack(dest.path())?.unwrap();
        assert_eq!(fs::read(&raw)?, fs::read(decoded.path())?);
        eprintln!(
            "{label} raw={} packed={}",
            fs::metadata(&raw)?.len(),
            fs::metadata(packed.path())?.len()
        );
        if let Some(export) = std::env::var_os("BACKUP_TEST_EXPORT") {
            fs::copy(&raw, Path::new(&export).join(format!("{label}.raw")))?;
            fs::copy(
                packed.path(),
                Path::new(&export).join(format!("{label}.packed")),
            )?;
        }
        Ok(())
    };
    measure(&db, "fixture")?;
    for n in 0..256 {
        let mut t = turn();
        t.actor = format!("conversation-{n}");
        t.proposal.log = (0..100).map(|i| {
            (0..4).map(|j| format!("Turn {i} of {n}. Please check the changes in module {j}. The tests finished with {} results and no errors.\n", n*i+j)).collect()
        }).collect();
        t.proposal.messages.clear();
        t.proposal.timers.clear();
        t.proposal.effects.clear();
        assert!(db.accept(&t.actor, "i", &input())?);
        assert_eq!(db.commit(t)?, Commit::Committed);
    }
    measure(&db, "conversations")?;
    Ok(())
}

#[test]
fn incompressible_blocks_fit_and_interrupted_packing_publishes_nothing() -> anyhow::Result<()> {
    let (dir, _, mut db) = fixture();
    prepared(&mut db);
    let output = tempdir()?;
    assert!(db.backup_zstd_while(output.path(), || false).is_err());
    assert!(db.last_backup_ms()?.is_none());
    assert_eq!(fs::read_dir(output.path())?.count(), 0);
    // The small fixture fits in one online step and one compressed frame.
    // Refuse the first expansion write. Only the container and its private
    // expansion can still be present, never a second raw allocation.
    let mut samples = 0;
    let stopped = db.backup_checked(
        output.path(),
        || {
            samples += 1;
            if samples == 2 {
                assert_eq!(fs::read_dir(output.path()).unwrap().count(), 2);
                return false;
            }
            true
        },
        |_| Ok(crate::BackupReader::Current),
    );
    assert_eq!(stopped.unwrap_err().to_string(), "backup stopped");
    assert_eq!(samples, 2);
    assert!(db.last_backup_ms()?.is_none());
    assert_eq!(fs::read_dir(output.path())?.count(), 0);
    let raw = dir.path().join("noise");
    rusqlite::Connection::open(&raw)?
        .execute_batch("CREATE TABLE noise AS SELECT randomblob(8388608) AS data")?;
    let (packed, _) = crate::packed::pack(&raw, output.path(), &mut || true)?;
    let size = fs::metadata(&raw)?.len();
    let actual = fs::metadata(packed.path())?.len();
    eprintln!("incompressible raw={size} packed={actual}");
    assert!(actual <= crate::packed_bound(size).unwrap());
    assert!(crate::packed_bound(u64::MAX).is_none());
    Ok(())
}

#[test]
fn daily_pages_include_indexes_and_no_values() -> anyhow::Result<()> {
    use crate::growth::record;
    use rusqlite::Connection;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("sample");
    let db = Connection::open(&path)?;
    db.execute_batch(
        "CREATE TABLE turns(value TEXT UNIQUE); INSERT INTO turns VALUES('private content')",
    )?;
    record(dir.path(), &path, 1)?;
    db.execute_batch("INSERT INTO turns VALUES(hex(zeroblob(16000)))")?;
    record(dir.path(), &path, 1)?;
    record(dir.path(), &path, 2)?;
    db.execute_batch("DROP TABLE turns")?;
    record(dir.path(), &path, 5)?;
    let text = fs::read_to_string(dir.path().join("growth.json"))?;
    assert!(!text.contains("private content") && !text.contains("autoindex"));
    let samples: Vec<serde_json::Value> = serde_json::from_str(&text)?;
    assert_eq!(samples.len(), 3);
    assert!(
        samples[1]["table_bytes"]["turns"].as_i64().unwrap()
            > samples[0]["table_bytes"]["turns"].as_i64().unwrap() + 60000
    );
    assert!(samples[2]["table_bytes"].get("turns").is_none());
    Ok(())
}

#[test]
fn changed_ledger_digest_refuses_restore_before_witness_or_replacement() -> anyhow::Result<()> {
    let (_dir, _, mut db) = fixture();
    prepared(&mut db);
    let output = tempdir()?;
    let copy = db.backup_zstd_while(output.path(), || true)?;
    assert!(output.path().join("growth.json").exists());
    let recovery = tempdir()?;
    let path = recovery.path().join("ledger.sqlite");
    fs::copy(copy, &path)?;
    let stamp = output.path().join("witness");
    let stale = output.path().join("witness.lock");
    fs::write(&stale, [])?;
    let original = fs::read(&path)?;
    assert!(Journal::restore(recovery.path(), &stamp).is_err());
    assert_eq!(fs::read(&path)?, original);
    fs::remove_file(stale)?;
    rusqlite::Connection::open(&path)?.execute(
        r#"UPDATE "Matrix zstd v1 (use a newer Matrix release to restore this backup)" SET data=zeroblob(32) WHERE part=0"#, [],
    )?;
    let before = fs::read(&path)?;
    assert!(Journal::restore(recovery.path(), &stamp).is_err());
    assert!(!stamp.exists());
    assert_eq!(fs::read(&path)?, before);
    Ok(())
}

#[test]
fn index_damage_cannot_displace_either_restorable_publication() -> anyhow::Result<()> {
    let (dir, path, db) = fixture();
    let out = tempdir()?;
    db.accept("reviewrecipient", "message", &input())?;
    let plain = db.backup(out.path())?;
    let packed = db.backup_zstd_while(out.path(), || true)?;
    let last = db.last_backup_ms()?;
    drop(db);
    let file = path.join("ledger.sqlite");
    damage_recipient_index(&file)?;
    let db = Journal::open(&path, &witness(&path))?;
    for _ in 0..2 {
        assert!(db.backup_zstd_while(out.path(), || true).is_err());
        assert!(db.backup(out.path()).is_err());
        assert_eq!(db.last_backup_ms()?, last);
    }
    assert_eq!(
        fs::read_dir(out.path())?
            .filter(|p| p.as_ref().unwrap().path().extension().unwrap() == "sqlite")
            .count(),
        2
    );
    for copy in [plain, packed] {
        let fresh = tempdir()?;
        fs::copy(copy, fresh.path().join("ledger.sqlite"))?;
        let restored = Journal::restore(fresh.path(), &dir.path().join("verify"))?;
        assert!(restored.needs_review());
        drop(restored);
        fs::remove_file(dir.path().join("verify.lock"))?;
    }
    Ok(())
}

fn damage_recipient_index(file: &Path) -> anyhow::Result<()> {
    let con = rusqlite::Connection::open(file)?;
    let start: usize = con.query_row("SELECT (rootpage-1)*(SELECT page_size FROM pragma_page_size) FROM sqlite_schema WHERE name='deliveries_recipient'", [], |r|r.get(0))?;
    drop(con);
    let mut bytes = fs::read(file)?;
    let marker = b"reviewrecipient";
    let idx = start
        + bytes[start..]
            .windows(marker.len())
            .position(|x| x == marker)
            .unwrap();
    bytes[idx] ^= 1;
    fs::write(file, bytes)?;
    let check = rusqlite::Connection::open(file)?;
    let quick: String = check.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    assert_eq!(quick, "ok");
    drop(check);
    Ok(())
}

#[test]
fn damage_at_compression_cannot_replace_checked_copies() -> anyhow::Result<()> {
    let (_dir, _, db) = fixture();
    let out = tempdir()?;
    db.accept("reviewrecipient", "message", &input())?;
    let good = [
        db.backup_checked(out.path(), || true, |_| Ok(crate::BackupReader::Current))?,
        db.backup_checked(out.path(), || true, |_| Ok(crate::BackupReader::Current))?,
    ];
    let last = db.last_backup_ms()?;
    for _ in 0..2 {
        let mut flipped = false;
        let attempt = db.backup_checked(
            out.path(),
            || {
                if !flipped {
                    let raw = fs::read_dir(out.path())
                        .unwrap()
                        .flatten()
                        .find(|entry| {
                            entry.file_name().to_string_lossy().starts_with(".tmp")
                                && fs::read(entry.path())
                                    .unwrap()
                                    .windows(15)
                                    .any(|w| w == b"reviewrecipient")
                        })
                        .unwrap();
                    damage_recipient_index(&raw.path()).unwrap();
                    flipped = true;
                }
                true
            },
            |_| Ok(crate::BackupReader::Current),
        );
        assert!(flipped);
        assert_eq!(attempt.unwrap_err().to_string(), "damaged copy");
        assert_eq!(db.last_backup_ms()?, last);
    }
    assert_eq!(fs::read_dir(out.path())?.count(), 3); // pair plus growth.json
    for copy in good {
        let fresh = tempdir()?;
        fs::copy(copy, fresh.path().join("ledger.sqlite"))?;
        let witness = tempdir()?;
        assert!(Journal::restore(fresh.path(), &witness.path().join("stamp"))?.needs_review());
    }
    Ok(())
}

#[test]
fn packed_writer_and_expansion_yield_between_blocks() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let raw = dir.path().join("raw");
    fs::write(&raw, vec![42; 6 << 20])?;
    crate::packed::SYNCED.set(0);
    let (packed, hash) = crate::packed::pack(&raw, dir.path(), &mut || true)?;
    assert_eq!(crate::packed::SYNCED.get(), 6);
    let expanded = crate::packed::read_back(packed.path(), dir.path(), hash, &mut || true)?;
    assert_eq!(crate::packed::SYNCED.get(), 12);
    assert_eq!(crate::packed::digest(expanded.path())?, hash);
    Ok(())
}
