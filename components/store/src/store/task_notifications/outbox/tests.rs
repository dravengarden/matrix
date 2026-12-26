use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup, WriteClass},
    store::{
        fixtures::session,
        preferences::faults::{KILL_AT, failing_at, meanwhile_at},
        task_notifications::ledger::{self as deliveries, Command, NotificationTables, Outcome},
    },
    task_notifications::Occurrence,
};
use serde_json::json;
use std::{os::unix::process::ExitStatusExt as _, path::PathBuf};

const WRITERS: &[u32] = &[ledger_format::OUTBOX];
const DIR: &str = "MATRIX_TEST_OUTBOX_DIR";

struct Host {
    dir: PathBuf,
    store: Store,
    db: Connection,
    ledger: Ledger,
}

impl Host {
    async fn open(dir: &Path) -> Result<Self> {
        let home = dir.join("home");
        std::fs::create_dir_all(&home)?;
        let file = dir.join("main.sqlite");
        let url = format!("sqlite://{}?mode=rwc", file.display());
        let store = Store::connect(&url, dir.join("artifacts")).await?;
        store.migrate().await?;
        let writer = HomeWriter::open(
            &home,
            10,
            1024,
            Startup::Live,
            RecoveryEvidence {
                deleted: &[],
                revoked: &[],
            },
        )?;
        let ledger = Ledger::start(writer);
        let db = Connection::open(file)?;
        Ok(Self {
            dir: dir.to_owned(),
            store,
            db,
            ledger,
        })
    }

    async fn new(dir: &Path) -> Result<Self> {
        let h = Self::open(dir).await?;
        let floor = dir.join("floor");
        std::fs::write(
            &floor,
            json!({"schema":1,"readerSchema":Outbox::FORMAT}).to_string(),
        )?;
        h.store
            .move_notifications_for_test(&h.ledger, &floor)
            .await?;
        h.db.execute("INSERT INTO users(id,username,password_algo,password_hash) VALUES ('owner','fixture','fixture','fixture')",[])?;
        for id in ["parent", "child", "second"] {
            let mut meta = session(id);
            meta.owner_user_id = Some("owner".into());
            h.store.insert_session(&meta).await?;
        }
        h.store.record_occurrence(&occurrence(1), 10).await?;
        h.store
            .write_route_receipt("child", "parent", "delegation", &json!({"choice":1}))
            .await?;
        Ok(h)
    }

    async fn locate(&self) -> Result<DomainPlace> {
        self.store
            .locate_outbox(&self.dir.join("home"), &self.ledger)
            .await
    }

    async fn move_to(&self, to: DomainPlace) -> Result<()> {
        let home = self.dir.join("home");
        if to == DomainPlace::Home {
            self.store
                .move_outbox_as(&home, &self.ledger, &self.dir.join("floor"), WRITERS)
                .await
        } else {
            self.store
                .return_outbox_as(&home, &self.ledger, WRITERS)
                .await
        }
    }

    async fn check(&self, place: DomainPlace) -> Result<()> {
        assert_eq!(self.locate().await?, place);
        assert_eq!(
            self.store.route_receipt("child", "parent").await?,
            Some(json!({"choice":1}))
        );
        assert_eq!(self.store.route_receipt("child", "other").await?, None);
        assert!(
            !self
                .store
                .record_occurrence_inserted(&occurrence(1), 20)
                .await?
        );
        let pending = self.store.due_intents(i64::MAX, 10).await?;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].dedupe_key, occurrence(1).dedupe_key);
        Ok(())
    }

    fn copy(&self, name: &str) -> Result<()> {
        self.db
            .execute("VACUUM INTO ?", [self.dir.join(name).to_str().unwrap()])?;
        Ok(())
    }
}

fn occurrence(n: u64) -> Occurrence {
    Occurrence::permission("parent", n)
}

