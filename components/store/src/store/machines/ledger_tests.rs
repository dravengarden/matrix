//! The registry in the ledger answers like the main Store, and every point at which
//! its move can end. All keys are made up.
use std::{
    os::unix::process::ExitStatusExt as _,
    path::{Path, PathBuf},
};

use super::{
    contract_tests::same_answers,
    ledger::{MachineTables, Rows},
};
use crate::{
    actor_ledger::{HomeWriter, Ledger, RecoveryEvidence, Startup},
    ledger_format::MACHINES,
    store::{
        DomainPlace, Store,
        ledger_place::{Domain as _, LedgerUnavailable},
        preferences::faults::{KILL_AT, failing_at, meanwhile_at},
    },
};

mod settle_tests;

const KEY: &str = "ssh-ed25519 YWxwaGE=";
const NEXT_KEY: &str = "ssh-ed25519 YmV0YQ==";
/// The public key of the X25519 base point.
const ENCRYPTION: &str = "CQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

async fn main_store(dir: &Path) -> Store {
    let url = format!("sqlite://{}?mode=rwc", dir.join("main.sqlite3").display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    store
}

fn ledger(dir: &Path) -> Ledger {
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    Ledger::start(HomeWriter::open(&home, 10, 1 << 20, Startup::Live, evidence).unwrap())
}

fn floor(dir: &Path, reader: u32) -> PathBuf {
    let path = dir.join("floor.json");
    let text = serde_json::json!({"schema": 1, "readerSchema": reader}).to_string();
    std::fs::write(&path, text).unwrap();
    path
}

async fn move_out(store: &Store, ledger: &Ledger, dir: &Path) -> anyhow::Result<()> {
    let floor = floor(dir, MACHINES);
    store.move_machines(&dir.join("home"), ledger, &floor).await
}

/// One Machine that is connected, one that is revoked, and an open token, which is
/// returned.
async fn machines(store: &Store) -> String {
    for id in ["alpha", "beta"] {
        let token = store.create_machine_enrollment(id, "Same", 60).await;
        let token = token.unwrap();
        let enrolled = store.consume_machine_enrollment(&token, KEY, ENCRYPTION);
        enrolled.await.unwrap();
        connect(store, id, "one").await.unwrap();
    }
    store.revoke_machine("beta").await.unwrap();
    let open = store.create_machine_enrollment("gamma", "Gamma", 60);
    open.await.unwrap()
}

async fn connect(store: &Store, id: &str, epoch: &str) -> anyhow::Result<()> {
    let inventory = serde_json::json!({"text": "\"é", "list": [1, 2.5]});
    store
        .machine_connected(
            id,
            KEY,
            epoch,
            "linux",
            "x86_64",
            "outbound_wss",
            &inventory,
        )
        .await
}

async fn rows(store: &Store) -> Rows {
    MachineTables::read_main(store).await.unwrap()
}

fn rows_of_ledger(dir: &Path) -> Rows {
    let db = rusqlite::Connection::open(dir.join("home/home.sqlite3")).unwrap();
    MachineTables::read(&db).unwrap()
}

#[tokio::test]
async fn the_ledger_answers_like_the_main_store() {
    let dir = tempfile::tempdir().unwrap();
    let (store, ledger) = (main_store(dir.path()).await, ledger(dir.path()));
    let before = rows(&store).await;
    move_out(&store, &ledger, dir.path()).await.unwrap();
    same_answers(&store, Some(&dir.path().join("home"))).await;
    assert!(rows(&store).await == before, "the main Store was changed");
}

#[tokio::test]
async fn the_move_keeps_every_row_and_open_token() {
    let dir = tempfile::tempdir().unwrap();
    let (store, ledger) = (main_store(dir.path()).await, ledger(dir.path()));
    let token = machines(&store).await;
    let before = rows(&store).await;
    let listed = serde_json::to_string(&store.list_machines().await.unwrap()).unwrap();

    // A host that may still activate an older release moves nothing.
    let older = floor(dir.path(), MACHINES - 1);
    let home = dir.path().join("home");
    let refused = store.move_machines(&home, &ledger, &older).await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("rollback_release_unverified"));
    assert_eq!(store.machines_place().await, DomainPlace::Main);
    connect(&store, "alpha", "one").await.unwrap();
    let again = rows(&store).await;
    assert!(again != before);

    move_out(&store, &ledger, dir.path()).await.unwrap();
    assert!(rows_of_ledger(dir.path()) == again);
    let moved = serde_json::to_string(&store.list_machines().await.unwrap()).unwrap();
    let untimed = |text: &str| {
        let mut all: serde_json::Value = serde_json::from_str(text).unwrap();
        for machine in all.as_array_mut().unwrap() {
            machine["last_seen_at_ms"].take();
        }
        all
    };
    assert_eq!(untimed(&moved), untimed(&listed));
    let current = store.machine_connection_is_current("alpha", "one").await;
    assert!(current.unwrap(), "the connection goes on");

    // The token of before enrols once.
    let enrol = || store.consume_machine_enrollment(&token, NEXT_KEY, ENCRYPTION);
    assert_eq!(enrol().await.unwrap().id, "gamma");
    assert!(enrol().await.is_err());
}

