//! A prompt that came back, and a Controller that stopped before it could
//! acknowledge that. The Machine sends the same event again.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::{CoreCommand, Frame, RemoteRuntime, RuntimeEvent, WorkerState, handle_frame};
use crate::agent_model::Status;
use crate::core::{DispatchReq, Hub, PersistenceHealth, StoreReceiver, StoreSink, StoreWrite};
use crate::store::Store;

const CMID: &str = "owner-message";
const EPOCH: &str = "epoch-1";

struct Controller {
    hub: Hub,
    runtime: Arc<RemoteRuntime>,
    dispatches: tokio::sync::mpsc::Receiver<DispatchReq>,
    writer: tokio::task::JoinHandle<()>,
}

/// The part of the store writer that decides about returned prompts.
async fn write(store: Store, acks: crate::core::StoreAckSink, mut writes: StoreReceiver) {
    while let Some(write) = writes.recv().await {
        let (ack, result) = match write {
            StoreWrite::UpdatePendingInFlight {
                session_id,
                queue,
                drafts,
                op,
                ack_id,
            } => {
                let stored = store
                    .update_pending_with_in_flight_op(&session_id, &queue, &drafts, &op)
                    .await;
                (ack_id, stored.map_err(|error| error.to_string()))
            }
            StoreWrite::MutateInFlightPrompts {
                session_id,
                mutation,
            } => {
                store
                    .mutate_in_flight_prompts(&session_id, &mutation)
                    .await
                    .unwrap();
                continue;
            }
            StoreWrite::UpdatePending { ack_id, .. } => (ack_id, Ok(true)),
            _ => continue,
        };
        if let Some(ack) = ack {
            acks.complete(ack, result);
        }
    }
}

impl Controller {
    /// `queue` is what the last process left in the database.
    fn start(store: &Store, queue: Vec<crate::model::QueuedMessage>) -> Self {
        let (sink, queue_end) = StoreSink::channel(256, Arc::new(PersistenceHealth::default()));
        let hub = Hub::with_store(Some(sink));
        hub.pin_test_runtime("antigravity=local");
        let (send, dispatches) = tokio::sync::mpsc::channel(8);
        hub.create_local_session(
            "s".into(),
            "antigravity".into(),
            "/tmp".into(),
            "s".into(),
            crate::core::SessionOrigin::Web,
            false,
        );
        hub.set_status("s", Status::Running, None);
        hub.set_paused("s", true);
        for row in queue {
            hub.requeue_prompt_for_epoch(
                "s",
                row.text,
                row.content,
                row.cmid,
                row.origin,
                row.initiator,
                None,
            );
        }
        hub.set_dispatch_tx(send);
        let writer = tokio::spawn(write(store.clone(), hub.store_ack_sink(), queue_end));
        let mut worker = super::tests::snapshot("s");
        worker.worker_epoch = EPOCH.into();
        worker.state = WorkerState::Running;
        let runtime = RemoteRuntime::for_test(hub.clone(), vec![worker]);
        *runtime.shared.native_store.lock() = Some(("workshop".into(), store.clone()));
        Self {
            hub,
            runtime,
            dispatches,
            writer,
        }
    }