#[tokio::test]
async fn dark_round_trip_keeps_first_receipt_and_frozen_audience() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::new(dir.path()).await?;
    let store = &h.store;
    let home = h.dir.join("home");
    let floor = h.dir.join("floor");
    assert!(store.move_outbox(&home, &h.ledger, &floor).await.is_err());
    assert!(store.return_outbox(&home, &h.ledger).await.is_err());
    assert!(
        !h.ledger
            .read(|db| ledger_format::has_table(db, "core_outbox_moved"))?
    );
    store
        .write_route_receipt("lost", "gone", "delegation", &json!({"gone":true}))
        .await?;
    h.move_to(DomainPlace::Home).await?;
    h.check(DomainPlace::Home).await?;
    assert_eq!(store.route_receipt("lost", "gone").await?, None);
    store
        .write_route_receipt("child", "other", "delegation", &json!({"choice":2}))
        .await?;
    store
        .write_route_receipt("second", "parent", "delegation", &json!({"choice":3}))
        .await?;
    assert!(store.record_occurrence_inserted(&occurrence(2), 30).await?);
    store
        .finish_intent(&occurrence(2).dedupe_key, "resolved")
        .await?;
    let key = occurrence(1).dedupe_key;
    let due = store.due_intents(i64::MAX, 10).await?;
    assert_eq!(due.len(), 1);
    assert!(store.freeze_audience(&key, &[], 40).await.is_err());
    let take = Command::take(due[0].clone(), vec!["device".into()], 40);
    h.ledger
        .core::<NotificationTables, _>(WriteClass::Control, move |tx| {
            deliveries::take(tx, "owner", &take)?;
            deliveries::take(tx, "owner", &take)
        })
        .await?;
    assert!(store.due_intents(i64::MAX, 10).await?.is_empty());
    store.freeze_audience(&key, &[], 41).await?;
    store.freeze_audience(&key, &[], 42).await?;
    h.ledger
        .core::<NotificationTables, _>(WriteClass::Control, move |tx| {
            deliveries::claim(tx, "owner", "device", std::slice::from_ref(&key), "push")?;
            deliveries::settle(tx, "owner", "push", &[(key, Outcome::Sent)])
        })
        .await?;
    drop(h);
    let h = Host::open(dir.path()).await?;
    for place in [
        DomainPlace::Home,
        DomainPlace::Main,
        DomainPlace::Home,
        DomainPlace::Main,
    ] {
        h.move_to(place).await?;
        assert!(h.store.due_intents(i64::MAX, 10).await?.is_empty());
        assert!(
            h.ledger
                .read(|db| deliveries::due(db, i64::MAX, 10))?
                .is_empty()
        );
        assert_eq!(
            h.store.route_receipt("child", "parent").await?,
            Some(json!({"choice":1}))
        );
        assert_eq!(
            h.store.route_receipt("second", "parent").await?,
            Some(json!({"choice":3}))
        );
    }
    assert_eq!(
        h.store.route_receipt("lost", "gone").await?,
        Some(json!({"gone":true}))
    );
    assert_eq!(
        h.db.query_row(
            "SELECT expanded_at_ms FROM notification_intents WHERE dedupe_key=?",
            [occurrence(1).dedupe_key],
            |r| r.get::<_, i64>(0)
        )?,
        40 // The poll recovered the original Take before either acknowledgement.
    );
    Ok(())
}

#[tokio::test]
async fn refuses_unowned_evidence() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::new(dir.path()).await?;
    h.store
        .write_route_receipt("unknown", "parent", "delegation", &json!({}))
        .await?;
    assert!(
        h.move_to(DomainPlace::Home)
            .await
            .unwrap_err()
            .to_string()
            .contains("no execution")
    );
    Ok(())
}