/// The old rows cannot admit, revoke or lock a Machine again.
#[tokio::test]
async fn nobody_uses_the_rows_left_behind() {
    let dir = tempfile::tempdir().unwrap();
    let (store, ledger) = (main_store(dir.path()).await, ledger(dir.path()));
    let token = machines(&store).await;
    move_out(&store, &ledger, dir.path()).await.unwrap();
    let left = rows(&store).await;

    // Another process that does not look for a ledger, such as the command line.
    let other = main_store(dir.path()).await;
    let refusals = [
        other.revoke_machine("alpha").await.err(),
        other
            .create_machine_enrollment("new", "New", 60)
            .await
            .err(),
        other.cancel_machine_enrollment(&token).await.err(),
        other
            .consume_machine_enrollment(&token, NEXT_KEY, ENCRYPTION)
            .await
            .err(),
        connect(&other, "alpha", "two").await.err(),
        // How the accounts and the plugins lock a Machine.
        other
            .execute_for_test("UPDATE machines SET id=id WHERE id='alpha'")
            .await
            .err(),
    ];
    for refused in refusals {
        let refused = format!("{:#}", refused.expect("a refusal"));
        assert!(
            refused.contains("machines have moved to the Home ledger"),
            "{refused}"
        );
        assert!(!refused.contains(&token) && !refused.contains(KEY));
    }
    assert!(rows(&store).await == left);
    store.revoke_machine("alpha").await.unwrap();
    assert!(rows(&store).await == left);
}

