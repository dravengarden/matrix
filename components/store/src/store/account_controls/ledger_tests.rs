//! The holds in the ledger answer like the main Store, and every point at which their
//! move can end. What is not known for certain is held.
use std::{
    os::unix::process::ExitStatusExt as _,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use super::{
    Raise, ReadHold as _, StateChange,
    ledger::{HoldTables, Rows},
    test_home::{database, execute, floor, forget_the_move, home, move_out, open},
};
use crate::{
    account_controls::AccountState::{self, Blocked, Ok as Open, VerificationRequired},
    actor_ledger::Ledger,
    ledger_format::HOLDS,
    store::{
        DomainPlace, StorageBackend, Store,
        fixtures::SqliteWriteLatch,
        ledger_place::{Domain as _, has},
        observed_sql as sql,
        preferences::faults::{KILL_AT, failing_at, meanwhile_at},
        storage_contract_tests::{account_controls as controls, claude_restore as restores},
    },
};

mod settle_tests;

const FREE: &str = "free";
const HELD: &str = "held";

async fn main_store(dir: &Path) -> Store {
    let url = format!("sqlite://{}?mode=rwc", dir.join("main.sqlite3").display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    store
}

/// A new Store whose holds are in the ledger.
async fn moved(dir: &Path) -> (Store, Ledger) {
    let (store, ledger) = (main_store(dir).await, open(dir));
    move_out(&store, &ledger, dir).await.unwrap();
    assert_eq!(store.holds_place().await, DomainPlace::Home);
    (store, ledger)
}

async fn signal(store: &Store, account: &str) -> anyhow::Result<bool> {
    let raise = Raise {
        account_id: account,
        owner_user_id: "owner",
        provider_id: "claude-code",
        state: (VerificationRequired, "verification_required", None),
        stop_units: false,
        machines: &["mach-a".to_owned()],
        now_ms: 20,
    };
    store.raise_account_state(&raise).await
}

async fn set(store: &Store, account: &str, state: AccountState) -> anyhow::Result<()> {
    let change = StateChange {
        account_id: account,
        owner_user_id: "owner",
        provider_id: "claude-code",
        state,
        reason: "owner",
        until_ms: Some(77),
        expected_revision: None,
        fence: None,
        now_ms: 10,
    };
    let written = store.set_account_state(&change).await?;
    written.map(drop).ok_or_else(|| anyhow::anyhow!("not set"))
}

/// One account that is released, one that is held with a command owed to its Machine,
/// and a restore that was dealt with.
async fn fill(store: &Store) {
    set(store, FREE, Open).await.unwrap();
    assert!(signal(store, HELD).await.unwrap());
    let machines = ["mach-a".to_owned(), "mach-b".to_owned()];
    let added = store.add_missing_stop_fences(HELD, &machines, 1, 30);
    assert_eq!(added.await.unwrap(), 2);
    let fence = store.account_fences().await.unwrap().remove(0);
    assert!(
        store
            .record_account_fence(&fence, true, "done", 40)
            .await
            .unwrap()
    );
    store
        .execute_for_test(
            "INSERT INTO provider_account_restores VALUES('main',5); \
             INSERT INTO provider_account_unobserved_files VALUES('ledger')",
        )
        .await
        .unwrap();
}

async fn rows(store: &Store) -> Rows {
    HoldTables::read_main(store).await.unwrap()
}

fn rows_of_ledger(dir: &Path) -> Rows {
    let db = rusqlite::Connection::open(database(dir)).unwrap();
    HoldTables::read(&db).unwrap()
}

/// Whether a transaction of another domain in the main Store may use the account.
async fn free_in_main(store: &Store, account: &str) -> bool {
    let StorageBackend::Sqlite(db) = &store.backend else {
        unreachable!()
    };
    let mut tx = sql::begin(&db.pool).await.unwrap();
    let units = tx.hold_shared(account).await.unwrap();
    let blocked = tx.hold(account).await.unwrap().blocked();
    let free = units.refuses_units().is_none();
    assert_eq!(free, matches!(blocked, Ok(false)), "{account}");
    free
}

/// Nobody gets an answer that would open an account, and nothing is stored.
async fn all_closed(store: &Store, why: &str) {
    for account in [FREE, HELD, "unknown"] {
        let read = store.account_control(account).await;
        assert!(read.is_err(), "{why}: {account}");
        assert!(!free_in_main(store, account).await, "{why}: {account}");
        assert!(signal(store, account).await.is_err(), "{why}: {account}");
        assert!(set(store, account, Open).await.is_err(), "{why}: {account}");
    }
    assert!(store.account_controls().await.is_err(), "{why}");
    assert!(store.account_fences().await.is_err(), "{why}");
    let restored = store.hold_claude_after_restore(&[], 50).await;
    assert!(restored.is_err(), "{why}");
}

#[tokio::test]
async fn the_ledger_follows_the_contracts_of_the_main_store() {
    let new = || tempfile::tempdir().unwrap();
    let dir = new();
    let (store, _ledger) = moved(dir.path()).await;
    controls::state_contract(&store).await;
    controls::raise_contract(&store).await;
    let dir = new();
    let (store, _ledger) = moved(dir.path()).await;
    restores::a_restore_holds_every_claude_account_once(&store).await;
    let dir = new();
    let (store, _ledger) = moved(dir.path()).await;
    restores::an_unobserved_file_holds_once(&store).await;
}

#[tokio::test]
async fn the_ledger_stores_what_was_always_stored() {
    let dirs: Vec<_> = (0..4).map(|_| tempfile::tempdir().unwrap()).collect();
    let mut open = Vec::new();
    for dir in &dirs {
        open.push(moved(dir.path()).await);
    }
    let stores: Vec<_> = open.iter().map(|(store, _)| store).collect();
    controls::transitions_as_always(&stores).await;
    // None of it went into the main Store.
    for store in stores {
        let old = "SELECT COUNT(*) FROM provider_account_controls";
        let StorageBackend::Sqlite(db) = &store.backend else {
            unreachable!()
        };
        let count: i64 = sql::query_scalar(old).fetch_one(&db.pool).await.unwrap();
        assert_eq!(count, 0);
    }
}

#[tokio::test]
async fn a_hold_after_a_restore_that_cannot_be_noted_changes_nothing() {
    use crate::file_origin::DataFile;
    let dir = tempfile::tempdir().unwrap();
    let (store, _ledger) = moved(dir.path()).await;
    store.origins().suppose(DataFile::Main, Some(5));
    store.origins().suppose(DataFile::Ledger, None);
    execute(
        dir.path(),
        "CREATE TRIGGER refuse BEFORE INSERT ON provider_account_restores \
         BEGIN SELECT RAISE(ABORT, 'refused'); END",
    );
    let used = [(FREE.to_owned(), "owner".to_owned())];
    let held = || store.hold_claude_after_restore(&used, 2);
    assert!(held().await.is_err());
    assert_eq!(store.account_control(FREE).await.unwrap(), None);
    execute(dir.path(), "DROP TRIGGER refuse");
    assert_eq!(held().await.unwrap(), ["owner"]);
    let control = store.account_control(FREE).await.unwrap().unwrap();
    assert_eq!(control.state, VerificationRequired);
    assert!(held().await.unwrap().is_empty());
}

/// State, reason, end, time and revision, the commands owed and the restores.
#[tokio::test]
async fn the_move_keeps_every_row_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = (main_store(dir).await, open(dir));
    fill(&store).await;
    store
        .execute_for_test(
            "UPDATE provider_account_fences SET detail = 'kept' WHERE machine_id = 'mach-b'",
        )
        .await
        .unwrap();
    let before = rows(&store).await;
    let seen = (
        store.account_controls().await.unwrap(),
        store.account_fences().await.unwrap(),
    );

    // A host that may still activate an older release moves nothing.
    let older = floor(dir, HOLDS - 1);
    let refused = store.move_holds(&home(dir), &ledger, &older).await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("rollback_release_unverified"), "{refused}");
    assert_eq!(store.holds_place().await, DomainPlace::Main);
    assert!(free_in_main(&store, FREE).await);

    move_out(&store, &ledger, dir).await.unwrap();
    assert_eq!(rows_of_ledger(dir), before);
    assert_eq!(rows(&store).await, before);
    let now = (
        store.account_controls().await.unwrap(),
        store.account_fences().await.unwrap(),
    );
    assert_eq!(now, seen);
}

