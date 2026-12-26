//! A person says which holds go on. No choice, and no crash during one, opens an account.
use serde_json::Value;

use super::*;
use crate::{
    account_controls::{
        Control, FenceState,
        claude_hold::{self, RESTORED},
        fence_revision,
    },
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    file_origin::{Origins, SNAPSHOT_ID},
    provider_account::AccountFenceAction,
    store::ledger_place::{
        Keep, Settle,
        choice_tests::{Restored, a_choice_always_works},
        has,
    },
};

/// The owner blocks it in the main Store and releases it in the ledger.
const BLOCKED: &str = "blocked";
/// Not of Claude, and nobody ever held it.
const OTHER: &str = "other";

fn used() -> Vec<(String, String)> {
    vec![("used".to_owned(), "owner".to_owned())]
}

fn put(from: &Path, to: &Path) {
    // Another file, so that a connection that is not closed yet cannot touch the copy.
    for more in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{more}", to.display()));
    }
    std::fs::copy(from, to).unwrap();
}

/// A main Store from before the move. Since then the owner has blocked `FREE` and
/// released `BLOCKED`.
async fn restored(dir: &Path) {
    let store = main_store(dir).await;
    fill(&store).await;
    set(&store, BLOCKED, Blocked).await.unwrap();
    let other = StateChange {
        account_id: OTHER,
        owner_user_id: "owner",
        provider_id: "codex",
        state: Open,
        reason: "",
        until_ms: None,
        expected_revision: None,
        fence: None,
        now_ms: 10,
    };
    store.set_account_state(&other).await.unwrap().unwrap();
    let before = dir.join("before.sqlite3");
    let copy = format!("VACUUM INTO '{}'", before.display());
    store.execute_for_test(&copy).await.unwrap();
    let ledger = open(dir);
    move_out(&store, &ledger, dir).await.unwrap();
    set(&store, FREE, Blocked).await.unwrap();
    set(&store, BLOCKED, Open).await.unwrap();
    drop((store, ledger));
    put(&before, &dir.join("main.sqlite3"));
}

/// Like a start. The place is in doubt.
async fn start(dir: &Path) -> (Store, Ledger) {
    let store = main_store(dir).await;
    store.locate_holds(Some(home(dir))).await.unwrap();
    let ledger = open(dir);
    let _ = store.connect_holds(&ledger).await;
    (store, ledger)
}

async fn choice(store: &Store) -> Value {
    store.holds_doubt().await.unwrap().unwrap()
}

async fn settle(store: &Store, keep: Keep) -> anyhow::Result<()> {
    let shown = choice(store).await;
    let accept = shown["accept"].as_str().unwrap();
    store.settle_holds(keep, accept, &used(), 60).await
}

fn of<'a>(all: &'a [Control], account: &str) -> &'a Control {
    all.iter().find(|one| one.account_id == account).unwrap()
}

/// The stricter state of both sides, and every Claude account is held.
async fn all_held(store: &Store) {
    let all = store.account_controls().await.unwrap();
    assert_eq!(of(&all, FREE).state, Blocked);
    assert_eq!(of(&all, BLOCKED).state, Blocked);
    assert_eq!(of(&all, "used").reason, RESTORED);
    assert_eq!(of(&all, OTHER).state, Open);
    for one in all.iter().filter(|one| one.provider_id == "claude-code") {
        assert!(
            one.state.severity() >= VerificationRequired.severity(),
            "{one:?}"
        );
    }
    let fences = store.account_fences().await.unwrap();
    assert_eq!(fences.len(), 2);
}

