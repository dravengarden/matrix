//! The rows go there and back, and each point at which either way can end. An unfinished
//! stop stays one. Every sign-in here is made up.
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::*;
use crate::{
    actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup},
    store::{
        DomainPlace,
        ledger_place::{
            Keep,
            choice_tests::{Restored, a_choice_always_works},
            has,
        },
        preferences::faults::failing_at,
    },
};

const FILE: &str = "main.sqlite3";
const ACCOUNT: &str = "11111111-1111-4111-8111-111111111111";

fn home(dir: &Path) -> PathBuf {
    dir.join("home")
}

/// Like a start.
async fn start(dir: &Path) -> (Store, Ledger) {
    let url = format!("sqlite://{}?mode=rwc", dir.join(FILE).display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    std::fs::create_dir_all(home(dir)).unwrap();
    store.locate_sign_ins(Some(home(dir))).await.unwrap();
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let writer = HomeWriter::open(&home(dir), 10, 1 << 20, Startup::Live, evidence);
    let ledger = Ledger::start(writer.unwrap());
    let _ = store.connect_sign_ins(&ledger).await;
    (store, ledger)
}

async fn move_out(dir: &Path, store: &Store, ledger: &Ledger) -> Result<()> {
    let floor = dir.join("floor.json");
    let text = json!({"schema": 1, "readerSchema": ledger_format::SIGN_INS}).to_string();
    std::fs::write(&floor, text).unwrap();
    store.move_sign_ins(&home(dir), ledger, &floor).await
}

fn record(revision: i64, dispatched: bool) -> Value {
    json!({"operation_id": format!("logout-{revision}"), "owner_user_id": "owner",
        "provider_id": "google-antigravity", "revision": revision, "requested_at_ms": 1,
        "targets": [{"machine_id": "mach-a", "generation": 1, "state": "pending",
            "dispatched": dispatched, "updated_at_ms": 1}]})
}

/// One transition of each stage. `stopped` has its stop, and nothing after it.
async fn fill(store: &Store) {
    for (operation, finished) in [
        ("planned", "FALSE"),
        ("stopped", "FALSE"),
        ("bound", "FALSE"),
        ("done", "TRUE"),
    ] {
        let row = format!(
            "INSERT INTO provider_session_transitions \
             VALUES('owner','{operation}','sess-{operation}','{{\"n\":1}}',{finished})"
        );
        store.execute_for_test(&row).await.unwrap();
    }
    for (table, operations) in [
        ("stops", &["stopped", "bound", "done"][..]),
        ("commits", &["bound", "done"]),
    ] {
        for operation in operations {
            let row = format!(
                "INSERT INTO provider_session_transition_{table} \
                 VALUES('owner','{operation}','{{\"of\":\"{operation}\"}}')"
            );
            store.execute_for_test(&row).await.unwrap();
        }
    }
    store
        .put_account_logout(ACCOUNT, &record(3, false))
        .await
        .unwrap();
}

async fn rows(store: &Store) -> Rows {
    SignInTables::read_main(store).await.unwrap()
}

async fn stages(store: &Store) -> Vec<Option<String>> {
    let mut all = Vec::new();
    for operation in ["planned", "stopped", "bound", "done", "missing"] {
        let stage = store.native_session_transition_stage("owner", operation);
        all.push(stage.await.unwrap());
    }
    all
}

fn all_stages() -> Vec<Option<String>> {
    let all = [
        Some("planned"),
        Some("stop_confirmed"),
        Some("binding_committed"),
        Some("completed"),
        None,
    ];
    all.map(|stage| stage.map(ToOwned::to_owned)).to_vec()
}

async fn logout(store: &Store) -> Option<Value> {
    let key = format!("{LOGOUT}{ACCOUNT}");
    let settings = store.load_settings().await.unwrap();
    let mut found = settings.into_iter().filter(|(name, _)| *name == key);
    let one = found.next().map(|(_, value)| value);
    assert!(found.next().is_none(), "two of one account");
    one
}

/// No connection has the old file open any more.
fn put(from: &Path, to: &Path) {
    for more in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{more}", to.display()));
    }
    std::fs::copy(from, to).unwrap();
}

async fn copy(store: &Store, to: &Path) {
    let copy = format!("VACUUM INTO '{}'", to.display());
    store.execute_for_test(&copy).await.unwrap();
}