/// A state that this release does not know does not move, so the main Store keeps it
/// and the account stays closed.
#[tokio::test]
async fn an_unknown_state_stays_and_stays_closed() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = (main_store(dir).await, open(dir));
    fill(&store).await;
    let unknown = "PRAGMA ignore_check_constraints = ON; UPDATE provider_account_controls \
                   SET state = 'made_up'; PRAGMA ignore_check_constraints = OFF";
    store.execute_for_test(unknown).await.unwrap();
    assert!(move_out(&store, &ledger, dir).await.is_err());
    assert_eq!(store.holds_place().await, DomainPlace::Main);
    assert!(store.account_controls().await.is_err());
    assert!(store.account_control(FREE).await.is_err());
    assert!(!free_in_main(&store, FREE).await);
}

/// The rows left behind neither open an account nor take a change.
#[tokio::test]
async fn nobody_uses_the_rows_left_behind() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = (main_store(dir).await, open(dir));
    fill(&store).await;
    // Another process that does not look for a ledger.
    let other = main_store(dir).await;
    assert!(free_in_main(&other, FREE).await);
    move_out(&store, &ledger, dir).await.unwrap();
    let left = rows(&store).await;
    // Held after the move, so the old row that says "ok" is wrong.
    assert!(signal(&store, FREE).await.unwrap());

    assert!(!free_in_main(&store, FREE).await);
    assert!(!free_in_main(&other, FREE).await);
    let refused = signal(&other, "new").await.unwrap_err();
    assert!(
        format!("{refused:#}").contains("holds have moved to the Home ledger"),
        "{refused:#}"
    );
    assert!(set(&other, HELD, Open).await.is_err());
    for change in [
        "DELETE FROM provider_account_controls",
        "UPDATE provider_account_fences SET state = 'confirmed'",
        "DELETE FROM provider_account_restores",
        "INSERT INTO provider_account_unobserved_files VALUES('main')",
    ] {
        assert!(other.execute_for_test(change).await.is_err(), "{change}");
    }
    assert_eq!(rows(&store).await, left);
    let held = store.account_control(FREE).await.unwrap().unwrap();
    assert_eq!(held.state, VerificationRequired);
}