#[tokio::test]
async fn either_choice_keeps_the_stricter_state_and_holds_every_claude_account() {
    for keep in [Keep::Main, Keep::Home] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        restored(dir).await;
        let (store, ledger) = start(dir).await;
        all_closed(&store, "two times").await;
        let shown = choice(&store).await;
        let released = |side: &str| shown[side]["loses"]["released_accounts"].to_string();
        assert!(released("main").contains(BLOCKED), "{shown}");
        assert!(released("home").contains(FREE), "{shown}");
        let refused = store.settle_holds(keep, "other", &used(), 60).await;
        assert!(refused.unwrap_err().to_string().contains("look at them"));
        all_closed(&store, "refused").await;

        settle(&store, keep).await.unwrap();
        all_held(&store).await;
        assert!(store.holds_doubt().await.unwrap().is_none());
        store
            .settle_holds(keep, "again", &used(), 60)
            .await
            .unwrap_err();
        drop((store, ledger));

        // The next start needs no answer, and only the owner releases an account.
        let (store, ledger) = start(dir).await;
        let place = match keep {
            Keep::Main => DomainPlace::Main,
            Keep::Home => DomainPlace::Home,
        };
        assert_eq!(store.holds_place().await, place);
        assert_eq!(ledger.read(has::<HoldTables>).unwrap(), keep == Keep::Home);
        all_held(&store).await;
        assert_eq!(free_in_main(&store, OTHER).await, keep == Keep::Main);
        set(&store, "used", Open).await.unwrap();
        // The holds can move again, or are where they were.
        move_out(&store, &ledger, dir).await.unwrap();
        assert_eq!(store.holds_place().await, DomainPlace::Home);
        let control = store.account_control("used").await.unwrap().unwrap();
        assert_eq!(control.state, Open);
    }
}

#[tokio::test]
async fn without_its_ledger_only_the_main_store_can_go_on() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = (main_store(dir).await, open(dir));
    fill(&store).await;
    move_out(&store, &ledger, dir).await.unwrap();
    drop((store, ledger));
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    let file = elsewhere.join("home.sqlite3");
    std::fs::write(&file, b"damaged".repeat(1_000)).unwrap();
    let store = main_store(dir).await;
    store.locate_holds(Some(elsewhere.clone())).await.unwrap();
    // The file is there, and nobody knows what is in it.
    let shown = choice(&store).await;
    assert!(shown.get("accept").is_none(), "{shown}");
    assert!(shown["next"].is_string(), "{shown}");
    for keep in [Keep::Main, Keep::Home] {
        let refused = store.settle_holds(keep, "", &used(), 60).await;
        refused.unwrap_err();
    }
    all_closed(&store, "damaged").await;

    std::fs::remove_file(&file).unwrap();
    let store = main_store(dir).await;
    store.locate_holds(Some(elsewhere.clone())).await.unwrap();
    assert!(choice(&store).await["home"].is_null());
    settle(&store, Keep::Home).await.unwrap_err();
    all_closed(&store, "gone").await;
    settle(&store, Keep::Main).await.unwrap();
    let all = store.account_controls().await.unwrap();
    assert_eq!(of(&all, FREE).reason, RESTORED);
    assert_eq!(of(&all, "used").reason, RESTORED);
    let next = main_store(dir).await;
    next.locate_holds(Some(elsewhere.clone())).await.unwrap();
    assert_eq!(next.holds_place().await, DomainPlace::Main);
}

const DIR: &str = "MATRIX_TEST_SETTLED_HOLDS_DIR";
const KEEP: &str = "MATRIX_TEST_SETTLED_HOLDS_KEEP";

