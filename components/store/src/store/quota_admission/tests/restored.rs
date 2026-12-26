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
    assert!(group.difference(&store, &ledger).await.is_err());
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

async fn settle(start: &Start, group: Group, keep: Keep, token: &str) -> Result<()> {
    group
        .settle_as(
            &start.store,
            &start.ledger,
            &start.dir.path().join("floor"),
            keep,
            token,
            WRITES,
        )
        .await
}

async fn difference(start: &Start, group: Group) -> Result<Difference> {
    group
        .difference(&start.store, &start.ledger)
        .await?
        .context("expected disagreement")
}

async fn check(start: &Start, group: Group, keep: Keep, expected: &str) -> Result<()> {
    let store = &start.store;
    assert!(!store.reset_timers_may_run());
    assert!(group.difference(store, &start.ledger).await?.is_none());
    let chosen = match group.locate(store, &start.ledger).await? {
        Location::Main => {
            assert_eq!(keep, Keep::Main);
            start.rows(group).await?
        }
        Location::Home(rows) => {
            assert_eq!(keep, Keep::Home);
            rows
        }
    };
    let receipt = match group {
        Group::Resets => {
            for table in group.schedules() {
                assert!(chosen[*table].is_empty());
            }
            assert_eq!(chosen["provider_action_logs"][0]["message"], expected);
            assert_eq!(chosen["provider_action_logs"][0]["status"], "unknown");
            assert!(!store.claim_provider_reset("example", "lane").await?);
            assert!(
                !store
                    .claim_account_reset_schedule("owner", "acct", "named")
                    .await?
            );
            "quota_actions_choice"
        }
        Group::Admission => {
            assert_eq!(chosen["p10_admission_freezes"][0]["reason"], expected);
            assert_eq!(chosen["p10_reservation_ledger"][0]["state"], "unknown");
            "admission_policy_choice"
        }
    };
    let record: serde_json::Value =
        serde_json::from_str(&store.mark(receipt).await?.context("missing choice")?)?;
    assert_eq!(record["keep"], serde_json::to_value(keep)?);
    assert!(
        record["accept"]
            .as_str()
            .is_some_and(|token| token.len() == 64)
    );
    if keep == Keep::Home {
        group.export(store, &start.ledger).await?;
        assert_eq!(start.rows(group).await?, chosen);
        if matches!(group, Group::Resets) {
            assert!(!store.claim_provider_reset("example", "lane").await?);
            assert!(
                !store
                    .claim_account_reset_schedule("owner", "acct", "named")
                    .await?
            );
        }
    }
    start.import(group).await?;
    group.export(store, &start.ledger).await?;
    assert_eq!(start.rows(group).await?, chosen);
    assert!(!store.reset_timers_may_run());
    Ok(())
}