/// Missing, damaged, of an older time, or moved only in part.
#[tokio::test]
async fn whatever_cannot_be_read_is_held() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = (main_store(dir).await, open(dir));
    fill(&store).await;
    let place = home(dir);
    let mark = |text: &'static str| {
        let store = &store;
        async move {
            store
                .set_moved_mark::<HoldTables>(Some(text))
                .await
                .unwrap();
        }
    };

    // Between the mark and the end of a move, for whoever asks the main Store.
    assert!(free_in_main(&store, FREE).await);
    mark("moving").await;
    assert!(!free_in_main(&store, FREE).await);
    store.set_moved_mark::<HoldTables>(None).await.unwrap();
    assert!(free_in_main(&store, FREE).await);

    // They left, and this ledger is from before, or there is none.
    mark("moved").await;
    for (why, found) in [("an older ledger", Some(place.clone())), ("no Home", None)] {
        let next = main_store(dir).await;
        next.locate_holds(found).await.unwrap();
        assert_eq!(next.holds_place().await, DomainPlace::Lost, "{why}");
        all_closed(&next, why).await;
    }
    let next = main_store(dir).await;
    let elsewhere = tempfile::tempdir().unwrap();
    let missing = next.locate_holds(Some(elsewhere.path().to_owned()));
    missing.await.unwrap();
    all_closed(&next, "the ledger is missing").await;
    store.set_moved_mark::<HoldTables>(None).await.unwrap();

    move_out(&store, &ledger, dir).await.unwrap();
    // They left, and the ledger is damaged.
    let damaged = tempfile::tempdir().unwrap();
    std::fs::write(
        damaged.path().join("home.sqlite3"),
        b"damaged".repeat(1_000),
    )
    .unwrap();
    let next = main_store(dir).await;
    let located = next.locate_holds(Some(damaged.path().to_owned()));
    located.await.unwrap();
    assert_eq!(next.holds_place().await, DomainPlace::Unreadable);
    all_closed(&next, "a damaged ledger").await;

    // Before the Home is open the holds are read, and none is stored.
    let next = main_store(dir).await;
    next.locate_holds(Some(place)).await.unwrap();
    assert_eq!(next.holds_place().await, DomainPlace::Home);
    assert_eq!(next.account_controls().await.unwrap().len(), 2);
    assert!(signal(&next, FREE).await.is_err());
    next.connect_holds(&ledger).await.unwrap();
    assert!(signal(&next, FREE).await.unwrap());
}

