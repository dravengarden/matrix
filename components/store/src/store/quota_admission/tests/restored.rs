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
    restored_with(group, older, "", "").await
}

async fn restored_with(group: Group, older: DataFile, before: &str, after: &str) -> Result<Start> {
    let source = Start::new().await?;
    source.db.execute_batch(before)?;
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
    source.db.execute_batch(after)?;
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
    assert!(group.difference(&store).await.is_err());
    group
        .acknowledge_restore(&store, epochs.0, epochs.1)
        .await?;
    assert!(group.locate(&store, &ledger).await.is_err());
    let db = Connection::open(dir.path().join("main"))?;
    Ok(Start {
        dir,
        store,
        db,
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

async fn settle(start: &Start, group: Group, keep: Keep, token: &str) -> Result<()> {
    group
        .settle_as(
            &start.store,
            &start.dir.path().join("floor"),
            keep,
            token,
            WRITES,
        )
        .await
}

async fn difference(start: &Start, group: Group) -> Result<Value> {
    group
        .difference(&start.store)
        .await?
        .context("expected disagreement")
}

async fn check(start: &Start, group: Group, keep: Keep, expected: &str) -> Result<()> {
    let store = &start.store;
    assert!(!store.reset_timers_may_run());
    assert!(group.difference(store).await?.is_none());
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
    let record = match group {
        Group::Resets => {
            for table in group.schedules() {
                assert!(chosen[*table].is_empty());
            }
            assert_eq!(chosen["provider_action_logs"][0]["message"], expected);
            assert_eq!(chosen["provider_action_logs"][0]["status"], "unknown");
            let provider = store.claim_provider_reset("example", "lane").await;
            let account = store
                .claim_account_reset_schedule("owner", "acct", "named")
                .await;
            if keep == Keep::Main {
                assert!(!provider? && !account?);
            } else {
                assert!(provider.is_err() && account.is_err());
            }
            store.last_choice::<Resets>().await?
        }
        Group::Admission => {
            assert_eq!(chosen["p10_admission_freezes"][0]["reason"], expected);
            assert_eq!(chosen["p10_reservation_ledger"][0]["state"], "unknown");
            store.last_choice::<Admission>().await?
        }
    };
    let record = record.context("missing choice")?;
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
            assert!(report["home"]["rows"].is_object());
            assert!(!report.to_string().contains("authority"));
            assert!(
                group
                    .settle(
                        &start.store,
                        &start.dir.path().join("floor"),
                        keep,
                        report["accept"].as_str().unwrap()
                    )
                    .await
                    .is_err()
            );
            settle(&start, group, keep, report["accept"].as_str().unwrap()).await?;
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
        assert!(report["home"].is_null());
        assert!(
            settle(
                &start,
                group,
                Keep::Home,
                report["accept"].as_str().unwrap()
            )
            .await
            .is_err()
        );
        assert!(settle(&start, group, Keep::Main, "stale").await.is_err());
        settle(
            &start,
            group,
            Keep::Main,
            report["accept"].as_str().unwrap(),
        )
        .await?;
        check(&start, group, Keep::Main, "newer").await?;
    }
    Ok(())
}

#[tokio::test]
async fn either_copy_changing_invalidates_the_choice() -> Result<()> {
    let group = Group::Resets;
    let start = restored(group, DataFile::Main).await?;
    let first = difference(&start, group).await?;
    // Simulate an out-of-band change to the reviewed main file.
    start.db.execute_batch(
        "DROP TRIGGER scheduled_provider_actions_moved_update;
        UPDATE scheduled_provider_actions SET fire_at_ms=124",
    )?;
    start
        .store
        .fence_moved::<Resets>(Resets::GUARDED, &["UPDATE"])
        .await?;
    assert!(
        settle(&start, group, Keep::Home, first["accept"].as_str().unwrap())
            .await
            .is_err()
    );
    let second = difference(&start, group).await?;
    assert_ne!(first["accept"], second["accept"]);
    start
        .ledger
        .core::<Resets, _>(WriteClass::Control, |tx| {
            let mut rows = Resets::read(tx)?;
            rows.get_mut("provider_action_logs").unwrap()[0]["message"] = "changed".into();
            replace(tx, &rows)
        })
        .await?;
    assert!(
        settle(
            &start,
            group,
            Keep::Main,
            second["accept"].as_str().unwrap()
        )
        .await
        .is_err()
    );
    let third = difference(&start, group).await?;
    assert_ne!(second["accept"], third["accept"]);
    settle(&start, group, Keep::Home, third["accept"].as_str().unwrap()).await?;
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
    assert!(group.locate(&store, &ledger).await.is_err());
    group
        .settle_as(&store, &dir.join("floor"), keep, &token, WRITES)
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
        (start.dir, report["accept"].as_str().unwrap().to_owned())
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
    if point == "after the found mark" {
        assert!(matches!(
            group.locate(&start.store, &start.ledger).await?,
            Location::Home(_)
        ));
    } else {
        assert!(group.locate(&start.store, &start.ledger).await.is_err());
        let report = difference(&start, group).await?;
        assert_eq!(report["last_choice"]["keep"], serde_json::to_value(keep)?);
        assert_eq!(report["last_choice"]["accept"], token);
        assert!(!start.store.reset_timers_may_run());
        if matches!(group, Group::Resets) {
            assert!(!matches!(
                start.store.claim_provider_reset("example", "lane").await,
                Ok(true)
            ));
            assert!(!matches!(
                start
                    .store
                    .claim_account_reset_schedule("owner", "acct", "named")
                    .await,
                Ok(true)
            ));
        }
        settle(&start, group, keep, report["accept"].as_str().unwrap()).await?;
    }
    check(&start, group, keep, "newer").await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recorded_choice_resumes_after_a_kill() -> Result<()> {
    for group in [Group::Resets, Group::Admission] {
        for keep in [Keep::Main, Keep::Home] {
            let points: &[&str] = match keep {
                Keep::Main => &[
                    "after the choice is noted",
                    "before the settled rows",
                    "after the settled rows",
                ],
                Keep::Home => &[
                    "after the choice is noted",
                    "after the ledger commit",
                    "between the found mark and its guards",
                    "after the found mark",
                ],
            };
            for &point in points {
                kill(group, keep, point)
                    .await
                    .with_context(|| format!("{group:?} {keep:?} {point}"))?;
            }
        }
    }
    Ok(())
}

fn replace<D: Back<Rows = Rows>>(tx: &CoreTx<'_, D>, rows: &Rows) -> Result<()> {
    let text = serde_json::to_string(rows)?;
    let digest = format!("{:x}", Sha256::digest(&text));
    tx.execute(
        &format!("UPDATE {} SET entries=?, digest=?", D::TABLES[0]),
        [text, digest],
    )?;
    Ok(())
}

#[tokio::test]
async fn both_groups_support_the_shared_choice() {
    use ledger_place::choice_tests::{Restored, a_choice_always_works};

    a_choice_always_works::<Resets>(&Restored {
        main: |store| Box::pin(async move {
            store.execute_for_test("INSERT INTO scheduled_provider_actions VALUES('example','rate_limit_reset',123,'lane',3,NULL)").await?;
            store.execute_for_test("INSERT INTO provider_action_logs(provider,action,trigger,status,phase,message,created_at_ms)
                VALUES('other','rate_limit_reset','scheduled','unknown','timer','uncertain',100)").await
        }),
        later: |tx| {
            let mut rows = Resets::read(tx)?;
            rows.get_mut("provider_action_logs").unwrap()[0]["status"] = "completed".into();
            replace(tx, &rows)
        },
        also_reads: &[],
        with: || (),
    }).await;
    a_choice_always_works::<Admission>(&Restored {
        main: |store| Box::pin(async move {
            store.execute_for_test("INSERT INTO p10_reservation_ledger VALUES('owner','operation','effect','pool','window','tokens',hex(zeroblob(32)),
                1,1,1,999,42,NULL,'unknown',1,NULL,'admit','[1]',1,2)").await
        }),
        later: |tx| {
            let mut rows = Admission::read(tx)?;
            let reservation = &mut rows.get_mut("p10_reservation_ledger").unwrap()[0];
            reservation["state"] = "final".into();
            reservation["charged_amount"] = 42.into();
            reservation["receipt_ref"] = "receipt".into();
            replace(tx, &rows)
        },
        also_reads: &[],
        with: || (),
    }).await;
}

#[tokio::test]
async fn either_choice_counts_the_other_sides_holds() -> Result<()> {
    let group = Group::Admission;
    for keep in [Keep::Main, Keep::Home] {
        let start = restored_with(group, DataFile::Main,
            "INSERT INTO specialized_tool_holds VALUES('owner','old','grant','embed',8,NULL,'uncertain',NULL,1,2);
             UPDATE specialized_tool_grants SET spent_usd_micros=0,held_usd_micros=10;
             UPDATE passive_spend_ledger SET cost_provenance='reported',cost_usd_micros=31;
             UPDATE p10_account_grants SET revoked_at_ms=2;",
            "DELETE FROM specialized_tool_holds WHERE operation_id='old';
             UPDATE specialized_tool_holds SET state='settled',settled_usd_micros=1,receipt_id='r';
             INSERT INTO specialized_tool_holds VALUES('owner','new','grant','embed',9,7,'settled','new',1,2);
             UPDATE specialized_tool_grants SET spent_usd_micros=8,held_usd_micros=0,revoked=1,revoked_at_ms=3;
             UPDATE passive_spend_ledger SET cost_usd_micros=12;
             INSERT INTO passive_spend_ledger(owner_user_id,receipt_id,contribution_key,account_id,cost_provenance,cost_usd_micros,billing_mode,charge_kind,recorded_at_ms)
                VALUES('owner','second','part','acct','reported',5,'subscription','turn',1);
             UPDATE p10_reservation_ledger SET state='final',charged_amount=20,receipt_ref='done';
             INSERT INTO p10_reservation_ledger VALUES('owner','second','effect','pool','window','tokens',hex(zeroblob(32)),
                1,1,1,999,11,NULL,'unknown',1,NULL,'admit','[1]',1,2);
             UPDATE p10_account_grants SET revoked_at_ms=NULL;
             UPDATE p10_admission_freezes SET state='open',unfrozen_at_ms=2,evidence_digest=hex(zeroblob(32)),evidence_observed_at_ms=2;"
        ).await?;
        let report = difference(&start, group).await?;
        settle(&start, group, keep, report["accept"].as_str().unwrap()).await?;
        let rows = match group.locate(&start.store, &start.ledger).await? {
            Location::Main => start.rows(group).await?,
            Location::Home(rows) => {
                group.export(&start.store, &start.ledger).await?;
                assert_eq!(rows, start.rows(group).await?);
                rows
            }
        };
        assert_eq!(rows["specialized_tool_holds"].len(), 3, "{keep:?}");
        let grant = &rows["specialized_tool_grants"][0];
        assert_eq!(grant["held_usd_micros"], 10);
        assert_eq!(grant["spent_usd_micros"], 7);
        assert_eq!(grant["revoked"], 1);
        assert_eq!(rows["p10_account_grants"][0]["revoked_at_ms"], 2);
        assert_eq!(rows["p10_admission_freezes"][0]["state"], "frozen");
        assert_eq!(rows["p10_reservation_ledger"].len(), 2);
        assert_eq!(rows["p10_reservation_ledger"][0]["state"], "unknown");
        assert_eq!(rows["passive_spend_ledger"].len(), 2);
        assert_eq!(rows["passive_spend_ledger"][0]["cost_usd_micros"], 31);
        for side in ["main", "home"] {
            let loses = &report[side]["loses"][1];
            assert_eq!(loses["p10_reservation_ledger"][0]["charged_amount"], 20);
            assert_eq!(loses["specialized_tool_holds"][0]["settled_usd_micros"], 1);
            assert_eq!(loses["passive_spend_ledger"][0]["cost_usd_micros"], 12);
        }
    }
    Ok(())
}

#[tokio::test]
async fn merged_holds_above_the_cap_leave_no_usable_grant() -> Result<()> {
    let group = Group::Admission;
    for keep in [Keep::Main, Keep::Home] {
        let start = restored_with(group, DataFile::Main,
            "UPDATE specialized_tool_grants SET cap_usd_micros=10,spent_usd_micros=0,held_usd_micros=8;
             UPDATE specialized_tool_holds SET state='held',reserved_usd_micros=8;",
            "UPDATE specialized_tool_holds SET operation_id='another';
             UPDATE p10_reservation_ledger SET state='dispatched',bound_amount=50;"
        ).await?;
        let report = difference(&start, group).await?;
        settle(&start, group, keep, report["accept"].as_str().unwrap()).await?;
        if keep == Keep::Home {
            group.export(&start.store, &start.ledger).await?;
        }
        let rows = start.rows(group).await?;
        let grant = &rows["specialized_tool_grants"][0];
        assert_eq!(grant["revoked"], 1);
        assert_eq!(grant["cap_usd_micros"], 16);
        assert_eq!(grant["held_usd_micros"], 16);
        assert_eq!(grant["spent_usd_micros"], 0);
        assert!(
            rows["specialized_tool_holds"]
                .iter()
                .all(|row| row["state"] == "uncertain")
        );
        let reservation = &rows["p10_reservation_ledger"][0];
        assert_eq!(reservation["bound_amount"], 50);
        assert_eq!(reservation["state"], "unknown");
        assert_eq!(Admission::join(rows.clone(), Some(&rows), &())?, rows);
    }
    Ok(())
}

#[tokio::test]
async fn either_choice_preserves_dispatch_evidence_against_non_dispatch() -> Result<()> {
    use crate::store::admission_ledger::{
        P10HardKind, P10ReservationKey, P10ReservationState, P10ReservationTransition,
    };

    let key = P10ReservationKey {
        owner_user_id: "owner".into(),
        operation_id: "operation".into(),
        effect_id: "effect".into(),
        pool: "pool".into(),
        window_id: "window".into(),
        kind: P10HardKind::Tokens,
    };
    let release = P10ReservationTransition::MarkNonDispatch {
        receipt_ref: "no-send".into(),
    };
    let group = Group::Admission;
    let prepared = "state='prepared',dispatched=0,charged_amount=NULL,receipt_ref=NULL";
    for evidence in [
        "state='dispatched',dispatched=1",
        "state='unknown',dispatched=1",
        // A final receipt can follow Unknown without a dispatch bit.
        "state='final',dispatched=0,charged_amount=20,receipt_ref='charged'",
    ] {
        for (main, home) in [(prepared, evidence), (evidence, prepared)] {
            for keep in [Keep::Main, Keep::Home] {
                let start = restored_with(
                    group,
                    DataFile::Main,
                    &format!("UPDATE p10_reservation_ledger SET {main},freeze_keys_json=json_array(json_array('scope','cap'))"),
                    &format!("UPDATE p10_reservation_ledger SET {home}"),
                ).await?;
                let report = difference(&start, group).await?;
                settle(&start, group, keep, report["accept"].as_str().unwrap()).await?;
                if keep == Keep::Home {
                    // Exercise the real writer after the return so that a
                    // Main fence alone cannot make this assertion pass.
                    group.export(&start.store, &start.ledger).await?;
                }
                let refused = start
                    .store
                    .p10_transition_reservation(&key, &release, 3)
                    .await
                    .unwrap_err();
                assert_eq!(
                    refused.to_string(),
                    "cannot mark dispatched or final reservation as non_dispatch",
                    "{keep:?}, Main {main}, Home {home}"
                );
                let row = start
                    .store
                    .load_p10_reservation(&key)
                    .await?
                    .context("missing reservation")?;
                assert_eq!(row.state, P10ReservationState::Unknown);
                assert!(row.dispatched);
                assert_eq!(row.bound_amount, 42);
            }
        }
    }
    Ok(())
}
