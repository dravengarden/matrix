//! What is left behind when the journal does not take an install. Before the
//! COMMIT nothing can have been written or sent, so there is nothing to fence.
use super::*;
use crate::plugin_operation::installation::machine_fixture;

struct Left {
    outcome: Outcome,
    fence: Option<PluginFenceState>,
    recorded: bool,
}

/// One attempt. It must not reach the Machine, not even to look at it.
async fn attempt(store: &Store, intent: &InstallIntent, before: Option<PluginFenceState>) -> Left {
    let fences = fences(before);
    let mut fence = InstallationFence::acquire(&fences, slot()).unwrap();
    let effects = MockEffects::default();
    let outcome = admit(store, intent, &effects, &mut fence).await;
    drop(fence);
    for calls in [&effects.checks, &effects.syncs, &effects.installs] {
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }
    let fence = fences.read().get(&slot()).copied();
    let saved = store.plugin_install_operation(&intent.operation_id).await;
    Left {
        outcome,
        fence,
        recorded: saved.unwrap().is_some(),
    }
}

async fn memory() -> (tempfile::TempDir, Store) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    (root, store)
}

async fn refuses_without_a_fence(store: &Store, intent: &InstallIntent) {
    for before in [None, Some(PluginFenceState::Uninstalled)] {
        let left = attempt(store, intent, before).await;
        assert_eq!(
            left.outcome,
            Outcome::NotDispatched(Precondition::NotRecorded)
        );
        assert_eq!(left.fence, before);
        assert!(!left.recorded);
    }
}

/// Once the storage works again, the same request is accepted.
async fn is_accepted(store: &Store, intent: &InstallIntent) {
    let fences = fences(None);
    let mut fence = InstallationFence::acquire(&fences, slot()).unwrap();
    let outcome = admit(store, intent, &MockEffects::default(), &mut fence).await;
    drop(fence);
    assert_eq!(outcome, Outcome::Installed);
    assert!(fences.read().is_empty());
}

#[tokio::test]
async fn an_approval_that_expired_while_waiting() {
    let (_root, store) = memory().await;
    let mut intent = machine_fixture("expired");
    intent.expires_at_ms = chrono::Utc::now().timestamp_millis() - 1;
    refuses_without_a_fence(&store, &intent).await;
}

/// Another connection holds the write lock until this one stops waiting for it.
#[tokio::test]
async fn a_lock_that_was_not_taken() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("store.sqlite");
    let url = format!("sqlite://{}?mode=rwc", file.display());
    let store = Store::connect(&url, root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let intent = machine_fixture("locked");
    let other = rusqlite::Connection::open(&file).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let left = attempt(&store, &intent, None).await;
    assert_eq!(
        left.outcome,
        Outcome::NotDispatched(Precondition::NotRecorded)
    );
    assert_eq!((left.fence, left.recorded), (None, false));
    other.execute_batch("ROLLBACK").unwrap();
    is_accepted(&store, &intent).await;
}

#[tokio::test]
async fn a_failure_before_the_insert() {
    let (_root, store) = memory().await;
    let intent = machine_fixture("unreadable");
    let rename = |from: &str, to: &str| format!("ALTER TABLE {from} RENAME TO {to}");
    let (table, away) = ("plugin_uninstall_operations", "away");
    store.execute_for_test(&rename(table, away)).await.unwrap();
    refuses_without_a_fence(&store, &intent).await;
    store.execute_for_test(&rename(away, table)).await.unwrap();
    is_accepted(&store, &intent).await;
}

#[tokio::test]
async fn an_insert_that_fails() {
    let (_root, store) = memory().await;
    let intent = machine_fixture("refused");
    store
        .execute_for_test(
            "CREATE TRIGGER broken BEFORE INSERT ON plugin_install_operations \
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        )
        .await
        .unwrap();
    refuses_without_a_fence(&store, &intent).await;
    store.execute_for_test("DROP TRIGGER broken").await.unwrap();
    is_accepted(&store, &intent).await;
}

/// The answer to a COMMIT may be lost after it took effect, so its failure proves
/// nothing and the fence stays.
#[tokio::test]
async fn a_commit_that_fails_stays_uncertain() {
    let (_root, store) = memory().await;
    for sql in [
        "CREATE TABLE owner(id TEXT PRIMARY KEY)",
        "CREATE TABLE owned(id TEXT REFERENCES owner(id) DEFERRABLE INITIALLY DEFERRED)",
        "CREATE TRIGGER late AFTER INSERT ON plugin_install_operations \
         BEGIN INSERT INTO owned VALUES('nobody'); END",
    ] {
        store.execute_for_test(sql).await.unwrap();
    }
    let left = attempt(&store, &machine_fixture("late"), None).await;
    assert_eq!(left.outcome, Outcome::NeedsReconcile);
    assert_eq!(left.fence, Some(PluginFenceState::NeedsReconcile));
}

/// Another operation in the slot is evidence, not a storage error.
#[tokio::test]
async fn a_taken_slot_or_known_id_keeps_the_fence() {
    let (_root, store) = memory().await;
    let known = machine_fixture("known");
    store.begin_plugin_install(&known).await.unwrap();
    for intent in [known, machine_fixture("next")] {
        let left = attempt(&store, &intent, None).await;
        assert_eq!(left.outcome, Outcome::NeedsReconcile);
        assert_eq!(left.fence, Some(PluginFenceState::NeedsReconcile));
    }
}

#[tokio::test]
async fn the_refusal_tells_the_operator_what_to_do() {
    let response = Outcome::NotDispatched(Precondition::NotRecorded).response();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("was not sent") && text.contains("Confirm again"));
}