/// Take holds, each of another account, until `enough` with what was confirmed and how
/// many failed.
async fn take_holds(
    store: Store,
    name: &str,
    enough: impl Fn(usize) -> bool,
) -> (Vec<String>, usize) {
    let (mut confirmed, mut failed) = (Vec::new(), 0);
    while !enough(failed) {
        let account = format!("{name}-{}", confirmed.len() + failed);
        match signal(&store, &account).await {
            Ok(written) => {
                assert!(written);
                confirmed.push(account);
            }
            Err(_) => failed += 1,
        }
    }
    (confirmed, failed)
}

/// Every hold whose storing was confirmed is there after the move, whichever process
/// took it. One that was not confirmed is sent again by its Machine.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_hold_is_lost_during_the_move() {
    for round in 0..6 {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let (store, ledger) = (main_store(dir).await, open(dir));
        let over = Arc::new(AtomicBool::new(false));
        let until = Arc::clone(&over);
        let own = take_holds(store.clone(), "own", move |_| until.load(Ordering::SeqCst));
        let own = tokio::spawn(own);
        // Another process, which does not know of the ledger.
        let other = main_store(dir).await;
        let other = tokio::spawn(take_holds(other, "other", |failed| failed == 3));
        tokio::time::sleep(Duration::from_millis(20 + round)).await;
        move_out(&store, &ledger, dir).await.unwrap();
        let (other, _) = other.await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        over.store(true, Ordering::SeqCst);
        let (own, failed) = own.await.unwrap();
        assert_eq!(failed, 0, "the Controller itself waits and stores");
        assert!(!own.is_empty() && !other.is_empty(), "round {round}");
        for account in own.iter().chain(&other) {
            let hold = store.account_control(account).await.unwrap();
            let hold = hold.unwrap_or_else(|| panic!("round {round}: {account} is lost"));
            assert_eq!((hold.state, hold.revision), (VerificationRequired, 1));
        }
        let stored = store.account_controls().await.unwrap().len();
        assert_eq!(stored, own.len() + other.len());
    }
}

#[tokio::test]
async fn a_failed_move_leaves_one_place() {
    for (point, stored) in [
        ("after the mark", false),
        ("before the ledger commit", false),
        ("after the ledger commit", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let (store, ledger) = (main_store(dir).await, open(dir));
        fill(&store).await;
        let main = rows(&store).await;
        let moved = failing_at(point, move_out(&store, &ledger, dir)).await;
        assert_eq!(moved.is_ok(), stored, "{point}");
        let place = store.holds_place().await;
        assert_eq!(place == DomainPlace::Home, stored, "{point}");
        assert_eq!(free_in_main(&store, FREE).await, !stored, "{point}");
        // Whoever has them now also takes a hold, and it goes with the next move.
        set(&store, FREE, Blocked).await.unwrap();
        assert_eq!(rows(&store).await == main, stored, "{point}");
        move_out(&store, &ledger, dir).await.unwrap();
        let hold = store.account_control(FREE).await.unwrap().unwrap();
        assert_eq!((hold.state, hold.revision), (Blocked, 2), "{point}");
    }
}

const DIR: &str = "MATRIX_TEST_HOLDS_DIR";

/// A start that moves the holds.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let dir = std::path::PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let store = main_store(&dir).await;
    store.locate_holds(Some(home(&dir))).await.unwrap();
    let ledger = open(&dir);
    store.connect_holds(&ledger).await.unwrap();
    // A copy that a backup could take just before the commit.
    let (from, to) = (database(&dir), dir.join("just-before"));
    let copy = move || copy(&from, &to);
    let moved = move_out(&store, &ledger, &dir);
    meanwhile_at("before the ledger commit", copy, moved)
        .await
        .unwrap();
}

