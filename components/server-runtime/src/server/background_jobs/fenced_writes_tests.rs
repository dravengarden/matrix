use std::sync::Arc;
use std::time::Duration;

use crate::core::{PersistenceHealth, QueuedMessage, StoreSink, StoreWrite, settings_keys as keys};
use crate::server::background_jobs::run_store_writer_with_acks;
use crate::store::{InFlightPromptMutation, InFlightPromptOp, Store, fixtures};

const MOVED: &str = "moved";

fn late() -> QueuedMessage {
    serde_json::from_value(serde_json::json!({"id": "late", "text": "late"})).unwrap()
}

fn pending(id: &str, require_claim_release: bool, ack_id: Option<u64>) -> StoreWrite {
    StoreWrite::UpdatePending {
        session_id: id.to_owned(),
        queue: vec![late()],
        drafts: Vec::new(),
        settled_notices: Vec::new(),
        released_claims: Vec::new(),
        retired_dispatches: Vec::new(),
        require_claim_release,
        ack_id,
        consumed_wakeup: None,
        ticket: None,
    }
}

/// Every kind of write for the queue that a moved session left behind.
fn refused(ack: u64) -> Vec<StoreWrite> {
    let session_id = || MOVED.to_owned();
    vec![
        pending(MOVED, false, Some(ack)),
        pending(MOVED, true, Some(ack + 1)),
        StoreWrite::UpdatePendingInFlight {
            session_id: session_id(),
            queue: vec![late()],
            drafts: Vec::new(),
            op: InFlightPromptOp::Upsert {
                command_id: "c".to_owned(),
                prompt: serde_json::json!({}),
                update_pending_queue: true,
            },
            ack_id: Some(ack + 2),
        },
        StoreWrite::UpsertWakeup {
            session_id: session_id(),
            fire_at_ms: 1,
            prompt: "late".to_owned(),
            generation: 1,
            ack_id: Some(ack + 3),
        },
        StoreWrite::UpdateTitle {
            session_id: session_id(),
            title: "late".to_owned(),
        },
        StoreWrite::UpdateConfigPreferences {
            session_id: session_id(),
            preferences: serde_json::json!({"model": "late"}),
        },
    ]
}

/// What the Hub goes on writing about a session of an actor.
fn stored() -> Vec<StoreWrite> {
    let session_id = || MOVED.to_owned();
    vec![
        StoreWrite::UpdateCwd {
            session_id: session_id(),
            cwd: "/elsewhere".to_owned(),
            title: None,
        },
        StoreWrite::UpdateConfigOptions {
            session_id: session_id(),
            options: serde_json::json!([]),
        },
        StoreWrite::PutSetting {
            key: format!("{}{MOVED}", keys::SESSION_HIBERNATED_PREFIX),
            value: true.into(),
        },
        StoreWrite::MutateInFlightPrompts {
            session_id: session_id(),
            mutation: InFlightPromptMutation::RetireCommand {
                command_id: "c".to_owned(),
            },
        },
        StoreWrite::DeleteWakeup {
            session_id: session_id(),
        },
    ]
}

#[tokio::test]
async fn a_write_for_the_old_queue_of_a_moved_session_is_dropped_and_holds_up_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"));
    let store = store.await.unwrap();
    store.migrate().await.unwrap();
    for id in [MOVED, "stays"] {
        let session = fixtures::session(id);
        store.insert_session(&session).await.unwrap();
    }
    store.fence_session_for_test(MOVED).await.unwrap();
    let before = store.load_all().await.unwrap();

    let health = Arc::new(PersistenceHealth::default());
    let (sink, writes) = StoreSink::channel(1024, health.clone());
    let hub = crate::core::Hub::with_store(Some(sink.clone()));
    let acks = hub.store_ack_sink();
    let (stop, shutdown) = tokio::sync::watch::channel(false);
    let writer = tokio::spawn(run_store_writer_with_acks(
        store.clone(),
        writes,
        health,
        shutdown,
        Some(acks),
    ));

    for write in refused(1_000_000) {
        assert!(sink.send(write));
    }
    for write in stored() {
        assert!(sink.send(write));
    }
    assert!(sink.send(pending("stays", false, None)));
    // The transcript and the evidence of the session can still be confirmed.
    for id in [MOVED, "stays"] {
        let ack = hub.session_store_barrier(id).unwrap();
        let settled = tokio::time::timeout(Duration::from_secs(20), ack).await;
        assert_eq!(settled.expect("nothing is held up").unwrap(), Ok(true));
    }

    let after = store.load_all().await.unwrap();
    let find = |rows: &[crate::store::LoadedSession], id: &str| {
        let row = rows.iter().find(|row| row.meta.id == id).unwrap();
        (
            row.queue.len(),
            row.meta.title.clone(),
            row.meta.cwd.clone(),
        )
    };
    let (queue, title, cwd) = find(&after, MOVED);
    assert_eq!((queue, title), (0, find(&before, MOVED).1));
    assert_eq!(cwd, "/elsewhere");
    assert_eq!(find(&after, "stays").0, 1);
    assert!(store.load_wakeups().await.unwrap().is_empty());
    let _ = stop.send(true);
    drop((hub, sink));
    writer.await.unwrap();
}

/// A new kind of write has to be put into one of the two lists.
#[test]
fn every_kind_of_write_is_known_to_the_fence() {
    const OTHERS: [&str; 24] = [
        // The whole session: its worker, its Provider, its end.
        "InsertSession",
        "DeleteSession",
        "ReloadProvider",
        "ReloadProviderWithRollback",
        "RollbackProvider",
        "MarkReloadStopAttempted",
        "ClearAgentSession",
        "SetAgentSessionId",
        "UpdateStatus",
        "RecordSessionError",
        "RecordTurnCompletion",
        "UpdateSessionUsage",
        "UpdateMobileReviewState",
        // Its transcript.
        "AppendEvent",
        "Barrier",
        "ClearEvents",
        "FreezeLineagePrefix",
        "Moved",
        "RecordOccurrence",
        // The sidebar and the Trash.
        "ReplaceSessionFolders",
        "SetSessionsTrashed",
        "UpdateSessionOrder",
        "UpdateSessionPlacement",
        "UpdateWorkspaceOrder",
    ];
    let inventory = include_str!("../../../../../tools/session-mutation-inventory.json");
    let files: std::collections::BTreeMap<String, std::collections::BTreeMap<String, u64>> =
        serde_json::from_str(inventory).unwrap();
    let kinds = files.values().flat_map(|file| file.keys());
    let found: std::collections::BTreeSet<String> = kinds
        .filter_map(|key| key.strip_prefix("store_write:"))
        .map(str::to_owned)
        .collect();
    let shown = |write: &StoreWrite| {
        let shown = format!("{write:?}");
        let end = shown.find(|c: char| !c.is_alphanumeric());
        shown[..end.unwrap_or(shown.len())].to_owned()
    };
    let tested = refused(0).iter().chain(&stored()).map(shown).collect();
    let known: std::collections::BTreeSet<String> = OTHERS.map(str::to_owned).into_iter().collect();
    assert_eq!(&known & &tested, std::collections::BTreeSet::new());
    assert_eq!(&known | &tested, found);
}