    /// Hand a prompt to the worker, and wait until that is durable.
    async fn dispatch(&self, store: &Store, content: Vec<serde_json::Value>, command: &str) {
        self.runtime
            .try_prompt_traced_with_command_id(
                "s",
                content,
                Some(CMID.into()),
                None,
                Some(command.into()),
            )
            .unwrap();
        let limit = Duration::from_secs(10);
        let tracked = async {
            while in_flight(store).await != [command] {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(limit, tracked).await.unwrap();
    }

    /// The worker event, and whether it was acknowledged.
    async fn returned(&self, command: &str, runtime_seq: u64) -> bool {
        let frame = Frame::WorkerEvent {
            agent_no: None,
            session_id: "s".into(),
            worker_epoch: EPOCH.into(),
            runtime_seq,
            event: RuntimeEvent::UndeliveredPrompt {
                command_id: command.into(),
                cmid: Some(CMID.into()),
                content: text("from the worker"),
                error: "worker recycling".into(),
            },
            diagnostics: Vec::new(),
        };
        let mut wire = Vec::new();
        handle_frame(&self.runtime.shared, frame, &mut wire)
            .await
            .unwrap();
        let mut frames = super::FrameReader::new(wire.as_slice());
        while let Some(frame) = frames.next().await.unwrap() {
            if matches!(frame, Frame::Ack { runtime_seq: at, .. } if at == runtime_seq) {
                return true;
            }
        }
        false
    }

    fn queued(&self) -> Vec<crate::model::QueuedMessage> {
        self.hub.queue_and_drafts("s", |_| true).unwrap().0
    }

    /// Prompts on their way to the Machine.
    fn sending(&self) -> Vec<String> {
        let pending = self.runtime.pending_for_test().into_iter();
        pending
            .filter_map(|command| match command {
                CoreCommand::Prompt { command_id, .. } => Some(command_id),
                _ => None,
            })
            .collect()
    }

    /// Whatever the acknowledged event started has had its chance.
    async fn settle(&self) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    fn crash(self) {
        self.writer.abort();
    }
}

fn text(text: &str) -> Vec<serde_json::Value> {
    vec![json!({"type": "text", "text": text})]
}

async fn in_flight(store: &Store) -> Vec<String> {
    let state = store.load_in_flight_prompt_state("s").await.unwrap();
    state
        .prompts
        .into_iter()
        .map(|row| row.command_id)
        .collect()
}

async fn stored_queue(store: &Store) -> Vec<crate::model::QueuedMessage> {
    let rows = store
        .texts("SELECT CAST(COALESCE(queue, '[]') AS TEXT) FROM sessions WHERE id = 's'")
        .await;
    serde_json::from_str(&rows[0]).unwrap()
}

#[tokio::test]
async fn a_replayed_return_does_not_pull_back_a_prompt_that_was_sent_again() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!(
        "sqlite://{}?mode=rwc",
        dir.path().join("m.sqlite3").display()
    );
    let store = Store::connect(&url, dir.path().join("a")).await.unwrap();
    store.migrate().await.unwrap();

    let first = Controller::start(&store, Vec::new());
    let mut meta = first.hub.session_info("s").unwrap().meta;
    meta.machine_id = "workshop".into();
    store.insert_session(&meta).await.unwrap();
    first
        .dispatch(&store, text("from the owner"), "cmd-1")
        .await;
    // Saved, and in this test the acknowledgement is what gets lost.
    assert!(first.returned("cmd-1", 1).await);
    let queue = stored_queue(&store).await;
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].cmid.as_deref(), Some(CMID));
    assert_eq!(queue[0].text, "from the owner");
    first.crash();

    // Before the owner's queue goes on: still one row.
    let mut second = Controller::start(&store, queue);
    assert!(second.returned("cmd-1", 1).await);
    assert_eq!(second.queued().len(), 1);
    second.crash();

    // The owner's queue sends it again, and then the replay comes.
    second = Controller::start(&store, stored_queue(&store).await);
    second.hub.set_paused("s", false);
    let again = second.dispatches.recv().await.unwrap();
    assert_eq!(again.cmid.as_deref(), Some(CMID));
    second.dispatch(&store, again.content, "cmd-2").await;
    assert_eq!(second.sending(), ["cmd-2"]);
    assert!(second.returned("cmd-1", 1).await);
    second.settle().await;
    assert!(second.queued().is_empty(), "not back in the queue");
    assert!(stored_queue(&store).await.is_empty());
    assert_eq!(in_flight(&store).await, ["cmd-2"], "still on its way");
    assert_eq!(second.sending(), ["cmd-2"], "neither withdrawn nor doubled");
    assert!(second.dispatches.try_recv().is_err(), "no second dispatch");

    // The second delivery can come back itself. The same client message ID
    // must not hide that, or the owner's prompt would be lost.
    second.hub.set_paused("s", true);
    assert!(second.returned("cmd-2", 2).await);
    assert_eq!(second.queued().len(), 1);
    assert_eq!(stored_queue(&store).await.len(), 1);
    second.crash();
}