#[tokio::test]
async fn review_claimed_push_keeps_the_outbox_open() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::new(dir.path()).await?;
    h.move_to(DomainPlace::Home).await?;
    let intent = h.store.due_intents(i64::MAX, 1).await?.remove(0);
    h.ledger
        .core::<NotificationTables, _>(WriteClass::Control, move |tx| {
            let take = Command::take(intent, vec!["device".into()], 12);
            deliveries::take(tx, "owner", &take)?;
            deliveries::claim(
                tx,
                "owner",
                "device",
                &[occurrence(1).dedupe_key],
                "unknown",
            )
        })
        .await?;
    h.store
        .freeze_audience(&occurrence(1).dedupe_key, &[], 13)
        .await?;
    drop(h);
    let h = Host::open(dir.path()).await?;
    assert_eq!(h.locate().await?, DomainPlace::Home);
    assert!(h.store.route_receipt("child", "parent").await?.is_some());
    let why = h.move_to(DomainPlace::Main).await.unwrap_err();
    assert!(
        format!("{why:#}").contains("uncertain notification push"),
        "{why:#}"
    );
    assert!(h.store.due_intents(i64::MAX, 10).await?.is_empty());
    assert!(
        h.store
            .record_occurrence_inserted(&occurrence(2), 42)
            .await?
    );
    assert_eq!(h.store.due_intents(i64::MAX, 10).await?.len(), 1);
    assert_eq!(
        h.ledger
            .read(|db| deliveries::claimed(db, "unknown"))?
            .len(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn both_tables_are_fenced_before_reading_rows() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::new(dir.path()).await?;
    let file = h.dir.join("main.sqlite");
    let probe = move || {
        let db = Connection::open(&file).unwrap();
        for table in ["route_receipts", "notification_intents"] {
            let field = if table == "route_receipts" {
                "execution_id"
            } else {
                "dedupe_key"
            };
            for change in [
                format!("DELETE FROM {table}"),
                format!("UPDATE {table} SET {field}={field}"),
                format!("INSERT OR IGNORE INTO {table} SELECT * FROM {table}"),
            ] {
                let e = db.execute(&change, []).unwrap_err();
                assert!(
                    e.to_string().contains("have moved") || e.to_string().contains("are moving"),
                    "{e}"
                );
            }
        }
    };
    meanwhile_at("after the mark", probe, h.move_to(DomainPlace::Home)).await?;
    h.check(DomainPlace::Home).await?;
    assert!(
        h.db.execute("UPDATE notification_intents SET state=state", [])
            .is_err()
    );
    h.move_to(DomainPlace::Main).await?;
    h.check(DomainPlace::Main).await
}

#[tokio::test]
#[ignore = "crash subprocess"]
async fn child() {
    let Some(dir) = std::env::var_os(DIR) else {
        return;
    };
    let h = Host::open(Path::new(&dir)).await.unwrap();
    let to = if h.dir.join("back").exists() {
        DomainPlace::Main
    } else {
        DomainPlace::Home
    };
    h.move_to(to).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn crash_at_each_commit_boundary() -> Result<()> {
    use DomainPlace::{Home, Main};
    let (_, module) = module_path!().split_once("::").unwrap();
    for (from, to, points) in [
        (
            Main,
            Home,
            &[
                "before the mark",
                "between the first marks",
                "after the mark",
            ][..],
        ),
        (
            Home,
            Main,
            &["before the main commit", "after the main commit"][..],
        ),
    ] {
        for point in points.iter().copied().chain([
            "before the ledger commit",
            "after the ledger commit",
            "before the end is noted",
            "between the last marks",
            "after the end is noted",
        ]) {
            let dir = tempfile::tempdir()?;
            let h = Host::new(dir.path()).await?;
            if from == Home {
                h.move_to(Home).await?;
                std::fs::write(dir.path().join("back"), "")?;
                h.store
                    .write_route_receipt("second", "parent", "delegation", &json!({"after":true}))
                    .await?;
            }
            drop(h);
            let status = std::process::Command::new(std::env::current_exe()?)
                .args([&format!("{module}::child"), "--exact", "--ignored"])
                .env(DIR, dir.path())
                .env(KILL_AT, point)
                .stdout(std::process::Stdio::null())
                .status()?;
            assert_eq!(status.signal(), Some(9), "{point}: {status}");
            let h = Host::open(dir.path()).await?;
            let before = points.contains(&point) || point == "before the ledger commit";
            h.check(if before { from } else { to }).await?;
            if from == Home {
                assert_eq!(
                    h.store.route_receipt("second", "parent").await?,
                    Some(json!({"after":true}))
                );
            }
            h.move_to(to).await?;
            h.check(to).await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn older_main_never_reoffers_an_occurrence_even_after_return() -> Result<()> {
    for back in [false, true] {
        let dir = tempfile::tempdir()?;
        let h = Host::new(dir.path()).await?;
        h.copy("old")?;
        h.move_to(DomainPlace::Home).await?;
        h.store
            .finish_intent(&occurrence(1).dedupe_key, "resolved")
            .await?;
        if back {
            h.move_to(DomainPlace::Main).await?;
        }
        drop(h);
        let h = restore(dir.path()).await?;
        assert!(h.locate().await.is_err());
        assert!(h.store.route_receipt("child", "parent").await.is_err());
        assert!(h.store.due_intents(i64::MAX, 1).await.is_err());
    }
    Ok(())
}

#[tokio::test]
async fn empty_ledger_cannot_cancel_another_moves_mark() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::new(dir.path()).await?;
    h.ledger.install_core::<Outbox>()?;
    h.store
        .set_moved_mark::<Outbox>(Some("moving:another"))
        .await?;
    assert!(h.locate().await.is_err());
    assert_eq!(
        h.store.moved_mark::<Outbox>().await?.as_deref(),
        Some("moving:another")
    );
    assert!(h.store.due_intents(i64::MAX, 1).await.is_err());
    Ok(())
}

#[tokio::test]
async fn backup_from_failed_return_is_not_the_later_return() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::new(dir.path()).await?;
    h.move_to(DomainPlace::Home).await?;
    let file = dir.path().join("main.sqlite");
    let backup = dir.path().join("old");
    let save = move || {
        Connection::open(&file)
            .unwrap()
            .execute("VACUUM INTO ?", [backup.to_str().unwrap()])
            .unwrap();
    };
    let interrupted = failing_at("before the ledger commit", h.move_to(DomainPlace::Main));
    assert!(
        meanwhile_at("after the main commit", save, interrupted)
            .await
            .is_err()
    );
    h.store
        .finish_intent(&occurrence(1).dedupe_key, "resolved")
        .await?;
    h.move_to(DomainPlace::Main).await?;
    drop(h);
    let h = restore(dir.path()).await?;
    assert!(h.locate().await.is_err());
    assert!(h.store.due_intents(i64::MAX, 1).await.is_err());
    Ok(())
}

async fn restore(dir: &Path) -> Result<Host> {
    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(dir.join(format!("main.sqlite{suffix}")));
    }
    std::fs::copy(dir.join("old"), dir.join("main.sqlite"))?;
    Host::open(dir).await
}

#[tokio::test]
async fn review_interrupted_audience_recovered_at_locate() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::new(dir.path()).await?;
    h.move_to(DomainPlace::Home).await?;
    let intent = h.store.due_intents(i64::MAX, 1).await?.remove(0);
    h.ledger
        .core::<NotificationTables, _>(WriteClass::Control, move |tx| {
            deliveries::take(
                tx,
                "owner",
                &Command::take(intent, vec!["device".into()], 12),
            )
        })
        .await?;
    drop(h);
    let h = Host::open(dir.path()).await?;
    assert_eq!(h.locate().await?, DomainPlace::Home);
    let at = h.ledger.read(|db| {
        Ok(
            db.query_row("SELECT expanded_at_ms FROM core_outbox_intents", [], |r| {
                r.get::<_, Option<i64>>(0)
            })?,
        )
    })?;
    assert_eq!(at, Some(12));
    assert!(h.store.due_intents(i64::MAX, 1).await?.is_empty());
    h.move_to(DomainPlace::Main).await?;
    assert!(h.store.due_intents(i64::MAX, 1).await?.is_empty());
    let at: i64 =
        h.db.query_row("SELECT expanded_at_ms FROM notification_intents", [], |r| {
            r.get(0)
        })?;
    assert_eq!(at, 12);
    assert_eq!(
        h.ledger.read(|db| deliveries::due(db, i64::MAX, 10))?.len(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn outbox_choice_survives_interruptions() {
    use crate::store::ledger_place::choice_tests::{Restored, a_choice_always_works};
    a_choice_always_works(&Restored::<Outbox> {
        main: |store| {
            Box::pin(async move {
                handover::prepare(&store.sqlite().pool).await?;
                store.execute_for_test(RETURN_TABLE).await?;
                store.insert_session(&session("a")).await?;
                store
                    .execute_for_test(
                        "INSERT INTO notification_intents
                VALUES('k','owner','a','input','','',1,10,'pending',5,1)",
                    )
                    .await?;
                store
                    .write_route_receipt("a", "a", "delegation", &json!({"route":"first"}))
                    .await
            })
        },
        later: |tx| {
            tx.execute("UPDATE core_outbox_intents SET state='resolved'", [])?;
            Ok(())
        },
        also_reads: &["sessions", "managed_agent_calls", "session_purges"],
        with: || None,
    })
    .await;
}

#[tokio::test]
async fn a_restored_pending_occurrence_stays_on_hold_after_choosing_main() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::new(dir.path()).await?;
    h.copy("old")?;
    h.move_to(DomainPlace::Home).await?;
    h.store
        .finish_intent(&occurrence(1).dedupe_key, "resolved")
        .await?;
    drop(h);
    let h = restore(dir.path()).await?;
    assert!(h.locate().await.is_err());
    let shown = h.store.outbox_difference().await?.unwrap();
    let accept = shown["accept"].as_str().unwrap();
    h.store
        .settle::<Outbox>(crate::store::Keep::Main, accept, &None)
        .await?;
    h.store.prune_notifications(i64::MAX).await?;
    assert_eq!(h.locate().await?, DomainPlace::Main);
    assert!(h.store.due_intents(i64::MAX, 1).await?.is_empty());
    assert!(
        !h.store
            .record_occurrence_inserted(&occurrence(1), 20)
            .await?
    );
    Ok(())
}

#[tokio::test]
async fn purge_forgets_only_that_sessions_evidence() -> Result<()> {
    use crate::store::session_lineage::purge_list::SessionRows;
    let dir = tempfile::tempdir()?;
    let h = Host::new(dir.path()).await?;
    h.ledger
        .install_core::<crate::session_rows::SessionTables>()?;
    h.store.delete_session("child").await?;
    h.move_to(DomainPlace::Home).await?;
    assert_eq!(h.store.purge_deleted(-1).await?, 1);
    let main_count: i64 =
        h.db.query_row("SELECT count(*) FROM route_receipts", [], |row| row.get(0))?;
    assert_eq!(main_count, 0);
    assert_eq!(h.store.forget_purged_session_rows().await?, 1);
    assert_eq!(h.store.forget_purged_session_rows().await?, 0);
    h.ledger
        .core::<Outbox, _>(WriteClass::Control, |tx| {
            assert_eq!(Outbox::sessions(tx)?, ["parent"]);
            crate::store::session_lineage::purge_list::forget(tx, "parent")?;
            ensure_empty(tx)
        })
        .await
}

#[tokio::test]
async fn review_a_proven_child_purge_does_not_strand_the_parent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::new(dir.path()).await?;
    h.store.delete_session("child").await?;
    assert_eq!(h.store.purge_deleted(-1).await?, 1);
    h.move_to(DomainPlace::Home).await?;
    assert_eq!(h.store.route_receipt("child", "parent").await?, None);
    h.move_to(DomainPlace::Main).await?;
    assert_eq!(
        h.store.route_receipt("child", "parent").await?,
        Some(json!({"choice":1}))
    );
    assert_eq!(h.store.due_intents(i64::MAX, 1).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn review_parent_purge_cascades_after_the_move() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::new(dir.path()).await?;
    h.ledger
        .install_core::<crate::session_rows::SessionTables>()?;
    h.move_to(DomainPlace::Home).await?;
    h.store.delete_session("parent").await?;
    assert_eq!(h.store.purge_deleted(-1).await?, 1);
    let old: i64 =
        h.db.query_row("SELECT count(*) FROM notification_intents", [], |r| {
            r.get(0)
        })?;
    assert_eq!(old, 0);
    assert_eq!(h.store.forget_purged_session_rows().await?, 1);
    h.ledger.read(ensure_empty)?;
    assert_eq!(h.store.forget_purged_session_rows().await?, 0);
    Ok(())
}

#[tokio::test]
async fn review_failed_ack_is_repaired_while_running() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = Host::new(dir.path()).await?;
    h.move_to(DomainPlace::Home).await?;
    let intent = h.store.due_intents(i64::MAX, 1).await?.remove(0);
    h.ledger
        .core::<NotificationTables, _>(WriteClass::Control, move |tx| {
            deliveries::take(
                tx,
                "owner",
                &Command::take(intent, vec!["device".into()], 12),
            )
        })
        .await?;
    assert!(h.store.due_intents(i64::MAX, 1).await?.is_empty());
    assert_eq!(h.store.oldest_due_notification(false).await?, None);
    assert_eq!(
        h.ledger.read(|db| deliveries::due(db, i64::MAX, 10))?.len(),
        1
    );
    assert_eq!(
        h.ledger.read(|db| Ok(db.query_row(
            "SELECT expanded_at_ms FROM core_outbox_intents",
            [],
            |row| row.get::<_, i64>(0)
        )?))?,
        12
    );
    Ok(())
}

#[tokio::test]
async fn restore_union_keeps_main_evidence_after_return_and_older_home() -> Result<()> {
    restore_union(crate::store::Keep::Home).await
}

#[tokio::test]
async fn restore_union_keeps_home_evidence_after_older_main() -> Result<()> {
    restore_union(crate::store::Keep::Main).await
}

async fn restore_union(keep: crate::store::Keep) -> Result<()> {
    use crate::store::{Keep, ledger_place::choice_tests::put_back};

    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let h = Host::new(path).await?;
    let old = path.join("old");
    let ledger = path.join("home/home.sqlite3");
    h.copy("old-main")?;
    h.move_to(DomainPlace::Home).await?;
    if keep == Keep::Home {
        Connection::open(&ledger)?.execute("VACUUM INTO ?", [old.to_str().unwrap()])?;
        h.move_to(DomainPlace::Main).await?;
    }
    let sent = occurrence(2);
    let pending = occurrence(3);
    assert!(h.store.record_occurrence_inserted(&sent, 20).await?);
    if keep == Keep::Home {
        let key = sent.dedupe_key.clone();
        let intent = h
            .store
            .due_intents(i64::MAX, 10)
            .await?
            .into_iter()
            .find(|row| row.dedupe_key == key)
            .unwrap();
        let take = Command::take(intent, vec!["device".into()], 30);
        h.ledger
            .core::<NotificationTables, _>(WriteClass::Control, move |tx| {
                deliveries::take(tx, "owner", &take)?;
                deliveries::claim(tx, "owner", "device", std::slice::from_ref(&key), "push")?;
                deliveries::settle(tx, "owner", "push", &[(key, Outcome::Sent)])
            })
            .await?;
        h.store.freeze_audience(&sent.dedupe_key, &[], 31).await?;
    }
    assert!(h.store.record_occurrence_inserted(&pending, 40).await?);
    let receipt = json!({"choice":2});
    h.store
        .write_route_receipt("second", "parent", "delegation", &receipt)
        .await?;
    drop(h);

    let place = match keep {
        Keep::Home => {
            put_back(&old, &ledger);
            DomainPlace::Home
        }
        Keep::Main => {
            put_back(&path.join("old-main"), &path.join("main.sqlite"));
            DomainPlace::Main
        }
    };
    let h = Host::open(path).await?;
    assert!(h.locate().await.is_err());
    let shown = h.store.outbox_difference().await?.unwrap();
    h.store
        .settle::<Outbox>(keep, shown["accept"].as_str().unwrap(), &None)
        .await?;
    drop(h);

    let h = Host::open(path).await?;
    assert_eq!(h.locate().await?, place);
    for item in [&sent, &pending] {
        assert!(
            !h.store.record_occurrence_inserted(item, 50).await?,
            "{keep:?} forgot {}",
            item.dedupe_key
        );
    }
    assert!(h.store.due_intents(i64::MAX, 10).await?.is_empty());
    assert_eq!(
        h.store.route_receipt("second", "parent").await?,
        Some(receipt.clone())
    );
    if keep == Keep::Home {
        h.move_to(DomainPlace::Main).await?;
    }
    let held: i64 = h.db.query_row(
        "SELECT expanded_at_ms FROM notification_intents WHERE dedupe_key=?",
        [&pending.dedupe_key],
        |r| r.get(0),
    )?;
    assert_eq!(held, settle::UNCERTAIN);
    assert_eq!(
        h.store.route_receipt("second", "parent").await?,
        Some(receipt)
    );
    assert!(h.store.due_intents(i64::MAX, 10).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn choosing_main_after_purge_keeps_the_full_intent_only_as_evidence() -> Result<()> {
    use crate::store::{Keep, ledger_place::choice_tests::put_back};

    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let h = Host::new(path).await?;
    h.move_to(DomainPlace::Home).await?;
    let mut intent = occurrence(2);
    intent.destination = "review".into();
    intent.marker = "approval with a quote \" and a newline\n".into();
    h.store.record_occurrence(&intent, 20).await?;
    h.store
        .write_route_receipt("parent", "second", "delegation", &json!({"choice":2}))
        .await?;
    let original = h
        .ledger
        .read(|db| Ok(serde_json::to_value(Outbox::read(db)?)?))?;
    let file = path.join("home/home.sqlite3");
    let old = path.join("old-ledger");
    Connection::open(&file)?.execute("VACUUM INTO ?", [old.to_str().unwrap()])?;
    h.move_to(DomainPlace::Main).await?;
    h.store.delete_session("parent").await?;
    assert_eq!(h.store.purge_deleted(-1).await?, 1);
    drop(h);

    put_back(&old, &file);
    let h = Host::open(path).await?;
    assert!(h.locate().await.is_err());
    let shown = h.store.outbox_difference().await?.unwrap();
    h.store
        .settle::<Outbox>(Keep::Main, shown["accept"].as_str().unwrap(), &None)
        .await?;
    let loses = &shown["main"]["loses"];
    assert_eq!(
        loses["intents"],
        json!([occurrence(1).dedupe_key, intent.dedupe_key])
    );
    assert_eq!(loses["receipts"], json!(["child", "parent"]));
    let choice = h.store.last_choice::<Outbox>().await?.unwrap();
    let bytes = std::fs::read(choice["both_sides"].as_str().unwrap())?;
    let evidence: serde_json::Value = serde_json::from_slice(&bytes)?;
    assert_eq!(evidence["home"], original);
    drop(h);

    let h = Host::open(path).await?;
    assert_eq!(h.locate().await?, DomainPlace::Main);
    let count: i64 =
        h.db.query_row("SELECT COUNT(*) FROM sessions WHERE id='parent'", [], |r| {
            r.get(0)
        })?;
    assert_eq!(count, 0);
    assert!(!h.store.record_occurrence_inserted(&intent, 30).await?);
    assert!(h.store.due_intents(i64::MAX, 10).await?.is_empty());
    let rows = Outbox::read_main(&h.store).await?;
    assert!(rows.intents.is_empty() && rows.receipts.is_empty());
    Ok(())
}

#[tokio::test]
async fn purge_list_covers_both_outbox_tables_and_both_ends_of_delegation() -> Result<()> {
    use crate::store::session_lineage::purge_list;

    let dir = tempfile::tempdir()?;
    let h = Host::new(dir.path()).await?;
    h.move_to(DomainPlace::Home).await?;
    let child = Occurrence::permission("child", 2);
    h.store.record_occurrence(&child, 20).await?;
    h.store
        .write_route_receipt("second", "child", "delegation", &json!({"choice":2}))
        .await?;
    h.store
        .write_route_receipt("third", "parent", "call", &json!({"choice":3}))
        .await?;
    h.ledger
        .core::<Outbox, _>(WriteClass::Control, |tx| {
            purge_list::forget(tx, "child")?;
            purge_list::forget(tx, "child")?;
            let rows = Outbox::read(tx)?;
            assert_eq!(rows.intents.len(), 1);
            assert_eq!(rows.intents[0]["dedupe_key"], occurrence(1).dedupe_key);
            assert_eq!(rows.receipts.len(), 1);
            assert_eq!(rows.receipts[0]["execution_id"], "third");
            purge_list::forget(tx, "parent")?;
            ensure_empty(tx)
        })
        .await
}

#[tokio::test]
async fn return_after_choosing_home_archives_sessions_unknown_to_older_main() -> Result<()> {
    use crate::store::Keep;
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    let h = Host::new(path).await?;
    h.copy("old")?;
    let mut later = session("later");
    later.owner_user_id = Some("owner".into());
    h.store.insert_session(&later).await?;
    let mut item = Occurrence::permission("later", 4);
    item.marker = "retain this text\nincluding quotes \"".into();
    h.store.record_occurrence(&item, 30).await?;
    h.store
        .write_route_receipt("second", "later", "delegation", &json!({"advice":"keep"}))
        .await?;
    h.move_to(DomainPlace::Home).await?;
    drop(h);

    let h = restore(path).await?;
    assert!(h.locate().await.is_err());
    let shown = h.store.outbox_difference().await?.unwrap();
    h.store
        .settle::<Outbox>(Keep::Home, shown["accept"].as_str().unwrap(), &None)
        .await?;
    let original = h.ledger.read(Outbox::read)?;
    let intent = original
        .intents
        .iter()
        .find(|row| row["session_id"] == "later")
        .unwrap();
    let receipt = original
        .receipts
        .iter()
        .find(|row| row["execution_id"] == "second")
        .unwrap();
    assert_eq!(intent["marker"], item.marker);
    let choice = h.store.last_choice::<Outbox>().await?.unwrap();
    let before = PathBuf::from(choice["both_sides"].as_str().unwrap());

    // No writable evidence directory: even the otherwise valid rows stay Home.
    let copies = before.parent().unwrap();
    let saved = path.join("saved");
    std::fs::rename(copies, &saved)?;
    std::fs::write(copies, b"unavailable")?;
    assert!(h.move_to(DomainPlace::Main).await.is_err());
    assert_eq!(h.locate().await?, DomainPlace::Home);
    assert!(h.ledger.read(Outbox::read)? == original);
    std::fs::remove_file(copies)?;
    std::fs::rename(&saved, copies)?;
    h.move_to(DomainPlace::Main).await?;
    drop(h);

    let h = Host::open(path).await?;
    assert_eq!(h.locate().await?, DomainPlace::Main);
    assert!(h.store.due_intents(i64::MAX, 10).await?.is_empty());
    assert!(!h.store.record_occurrence_inserted(&item, 50).await?);
    assert_eq!(h.store.route_receipt("second", "later").await?, None);
    assert_eq!(
        h.store.route_receipt("child", "parent").await?,
        Some(json!({"choice":1}))
    );
    let rows = Outbox::read_main(&h.store).await?;
    assert_eq!(rows.intents.len(), 1);
    assert_eq!(rows.intents[0]["dedupe_key"], occurrence(1).dedupe_key);
    let copy = std::fs::read_dir(copies)?
        .filter_map(|file| file.ok().map(|f| f.path()))
        .find(|file| file != &before)
        .context("missing return evidence")?;
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&copy.metadata()?.permissions()) & 0o777,
        0o600
    );
    let evidence: serde_json::Value = serde_json::from_slice(&std::fs::read(copy)?)?;
    assert_eq!(evidence["loses"]["intents"], json!([item.dedupe_key]));
    assert_eq!(evidence["loses"]["receipts"], json!(["second"]));
    assert_eq!(evidence["home"]["intents"], json!([intent]));
    assert_eq!(evidence["home"]["receipts"], json!([receipt]));
    Ok(())
}

mod writers {
    use super::*;
    use crate::store::{
        managed_calls::{complete_steps, make_notify_call},
        transcripts::NewRows,
    };
    use crate::task_notifications::Category;

    fn expected(call: bool) -> Occurrence {
        if call {
            Occurrence::call("parent", "call-1", Category::Completion, 200)
        } else {
            occurrence(8)
        }
    }

    async fn cause(h: &Host, call: bool) -> Result<bool> {
        if call {
            let (record, _) = make_notify_call("parent", "call-1", "req-1", true);
            return h
                .store
                .advance_managed_call_through(&record, &complete_steps(&record, 200))
                .await;
        }
        let row = crate::model::Envelope {
            session_id: "parent".into(),
            seq: 8,
            cmid: None,
            event: crate::agent_model::Event::Update {
                update: json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"test"}}),
            },
        };
        h.store
            .upsert_event_batch_with_anchors(
                &[row],
                &std::collections::HashMap::from([("parent".into(), 9)]),
                &[],
                &[expected(false)],
            )
            .await?;
        Ok(true)
    }

    async fn count(h: &Host, call: bool) -> Result<usize> {
        let wanted = expected(call);
        let batch = h.store.due_intents(i64::MAX, 10).await?;
        let mut count = 0;
        for item in batch
            .iter()
            .filter(|row| row.dedupe_key == wanted.dedupe_key)
        {
            assert_eq!(item.owner_user_id, "owner");
            assert_eq!(item.session_id, "parent");
            assert_eq!(item.category, wanted.category);
            assert_eq!(item.marker, wanted.marker);
            assert_eq!(item.destination, wanted.destination);
            count += 1;
        }
        Ok(count)
    }

    #[tokio::test]
    async fn outbox_choice_immediate_use() -> Result<()> {
        use crate::store::Keep;
        let dir = tempfile::tempdir()?;
        let h = Host::new(dir.path()).await?;
        h.copy("old")?;
        h.move_to(DomainPlace::Home).await?;
        drop(h);

        let h = restore(dir.path()).await?;
        assert!(h.locate().await.is_err());
        h.store.moved.write_formats(WRITERS);
        let shown = h.store.outbox_difference().await?.unwrap();
        assert!(h.store.settle_outbox(Keep::Home, "stale").await.is_err());
        assert!(!handover::installed(&h.store.sqlite().pool).await?);
        h.store
            .settle_outbox(Keep::Home, shown["accept"].as_str().unwrap())
            .await?;
        // No locate or move between the choice and the first writes.
        h.store.record_occurrence(&occurrence(2), 20).await?;
        let due = h.store.due_intents(i64::MAX, 10).await?;
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].dedupe_key, occurrence(2).dedupe_key);
        let (record, request) = make_notify_call("parent", "call-1", "req-1", true);
        h.store.admit_managed_call(&record, &request).await?;
        for call in [false, true] {
            assert!(cause(&h, call).await?);
            assert_eq!(count(&h, call).await?, 1);
        }
        Ok(())
    }

    #[tokio::test]
    async fn outbox_choice_missing_acknowledged_causes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        let h = Host::new(path).await?;
        h.move_to(DomainPlace::Home).await?;
        let ledger = path.join("home/home.sqlite3");
        let old = path.join("old-home");
        Connection::open(&ledger)?.execute("VACUUM INTO ?", [old.to_str().unwrap()])?;
        h.move_to(DomainPlace::Main).await?;
        h.move_to(DomainPlace::Home).await?;
        cause(&h, false).await?;
        assert_eq!(count(&h, false).await?, 1);
        assert_eq!(
            h.db.query_row("SELECT count(*) FROM outbox_owed", [], |r| r
                .get::<_, i64>(0))?,
            0
        );
        drop(h);

        crate::store::ledger_place::choice_tests::put_back(&old, &ledger);
        let h = Host::open(path).await?;
        assert!(h.locate().await.is_err());
        let shown = h.store.outbox_difference().await?.unwrap();
        for side in ["main", "home"] {
            let rows = shown[side]["rows"]["intents"].as_array().unwrap();
            assert!(
                !rows
                    .iter()
                    .any(|row| row["key"] == expected(false).dedupe_key)
            );
        }
        let warning = shown["after"].as_str().unwrap();
        assert!(warning.contains("Home is older than Main"));
        assert!(warning.contains("events and completed or failed calls"));
        assert!(warning.contains("missing from both outboxes"));
        Ok(())
    }

    // Executable proposal only. The call actor still owns its existing route.
    #[tokio::test]
    async fn outbox_choice_one_call_queue() -> Result<()> {
        use crate::store::managed_calls::{ledger as calls, rules};
        let dir = tempfile::tempdir()?;
        let h = Host::new(dir.path()).await?;
        h.move_to(DomainPlace::Home).await?;
        h.ledger.install_core::<calls::CallTables>()?;
        let (record, request) = make_notify_call("parent", "call-1", "req-1", true);
        let mut entry = calls::Entry {
            record,
            request,
            owner_turn: None,
            dismissed: false,
            owner: Some("owner".into()),
            clear_generation: 0,
            told: false,
            read: false,
        };
        let initial = entry.clone();
        h.ledger
            .core::<calls::CallTables, _>(WriteClass::Control, move |tx| calls::admit(tx, &initial))
            .await?;
        let from = entry.record.revision;
        entry.record = complete_steps(&entry.record, 200).pop().unwrap();
        for rollback in [true, false] {
            let end = entry.clone();
            let result = h
                .ledger
                .core::<calls::CallTables, _>(WriteClass::Control, move |tx| {
                    calls::change(tx, from, &end)?;
                    let owner = end.owner.as_deref().unwrap();
                    let item = rules::occurrence(&end.record).unwrap();
                    access::accept(&tx.of::<Outbox>(), owner, &item, 200)?;
                    ensure!(!rollback, "rollback call end");
                    Ok(())
                })
                .await;
            if rollback {
                assert_eq!(result.unwrap_err().to_string(), "rollback call end");
            } else {
                result?;
            }
            h.ledger.read(|db| {
                let call = calls::reads::one(db, "call-1")?.unwrap();
                assert_eq!(
                    call.record.revision,
                    if rollback {
                        from
                    } else {
                        entry.record.revision
                    }
                );
                assert!(
                    calls::reads::due(db, i64::MAX, 10)?.is_empty(),
                    "second call queue"
                );
                Ok(())
            })?;
            assert_eq!(count(&h, true).await?, usize::from(!rollback));
        }
        assert!(
            !h.store
                .record_occurrence_inserted(&expected(true), 201)
                .await?
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "crash subprocess"]
    async fn writer_child() {
        let Some(dir) = std::env::var_os(DIR) else {
            return;
        };
        let h = Host::open(Path::new(&dir)).await.unwrap();
        assert_eq!(h.locate().await.unwrap(), DomainPlace::Home);
        let call = h.dir.join("call").exists();
        assert!(cause(&h, call).await.unwrap());
        count(&h, call).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn outbox_writer_crashes() -> Result<()> {
        let (_, module) = module_path!().split_once("::").unwrap();
        for call in [false, true] {
            for point in [
                "outbox before cause commit",
                "outbox cause committed",
                "outbox home committed",
                "outbox acknowledged",
            ] {
                let dir = tempfile::tempdir()?;
                let h = Host::new(dir.path()).await?;
                h.move_to(DomainPlace::Home).await?;
                if call {
                    std::fs::write(dir.path().join("call"), "")?;
                    let (record, request) = make_notify_call("parent", "call-1", "req-1", true);
                    h.store.admit_managed_call(&record, &request).await?;
                }
                drop(h);
                let status = std::process::Command::new(std::env::current_exe()?)
                    .args([&format!("{module}::writer_child"), "--exact", "--ignored"])
                    .env(DIR, dir.path())
                    .env(KILL_AT, point)
                    .stdout(std::process::Stdio::null())
                    .status()?;
                assert_eq!(status.signal(), Some(9), "{point} call={call}: {status}");
                let h = Host::open(dir.path()).await?;
                let committed = point != "outbox before cause commit";
                let query = if call {
                    "SELECT revision=4 FROM managed_agent_calls WHERE call_id='call-1'"
                } else {
                    "SELECT EXISTS(SELECT 1 FROM events WHERE session_id='parent' AND seq=8)"
                };
                assert_eq!(
                    h.db.query_row(query, [], |r| r.get::<_, bool>(0))?,
                    committed
                );
                assert_eq!(h.locate().await?, DomainPlace::Home);
                assert_eq!(
                    count(&h, call).await?,
                    usize::from(committed),
                    "restart {point}"
                );
                assert_eq!(cause(&h, call).await?, !call || !committed);
                assert_eq!(count(&h, call).await?, 1, "repeat {point}");
                h.store
                    .finish_intent(&expected(call).dedupe_key, "resolved")
                    .await?;
                cause(&h, call).await?;
                assert_eq!(count(&h, call).await?, 0, "resolved {point}");
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn outbox_writer_repeat_after_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let h = Host::new(dir.path()).await?;
        h.move_to(DomainPlace::Home).await?;
        cause(&h, false).await?;
        assert_eq!(count(&h, false).await?, 1);
        h.store
            .finish_intent(&expected(false).dedupe_key, "resolved")
            .await?;
        drop(h);
        let h = Host::open(dir.path()).await?;
        assert_eq!(h.locate().await?, DomainPlace::Home);
        cause(&h, false).await?;
        assert_eq!(
            count(&h, false).await?,
            0,
            "repeat reopened a resolved intent"
        );
        Ok(())
    }

    #[tokio::test]
    async fn outbox_writer_older_copy() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let h = Host::new(dir.path()).await?;
        h.move_to(DomainPlace::Home).await?;
        cause(&h, false).await?;
        h.copy("old")?;
        assert_eq!(count(&h, false).await?, 1);
        h.store
            .finish_intent(&expected(false).dedupe_key, "resolved")
            .await?;
        drop(h);
        let h = restore(dir.path()).await?;
        assert_eq!(h.locate().await?, DomainPlace::Home);
        assert_eq!(
            count(&h, false).await?,
            0,
            "older copy reopened a resolved intent"
        );
        assert!(
            !h.store
                .record_occurrence_inserted(&expected(false), 123)
                .await?
        );
        Ok(())
    }

    #[tokio::test]
    async fn outbox_writer_return_open() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let h = Host::new(dir.path()).await?;
        h.move_to(DomainPlace::Home).await?;
        cause(&h, false).await?;
        let rows = NewRows {
            from: 9,
            to: 10,
            rows: vec![],
            ended: vec![],
            prompts: vec![],
        };
        let pending = occurrence(9);
        h.store
            .settle_new_rows(
                "parent",
                &rows,
                &[(pending.clone(), 100), (occurrence(10), 0)],
                100 + pending.category.ttl_ms() - 1,
                false,
            )
            .await?;
        h.move_to(DomainPlace::Main).await?;
        assert_eq!(count(&h, false).await?, 1, "open event missing on return");
        let rows = h.store.due_intents(i64::MAX, 10).await?;
        assert_eq!(rows.len(), 3);
        let row = rows
            .iter()
            .find(|r| r.dedupe_key == pending.dedupe_key)
            .unwrap();
        assert_eq!(row.expires_at_ms, 100 + pending.category.ttl_ms());
        assert!(!h.store.record_occurrence_inserted(&pending, 300).await?);
        Ok(())
    }
}