#[tokio::test]
async fn restored_main_can_follow_home() -> Result<()> {
    for group in [Group::Resets, Group::Admission] {
        for keep in [Keep::Home, Keep::Main] {
            let start = restored(group, DataFile::Main).await?;
            let report = difference(&start, group).await?;
            assert_ne!(report.home.as_ref(), Some(&report.main));
            assert!(
                group
                    .settle(
                        &start.store,
                        &start.ledger,
                        &start.dir.path().join("floor"),
                        keep,
                        &report.accept
                    )
                    .await
                    .is_err()
            );
            settle(&start, group, keep, &report.accept).await?;
            let expected = match (group, keep) {
                (_, Keep::Home) => "newer",
                (Group::Resets, _) => "uncertain",
                (Group::Admission, _) => "hold",
            };
            check(&start, group, keep, expected).await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn lost_domain_can_keep_main() -> Result<()> {
    for group in [Group::Resets, Group::Admission] {
        let start = restored(group, DataFile::Ledger).await?;
        let report = difference(&start, group).await?;
        assert!(report.home.is_none());
        assert!(
            settle(&start, group, Keep::Home, &report.accept)
                .await
                .is_err()
        );
        assert!(settle(&start, group, Keep::Main, "stale").await.is_err());
        settle(&start, group, Keep::Main, &report.accept).await?;
        check(&start, group, Keep::Main, "newer").await?;
    }
    Ok(())
}

#[tokio::test]
async fn either_copy_changing_invalidates_the_choice() -> Result<()> {
    let group = Group::Resets;
    let start = restored(group, DataFile::Main).await?;
    let first = difference(&start, group).await?;
    start
        .db
        .execute("UPDATE scheduled_provider_actions SET fire_at_ms=124", [])?;
    assert!(
        settle(&start, group, Keep::Home, &first.accept)
            .await
            .is_err()
    );
    let second = difference(&start, group).await?;
    assert_ne!(first.accept, second.accept);
    start
        .ledger
        .core::<Resets, _>(WriteClass::Control, |tx| {
            let mut rows = Resets::read(tx)?;
            rows.get_mut("provider_action_logs").unwrap()[0]["message"] = "changed".into();
            let text = serde_json::to_string(&rows)?;
            let digest = format!("{:x}", Sha256::digest(&text));
            tx.execute(
                "UPDATE core_quota_actions_moved SET entries=?, digest=?",
                [text, digest],
            )?;
            Ok(())
        })
        .await?;
    assert!(
        settle(&start, group, Keep::Main, &second.accept)
            .await
            .is_err()
    );
    let third = difference(&start, group).await?;
    assert_ne!(second.accept, third.accept);
    settle(&start, group, Keep::Home, &third.accept).await?;
    check(&start, group, Keep::Home, "changed").await
}

#[tokio::test]
#[ignore = "killed by the choice recovery test"]
async fn child() -> Result<()> {
    let Some(dir) = std::env::var_os(CHILD_DIR) else {
        return Ok(());
    };
    let dir = Path::new(&dir);
    let (store, ledger) = open(dir).await?;
    let group = if std::env::var_os("MATRIX_TEST_QUOTA_RESETS").is_some() {
        Group::Resets
    } else {
        Group::Admission
    };
    let keep = if std::env::var_os("MATRIX_TEST_KEEP_HOME").is_some() {
        Keep::Home
    } else {
        Keep::Main
    };
    let token = std::env::var("MATRIX_TEST_CHOICE")?;
    group
        .settle_as(&store, &ledger, &dir.join("floor"), keep, &token, WRITES)
        .await
}

async fn kill(group: Group, keep: Keep, point: &str) -> Result<()> {
    use crate::store::preferences::faults::KILL_AT;
    use std::os::unix::process::ExitStatusExt as _;
    let older = if keep == Keep::Home {
        DataFile::Main
    } else {
        DataFile::Ledger
    };
    let (dir, token) = {
        let start = restored(group, older).await?;
        let report = difference(&start, group).await?;
        (start.dir, report.accept)
    };
    let (_, module) = module_path!().split_once("::").unwrap();
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    if matches!(group, Group::Resets) {
        cmd.env("MATRIX_TEST_QUOTA_RESETS", "1");
    }
    if keep == Keep::Home {
        cmd.env("MATRIX_TEST_KEEP_HOME", "1");
    }
    let status = cmd
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(CHILD_DIR, dir.path())
        .env(KILL_AT, point)
        .env("MATRIX_TEST_CHOICE", &token)
        .status()?;
    assert_eq!(status.signal(), Some(9), "{group:?} {keep:?} {point}");
    let (store, ledger) = open(dir.path()).await?;
    let start = Start {
        store,
        ledger,
        db: Connection::open(dir.path().join("main"))?,
        dir,
    };
    if point != "after choice main commit" {
        assert!(group.locate(&start.store, &start.ledger).await.is_err());
        let report = difference(&start, group).await?;
        assert_eq!(report.accept, token);
        if point != "before choice recorded" {
            assert_eq!(report.pending, Some(keep));
            let other = if keep == Keep::Main {
                Keep::Home
            } else {
                Keep::Main
            };
            assert!(settle(&start, group, other, &token).await.is_err());
            if matches!(group, Group::Resets) {
                assert!(
                    start
                        .store
                        .claim_provider_reset("example", "lane")
                        .await
                        .is_err()
                );
            }
        }
        settle(&start, group, keep, &token).await?;
    }
    check(&start, group, keep, "newer").await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recorded_choice_resumes_after_a_kill() -> Result<()> {
    for group in [Group::Resets, Group::Admission] {
        for keep in [Keep::Main, Keep::Home] {
            for point in [
                "before choice recorded",
                "after choice recorded",
                "inside choice ledger commit",
                "after choice ledger commit",
                "inside choice main commit",
                "after choice main commit",
            ] {
                kill(group, keep, point)
                    .await
                    .with_context(|| format!("{group:?} {keep:?} {point}"))?;
            }
        }
    }
    Ok(())
}