/// A start in which a person chooses.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let dir = std::path::PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let keep = match std::env::var(KEEP).unwrap().as_str() {
        "main" => Keep::Main,
        _ => Keep::Home,
    };
    let (store, _ledger) = start(&dir).await;
    settle(&store, keep).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kill_during_a_choice_opens_no_account() {
    let (_, module) = module_path!().split_once("::").unwrap();
    for (keep, point, settled) in [
        ("main", "before the settled rows", false),
        ("main", "after the settled rows", false),
        ("main", "after the ledger commit", false),
        ("home", "after the ledger commit", false),
        ("home", "between the found mark and its guards", false),
        ("home", "after the found mark", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        restored(dir).await;
        // This start leaves the mark of the doubt, so the points below are of the choice.
        drop(start(dir).await);
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([&format!("{module}::child"), "--exact", "--ignored"])
            .env(DIR, dir)
            .env(KEEP, keep)
            .env(KILL_AT, point)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.signal(), Some(9), "{keep}, {point}: {status}");
        let (store, _ledger) = start(dir).await;
        if !settled {
            all_closed(&store, point).await;
            let keep = match store.holds_doubt().await.unwrap().unwrap()["home"] {
                Value::Null => Keep::Main,
                _ if keep == "main" => Keep::Main,
                _ => Keep::Home,
            };
            settle(&store, keep).await.unwrap();
        }
        all_held(&store).await;
    }
}

/// A start of the Controller that keeps count of the starts of the ledger.
async fn start_counted(dir: &Path, startup: Startup) -> (Store, Ledger) {
    let store = main_store(dir).await;
    store.locate_holds(Some(home(dir))).await.unwrap();
    let ledger = open_counted(dir, startup);
    let _ = store.connect_holds(&ledger).await;
    (store, ledger)
}

fn open_counted(dir: &Path, startup: Startup) -> Ledger {
    let origins = Origins::default();
    std::fs::create_dir_all(home(dir)).unwrap();
    origins.locate(home(dir));
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let writer =
        HomeWriter::open_observed(&home(dir), 10, 1 << 20, startup, evidence, Some(&origins));
    Ledger::start(writer.unwrap())
}

/// The holds are in the ledger, which was blocked `FREE` since the returned backup.
async fn with_backup(dir: &Path) -> std::path::PathBuf {
    let (store, ledger) = start_counted(dir, Startup::Live).await;
    fill(&store).await;
    move_out(&store, &ledger, dir).await.unwrap();
    let old = dir.join("old.sqlite3");
    let db = rusqlite::Connection::open(database(dir)).unwrap();
    db.execute("VACUUM INTO ?", [old.to_str().unwrap()])
        .unwrap();
    drop(db);
    let db = rusqlite::Connection::open(&old).unwrap();
    db.pragma_update(None, "application_id", SNAPSHOT_ID)
        .unwrap();
    set(&store, FREE, Blocked).await.unwrap();
    old
}

const RESTORE: Startup = Startup::Restore { epoch_floor: 1 };

/// The same move, but the copy does not know the block.
#[tokio::test]
async fn a_backup_put_in_place_during_a_start_opens_no_account() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let old = with_backup(dir).await;
    let store = main_store(dir).await;
    store.locate_holds(Some(home(dir))).await.unwrap();
    assert_eq!(store.holds_place().await, DomainPlace::Home);
    put(&old, &database(dir));
    all_closed(&store, "before the Home opens").await;
    let ledger = open_counted(dir, RESTORE);
    assert!(store.connect_holds(&ledger).await.is_err());
    all_closed(&store, "with the open Home").await;
    assert_eq!(store.holds_place().await, DomainPlace::Lost);
    settle(&store, Keep::Home).await.unwrap();
    let free = store.account_control(FREE).await.unwrap().unwrap();
    assert_eq!(free.reason, RESTORED);
}

/// The main Store has the mark of this move already, which must not end the doubt.
#[tokio::test]
async fn a_choice_of_the_same_move_that_breaks_off_opens_no_account() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let old = with_backup(dir).await;
    put(&old, &database(dir));
    let (store, ledger) = start_counted(dir, RESTORE).await;
    let mark = store.moved_mark::<HoldTables>().await.unwrap().unwrap();
    assert!(mark.starts_with("moved:"), "{mark}");
    let broken = failing_at("after the ledger commit", settle(&store, Keep::Home)).await;
    assert!(broken.is_err());
    all_closed(&store, "broken off").await;
    drop((store, ledger));
    let (store, ledger) = start_counted(dir, Startup::Live).await;
    all_closed(&store, "the next start").await;
    settle(&store, Keep::Home).await.unwrap();
    drop((store, ledger));
    let (store, _ledger) = start_counted(dir, Startup::Live).await;
    assert_eq!(store.holds_place().await, DomainPlace::Home);
}

