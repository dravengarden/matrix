use super::*;

async fn open(dir: &Path) -> Result<(Store, Ledger)> {
    let home = dir.join("home");
    let url = format!("sqlite://{}", dir.join("main").display());
    let store = Store::connect_without_template(&url, dir.join("artifacts")).await?;
    store.observe_origin(home.clone()).await?;
    let writer = HomeWriter::open_observed(
        &home,
        10,
        1024,
        Startup::Live,
        RecoveryEvidence {
            deleted: &[],
            revoked: &[],
        },
        Some(store.origins()),
    )?;
    Ok((store, Ledger::start(writer)))
}

// Assemble the two starts from SQLite copies on opposite sides of the move.
// Mark only the older file as a snapshot and let the real observers read it.
async fn restored(group: Group, older: DataFile) -> Result<Start> {
    let source = Start::new().await?;
    let dir = tempfile::tempdir()?;
    let home = dir.path().join("home");
    std::fs::create_dir(&home)?;
    std::fs::write(home.join("home-epoch.json"), "{}")?;
    std::fs::copy(source.dir.path().join("floor"), dir.path().join("floor"))?;
    let backup = |file| -> Result<()> {
        let name = if file == DataFile::Main {
            "main"
        } else {
            "home/home.sqlite3"
        };
        let to = dir.path().join(name);
        Connection::open(source.dir.path().join(name))?
            .execute("VACUUM INTO ?", [to.to_str().unwrap()])?;
        if file == older {
            Connection::open(to)?.execute_batch(
                "CREATE TABLE snapshot_origin(id TEXT,taken_at_ms INTEGER);
              INSERT INTO snapshot_origin VALUES('old',1);",
            )?;
        }
        Ok(())
    };
    backup(older)?;
    source.db.execute_batch(
        "UPDATE provider_action_logs SET message='newer';
        UPDATE p10_admission_freezes SET reason='newer'",
    )?;
    source.import(group).await?;
    backup(if older == DataFile::Main {
        DataFile::Ledger
    } else {
        DataFile::Main
    })?;
    let (store, ledger) = open(dir.path()).await?;
    let epochs = observed(&store)?;
    assert_eq!(epochs.0.is_some(), older == DataFile::Main);
    assert_eq!(epochs.1.is_some(), older == DataFile::Ledger);
    assert!(group.locate(&store, &ledger).await.is_err());
    group
        .acknowledge_restore(&store, epochs.0, epochs.1)
        .await?;
    assert!(group.locate(&store, &ledger).await.is_err());
    let db = Connection::open(dir.path().join("main"))?;
    Ok(Start {
        dir,
        db,
        store,
        ledger,
    })
}

#[tokio::test]
async fn conflicting_copies_remain_fenced_until_shared_settlement() -> Result<()> {
    for group in [Group::Resets, Group::Admission] {
        for older in [DataFile::Main, DataFile::Ledger] {
            let start = restored(group, older).await?;
            assert_fenced(&start.db, group);
            assert!(start.import(group).await.is_err());
            assert!(group.export(&start.store, &start.ledger).await.is_err());
            assert!(!start.store.reset_timers_may_run());
            if matches!(group, Group::Resets) {
                assert!(
                    start
                        .store
                        .claim_provider_reset("example", "lane")
                        .await
                        .is_err()
                );
                assert!(
                    start
                        .store
                        .claim_account_reset_schedule("owner", "acct", "named")
                        .await
                        .is_err()
                );
            }
        }
    }
    Ok(())
}
