//! Worker events of a session whose transcript the ledger keeps. The test
//! stands in for the store queue and says what the ledger has.

use std::sync::Arc;

use serde_json::json;

use super::highwaters::send_stored_acks;
use super::{Frame, RemoteRuntime, RuntimeEvent, WorkerState, handle_frame};
use crate::core::{
    Hub, MovedMark, PersistenceHealth, SessionOrigin, StoreReceiver, StoreSink, StoreWrite,
};
use crate::transcript::position::SkipReason;

struct World {
    hub: Hub,
    runtime: Arc<RemoteRuntime>,
    writes: StoreReceiver,
    sent: Vec<u8>,
}

/// `moved` has the events of worker `w` up to 4 in the ledger.
fn world() -> World {
    let (sink, writes) = StoreSink::channel(256, Arc::new(PersistenceHealth::default()));
    let hub = Hub::with_store(Some(sink));
    for id in ["moved", "old"] {
        let text = |text: &str| text.to_owned();
        let (provider, directory) = (text("codex"), text("/tmp"));
        hub.create_local_session(
            id.into(),
            provider,
            directory,
            text("t"),
            SessionOrigin::Web,
            false,
        );
    }
    hub.keep_output_in_ledger("moved");
    hub.learn_durable_output("moved", [("w".to_owned(), 4)]);
    let mut world = World {
        runtime: RemoteRuntime::for_test(hub.clone(), vec![]),
        hub,
        writes,
        sent: Vec::new(),
    };
    world.written();
    world
}

impl World {
    async fn event(&mut self, id: &str, epoch: &str, runtime_seq: u64) {
        let update = json!({"sessionUpdate": "agent_message_chunk",
            "messageId": format!("m{runtime_seq}"),
            "content": {"type": "text", "text": "text"}});
        let frame = Frame::WorkerEvent {
            agent_no: None,
            session_id: id.into(),
            worker_epoch: epoch.into(),
            runtime_seq,
            event: RuntimeEvent::Update { cmid: None, update },
            diagnostics: vec![],
        };
        // Never an error: that would cost every session its connection.
        handle_frame(&self.runtime.shared, frame, &mut self.sent)
            .await
            .unwrap();
    }

    /// The acknowledgements since the last call.
    fn acknowledged(&mut self) -> Vec<u64> {
        let sent = std::mem::take(&mut self.sent);
        let (mut rest, mut sequences) = (sent.as_slice(), Vec::new());
        // Every frame comes after its length.
        while let Some((length, after)) = rest.split_first_chunk::<4>() {
            let length = usize::try_from(u32::from_be_bytes(*length)).unwrap();
            let (frame, next) = after.split_at(length);
            let frame: serde_json::Value = serde_json::from_slice(frame).unwrap();
            sequences.extend(frame["runtime_seq"].as_u64());
            rest = next;
        }
        assert!(rest.is_empty());
        sequences
    }

    async fn stored(&mut self, runtime_seq: u64) {
        self.hub.output_stored("moved", "w", runtime_seq);
        send_stored_acks(&self.runtime.shared, &mut self.sent)
            .await
            .unwrap();
    }

    /// Rows and marks since the last call.
    fn written(&mut self) -> Vec<String> {
        let mut written = Vec::new();
        while let Ok(write) = self.writes.try_recv() {
            match write {
                StoreWrite::AppendEvent(_) => written.push("row".to_owned()),
                StoreWrite::Moved { mark, .. } => written.push(match mark {
                    MovedMark::Begin => "begin".to_owned(),
                    MovedMark::End { output: None } => "end".to_owned(),
                    MovedMark::End { output: Some(one) } => match one.skipped {
                        None => format!("end {}", one.runtime_seq),
                        Some(reason) => format!("end {} {reason:?}", one.runtime_seq),
                    },
                    MovedMark::Abort => "abort".to_owned(),
                    MovedMark::Resume => "resume".to_owned(),
                }),
                _ => {}
            }
        }
        written
    }
}

#[tokio::test]
async fn an_event_is_acknowledged_when_the_ledger_has_it() {
    let mut world = world();
    world.event("moved", "w", 5).await;
    world.event("moved", "w", 6).await;
    assert_eq!(
        world.written(),
        ["begin", "row", "end 5", "begin", "row", "end 6"]
    );
    assert!(world.acknowledged().is_empty());
    // Repeated on the same connection, and still not stored.
    world.event("moved", "w", 5).await;
    assert!(world.written().is_empty(), "not projected again");
    assert!(world.acknowledged().is_empty());

    world.stored(5).await;
    assert_eq!(world.acknowledged(), [5]);
    world.stored(5).await;
    assert!(world.acknowledged().is_empty(), "once");
    world.stored(6).await;
    assert_eq!(world.acknowledged(), [6]);
    // The Machine did not get that one.
    world.event("moved", "w", 6).await;
    assert_eq!(world.acknowledged(), [6]);

    // A session in the main Store is acknowledged at once, without marks.
    world.event("old", "w", 1).await;
    assert_eq!(world.written(), ["row"]);
    assert_eq!(world.acknowledged(), [1]);
}