/// Set a state and command the Machine, which confirms it if `done`.
async fn command(store: &Store, account: &str, machine: &str, to: AccountState, done: bool) {
    let action = match to {
        Open => AccountFenceAction::Admit,
        _ => AccountFenceAction::Stop,
    };
    let change = StateChange {
        account_id: account,
        owner_user_id: "owner",
        provider_id: "codex",
        state: to,
        reason: "",
        until_ms: None,
        expected_revision: None,
        fence: Some((action, &[machine.to_owned()])),
        now_ms: 10,
    };
    store.set_account_state(&change).await.unwrap().unwrap();
    let fences = store.account_fences().await.unwrap();
    let fence = fences
        .iter()
        .find(|one| one.account_id == account && one.machine_id == machine);
    if done {
        let recorded = store.record_account_fence(fence.unwrap(), true, "done", 20);
        assert!(recorded.await.unwrap());
    }
}

/// A main Store from before `later`, which happened in the ledger.
async fn restored_before(dir: &Path, first: AccountState, later: &[(&str, AccountState, bool)]) {
    let store = main_store(dir).await;
    command(&store, OTHER, "mach-a", first, true).await;
    let before = dir.join("before.sqlite3");
    let copy = format!("VACUUM INTO '{}'", before.display());
    store.execute_for_test(&copy).await.unwrap();
    let ledger = open(dir);
    move_out(&store, &ledger, dir).await.unwrap();
    for (machine, state, done) in later {
        command(&store, OTHER, machine, *state, *done).await;
    }
    drop((store, ledger));
    put(&before, &dir.join("main.sqlite3"));
}

/// The Machine has admitted the account after the Stop that one side still has, and
/// refuses that one. So it gets a later one, also a Machine that only one side knows.
#[tokio::test]
async fn a_blocked_account_is_stopped_after_everything_that_a_machine_got() {
    for keep in [Keep::Main, Keep::Home] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let later = [("mach-a", Open, true), ("mach-b", Open, true)];
        restored_before(dir, Blocked, &later).await;
        let (store, _ledger) = start(dir).await;
        settle(&store, keep).await.unwrap();
        let control = store.account_control(OTHER).await.unwrap().unwrap();
        assert_eq!(control.state, Blocked);
        let fences = store.account_fences().await.unwrap();
        assert_eq!(fences.len(), 2, "{keep:?}");
        for fence in &fences {
            assert_eq!(fence.action, AccountFenceAction::Stop, "{keep:?}");
            assert_eq!(fence.state, FenceState::Pending, "{keep:?}");
            // The ledger has given out 3.
            let revision = fence_revision(fence, control.revision).unwrap();
            assert!(revision > 3, "{keep:?}: {revision}");
        }
    }
}

/// The state is the same on both sides, but a command of the ledger is not carried out.
#[tokio::test]
async fn a_choice_names_the_commands_that_it_drops() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    restored_before(dir, Open, &[("mach-b", Open, false)]).await;
    let (store, _ledger) = start(dir).await;
    let shown = choice(&store).await;
    let dropped = serde_json::json!([{"account": OTHER, "machine": "mach-b",
        "action": "admit", "state": "pending", "instead": null}]);
    assert_eq!(shown["main"]["loses"]["commands"], dropped, "{shown}");
    assert_eq!(shown["home"]["loses"]["commands"], serde_json::json!([]));
}

