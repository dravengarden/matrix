use super::{Store, session, test_support};
use crate::store::reservations::{Decision, Direction, Move, Reservation, Reserve};
use crate::store::{StartupFailureTrashCheck, TrashIdleResult};

const TREE: [&str; 3] = ["child", "grandchild", "root"];

fn ids(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

fn cascade() -> Vec<(String, String)> {
    vec![
        ("child".into(), "root".into()),
        ("grandchild".into(), "root".into()),
    ]
}

async fn insert(store: &Store, ids: &[&str]) {
    for id in ids {
        store.insert_session(&session(id)).await.unwrap();
    }
}

async fn trash(store: &Store, operation: &str, sessions: &[&str], now: i64) -> Reserve {
    let change = Move::Trash {
        cascade: &cascade(),
        startup_failure: None,
    };
    store
        .reserve_sessions(operation, &ids(sessions), change, now)
        .await
        .unwrap()
}

async fn restore(store: &Store, operation: &str, sessions: &[&str], now: i64) -> Reserve {
    store
        .reserve_sessions(operation, &ids(sessions), Move::Restore, now)
        .await
        .unwrap()
}

/// Every mark, and who goes with whom.
async fn marks(store: &Store) -> (Vec<(String, Option<i64>)>, Vec<(String, serde_json::Value)>) {
    let mut sessions: Vec<_> = store
        .load_all()
        .await
        .unwrap()
        .into_iter()
        .map(|row| (row.meta.id, row.meta.trashed_at_ms))
        .collect();
    sessions.sort();
    let mut members = store.load_settings().await.unwrap();
    members.retain(|(key, _)| {
        key.starts_with(crate::model::settings_keys::SESSION_TRASHED_WITH_PREFIX)
    });
    members.sort_by(|a, b| a.0.cmp(&b.0));
    (sessions, members)
}

async fn a_hold_writes_todays_marks(store: &Store) {
    insert(store, &TREE).await;
    let before = marks(store).await;
    assert_eq!(
        store
            .trash_idle_sessions_with_cascade(&ids(&TREE), &[], &[], 10, None, &cascade())
            .await
            .unwrap(),
        TrashIdleResult::Moved
    );
    let moved = marks(store).await;
    store.set_sessions_trashed(&ids(&TREE), None).await.unwrap();
    assert_eq!(marks(store).await, before);

    // One that is missing refuses for all.
    assert_eq!(
        trash(store, "op", &["root", "missing"], 10).await,
        Reserve::Refused("missing".into())
    );
    assert_eq!(marks(store).await, before);
    assert_eq!(store.reserved_sessions().await.unwrap(), []);

    // The marks are there from the first moment, and a repeat keeps them.
    for now in [10, 20] {
        assert_eq!(trash(store, "op", &TREE, now).await, Reserve::Reserved);
        assert_eq!(marks(store).await, moved);
    }
    assert!(!store.upsert_wakeup("child", 1, "p").await.unwrap());
    let held = Reservation {
        operation: "op".into(),
        direction: Direction::Trash,
        at_ms: 10,
        sessions: ids(&TREE),
    };
    assert_eq!(store.reserved_sessions().await.unwrap(), [held]);

    // An abort leaves nothing behind, and only the first one counts.
    for _ in 0..2 {
        store
            .release_sessions("op", Decision::Aborted)
            .await
            .unwrap();
        assert_eq!(marks(store).await, before);
        assert_eq!(store.reserved_sessions().await.unwrap(), []);
    }

    assert_eq!(trash(store, "op-2", &TREE, 10).await, Reserve::Reserved);
    for decision in [Decision::Final, Decision::Aborted] {
        store.release_sessions("op-2", decision).await.unwrap();
        assert_eq!(marks(store).await, moved);
    }

    // Out again: the marks stay until the decision.
    assert_eq!(restore(store, "op-3", &TREE, 30).await, Reserve::Reserved);
    assert_eq!(marks(store).await, moved);
    store
        .release_sessions("op-3", Decision::Aborted)
        .await
        .unwrap();
    assert_eq!(marks(store).await, moved);
    assert_eq!(restore(store, "op-4", &TREE, 30).await, Reserve::Reserved);
    store
        .release_sessions("op-4", Decision::Final)
        .await
        .unwrap();
    assert_eq!(marks(store).await, before);
    assert_eq!(
        restore(store, "op-5", &TREE, 40).await,
        Reserve::Refused("child".into())
    );
}

async fn two_operations_never_hold_one_session(store: &Store) {
    insert(store, &TREE).await;
    assert_eq!(trash(store, "a", &["child"], 10).await, Reserve::Reserved);
    let held = store.reserved_sessions().await.unwrap();
    assert_eq!(
        trash(store, "b", &["root", "child"], 11).await,
        Reserve::Refused("child".into())
    );
    // It has a mark, but it is not in the Trash yet.
    assert_eq!(
        restore(store, "b", &["child"], 11).await,
        Reserve::Refused("child".into())
    );
    // The same name for something else is an error, not an answer.
    for (sessions, change) in [
        (ids(&["child"]), Move::Restore),
        (
            ids(&["root"]),
            Move::Trash {
                cascade: &[],
                startup_failure: None,
            },
        ),
    ] {
        assert!(
            store
                .reserve_sessions("a", &sessions, change, 12)
                .await
                .is_err()
        );
    }
    assert_eq!(store.reserved_sessions().await.unwrap(), held);
    store
        .release_sessions("b", Decision::Aborted)
        .await
        .unwrap();
    assert_eq!(store.reserved_sessions().await.unwrap(), held);
}

async fn work_refuses_a_hold(store: &Store) {
    insert(store, &TREE).await;
    store
        .execute_for_test(
            "INSERT INTO background_commands (command_id, session_id, owner_user_id, provider_account_id, \
             target_machine_id, operation_id, args_hash, clear_generation, command_preview, cwd, state, \
             cleanup_state, created_at_ms, deadline_ms, updated_at_ms) \
             VALUES ('c', 'grandchild', 'o', 'a', 'hawk', 'op', 'h', 0, 'ls', '/tmp', 'running', \
             'pending', 1, 2, 1)",
        )
        .await
        .unwrap();
    assert!(store.session_work_blocks_trash("grandchild").await.unwrap());
    let before = marks(store).await;
    assert_eq!(
        trash(store, "op", &TREE, 10).await,
        Reserve::Refused("grandchild".into())
    );
    // A start that failed is moved only as it was seen: these did not crash.
    let check = StartupFailureTrashCheck::new(0, &[]);
    let change = Move::Trash {
        cascade: &[],
        startup_failure: Some(&check),
    };
    assert_eq!(
        store
            .reserve_sessions("op", &ids(&["root"]), change, 10)
            .await
            .unwrap(),
        Reserve::Refused("root".into())
    );
    assert_eq!(marks(store).await, before);
    assert_eq!(store.reserved_sessions().await.unwrap(), []);
}

#[tokio::test]
async fn sqlite_a_hold_writes_todays_marks_and_an_abort_removes_them() {
    a_hold_writes_todays_marks(&test_support::sqlite().await.store).await;
}

#[tokio::test]
async fn sqlite_two_operations_never_hold_one_session() {
    two_operations_never_hold_one_session(&test_support::sqlite().await.store).await;
}

#[tokio::test]
async fn sqlite_work_refuses_a_hold() {
    work_refuses_a_hold(&test_support::sqlite().await.store).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_a_hold_writes_todays_marks_and_an_abort_removes_them() {
    a_hold_writes_todays_marks(&test_support::postgres().await.store).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_two_operations_never_hold_one_session() {
    two_operations_never_hold_one_session(&test_support::postgres().await.store).await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_work_refuses_a_hold() {
    work_refuses_a_hold(&test_support::postgres().await.store).await;
}

#[tokio::test]
async fn a_hold_and_its_marks_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("state.sqlite").display());
    let open = || async {
        let store = Store::connect_without_template(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        store
    };
    let store = open().await;
    insert(&store, &TREE).await;
    let before = marks(&store).await;
    assert_eq!(trash(&store, "op", &TREE, 10).await, Reserve::Reserved);
    let (held, moved) = (
        store.reserved_sessions().await.unwrap(),
        marks(&store).await,
    );
    drop(store);
    let store = open().await;
    assert_eq!(store.reserved_sessions().await.unwrap(), held);
    assert_eq!(marks(&store).await, moved);
    assert!(!store.upsert_wakeup("root", 1, "p").await.unwrap());
    store
        .release_sessions("op", Decision::Aborted)
        .await
        .unwrap();
    assert_eq!(marks(&store).await, before);
    assert!(store.upsert_wakeup("root", 1, "p").await.unwrap());
}
