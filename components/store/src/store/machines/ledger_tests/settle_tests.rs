//! A person says which Machines go on. None that a side has revoked comes back.
use serde_json::Value;

use super::*;
use crate::store::ledger_place::{
    Keep,
    choice_tests::{Restored, a_choice_always_works},
};

const FILE: &str = "main.sqlite3";
const ANOTHER_KEY: &str = "ssh-ed25519 Z2FtbWE=";

fn put(from: &Path, to: &Path) {
    // Another file, so that a connection that is not closed yet cannot touch the copy.
    for more in ["", "-wal", "-shm"] {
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

/// A key is replaced only after its revocation, and no clock says for certain which one
/// is the older. The Machine enrols again.
#[tokio::test]
async fn no_key_goes_on_if_both_sides_have_another_one() {
    let both = [Keep::Home, Keep::Main];
    let cases = both.map(|keep| [1_000, 0, -1_000].map(|later| (keep, later)));
    for (keep, enrolled_later_by) in cases.into_iter().flatten() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        restored(dir).await;
        let (store, ledger) = start(dir).await;
        settle(&store, Keep::Home).await.unwrap();
        let token = store.create_machine_enrollment("alpha", "Same", 60).await;
        let token = token.unwrap();
        let enrolled = store.consume_machine_enrollment(&token, NEXT_KEY, ENCRYPTION);
        enrolled.await.unwrap();
        drop((store, ledger));
        let before = rusqlite::Connection::open(dir.join("before.sqlite3")).unwrap();
        let first = "SELECT enrolled_at_ms FROM machines WHERE id='alpha'";
        let first: i64 = before.query_row(first, [], |row| row.get(0)).unwrap();
        drop(before);
        let db = rusqlite::Connection::open(dir.join("home/home.sqlite3")).unwrap();
        let clock = "UPDATE core_machines_rows SET enrolled_at_ms=? WHERE id='alpha'";
        db.execute(clock, [first + enrolled_later_by]).unwrap();
        drop(db);
        put(&dir.join("before.sqlite3"), &dir.join(FILE));
        let (store, _ledger) = start(dir).await;
        let shown = settle(&store, keep).await.unwrap();
        let there = store.machine_public_key("alpha").await.unwrap();
        assert!(there.is_none(), "{keep:?}, {enrolled_later_by}");
        for side in ["main", "home"] {
            let again = shown[side]["loses"]["enrol_again"].to_string();
            assert!(again.contains("alpha"), "{again}");
        }
    }
}

/// The revocation removed the used token, so nothing in the ledger says that it was used.
#[tokio::test]
async fn a_token_that_was_used_before_a_revocation_does_not_come_back() {
    for keep in [Keep::Main, Keep::Home] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let store = main_store(dir).await;
        machines(&store).await;
        // Beta is revoked already.
        let token = store.create_machine_enrollment("beta", "Beta", 60).await;
        let token = token.unwrap();
        let before = dir.join("before.sqlite3");
        let copy = format!("VACUUM INTO '{}'", before.display());
        store.execute_for_test(&copy).await.unwrap();
        let ledger = ledger(dir);
        move_out(&store, &ledger, dir).await.unwrap();
        let enrolled = store.consume_machine_enrollment(&token, NEXT_KEY, ENCRYPTION);
        enrolled.await.unwrap();
        store.revoke_machine("beta").await.unwrap();
        drop((store, ledger));
        put(&before, &dir.join(FILE));
        let (store, _ledger) = start(dir).await;
        settle(&store, keep).await.unwrap();
        let again = store.consume_machine_enrollment(&token, ANOTHER_KEY, ENCRYPTION);
        assert!(again.await.is_err(), "{keep:?}");
        assert!(store.machine_public_key("beta").await.unwrap().is_none());
    }
}

/// Nobody is shown a key, but a choice stands for the ones that were there.
#[tokio::test]
async fn a_choice_is_refused_if_a_key_has_changed() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    restored(dir).await;
    let (store, _ledger) = start(dir).await;
    let shown = store.machines_doubt().await.unwrap().unwrap();
    let db = rusqlite::Connection::open(dir.join("home/home.sqlite3")).unwrap();
    let key = "UPDATE core_machines_rows SET public_key=? WHERE id='gamma'";
    assert_eq!(db.execute(key, [ANOTHER_KEY]).unwrap(), 1);
    let now = store.machines_doubt().await.unwrap().unwrap();
    assert_eq!(now["home"]["rows"], shown["home"]["rows"]);
    let accept = shown["accept"].as_str().unwrap();
    assert!(store.settle_machines(Keep::Home, accept).await.is_err());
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

/// A Machine is revoked and a token used in the ledger only.
const RESTORED: Restored<MachineTables> = Restored {
    main: |store| {
        Box::pin(async {
            machines(store).await;
            Ok(())
        })
    },
    later: |tx| {
        tx.execute_batch(
            "UPDATE core_machines_rows SET status='offline', connection_epoch=NULL,
                 reconnect_deadline_at_ms=NULL, revoked_at_ms=updated_at_ms WHERE id='alpha';
             UPDATE core_machines_tokens SET used_at_ms=created_at_ms;",
        )?;
        Ok(())
    },
    also_reads: &[],
    with: || (),
};

#[tokio::test]
async fn a_person_can_always_choose_one_side_of_the_machines() {
    a_choice_always_works(&RESTORED).await;
}