/// The reason is not shown, but the person has seen another one's rows.
#[tokio::test]
async fn a_choice_is_refused_if_anything_has_changed() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    restored(dir).await;
    let (store, _ledger) = start(dir).await;
    let shown = choice(&store).await;
    execute(dir, "UPDATE provider_account_controls SET reason='another'");
    let now = choice(&store).await;
    assert_eq!(now["home"]["rows"], shown["home"]["rows"]);
    let accept = shown["accept"].as_str().unwrap();
    let refused = store.settle_holds(Keep::Home, accept, &used(), 60).await;
    assert!(refused.unwrap_err().to_string().contains("look at them"));
}

/// Somebody decides by a hold while a choice comes that is not wanted any more.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_choice_blocks_nobody() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, _ledger) = moved(dir).await;
    let stay = store.stay::<HoldTables>().await.unwrap();
    let late = store.clone();
    let late = tokio::spawn(async move { late.settle_holds(Keep::Main, "", &[], 60).await });
    let wait = Duration::from_secs(20);
    let waits = async {
        while HoldTables::place(&store).source().is_some() {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    tokio::time::timeout(wait, waits).await.unwrap();
    let decides = tokio::time::timeout(wait, store.moved.hold_changes.read()).await;
    assert!(decides.is_ok(), "both wait for each other");
    drop((decides, stay));
    assert!(late.await.unwrap().is_err());
}

/// The generation of the move is the same, but the copy does not know the block.
#[tokio::test]
async fn an_older_ledger_of_the_same_move_opens_no_account() {
    for backup in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let (store, ledger) = start_counted(dir, Startup::Live).await;
        fill(&store).await;
        move_out(&store, &ledger, dir).await.unwrap();
        let old = dir.join("old.sqlite3");
        let db = rusqlite::Connection::open(database(dir)).unwrap();
        db.execute("VACUUM INTO ?", [old.to_str().unwrap()])
            .unwrap();
        drop(db);
        drop((store, ledger));
        let (store, ledger) = start_counted(dir, Startup::Live).await;
        assert_eq!(store.holds_place().await, DomainPlace::Home, "a start");
        set(&store, FREE, Blocked).await.unwrap();
        drop((store, ledger));
        let mut startup = Startup::Live;
        if backup {
            let db = rusqlite::Connection::open(&old).unwrap();
            db.pragma_update(None, "application_id", SNAPSHOT_ID)
                .unwrap();
            startup = Startup::Restore { epoch_floor: 1 };
        }
        put(&old, &database(dir));

        // Also before the Home opens, and at each start until a person has chosen.
        let store = main_store(dir).await;
        store.locate_holds(Some(home(dir))).await.unwrap();
        all_closed(&store, "before the Home opens").await;
        drop(store);
        drop(start_counted(dir, startup).await);
        let (store, ledger) = start_counted(dir, Startup::Live).await;
        all_closed(&store, "the next start").await;
        assert!(store.return_holds().await.is_err());
        settle(&store, Keep::Home).await.unwrap();
        drop((store, ledger));
        let (store, _ledger) = start_counted(dir, Startup::Live).await;
        assert_eq!(store.holds_place().await, DomainPlace::Home, "settled");
        let free = store.account_control(FREE).await.unwrap().unwrap();
        assert_eq!(free.reason, RESTORED);
    }
}

/// The file is replaced after a start has found the ledger of the move.
#[tokio::test]
async fn another_ledger_in_its_place_opens_no_account() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = (main_store(dir).await, open(dir));
    fill(&store).await;
    move_out(&store, &ledger, dir).await.unwrap();
    drop((store, ledger));
    let store = main_store(dir).await;
    store.locate_holds(Some(home(dir))).await.unwrap();
    let free = store.account_control(FREE).await.unwrap().unwrap();
    assert_eq!(free.state, Open);
    let db = rusqlite::Connection::open(database(dir)).unwrap();
    db.execute("UPDATE core_holds_moved SET generation='another'", [])
        .unwrap();
    drop(db);
    all_closed(&store, "before the Home opens").await;
    let connected = store.connect_holds(&open(dir)).await;
    assert!(connected.is_err());
    all_closed(&store, "with the open Home").await;
    assert_eq!(store.holds_place().await, DomainPlace::Lost);
}

