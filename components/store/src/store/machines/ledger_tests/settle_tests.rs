//! A person says which Machines go on. None that a side has revoked comes back.
use serde_json::Value;

use super::*;
use crate::store::ledger_place::Keep;

const FILE: &str = "main.sqlite3";

fn put(from: &Path, to: &Path) {
    for more in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{more}", to.display()));
    }
    std::fs::copy(from, to).unwrap();
}

/// A main Store from before the move. Only the ledger knows that alpha was revoked and
/// gamma enrolled, and only the main Store that delta was revoked. Also the token.
async fn restored(dir: &Path) -> String {
    let store = main_store(dir).await;
    let token = machines(&store).await;
    let delta = store.create_machine_enrollment("delta", "Delta", 60).await;
    let delta = delta.unwrap();
    let enrolled = store.consume_machine_enrollment(&delta, KEY, ENCRYPTION);
    enrolled.await.unwrap();
    let before = dir.join("before.sqlite3");
    let copy = format!("VACUUM INTO '{}'", before.display());
    store.execute_for_test(&copy).await.unwrap();
    let ledger = ledger(dir);
    move_out(&store, &ledger, dir).await.unwrap();
    store.revoke_machine("alpha").await.unwrap();
    let enrolled = store.consume_machine_enrollment(&token, NEXT_KEY, ENCRYPTION);
    enrolled.await.unwrap();
    drop((store, ledger));
    put(&before, &dir.join(FILE));
    main_store(dir).await.revoke_machine("delta").await.unwrap();
    token
}

async fn start(dir: &Path) -> (Store, Ledger) {
    let store = main_store(dir).await;
    let floor = floor(dir, MACHINES);
    let located = store.locate_machines(Some(dir.join("home")), Some(&floor));
    located.await.unwrap();
    let ledger = ledger(dir);
    let _ = store.connect_machines(&ledger).await;
    (store, ledger)
}

async fn settle(store: &Store, keep: Keep) -> anyhow::Result<Value> {
    let shown = store.machines_doubt().await.unwrap().unwrap();
    let accept = shown["accept"].as_str().unwrap();
    store.settle_machines(keep, accept).await?;
    Ok(shown)
}

/// What holds after every choice.
async fn none_is_back(store: &Store, token: &str) {
    for id in ["alpha", "beta", "delta"] {
        assert!(
            store.machine_public_key(id).await.unwrap().is_none(),
            "{id}"
        );
        assert!(connect(store, id, "two").await.is_err(), "{id}");
    }
    let again = store.consume_machine_enrollment(token, KEY, ENCRYPTION);
    assert!(again.await.is_err());
}

#[tokio::test]
async fn either_choice_keeps_every_revocation_and_used_token() {
    for keep in [Keep::Main, Keep::Home] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let token = restored(dir).await;
        let (store, ledger) = start(dir).await;
        assert_eq!(store.machines_place().await, DomainPlace::Lost);
        assert!(store.settle_machines(keep, "other").await.is_err());
        assert!(store.list_machines().await.is_err());
        let shown = settle(&store, keep).await.unwrap();
        let hash = crate::digest::hex_sha256(token.as_bytes());
        let text = shown.to_string();
        for secret in [KEY, NEXT_KEY, ENCRYPTION, &token, &hash] {
            assert!(!text.contains(secret));
        }
        let lost = shown["main"]["loses"]["machines"].to_string();
        assert!(lost.contains("gamma"), "{lost}");
        none_is_back(&store, &token).await;
        let gamma = store.machine_public_key("gamma").await.unwrap();
        assert_eq!(gamma.is_some(), keep == Keep::Home);
        drop((store, ledger));

        let (store, _ledger) = start(dir).await;
        let place = match keep {
            Keep::Main => DomainPlace::Main,
            Keep::Home => DomainPlace::Home,
        };
        assert_eq!(store.machines_place().await, place);
        assert!(store.machines_doubt().await.unwrap().is_none());
        none_is_back(&store, &token).await;
        // The registry works again.
        let token = store.create_machine_enrollment("new", "New", 60).await;
        let token = token.unwrap();
        let enrolled = store.consume_machine_enrollment(&token, KEY, ENCRYPTION);
        enrolled.await.unwrap();
    }
}

/// A key is replaced only after its revocation. The side that has the older one does not
/// know of it.
#[tokio::test]
async fn an_older_key_is_a_revoked_one() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    restored(dir).await;
    let (store, ledger) = start(dir).await;
    settle(&store, Keep::Home).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let token = store.create_machine_enrollment("alpha", "Same", 60).await;
    let token = token.unwrap();
    let enrolled = store.consume_machine_enrollment(&token, NEXT_KEY, ENCRYPTION);
    enrolled.await.unwrap();
    drop((store, ledger));
    for (keep, key) in [(Keep::Home, Some(NEXT_KEY)), (Keep::Main, None)] {
        put(&dir.join("before.sqlite3"), &dir.join(FILE));
        let (store, _ledger) = start(dir).await;
        settle(&store, keep).await.unwrap();
        let there = store.machine_public_key("alpha").await.unwrap();
        assert!(there.as_deref() == key, "{keep:?}");
    }
}

#[tokio::test]
async fn a_choice_that_breaks_off_brings_no_machine_back() {
    for (keep, point) in [
        (Keep::Main, "before the settled rows"),
        (Keep::Main, "after the settled rows"),
        (Keep::Main, "after the ledger commit"),
        (Keep::Home, "after the ledger commit"),
        (Keep::Home, "between the found mark and its guards"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let token = restored(dir).await;
        let (store, ledger) = start(dir).await;
        let broken = failing_at(point, settle(&store, keep)).await;
        assert!(broken.is_err(), "{point}");
        assert!(store.list_machines().await.is_err(), "{point}");
        drop((store, ledger));
        let (store, _ledger) = start(dir).await;
        assert_eq!(store.machines_place().await, DomainPlace::Lost, "{point}");
        settle(&store, keep).await.unwrap();
        none_is_back(&store, &token).await;
    }
}

/// The generation of the move is the same, but the backup does not know the revocation.
#[tokio::test]
async fn an_older_ledger_of_the_same_move_brings_no_machine_back() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = (main_store(dir).await, ledger(dir));
    machines(&store).await;
    move_out(&store, &ledger, dir).await.unwrap();
    let (file, old) = (dir.join("home/home.sqlite3"), dir.join("old.sqlite3"));
    let db = rusqlite::Connection::open(&file).unwrap();
    db.execute("VACUUM INTO ?", [old.to_str().unwrap()])
        .unwrap();
    drop(db);
    let db = rusqlite::Connection::open(&old).unwrap();
    db.pragma_update(None, "application_id", crate::file_origin::SNAPSHOT_ID)
        .unwrap();
    drop(db);
    store.revoke_machine("alpha").await.unwrap();
    drop((store, ledger));
    put(&old, &file);
    let store = main_store(dir).await;
    let floor = floor(dir, MACHINES);
    let located = store.locate_machines(Some(dir.join("home")), Some(&floor));
    located.await.unwrap();
    assert_eq!(store.machines_place().await, DomainPlace::Lost);
    assert!(store.machine_public_key("alpha").await.is_err());
    assert!(connect(&store, "alpha", "two").await.is_err());
    assert!(store.machines_doubt().await.unwrap().is_some());
}
