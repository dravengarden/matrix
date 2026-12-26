//! A person says which holds go on. No choice, and no crash during one, opens an account.
use serde_json::Value;

use super::*;
use crate::{
    account_controls::{Control, claude_hold::RESTORED},
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    file_origin::{Origins, SNAPSHOT_ID},
    store::ledger_place::{Keep, has},
};

/// The owner blocks it in the main Store and releases it in the ledger.
const BLOCKED: &str = "blocked";
/// Not of Claude, and nobody ever held it.
const OTHER: &str = "other";

fn used() -> Vec<(String, String)> {
    vec![("used".to_owned(), "owner".to_owned())]
}

fn put(from: &Path, to: &Path) {
    for more in ["-wal", "-shm"] {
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
    let origins = Origins::default();
    std::fs::create_dir_all(home(dir)).unwrap();
    origins.locate(home(dir));
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let writer =
        HomeWriter::open_observed(&home(dir), 10, 1 << 20, startup, evidence, Some(&origins));
    let ledger = Ledger::start(writer.unwrap());
    let _ = store.connect_holds(&ledger).await;
    (store, ledger)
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