/// The owner has blocked an account in the ledger only.
const BLOCKED_LATER: Restored<HoldTables> = Restored {
    main: |store| Box::pin(set(store, FREE, Open)),
    later: |tx| {
        let blocked = "UPDATE core_holds_controls SET state='blocked', revision=revision+1";
        tx.execute(blocked, [])?;
        Ok(())
    },
    also_reads: &[],
    with: <<HoldTables as Settle>::With>::none,
};

#[tokio::test]
async fn a_person_can_always_choose_one_side_of_the_holds() {
    a_choice_always_works(&BLOCKED_LATER).await;
}

async fn for_return(dir: &Path) -> (Store, Ledger) {
    let store = main_store(dir).await;
    fill(&store).await;
    let ledger = open(dir);
    move_out(&store, &ledger, dir).await.unwrap();
    set(&store, FREE, Blocked).await.unwrap();
    set(&store, "unknown", AccountState::UnknownRefusal)
        .await
        .unwrap();
    execute(dir, "UPDATE provider_account_restores SET epoch=8");
    (store, ledger)
}

#[tokio::test]
async fn holds_return_exact_rows_and_only_from_connected_home() {
    use std::os::unix::fs::PermissionsExt as _;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (store, ledger) = for_return(dir).await;
    let expected = rows_of_ledger(dir);
    assert_ne!(rows(&store).await, expected);
    drop((store, ledger));
    let store = main_store(dir).await;
    store.locate_holds(Some(home(dir))).await.unwrap();
    assert!(store.return_holds().await.is_err());
    let writer = open(dir);
    store.connect_holds(&writer).await.unwrap();
    store.return_holds().await.unwrap();
    assert_eq!(store.holds_place().await, DomainPlace::Main);
    assert_eq!(rows(&store).await, expected);
    assert!(!free_in_main(&store, FREE).await);
    assert_eq!(
        store
            .account_control("unknown")
            .await
            .unwrap()
            .unwrap()
            .state,
        AccountState::UnknownRefusal
    );
    let path = std::fs::read_dir(home(dir).join("before-choices"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    let saved: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert!(saved["main"].is_object() && saved["home"].is_object());
    assert_ne!(saved["main"], saved["home"]);
    move_out(&store, &writer, dir).await.unwrap();
    assert_eq!(rows_of_ledger(dir), expected);
}

#[tokio::test]
async fn holds_return_after_choice_over_older_main() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    restored(dir).await;
    let (store, _ledger) = start(dir).await;
    assert!(store.return_holds().await.is_err());
    settle(&store, Keep::Home).await.unwrap();
    let selected = rows_of_ledger(dir);
    store.return_holds().await.unwrap();
    all_held(&store).await;
    assert_eq!(rows(&store).await, selected);
}

#[tokio::test]
async fn holds_return_refuses_a_restored_file_after_connect() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (store, _ledger) = for_return(dir).await;
    let main = rows(&store).await;
    execute(
        dir,
        "CREATE TABLE snapshot_origin(id TEXT NOT NULL,taken_at_ms INTEGER NOT NULL)",
    );
    assert!(store.return_holds().await.is_err());
    assert_eq!(rows(&store).await, main);
    assert!(!free_in_main(&store, FREE).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn holds_return_keeps_both_blocks_through_the_commit() {
    use crate::store::preferences::faults::meanwhile_at;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (store, _ledger) = for_return(dir).await;
    let other = main_store(dir).await;
    let reader = store.clone();
    let checked = Arc::new(AtomicBool::new(false));
    let seen = checked.clone();
    let check = move || {
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                assert!(
                    tokio::time::timeout(Duration::from_millis(20), reader.account_control(FREE))
                        .await
                        .is_err()
                );
                assert!(!free_in_main(&other, FREE).await);
                seen.store(true, Ordering::SeqCst);
            });
        });
    };
    meanwhile_at("after the main commit", check, store.return_holds())
        .await
        .unwrap();
    assert!(checked.load(Ordering::SeqCst));
    assert_eq!(
        store.account_control(FREE).await.unwrap().unwrap().state,
        Blocked
    );
}