/// Of a database that is in use.
fn copy(file: &Path, to: &Path) {
    let _ = std::fs::remove_file(to);
    let db = rusqlite::Connection::open(file).unwrap();
    db.execute("VACUUM INTO ?", [to.to_str().unwrap()]).unwrap();
}

/// How a start ends that is killed at `point`.
fn start_killed(dir: &Path, point: &str) -> std::process::ExitStatus {
    let (_, module) = module_path!().split_once("::").unwrap();
    std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(DIR, dir)
        .env(KILL_AT, point)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_move_leaves_all_holds_in_one_place() {
    for (point, stored) in [
        ("after the mark", false),
        ("before the ledger commit", false),
        ("after the ledger commit", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let first = main_store(dir).await;
        fill(&first).await;
        let main = rows(&first).await;
        for kill_at in [point, "never"] {
            let status = start_killed(dir, kill_at);
            let killed = kill_at != "never";
            assert_eq!(status.signal(), killed.then_some(9), "{point}: {status}");
            assert_eq!(status.success(), !killed, "{point}: {status}");
            // Until a start has found out where they are, every account is held.
            assert!(!free_in_main(&first, FREE).await, "{point}");
            assert_eq!(rows(&first).await, main, "{point}");
            let there = rows_of_ledger(dir) == main;
            assert_eq!(there, stored || !killed, "{point}");
            if killed {
                let next = main_store(dir).await;
                next.locate_holds(Some(home(dir))).await.unwrap();
                let expected = if stored {
                    DomainPlace::Home
                } else {
                    DomainPlace::Main
                };
                assert_eq!(next.holds_place().await, expected, "{point}");
                let held = next.account_control(HELD).await.unwrap().unwrap();
                assert_eq!(held.state, VerificationRequired, "{point}");
                assert_eq!(free_in_main(&next, FREE).await, !stored, "{point}");
            }
        }
    }
}

/// The move is committed, the process ends before the main Store says so, and the ledger
/// comes back from just before the commit. Nothing was stored in the ledger until then,
/// and nothing changed the old rows, so those have every hold.
#[tokio::test(flavor = "multi_thread")]
async fn an_older_ledger_after_a_kill_loses_no_hold() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let first = main_store(dir).await;
    fill(&first).await;
    let before = rows(&first).await;
    let status = start_killed(dir, "after the ledger commit");
    assert_eq!(status.signal(), Some(9), "{status}");
    assert_eq!(rows_of_ledger(dir), before);
    no_change_in_main(&first, "after the kill").await;
    for more in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{more}", database(dir).display()));
    }
    std::fs::copy(dir.join("just-before"), database(dir)).unwrap();

    let next = main_store(dir).await;
    next.locate_holds(Some(home(dir))).await.unwrap();
    assert_eq!(next.holds_place().await, DomainPlace::Main);
    assert_eq!(rows(&next).await, before);
    let held = next.account_control(HELD).await.unwrap().unwrap();
    assert_eq!(held.state, VerificationRequired);
    // They are the current ones, so a new hold is stored there and moves with them.
    assert!(signal(&next, FREE).await.unwrap());
    let ledger = open(dir);
    next.connect_holds(&ledger).await.unwrap();
    move_out(&next, &ledger, dir).await.unwrap();
    for account in [FREE, HELD] {
        let held = next.account_control(account).await.unwrap().unwrap();
        assert_eq!(held.state, VerificationRequired, "{account}");
    }
}

/// The ledger has them, and the main Store cannot say so. Nothing is stored in the
/// ledger before that is noted: until the next start every account is held.
#[tokio::test]
async fn nothing_reaches_the_ledger_before_the_move_is_noted() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = (main_store(dir).await, open(dir));
    fill(&store).await;
    let before = rows(&store).await;
    let moved = failing_at("before the end is noted", move_out(&store, &ledger, dir));
    moved.await.unwrap_err();
    assert_eq!(store.holds_place().await, DomainPlace::Lost);
    all_closed(&store, "not noted").await;
    assert_eq!(rows_of_ledger(dir), before);
    let next = main_store(dir).await;
    next.locate_holds(Some(home(dir))).await.unwrap();
    next.connect_holds(&ledger).await.unwrap();
    assert_eq!(next.holds_place().await, DomainPlace::Home);
    assert!(signal(&next, FREE).await.unwrap());
}