/// What cannot be read is not taken for a Machine that is allowed, or for none.
#[tokio::test]
async fn a_lost_or_unreadable_ledger_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let (store, ledger) = (main_store(dir.path()).await, ledger(dir.path()));
    let token = machines(&store).await;
    move_out(&store, &ledger, dir.path()).await.unwrap();
    let (home, floor) = (dir.path().join("home"), dir.path().join("floor.json"));
    // Beside the open ledger, so that only a reader by its path sees it.
    let aside = home.join("aside");
    std::fs::create_dir(&aside).unwrap();
    let swap = |from: &Path, to: &Path| {
        for name in ["home.sqlite3", "home.sqlite3-wal", "home.sqlite3-shm"] {
            let _ = std::fs::rename(from.join(name), to.join(name));
        }
    };

    let all_refuse = |next: Store| {
        let token = token.clone();
        async move {
            assert!(next.machine_public_key("alpha").await.is_err());
            assert!(next.machine_encryption_public_key("alpha").await.is_err());
            assert!(next.list_machines().await.is_err());
            assert!(next.machine_inventory("alpha").await.is_err());
            assert!(next.stable_machine_rows().await.is_err());
            assert!(next.card_machine_keys(true).await.is_err());
            let current = next.machine_connection_is_current("alpha", "one").await;
            assert!(current.is_err());
            assert!(next.machine_seen("alpha", "one", None).await.is_err());
            assert!(connect(&next, "alpha", "two").await.is_err());
            assert!(next.create_machine_enrollment("n", "N", 60).await.is_err());
            let enrolled = next.consume_machine_enrollment(&token, NEXT_KEY, ENCRYPTION);
            assert!(enrolled.await.is_err());
            next.revoke_machine("alpha").await.unwrap_err()
        }
    };

    // Without a Home.
    let next = main_store(dir.path()).await;
    next.locate_machines(None, Some(&floor)).await.unwrap();
    assert_eq!(next.machines_place().await, DomainPlace::Lost);
    all_refuse(next).await;

    swap(&home, &aside);
    std::fs::write(home.join("home.sqlite3"), b"damaged".repeat(1_000)).unwrap();
    let next = main_store(dir.path()).await;
    let located = next.locate_machines(Some(home.clone()), Some(&floor));
    located.await.unwrap();
    assert_eq!(next.machines_place().await, DomainPlace::Unreadable);
    let error = all_refuse(next).await;
    assert!(error.is::<LedgerUnavailable>(), "{error:#}");

    // Before the Home is open the rows can be read, and not written.
    swap(&aside, &home);
    let next = main_store(dir.path()).await;
    let located = next.locate_machines(Some(home), Some(&floor));
    located.await.unwrap();
    let key = next.machine_public_key("alpha").await.unwrap();
    assert!(key.is_some_and(|key| key == KEY));
    assert!(next.revoke_machine("alpha").await.is_err());
    next.connect_machines(&ledger).await.unwrap();
    next.revoke_machine("alpha").await.unwrap();
    assert!(next.machine_public_key("alpha").await.unwrap().is_none());
}

/// Two uses of one token at the same time enrol one Machine.
#[tokio::test(flavor = "multi_thread")]
async fn a_token_is_used_once() {
    let dir = tempfile::tempdir().unwrap();
    let (store, ledger) = (main_store(dir.path()).await, ledger(dir.path()));
    let token = machines(&store).await;
    move_out(&store, &ledger, dir.path()).await.unwrap();
    let enrol = |key| store.consume_machine_enrollment(&token, key, ENCRYPTION);
    let (one, two) = tokio::join!(enrol(KEY), enrol(NEXT_KEY));
    assert!(one.is_ok() ^ two.is_ok());
    let expected = if one.is_ok() { KEY } else { NEXT_KEY };
    let key = store.machine_public_key("gamma").await.unwrap();
    assert!(key.is_some_and(|key| key == expected));
}