#[tokio::test]
#[ignore = "child for the interrupted hold return"]
async fn return_child() {
    let dir = std::path::PathBuf::from(std::env::var_os(DIR).unwrap());
    let (store, _ledger) = start(&dir).await;
    store.return_holds().await.unwrap();
}

fn kill_return(dir: &Path, point: &str) {
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::return_child"), "--exact", "--ignored"])
        .env(DIR, dir)
        .env(KILL_AT, point)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9), "{point}: {status}");
}

#[tokio::test(flavor = "multi_thread")]
async fn holds_return_reopens_after_each_kill() {
    for point in [
        "return copy saved",
        "return mark removed",
        "return rows fenced",
        "after the main commit",
        "return ledger cleared",
        "after the ledger commit",
        "before the end is noted",
        "between the last marks",
        "after the end is noted",
        "returned hold rows",
        "return observations cleared",
        "return restore written",
        "return unknown written",
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (store, writer) = for_return(dir).await;
        let expected = rows_of_ledger(dir);
        drop((store, writer));
        kill_return(dir, point);
        let (store, _writer) = start(dir).await;
        assert_eq!(
            store.account_control(FREE).await.unwrap().unwrap().state,
            Blocked,
            "{point}"
        );
        if store.holds_place().await == DomainPlace::Home {
            assert_eq!(rows_of_ledger(dir), expected, "{point}");
            store.return_holds().await.unwrap();
        }
        assert_eq!(store.holds_place().await, DomainPlace::Main, "{point}");
        assert_eq!(rows(&store).await, expected, "{point}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn holds_return_preserves_a_stronger_main_and_missing_stop() {
    for point in [
        "return protection requested",
        "return copy saved",
        "inside strengthened holds",
        "return protection committed",
        "after the main commit",
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let store = main_store(dir).await;
        fill(&store).await;
        set(&store, BLOCKED, Blocked).await.unwrap();
        let ledger = open(dir);
        move_out(&store, &ledger, dir).await.unwrap();
        set(&store, BLOCKED, Open).await.unwrap();
        set(&store, FREE, Blocked).await.unwrap();
        execute(
            dir,
            "DELETE FROM provider_account_fences WHERE state='pending'",
        );
        drop((store, ledger));
        kill_return(dir, point);
        let (store, _writer) = start(dir).await;
        for id in [FREE, BLOCKED] {
            assert_eq!(
                store.account_control(id).await.unwrap().unwrap().state,
                Blocked,
                "{point}"
            );
        }
        if store.holds_place().await == DomainPlace::Home {
            store.return_holds().await.unwrap();
        }
        for id in [FREE, BLOCKED] {
            assert!(!free_in_main(&store, id).await);
        }
        let fences = store.account_fences().await.unwrap();
        assert_eq!(fences.len(), 2);
        assert!(fences.iter().any(|f| f.state == FenceState::Pending));
    }
}

#[tokio::test]
async fn holds_return_orders_the_stop_after_a_newer_admit() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = main_store(dir).await;
    command(&store, OTHER, "mach-a", Blocked, true).await;
    let ledger = open(dir);
    move_out(&store, &ledger, dir).await.unwrap();
    command(&store, OTHER, "mach-a", Open, true).await;
    let admitted = store
        .account_control(OTHER)
        .await
        .unwrap()
        .unwrap()
        .revision;
    store.return_holds().await.unwrap();
    let control = store.account_control(OTHER).await.unwrap().unwrap();
    assert_eq!(control.state, Blocked);
    let fences = store.account_fences().await.unwrap();
    assert_eq!(fences.len(), 1);
    let fence = &fences[0];
    assert_eq!(fence.action, AccountFenceAction::Stop);
    assert_eq!(fence.state, FenceState::Pending);
    assert!(fence_revision(fence, control.revision).unwrap() > u64::try_from(admitted).unwrap());
}

async fn equal_holds(state: AccountState, a: &str, b: &str, expected: &str) {
    for (main, home) in [(a, b), (b, a)] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let store = main_store(dir).await;
        let mut change = StateChange {
            account_id: OTHER,
            owner_user_id: "owner",
            provider_id: "claude-code",
            state,
            reason: main,
            until_ms: (state == AccountState::RateLimited).then_some(90),
            expected_revision: None,
            fence: None,
            now_ms: 10,
        };
        store.set_account_state(&change).await.unwrap().unwrap();
        let ledger = open(dir);
        move_out(&store, &ledger, dir).await.unwrap();
        change.reason = home;
        change.now_ms = 20;
        change.until_ms = (state == AccountState::RateLimited).then_some(70);
        let before = store.set_account_state(&change).await.unwrap().unwrap();
        store.return_holds().await.unwrap();
        if claude_hold::rejected_login(&before).is_some() {
            // A newer login was seen before the return, but the release arrives afterwards.
            change.state = Open;
            change.reason = claude_hold::SIGNED_IN_AGAIN;
            change.expected_revision = Some(before.revision);
            assert!(store.set_account_state(&change).await.unwrap().is_none());
        }
        let held = store.account_control(OTHER).await.unwrap().unwrap();
        assert_eq!(held.state, state);
        // release_renewed_logins only considers accounts with a matching rejection.
        assert_eq!(claude_hold::rejected_login(&held), None);
        assert_eq!(held.reason, expected);
        assert_eq!(
            held.until_ms,
            (state == AccountState::RateLimited).then_some(90)
        );
    }
}