fn mark_in(dir: &Path) -> Option<String> {
    use rusqlite::OptionalExtension as _;
    let db = rusqlite::Connection::open(dir.join("main.sqlite3")).unwrap();
    let mark = "SELECT request_hash FROM agent_api_operations
        WHERE owner_user_id='matrix.moved' AND operation_id='holds'";
    let mark = db.query_row(mark, [], |row| row.get(0)).optional();
    mark.unwrap()
}

/// A start writes the mark and the guards of a restored main Store in one commit. Before
/// it nobody sees the mark, and with it nobody changes an old row.
#[tokio::test]
async fn a_found_mark_is_never_there_without_its_guards() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = (main_store(dir).await, open(dir));
    fill(&store).await;
    move_out(&store, &ledger, dir).await.unwrap();
    drop(store);
    let moved = mark_in(dir).unwrap();
    let moving = moved.replace("moved:", "moving:");
    // A copy from during the move, and one from before it.
    for (before, after, place) in [
        (Some(&moving), &*moved, DomainPlace::Home),
        (None, "unreadable", DomainPlace::Lost),
    ] {
        forget_the_move(dir);
        let next = main_store(dir).await;
        next.set_moved_mark::<HoldTables>(before.map(String::as_str))
            .await
            .unwrap();
        let locate = || next.locate_holds(Some(home(dir)));
        let point = "between the found mark and its guards";
        failing_at(point, locate()).await.unwrap_err();
        assert_eq!(mark_in(dir).as_ref(), before, "{after}");
        let (at, expected) = (dir.to_owned(), before.cloned());
        let unseen = move || assert_eq!(mark_in(&at), expected);
        let at = dir.to_owned();
        let guarded = move || {
            let db = rusqlite::Connection::open(at.join("main.sqlite3")).unwrap();
            let change = "UPDATE provider_account_controls SET state='ok'";
            let refused = db.execute(change, []).unwrap_err().to_string();
            assert!(refused.contains("holds have moved"), "{refused}");
        };
        let located = meanwhile_at(point, unseen, locate());
        located.await.unwrap();
        assert_eq!(mark_in(dir).as_deref(), Some(after));
        assert_eq!(next.holds_place().await, place, "{after}");
        forget_the_move(dir);
        next.set_moved_mark::<HoldTables>(before.map(String::as_str))
            .await
            .unwrap();
        let located = meanwhile_at("after the found mark", guarded, locate());
        located.await.unwrap();
    }
}

async fn no_change_in_main(other: &Store, why: &str) {
    for change in [
        "DELETE FROM provider_account_controls",
        "UPDATE provider_account_fences SET state = 'confirmed'",
        "DELETE FROM provider_account_restores",
        "INSERT INTO provider_account_unobserved_files VALUES('main')",
    ] {
        let refused = other.execute_for_test(change).await.unwrap_err();
        let refused = format!("{refused:#}");
        assert!(refused.contains("holds have moved"), "{why}: {refused}");
    }
    assert!(signal(other, "new").await.is_err(), "{why}");
    assert!(set(other, HELD, Open).await.is_err(), "{why}");
}

/// A restored main Store knows neither the move nor the guard. A start that finds holds
/// in the ledger, or cannot tell, gives it both. It does not know either whether those
/// are of the last move, so every account is held.
#[tokio::test]
async fn a_restored_main_store_takes_no_change_of_the_old_holds() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = (main_store(dir).await, open(dir));
    fill(&store).await;
    store.connect_holds(&ledger).await.unwrap();
    move_out(&store, &ledger, dir).await.unwrap();
    drop(store);
    let damaged = tempfile::tempdir().unwrap();
    let file = damaged.path().join("home.sqlite3");
    std::fs::write(&file, b"damaged".repeat(1_000)).unwrap();
    for (why, found, place) in [
        ("in the ledger", home(dir), DomainPlace::Lost),
        (
            "unreadable",
            damaged.path().to_owned(),
            DomainPlace::Unreadable,
        ),
    ] {
        forget_the_move(dir);
        // A process that does not look for a ledger.
        let other = main_store(dir).await;
        let next = main_store(dir).await;
        next.locate_holds(Some(found)).await.unwrap();
        assert_eq!(next.holds_place().await, place, "{why}");
        no_change_in_main(&other, why).await;
        no_change_in_main(&next, why).await;
        assert!(!free_in_main(&other, FREE).await, "{why}");
        all_closed(&next, why).await;
    }
}