#[tokio::test]
async fn an_unfinished_stop_stays_one_there_and_back() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = start(dir).await;
    fill(&store).await;
    let before = rows(&store).await;
    assert_eq!(stages(&store).await, all_stages());
    move_out(dir, &store, &ledger).await.unwrap();
    assert_eq!(store.place_of::<SignInTables>().await, DomainPlace::Home);
    assert!(ledger.read(SignInTables::read).unwrap() == before);
    drop((store, ledger));

    let (store, ledger) = start(dir).await;
    assert_eq!(store.place_of::<SignInTables>().await, DomainPlace::Home);
    assert_eq!(stages(&store).await, all_stages());
    let finished = store.native_session_transition_finished("owner", "done");
    assert!(finished.await.unwrap());
    // No step commits in only one of the stores.
    assert!(store.step_of_transition().await.is_err());
    for change in [
        "UPDATE provider_session_transitions SET finished=TRUE",
        "INSERT INTO provider_session_transition_stops VALUES('owner','planned','{}')",
        "DELETE FROM provider_session_transition_commits",
        "UPDATE settings SET value='{}' WHERE key GLOB 'provider_account_logout:*'",
        "DELETE FROM settings WHERE key GLOB 'provider_account_logout:*'",
        "INSERT INTO settings(key,value) VALUES('provider_account_logout:x','{}')",
    ] {
        assert!(store.execute_for_test(change).await.is_err(), "{change}");
    }
    // Other settings are not of this domain.
    let other = "INSERT INTO settings(key,value) VALUES('another','{}')";
    store.execute_for_test(other).await.unwrap();

    // A logout is written there, and a start finds it instead of the old one.
    assert_eq!(logout(&store).await, Some(record(3, false)));
    store
        .put_account_logout(ACCOUNT, &record(3, true))
        .await
        .unwrap();
    drop((store, ledger));
    let (store, ledger) = start(dir).await;
    assert_eq!(logout(&store).await, Some(record(3, true)));

    store.return_sign_ins(&ledger).await.unwrap();
    assert!(!ledger.read(has::<SignInTables>).unwrap());
    let after = rows(&store).await;
    assert!(after.transitions == before.transitions && after.stops == before.stops);
    assert!(after.commits == before.commits);
    drop((store, ledger));
    let (store, ledger) = start(dir).await;
    assert_eq!(store.place_of::<SignInTables>().await, DomainPlace::Main);
    assert_eq!(stages(&store).await, all_stages());
    assert_eq!(logout(&store).await, Some(record(3, true)));
    assert_eq!(rows(&store).await.logouts[0].2, 2);
    store
        .put_account_logout(ACCOUNT, &record(4, false))
        .await
        .unwrap();
    drop(store.step_of_transition().await.unwrap());
    // And there again.
    move_out(dir, &store, &ledger).await.unwrap();
    assert_eq!(logout(&store).await, Some(record(4, false)));
}