#[tokio::test]
async fn holds_return_equal_restored() {
    equal_holds(
        VerificationRequired,
        RESTORED,
        &claude_hold::login_reason("mach-a", 1),
        RESTORED,
    )
    .await;
}

#[tokio::test]
async fn holds_return_equal_manual() {
    equal_holds(
        VerificationRequired,
        "account_on_hold",
        &claude_hold::login_reason("mach-a", 1),
        "account_on_hold",
    )
    .await;
}

#[tokio::test]
async fn holds_return_equal_unknown() {
    equal_holds(
        VerificationRequired,
        claude_hold::UNKNOWN_LOGIN,
        &claude_hold::login_reason("mach-a", 1),
        claude_hold::UNKNOWN_LOGIN,
    )
    .await;
}

#[tokio::test]
async fn holds_return_equal_generation() {
    equal_holds(
        VerificationRequired,
        &claude_hold::login_reason("mach-a", 1),
        &claude_hold::login_reason("mach-a", 2),
        claude_hold::UNKNOWN_LOGIN,
    )
    .await;
}

#[tokio::test]
async fn holds_return_equal_machine() {
    equal_holds(
        VerificationRequired,
        &claude_hold::login_reason("mach-a", 1),
        &claude_hold::login_reason("mach-b", 1),
        claude_hold::UNKNOWN_LOGIN,
    )
    .await;
}

#[tokio::test]
async fn holds_return_equal_groups() {
    use crate::account_controls::{CLAUDE_GPT_GROUP, GEMINI_GROUP, rate_limit_reason};
    equal_holds(
        AccountState::RateLimited,
        &rate_limit_reason(Some(GEMINI_GROUP)),
        &rate_limit_reason(Some(CLAUDE_GPT_GROUP)),
        &rate_limit_reason(None),
    )
    .await;
}