#[tokio::test]
async fn a_failed_move_leaves_all_or_nothing() {
    for (point, stored) in [
        ("after the mark", false),
        ("before the ledger commit", false),
        ("after the ledger commit", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (store, ledger) = (main_store(dir.path()).await, ledger(dir.path()));
        machines(&store).await;
        let main = rows(&store).await;
        let moved = failing_at(point, move_out(&store, &ledger, dir.path())).await;
        assert_eq!(moved.is_ok(), stored, "{point}");
        let place = store.machines_place().await;
        assert_eq!(place == DomainPlace::Home, stored, "{point}");
        // Whoever has them now also serves a change.
        store.revoke_machine("alpha").await.unwrap();
        assert_eq!(rows(&store).await == main, stored, "{point}");
        move_out(&store, &ledger, dir.path()).await.unwrap();
        let key = store.machine_public_key("alpha").await.unwrap();
        assert!(key.is_none(), "{point}");
    }
}

const DIR: &str = "MATRIX_TEST_MACHINES_DIR";

/// A start that moves the Machines.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let store = main_store(&dir).await;
    let floor = floor(&dir, MACHINES);
    let located = store.locate_machines(Some(dir.join("home")), Some(&floor));
    located.await.unwrap();
    let ledger = ledger(&dir);
    store.connect_machines(&ledger).await.unwrap();
    move_out(&store, &ledger, &dir).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_move_leaves_all_machines_or_none() {
    let (_, module) = module_path!().split_once("::").unwrap();
    for (point, stored) in [
        ("after the mark", false),
        ("before the ledger commit", false),
        ("after the ledger commit", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let first = main_store(dir.path()).await;
        machines(&first).await;
        let main = rows(&first).await;
        for kill_at in [point, "never"] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([&format!("{module}::child"), "--exact", "--ignored"])
                .env(DIR, dir.path())
                .env(KILL_AT, kill_at)
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            let killed = kill_at != "never";
            assert_eq!(status.signal(), killed.then_some(9), "{point}: {status}");
            assert_eq!(status.success(), !killed, "{point}: {status}");
            assert!(rows(&first).await == main, "{point}");
            let there = rows_of_ledger(dir.path()) == main;
            assert_eq!(there, stored || !killed, "{point}");
        }
    }
}

const GUARDS: &str = "FROM sqlite_schema WHERE type='trigger' AND name GLOB '*_moved_*'
    AND tbl_name IN ('machines','machine_enrollment_tokens')";

/// A main Store from before the move has neither the mark nor the guard. A start that
/// finds Machines in the ledger, or cannot tell after a move was possible, gives it both.
/// It does not know whether those are of the last move, so no Machine is allowed.
#[tokio::test]
async fn a_restored_main_store_takes_no_change_of_the_old_machines() {
    let dir = tempfile::tempdir().unwrap();
    let (store, ledger) = (main_store(dir.path()).await, ledger(dir.path()));
    let token = machines(&store).await;
    move_out(&store, &ledger, dir.path()).await.unwrap();
    drop(store);
    let floor = dir.path().join("floor.json");
    let damaged = tempfile::tempdir().unwrap();
    let file = damaged.path().join("home.sqlite3");
    std::fs::write(&file, b"damaged".repeat(1_000)).unwrap();
    let home = dir.path().join("home");
    for (found, place) in [
        (home, DomainPlace::Lost),
        (damaged.path().to_owned(), DomainPlace::Unreadable),
    ] {
        {
            let db = rusqlite::Connection::open(dir.path().join("main.sqlite3")).unwrap();
            let mut names = db.prepare(&format!("SELECT name {GUARDS}")).unwrap();
            let names = names.query_map([], |row| row.get::<_, String>(0)).unwrap();
            let names: Vec<_> = names.map(Result::unwrap).collect();
            assert_eq!(names.len(), 6, "{place:?}");
            for name in names {
                db.execute_batch(&format!("DROP TRIGGER {name}")).unwrap();
            }
            let mark = "DELETE FROM agent_api_operations WHERE owner_user_id='matrix.moved'";
            db.execute(mark, []).unwrap();
        }
        // A process that does not look for a ledger.
        let other = main_store(dir.path()).await;
        let next = main_store(dir.path()).await;
        let located = next.locate_machines(Some(found), Some(&floor));
        located.await.unwrap();
        assert_eq!(next.machines_place().await, place);
        assert!(next.machine_public_key("alpha").await.is_err());
        for change in [
            "UPDATE machines SET display_name='other'",
            "DELETE FROM machines",
            "DELETE FROM machine_enrollment_tokens",
        ] {
            let refused = other.execute_for_test(change).await.unwrap_err();
            let refused = format!("{refused:#}");
            assert!(refused.contains("have moved"), "{place:?}: {refused}");
        }
        let enrolled = other.consume_machine_enrollment(&token, NEXT_KEY, ENCRYPTION);
        assert!(enrolled.await.is_err(), "{place:?}");
        assert!(other.revoke_machine("alpha").await.is_err(), "{place:?}");
        assert!(connect(&other, "alpha", "two").await.is_err(), "{place:?}");
        let token = other.create_machine_enrollment("n", "N", 60).await;
        assert!(token.is_err(), "{place:?}");
    }
}

/// A revoked Machine stays revoked, whatever ledger is found after one could not be read,
/// or after a kill between the commit of the move and its mark in the main Store.
#[tokio::test]
async fn no_other_ledger_brings_a_revoked_machine_back() {
    let dir = tempfile::tempdir().unwrap();
    let (store, ledger) = (main_store(dir.path()).await, ledger(dir.path()));
    machines(&store).await;
    let home = dir.path().join("home");
    let floor = dir.path().join("floor.json");
    let old = dir.path().join("just-before");
    let copy = {
        let (from, to) = (home.join("home.sqlite3"), old.clone());
        move || {
            let db = rusqlite::Connection::open(&from).unwrap();
            db.execute("VACUUM INTO ?", [to.to_str().unwrap()]).unwrap();
        }
    };
    let before = dir.path().join("before.sqlite3");
    store
        .execute_for_test(&format!("VACUUM INTO '{}'", before.display()))
        .await
        .unwrap();
    store.revoke_machine("alpha").await.unwrap();
    let main = rows(&store).await;
    let moved = move_out(&store, &ledger, dir.path());
    let moved = meanwhile_at("before the ledger commit", copy, moved);
    failing_at("before the end is noted", moved)
        .await
        .unwrap_err();
    assert_eq!(store.machines_place().await, DomainPlace::Lost);
    assert!(store.machine_public_key("alpha").await.is_err());
    drop((store, ledger));
    let put = |file: &Path, to: &Path| {
        for more in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{more}", to.display()));
        }
        std::fs::copy(file, to).unwrap();
    };
    put(&old, &home.join("home.sqlite3"));
    let next = main_store(dir.path()).await;
    let located = next.locate_machines(Some(home.clone()), Some(&floor));
    located.await.unwrap();
    assert_eq!(next.machines_place().await, DomainPlace::Main);
    assert!(rows(&next).await == main);
    assert!(next.machine_public_key("alpha").await.unwrap().is_none());
    drop(next);

    // A main Store from before the move and the revocation, and a damaged ledger.
    put(&before, &dir.path().join("main.sqlite3"));
    let file = home.join("home.sqlite3");
    let _ = std::fs::remove_file(&file);
    std::fs::write(&file, b"damaged".repeat(1_000)).unwrap();
    for place in [DomainPlace::Unreadable, DomainPlace::Lost] {
        let next = main_store(dir.path()).await;
        let located = next.locate_machines(Some(home.clone()), Some(&floor));
        located.await.unwrap();
        assert_eq!(next.machines_place().await, place);
        assert!(next.machine_public_key("alpha").await.is_err());
        // A readable ledger, which is not the one of the move.
        put(&old, &file);
    }
}

/// A refused move leaves no trace in the main Store, not even a guard.
#[tokio::test]
async fn a_refused_move_installs_no_guard() {
    let dir = tempfile::tempdir().unwrap();
    let (store, ledger) = (main_store(dir.path()).await, ledger(dir.path()));
    let older = floor(dir.path(), MACHINES - 1);
    let home = dir.path().join("home");
    let refused = store.move_machines(&home, &ledger, &older);
    assert_eq!(
        refused.await.unwrap_err().to_string(),
        "rollback_release_unverified"
    );
    let db = rusqlite::Connection::open(dir.path().join("main.sqlite3")).unwrap();
    let guards = format!("SELECT count(*) {GUARDS}");
    let guards: i64 = db.query_row(&guards, [], |row| row.get(0)).unwrap();
    assert_eq!(guards, 0);
}