/// One start could not read the ledger, and the main Store says nothing of a move. It can
/// be a copy from before one, so no ledger without the holds opens an account: not a
/// new one, not one from before the move, and not a missing one. Only a person does.
#[tokio::test]
async fn after_a_ledger_that_could_not_be_read_only_a_person_opens_the_accounts() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = main_store(dir).await;
    fill(&store).await;
    drop(open(dir));
    let elsewhere = tempfile::tempdir().unwrap();
    let elsewhere = elsewhere.path().to_owned();
    let file = elsewhere.join("home.sqlite3");
    std::fs::write(&file, b"damaged".repeat(1_000)).unwrap();
    let next = main_store(dir).await;
    next.locate_holds(Some(elsewhere.clone())).await.unwrap();
    all_closed(&next, "damaged").await;
    std::fs::remove_file(&file).unwrap();
    let next = main_store(dir).await;
    next.locate_holds(Some(elsewhere)).await.unwrap();
    assert_eq!(next.holds_place().await, DomainPlace::Lost);
    all_closed(&next, "gone").await;

    // Without the table, and then with it: the same start finds a readable ledger.
    let says = |ledger: &Ledger| ledger.read(has::<HoldTables>).unwrap();
    for prepared in [false, true] {
        let ledger = open(dir);
        if prepared {
            ledger.install_core::<HoldTables>().unwrap();
        }
        assert!(!says(&ledger));
        for _ in 0..2 {
            let next = main_store(dir).await;
            next.locate_holds(Some(home(dir))).await.unwrap();
            assert_eq!(next.holds_place().await, DomainPlace::Lost);
            all_closed(&next, "a readable ledger without them").await;
            assert_eq!(mark_in(dir).as_deref(), Some("unreadable"));
        }
    }
    let next = main_store(dir).await;
    next.locate_holds(Some(home(dir))).await.unwrap();
    // Nobody but a person ends the doubt. See `settle_tests`.
    assert!(next.holds_doubt().await.unwrap().is_some());
}

/// In the same process: the ledger can be read again, and it has no holds.
#[tokio::test]
async fn a_later_look_at_another_ledger_opens_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = main_store(dir).await;
    fill(&store).await;
    std::fs::create_dir_all(home(dir)).unwrap();
    std::fs::write(database(dir), b"damaged".repeat(1_000)).unwrap();
    store.locate_holds(Some(home(dir))).await.unwrap();
    all_closed(&store, "damaged").await;
    std::fs::remove_file(database(dir)).unwrap();
    drop(open(dir));
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    all_closed(&store, "another ledger").await;
}

/// A refused move leaves no trace in the main Store, not even a guard.
#[tokio::test]
async fn a_refused_move_installs_no_guard() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = (main_store(dir).await, open(dir));
    let older = floor(dir, HOLDS - 1);
    let refused = store.move_holds(&home(dir), &ledger, &older).await;
    assert_eq!(
        refused.unwrap_err().to_string(),
        "rollback_release_unverified"
    );
    let db = rusqlite::Connection::open(dir.join("main.sqlite3")).unwrap();
    let guards = "SELECT count(*) FROM sqlite_schema WHERE type='trigger'
        AND name GLOB 'provider_account_*_moved_*'";
    let guards: i64 = db.query_row(guards, [], |row| row.get(0)).unwrap();
    assert_eq!(guards, 0);
}