#[tokio::test]
async fn after_a_restart_the_ledger_says_where_the_worker_goes_on() {
    let mut world = world();
    // Stored before the restart, and the acknowledgement was lost.
    world.event("moved", "w", 4).await;
    assert!(world.written().is_empty());
    assert_eq!(world.acknowledged(), [4]);
    world.event("moved", "w", 5).await;
    assert_eq!(world.written(), ["begin", "row", "end 5"]);
    // A new worker begins with its first event.
    world.event("moved", "w2", 1).await;
    assert_eq!(world.written(), ["begin", "row", "end 1"]);
    assert!(world.hub.history_unavailable("moved").is_none());
}

#[tokio::test]
async fn a_gap_holds_the_session_and_skips_nothing() {
    for (epoch, seq) in [("w", 6), ("w2", 2)] {
        let mut world = world();
        world.event("moved", epoch, seq).await;
        assert!(world.written().is_empty());
        assert!(world.hub.output_is_held("moved"));
        assert!(world.hub.history_unavailable("moved").is_some());
        // Not even the missing event, and nothing ends the hold.
        world.event("moved", "w", 5).await;
        world.event("moved", "w", 4).await;
        assert!(world.written().is_empty());
        assert!(world.acknowledged().is_empty());
        assert!(world.hub.sessions_held_for_history().is_empty());
        assert_eq!(world.hub.release_history("moved"), None);
        assert!(world.hub.history_unavailable("moved").is_some());
        world.event("old", "w", 1).await;
        assert_eq!(world.acknowledged(), [1]);
    }
}

#[tokio::test]
async fn a_projection_that_stops_holds_the_session() {
    let mut world = world();
    let hub = world.hub.clone();
    let stopped = tokio::spawn(async move {
        let _step = hub.begin_output("moved").unwrap();
        panic!("in the middle of a projection");
    });
    assert!(stopped.await.is_err());
    assert_eq!(world.written(), ["begin", "abort"]);
    world.event("moved", "w", 5).await;
    assert!(world.written().is_empty());
    assert!(world.acknowledged().is_empty());
}

#[tokio::test]
async fn a_lost_queue_write_holds_the_session() {
    let mut world = world();
    world.writes.close();
    world.event("moved", "w", 5).await;
    assert!(world.hub.output_is_held("moved"));
    assert!(world.acknowledged().is_empty());
}

/// An event that is refused for good is a position without a row.
#[tokio::test]
async fn a_refused_event_moves_the_position() {
    let mut world = world();
    let output = crate::transcript::writer::Output {
        worker_epoch: "w".to_owned(),
        runtime_seq: 5,
        skipped: Some(SkipReason::Refused),
    };
    world.hub.finish_output("moved", output);
    assert_eq!(world.written(), ["begin", "end 5 Refused"]);
}

/// A login that ran out is saved after the rows of its event.
#[tokio::test]
async fn an_event_with_a_save_ends_after_it() {
    let mut world = world();
    let frame = Frame::WorkerEvent {
        agent_no: None,
        session_id: "moved".into(),
        worker_epoch: "w".into(),
        runtime_seq: 5,
        event: RuntimeEvent::Status {
            state: WorkerState::Crashed,
            detail: Some("Provider authentication required - sign in again".into()),
        },
        diagnostics: vec![],
    };
    handle_frame(&world.runtime.shared, frame, &mut world.sent)
        .await
        .unwrap();
    let written = world.written();
    let marks: Vec<_> = written.iter().filter(|one| *one != "row").collect();
    assert_eq!(marks, ["begin", "end", "begin", "end 5"]);
}

#[tokio::test]
async fn output_that_cannot_be_stored_stays_with_the_machine() {
    let mut world = world();
    for seq in 5..1_029 {
        world.event("moved", "w", seq).await;
        assert_eq!(world.written().len(), 3, "{seq}");
    }
    assert!(world.hub.history_unavailable("moved").is_none());
    for seq in [1_029, 1_030, 1_029] {
        world.event("moved", "w", seq).await;
    }
    assert!(world.written().is_empty(), "not projected");
    assert!(world.acknowledged().is_empty());
    assert!(!world.hub.output_is_held("moved"));
    let reason = world.hub.history_unavailable("moved");
    assert_eq!(reason, Some(crate::core::OUTPUT_NOT_STORED));
    assert!(world.hub.release_history("moved").is_none(), "not over");
    world.event("old", "w", 1).await;
    assert_eq!(world.acknowledged(), [1]);
    world.stored(1_028).await;
    assert_eq!(world.acknowledged(), [1_028]);
}

/// A replay can come faster than the store writer runs. A row that its queue
/// refuses would be lost.
#[tokio::test]
async fn a_full_store_queue_loses_no_row() {
    let mut world = world();
    for seq in 5..200 {
        world.event("moved", "w", seq).await;
    }
    assert!(!world.hub.output_is_held("moved"));
    assert!(world.hub.output_is_paused("moved"));
    let written = world.written();
    let rows = written.iter().filter(|one| *one == "row").count();
    let last = format!("end {}", 4 + rows);
    assert!(rows > 30, "{rows}");
    assert_eq!(written.last(), Some(&last));
}