/// Each point leaves them in one place, and the next start knows it.
#[tokio::test]
async fn a_way_that_breaks_off_loses_nothing() {
    for (back, point) in [
        (false, "between the first marks"),
        (false, "before the ledger commit"),
        (false, "after the ledger commit"),
        (false, "before the end is noted"),
        (true, "before the main commit"),
        (true, "after the main commit"),
        (true, "before the ledger commit"),
        (true, "after the ledger commit"),
        (true, "before the end is noted"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let (store, ledger) = start(dir).await;
        fill(&store).await;
        let before = rows(&store).await;
        if back {
            move_out(dir, &store, &ledger).await.unwrap();
            let _ = failing_at(point, store.return_sign_ins(&ledger)).await;
        } else {
            let _ = failing_at(point, move_out(dir, &store, &ledger)).await;
        }
        drop((store, ledger));
        let (store, ledger) = start(dir).await;
        let place = store.place_of::<SignInTables>().await;
        let there = ledger.read(has::<SignInTables>).unwrap();
        assert_eq!(place == DomainPlace::Home, there, "{back}, {point}");
        assert_eq!(place == DomainPlace::Main, !there, "{back}, {point}");
        assert_eq!(stages(&store).await, all_stages(), "{back}, {point}");
        assert_eq!(logout(&store).await, Some(record(3, false)));
        if there {
            assert!(ledger.read(SignInTables::read).unwrap() == before);
            store.return_sign_ins(&ledger).await.unwrap();
        }
        assert!(rows(&store).await == before, "{back}, {point}");
        move_out(dir, &store, &ledger).await.unwrap();
    }
}

/// A main Store from before the move. In the ledger a Machine may have got the logout
/// since, and in the older main Store another transition has ended.
#[tokio::test]
async fn a_person_chooses_after_an_older_main_store_and_no_stop_is_lost() {
    for keep in [Keep::Main, Keep::Home] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let (store, ledger) = start(dir).await;
        fill(&store).await;
        let before = dir.join("before.sqlite3");
        copy(&store, &before).await;
        move_out(dir, &store, &ledger).await.unwrap();
        store
            .put_account_logout(ACCOUNT, &record(3, true))
            .await
            .unwrap();
        drop((store, ledger));
        let db = Connection::open(&before).unwrap();
        db.execute_batch(
            "UPDATE provider_session_transitions SET finished=TRUE WHERE operation_id='bound';
             DELETE FROM provider_session_transition_stops WHERE operation_id='stopped'",
        )
        .unwrap();
        drop(db);
        put(&before, &dir.join(FILE));

        let (store, ledger) = start(dir).await;
        assert_eq!(store.place_of::<SignInTables>().await, DomainPlace::Lost);
        assert!(
            store
                .native_session_transition_stage("owner", "stopped")
                .await
                .is_err()
        );
        assert!(store.step_of_transition().await.is_err());
        // Nothing is asked of a Machine that could not be written down.
        assert!(logout(&store).await.is_none());
        let refused = store.put_account_logout(ACCOUNT, &record(4, false)).await;
        assert!(refused.is_err());
        let shown = store.sign_ins_doubt().await.unwrap().unwrap();
        assert!(!shown.to_string().contains("\\\"n\\\""), "{shown}");
        assert!(store.settle_sign_ins(keep, "other").await.is_err());
        let accept = shown["accept"].as_str().unwrap();
        store.settle_sign_ins(keep, accept).await.unwrap();
        drop((store, ledger));

        let (store, ledger) = start(dir).await;
        assert_eq!(
            ledger.read(has::<SignInTables>).unwrap(),
            keep == Keep::Home
        );
        assert!(store.sign_ins_doubt().await.unwrap().is_none());
        let mut expected = all_stages();
        expected[2] = expected[3].clone();
        assert_eq!(stages(&store).await, expected, "{keep:?}");
        let sent = logout(&store).await.unwrap();
        assert_eq!(sent["targets"][0]["dispatched"], true, "{keep:?}");
    }
}

/// Another transition of a Session cannot begin while one is not finished.
#[tokio::test]
async fn a_choice_keeps_one_unfinished_transition_and_names_the_other() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = start(dir).await;
    let before = dir.join("before.sqlite3");
    copy(&store, &before).await;
    let row = |operation| {
        format!(
            "INSERT INTO provider_session_transitions \
             VALUES('owner','{operation}','sess-a','{{}}',FALSE)"
        )
    };
    store.execute_for_test(&row("there")).await.unwrap();
    move_out(dir, &store, &ledger).await.unwrap();
    drop((store, ledger));
    let db = Connection::open(&before).unwrap();
    db.execute_batch(&row("here")).unwrap();
    drop(db);
    put(&before, &dir.join(FILE));
    let (store, _ledger) = start(dir).await;
    let shown = store.sign_ins_doubt().await.unwrap().unwrap();
    assert_eq!(shown["main"]["loses"]["transitions"], json!(["there"]));
    assert_eq!(shown["home"]["loses"]["transitions"], json!(["here"]));
    let accept = shown["accept"].as_str().unwrap();
    store.settle_sign_ins(Keep::Main, accept).await.unwrap();
    assert_eq!(rows(&store).await.transitions.len(), 1);
}

/// A transition is bound in the main Store, and has ended in the ledger.
const RESTORED: Restored<SignInTables> = Restored {
    main: |store| {
        Box::pin(async {
            fill(store).await;
            Ok(())
        })
    },
    later: |tx| {
        let ended = "UPDATE core_sign_ins_transitions SET finished=1 WHERE operation_id='bound'";
        assert_eq!(tx.execute(ended, [])?, 1);
        Ok(())
    },
    // Only the keys of the logouts are its own there: `fence_logouts`.
    also_reads: &["settings"],
    with: || (),
};

#[tokio::test]
async fn a_person_can_always_choose_one_side() {
    a_choice_always_works(&RESTORED).await;
}
