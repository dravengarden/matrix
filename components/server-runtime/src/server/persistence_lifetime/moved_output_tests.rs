use std::time::Duration;

use serde_json::json;

use super::super::wal_tests::{lifetime, wal_store};
use super::*;
use crate::agent_model::Event;
use crate::core::{MovedMark, PersistenceHealth, StoreSink, StoreWrite};
use crate::model::Envelope;
use crate::server::RuntimeHealth;
use crate::server::startup_restore::restore_hub_from_store;
use crate::store::Store;
use crate::store::fixtures::{TranscriptHome, session};
use crate::transcript::writer::Output;

fn prompt(id: &str, seq: u64) -> Envelope {
    let update = json!({"sessionUpdate": "user_message_chunk",
        "content": {"type": "text", "text": format!("row {seq}")}});
    Envelope {
        session_id: id.to_owned(),
        seq,
        event: Event::Update { update },
        cmid: None,
    }
}

async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let wait = async {
        while !done().await {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(20), wait).await;
    waited.unwrap_or_else(|_| panic!("{what}"));
}

fn event(sink: &StoreSink, seq: u64, runtime_seq: u64) {
    let session_id = || "moved".to_owned();
    let mark = |mark| StoreWrite::Moved {
        session_id: session_id(),
        mark,
    };
    let output = Output {
        worker_epoch: "w".to_owned(),
        runtime_seq,
        skipped: None,
    };
    assert!(sink.send(mark(MovedMark::Begin)));
    assert!(sink.send(StoreWrite::AppendEvent(prompt("moved", seq))));
    let output = Some(output);
    assert!(sink.send(mark(MovedMark::End { output })));
}

async fn rows(store: &Store, id: &str) -> u64 {
    store.transcript_head(id).await.unwrap().unwrap().next_seq
}

/// The writer of a started Controller: the ledger opens after it, and the Hub
/// learns what is durable.
#[tokio::test]
async fn rows_wait_for_the_home_and_the_hub_hears_of_them() {
    let dir = tempfile::tempdir().unwrap();
    let store = wal_store(&dir).await;
    let home = TranscriptHome::new(&store).await;
    for id in ["moved", "old"] {
        store.insert_session(&session(id)).await.unwrap();
        let next = std::collections::HashMap::from([(id.to_owned(), 1)]);
        store
            .upsert_event_batch(&[prompt(id, 0)], &next)
            .await
            .unwrap();
    }
    home.take(&store, "moved", &[("w", 4)]).await;

    let health = Arc::new(PersistenceHealth::default());
    let (sink, receiver) = StoreSink::channel(64, health.clone());
    let hub = Hub::with_store(Some(sink.clone()));
    restore_hub_from_store(&store, &hub).await.unwrap();
    assert!(hub.output_is_in_ledger("moved") && !hub.output_is_in_ledger("old"));
    // A cold session learns its positions with its history.
    assert!(hub.ensure_resident("moved", "test").await.unwrap());
    assert_eq!(hub.durable_output("moved", "w"), 4);

    let mut owner = lifetime(&dir);
    let runtime = Arc::new(RuntimeHealth::default());
    owner
        .start_writer(store.clone(), receiver, &hub, runtime, health)
        .await
        .unwrap();
    event(&sink, 1, 5);
    assert!(sink.send(StoreWrite::AppendEvent(prompt("old", 1))));
    until("the other session goes on", async || {
        rows(&store, "old").await == 2
    })
    .await;
    assert_eq!(hub.durable_output("moved", "w"), 4);

    let machines = RuntimeRouter::new();
    let moved = owner.moved_output.as_mut().unwrap();
    moved.connect(Some(home.ledger.clone()), &hub, &machines);
    until("the Hub hears of the row", async || {
        hub.durable_output("moved", "w") == 5
    })
    .await;
    assert_eq!(
        store.worker_positions("moved").await.unwrap(),
        [("w".to_owned(), 5)]
    );

    // A row that does not follow holds the session in the Hub as well.
    event(&sink, 7, 6);
    until("the Hub hears of the hold", async || {
        hub.output_is_held("moved")
    })
    .await;
    assert!(hub.history_unavailable("moved").is_some());
    assert!(hub.history_unavailable("old").is_none());
    owner.finish(Ok(())).await.unwrap();
}

/// A release that moves nothing needs no lane before a session has moved. This one
/// has it from the start, because the first session can move at any time.
#[tokio::test]
async fn without_moved_sessions_only_a_release_that_moves_them_has_a_lane() {
    for moves in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let store = wal_store(&dir).await;
        let health = Arc::new(PersistenceHealth::default());
        let (sink, receiver) = StoreSink::channel(64, health.clone());
        let hub = Hub::with_store(Some(sink));
        let mut owner = lifetime(&dir);
        if !moves {
            owner.move_nothing();
        }
        let runtime = Arc::new(RuntimeHealth::default());
        owner
            .start_writer(store, receiver, &hub, runtime, health)
            .await
            .unwrap();
        assert_eq!(owner.moved_output.is_some(), moves);
        owner.finish(Ok(())).await.unwrap();
    }
}