/// Whoever read the holds before sees every later change, from before its commit on.
#[tokio::test]
async fn a_change_of_a_hold_shows_before_it_is_committed() {
    let (main, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (moved, _ledger) = moved(home.path()).await;
    for store in [main_store(main.path()).await, moved.clone()] {
        let machines = ["mach-a".to_owned()];
        let mut seen = store.admission_seen().unwrap();
        let mut changed = |store: &Store| {
            let now = store.admission_seen().unwrap();
            assert_ne!(std::mem::replace(&mut seen, now), now);
            assert_eq!(store.admission_seen().unwrap(), now);
        };
        set(&store, HELD, Blocked).await.unwrap();
        changed(&store);
        signal(&store, FREE).await.unwrap();
        changed(&store);
        let control = store.account_control(HELD).await.unwrap().unwrap();
        store.put_back_account_control(&control).await.unwrap();
        changed(&store);
        (store.add_missing_stop_fences(HELD, &machines, 1, 30).await).unwrap();
        changed(&store);
        for fence in store.account_fences().await.unwrap() {
            (store.record_account_fence(&fence, true, "", 40).await).unwrap();
            changed(&store);
        }
        store.hold_claude_after_restore(&[], 50).await.unwrap();
        changed(&store);
    }
    // Somebody decides by the holds, so the change cannot be committed yet.
    let before = moved.admission_seen();
    let deciding = moved.moved.hold_changes.read().await;
    let mut change = Box::pin(set(&moved, HELD, Open));
    let early = tokio::time::timeout(Duration::from_millis(100), &mut change).await;
    assert!(early.is_err());
    assert_eq!(moved.admission_seen(), None);
    drop(deciding);
    change.await.unwrap();
    assert!(moved.admission_seen().is_some() && moved.admission_seen() != before);
}

/// A caller who leaves during the commit takes nothing back, so the change still shows.
#[tokio::test]
async fn a_change_of_a_hold_shows_until_its_commit_is_over() {
    let (main, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (moved, _ledger) = moved(home.path()).await;
    for store in [main_store(main.path()).await, moved] {
        set(&store, FREE, Open).await.unwrap();
        assert!(signal(&store, HELD).await.unwrap());
        let known = ["mach-a".to_owned()];
        (store.add_missing_stop_fences(HELD, &known, 1, 30).await).unwrap();
        let machines = ["mach-c".to_owned()];
        let mut fence = store.account_fences().await.unwrap();
        fence.retain(|fence| fence.state == crate::account_controls::FenceState::Pending);
        let mut lost = store.account_control(FREE).await.unwrap().unwrap();
        lost.account_id = "lost".into();
        let writers: [(&str, futures::future::BoxFuture<'_, anyhow::Result<()>>); 5] = [
            ("set", Box::pin(set(&store, FREE, Blocked))),
            (
                "raise",
                Box::pin(async { signal(&store, "raised").await.map(drop) }),
            ),
            ("put back", Box::pin(store.put_back_account_control(&lost))),
            (
                "fence",
                Box::pin(async {
                    let sent = store.record_account_fence(&fence[0], true, "", 40).await?;
                    anyhow::ensure!(sent, "no such fence");
                    Ok(())
                }),
            ),
            (
                "missing",
                Box::pin(async {
                    let added = store
                        .add_missing_stop_fences(HELD, &machines, 1, 30)
                        .await?;
                    anyhow::ensure!(added == 1, "added {added}");
                    Ok(())
                }),
            ),
        ];
        for (name, writer) in writers {
            let before = (
                store.account_controls().await.unwrap(),
                store.account_fences().await.unwrap(),
            );
            let commit = SqliteWriteLatch::new("finish");
            let mut writer = Box::pin(commit.scope(writer));
            tokio::select! {
                biased;
                () = commit.reached() => {}
                done = &mut writer => panic!("{name} committed by itself: {done:?}"),
            }
            drop(writer);
            tokio::time::sleep(Duration::from_millis(20)).await;
            assert_eq!(store.admission_seen(), None, "{name}");
            commit.release();
            let over = async {
                while store.admission_seen().is_none() {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(5), over)
                .await
                .unwrap();
            let after = (
                store.account_controls().await.unwrap(),
                store.account_fences().await.unwrap(),
            );
            assert_ne!(before, after, "{name}");
        }
    }
}
