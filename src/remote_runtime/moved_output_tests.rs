//! Worker events of a session whose transcript the ledger keeps. The test
//! stands in for the store queue and says what the ledger has.

use std::sync::Arc;

use serde_json::json;

use super::highwaters::send_stored_acks;
use super::paused_output::{ask_again, connected_anew};
use super::{Frame, RemoteRuntime, RuntimeEvent, WorkerSnapshot, WorkerState, handle_frame};
use crate::core::{
    DispatchReq, Event, Hub, MovedMark, OUTPUT_LOST, PersistenceHealth, SessionOrigin, Status,
    StoreReceiver, StoreSink, StoreWrite,
};
use crate::prompt_origin::RequestCaller;
use crate::transcript::position::SkipReason;

struct World {
    hub: Hub,
    runtime: Arc<RemoteRuntime>,
    writes: StoreReceiver,
    sent: Vec<u8>,
}

fn world() -> World {
    world_of("codex")
}

/// `moved` has the events of worker `w` up to 4 in the ledger.
fn world_of(provider: &str) -> World {
    let (sink, writes) = StoreSink::channel(256, Arc::new(PersistenceHealth::default()));
    let hub = Hub::with_store(Some(sink));
    for id in ["moved", "old"] {
        let text = |text: &str| text.to_owned();
        let (provider, directory) = (text(provider), text("/tmp"));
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
                    MovedMark::Abandon => "abandon".to_owned(),
                    MovedMark::Resume => "resume".to_owned(),
                    MovedMark::Cleared { applied } => format!("cleared {applied}"),
                    MovedMark::SetAside(_) => "set aside".to_owned(),
                    MovedMark::Keep(_) => "keep".to_owned(),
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

/// What the Machine says about the session's worker.
fn reported(epoch: &str, state: WorkerState, detail: Option<&str>) -> WorkerSnapshot {
    let mut worker = super::tests::snapshot("moved");
    epoch.clone_into(&mut worker.worker_epoch);
    worker.state = state;
    worker.current_turn_id = None;
    worker.exit_detail = detail.map(str::to_owned);
    worker
}

impl World {
    /// A prompt is with the worker and another one waits. Then an outage begins,
    /// and the worker's next event stays with the Machine.
    fn in_an_outage(&self) -> tokio::sync::mpsc::Receiver<DispatchReq> {
        let (sender, mut left) = tokio::sync::mpsc::channel(8);
        self.hub.set_dispatch_tx(sender);
        self.hub.set_status("moved", Status::Running, None);
        for id in ["first", "second"] {
            let (text, person) = (id.to_owned(), &RequestCaller::Person);
            self.hub
                .submit("moved", text, Vec::new(), Some(id.into()), person);
        }
        assert_eq!(left.try_recv().unwrap().cmid.as_deref(), Some("first"));
        self.hub.pause_output("moved", "w", 5);
        left
    }

    /// Heartbeats of the connection, with a store queue that works. The answer
    /// is how often the Machine was asked for the events of `w`.
    async fn heartbeats(&mut self, count: usize, worker: Option<WorkerSnapshot>) -> usize {
        let shared = &self.runtime.shared;
        match worker {
            Some(worker) => shared.workers.lock().insert("moved".into(), worker),
            None => shared.workers.lock().remove("moved"),
        };
        (shared.inventory_seen).store(true, std::sync::atomic::Ordering::Release);
        let mut sent = Vec::new();
        for _ in 0..count {
            ask_again(shared, &mut sent).await.unwrap();
            while let Ok(write) = self.writes.try_recv() {
                if let StoreWrite::Barrier { ack_id, .. } = write {
                    self.hub
                        .store_ack_sink()
                        .complete(ack_id.unwrap(), Ok(true));
                }
            }
            tokio::time::advance(std::time::Duration::from_secs(10)).await;
        }
        let sent = String::from_utf8_lossy(&sent);
        sent.matches("\"after_runtime_seq\"").count()
    }

    fn told(&self) -> usize {
        let (log, _) = self.hub.snapshot("moved").unwrap();
        let lost = |event: &Event| {
            matches!(event, Event::Lifecycle { status: Status::Interrupted, detail }
                if detail.as_deref() == Some(OUTPUT_LOST))
        };
        log.iter().filter(|row| lost(&row.event)).count()
    }
}

/// How the turn ended was among the lost events. Also for Claude, whose
/// sessions no import moves yet.
#[tokio::test(start_paused = true)]
async fn output_lost_with_its_worker_is_told_and_no_prompt_leaves_by_itself() {
    let ends = [
        Some(reported("w2", WorkerState::Running, None)),
        Some(reported("broker-moved", WorkerState::Crashed, None)),
        Some(reported("broker-moved", WorkerState::Exited, None)),
        Some(reported("w", WorkerState::Exited, Some("hibernated"))),
        None,
    ];
    for provider in ["codex", "claude-code"] {
        for end in &ends {
            let mut world = world_of(provider);
            let mut left = world.in_an_outage();
            let what = end.as_ref().map(|end| (&end.worker_epoch, end.state));
            // One to pass the barrier, one to ask.
            assert_eq!(world.heartbeats(2, end.clone()).await, 1, "{what:?}");
            assert_eq!(world.told(), 0, "asked first: {what:?}");
            assert!(world.hub.output_is_paused("moved"), "{what:?}");
            assert!(world.hub.release_history("moved").is_none());

            world.heartbeats(20, end.clone()).await;
            assert!(!world.hub.output_is_paused("moved"), "{what:?}");
            assert_eq!(world.told(), 1, "{what:?}");
            assert_eq!(world.hub.release_history("moved"), Some(true));
            assert_eq!(world.hub.status("moved"), Some(Status::Interrupted));
            // A worker in its place reports that it is idle.
            let idle = Status::Running;
            world.hub.project_runtime_status("moved", idle, None);
            assert!(left.try_recv().is_err(), "nothing leaves: {what:?}");

            world.hub.drain_now("moved", &RequestCaller::Person);
            let next = left.try_recv().unwrap();
            assert_eq!(next.cmid.as_deref(), Some("second"), "never the first");
            assert!(left.try_recv().is_err());
        }
    }
}

/// A crash can come after the line and before the end of the mark. The start
/// finds both.
#[tokio::test(start_paused = true)]
async fn a_pause_that_comes_back_is_told_once_and_needs_a_missing_event() {
    let mut world = world();
    let _left = world.in_an_outage();
    world.heartbeats(20, None).await;
    assert_eq!(world.told(), 1);
    world.hub.restore_pause("moved");
    assert!(world.hub.output_is_paused("moved"));
    world.heartbeats(20, None).await;
    assert!(!world.hub.output_is_paused("moved"));
    assert_eq!(world.told(), 1, "once");

    // A turn since then, and the ledger has the event of the mark. Only the
    // worker knows whether that was its last one.
    world.hub.set_status("moved", Status::Busy, None);
    world.hub.output_stored("moved", "w", 5);
    let mut worker = reported("w", WorkerState::Running, None);
    worker.last_runtime_seq = 5;
    world.hub.restore_pause("moved");
    world.heartbeats(2, Some(worker.clone())).await;
    assert!(!world.hub.output_is_paused("moved"));
    assert_eq!(world.told(), 1);

    worker.last_runtime_seq = 7;
    world.hub.restore_pause("moved");
    world.heartbeats(20, Some(worker)).await;
    assert!(world.hub.output_is_paused("moved"), "6 and 7 are missing");
    // Only a new connection can come without a worker that was listed.
    connected_anew(&world.runtime.shared);
    world.heartbeats(20, None).await;
    assert_eq!(world.told(), 2);

    // Nobody can say any more whether something is missing.
    world.hub.set_status("moved", Status::Busy, None);
    world.hub.restore_pause("moved");
    world.heartbeats(20, None).await;
    assert_eq!(world.told(), 3);
}

/// The waits of the old connection do not delay the new one, and no prompt
/// leaves for it.
#[tokio::test(start_paused = true)]
async fn a_new_connection_asks_at_once_and_soon_tells_a_loss() {
    for provider in ["codex", "claude-code"] {
        let mut world = world_of(provider);
        let mut left = world.in_an_outage();
        let ended = Some(reported("w", WorkerState::Exited, None));
        // Long enough for the longest wait between two requests.
        world.heartbeats(100, ended.clone()).await;
        assert!(world.heartbeats(12, ended).await <= 1);

        let gone = Some(reported("broker-moved", WorkerState::Exited, None));
        connected_anew(&world.runtime.shared);
        assert_eq!(world.heartbeats(1, gone.clone()).await, 1, "at once");
        assert_eq!(world.heartbeats(1, gone.clone()).await, 0, "and not again");
        assert_eq!(world.told(), 0, "asked first over this connection");
        assert!(left.try_recv().is_err());
        world.heartbeats(1, gone).await;
        assert_eq!(world.told(), 1);
        assert!(!world.hub.output_is_paused("moved"));
        assert!(left.try_recv().is_err(), "nothing leaves by itself");
    }
}

/// Its agent may have ended, but it stays until its events were acknowledged.
/// After a restart of the Machine it needs a moment to come back.
#[tokio::test(start_paused = true)]
async fn a_worker_that_may_have_its_events_is_not_given_up() {
    let waits = [
        Some(reported("w", WorkerState::Exited, None)),
        Some(reported(
            "w",
            WorkerState::Crashed,
            Some("the agent failed"),
        )),
        Some(reported("broker-moved", WorkerState::Starting, None)),
    ];
    for provider in ["codex", "claude-code"] {
        for worker in &waits {
            let mut world = world_of(provider);
            let mut left = world.in_an_outage();
            assert!(world.heartbeats(200, worker.clone()).await >= 5);
            assert!(world.hub.output_is_paused("moved"));
            assert_eq!(world.told(), 0);
            assert!(world.hub.release_history("moved").is_none());
            assert!(left.try_recv().is_err(), "nothing leaves");
        }
    }
}

/// The worker would take along what the Controller did not take.
#[tokio::test]
async fn no_idle_worker_is_put_to_sleep_during_a_pause() {
    let world = world();
    for id in ["moved", "old"] {
        let mut worker = super::tests::snapshot(id);
        (worker.state, worker.current_turn_id) = (WorkerState::Running, None);
        worker.reports_worker_pins = true;
        worker.worker_pinned_background_tasks = Some(0);
        let shared = &world.runtime.shared;
        shared.workers.lock().insert(id.into(), worker);
        world.hub.set_status(id, Status::Running, None);
    }
    let router = crate::runtime_router::RuntimeRouter::new();
    let machine = world.hub.session_machine_id("moved").unwrap();
    router.install(machine, Arc::clone(&world.runtime));
    let supervisor =
        crate::supervisor::Supervisor::new(world.hub.clone(), "/tmp".into(), 0, router);

    world.hub.pause_output("moved", "epoch-1", 5);
    let refused = supervisor.hibernate_session("moved").unwrap_err();
    assert!(refused.contains("could not be stored"), "{refused}");
    assert!(!world.runtime.hibernation_pending("moved"));
    supervisor.hibernate_session("old").unwrap();
    assert!(world.runtime.hibernation_pending("old"));
}

/// Its worker keeps what it says until a Controller has the session again.
#[tokio::test]
async fn output_of_a_session_that_was_left_out_is_not_acknowledged() {
    let mut world = world();
    let reason = "the ledger cannot be read".to_owned();
    let mark = crate::core::SessionMark::Unavailable(reason);
    world.hub.leave_out("left", None, mark);
    world.event("left", "w", 1).await;
    assert!(world.written().is_empty());
    assert!(world.acknowledged().is_empty());
    assert!(!super::inventory::command_admitted(
        &world.runtime.shared,
        "left"
    ));
    // The others go on.
    world.event("old", "w", 1).await;
    assert_eq!(world.acknowledged(), [1]);
}

fn wake_request(session: &str, seq: u64) -> Frame {
    Frame::WorkerEvent {
        session_id: session.into(),
        worker_epoch: "w".into(),
        agent_no: None,
        runtime_seq: seq,
        diagnostics: Vec::new(),
        event: RuntimeEvent::ScheduleWakeup {
            delay_seconds: 60,
            prompt: "wake".into(),
        },
    }
}

#[tokio::test]
async fn an_actor_wake_request_waits_for_storage_before_the_worker_ack() {
    let mut world = world();
    world
        .hub
        .show_actor("moved", Some(crate::core::ActorView::default()));
    let mut reports = world.hub.listen_for_actors();
    let runtime = world.runtime.clone();
    let mut sent = Vec::new();
    let delivery = handle_frame(&runtime.shared, wake_request("moved", 5), &mut sent);
    tokio::pin!(delivery);
    tokio::select! {
        biased;
        result = &mut delivery => {
            result.unwrap();
            panic!("worker position advanced before the actor saved the wake: {:?}", world.written());
        }
        report = reports.recv() => {
            let report = report.unwrap();
            assert_eq!(world.written(), ["begin", "end"]);
            report.stored.expect("wake receipt").send(()).unwrap();
        }
    }
    delivery.await.unwrap();
    assert_eq!(world.written(), ["begin", "end 5"]);
    world.stored(5).await;
    assert_eq!(world.acknowledged(), [5]);
    handle_frame(&runtime.shared, wake_request("moved", 5), &mut world.sent)
        .await
        .unwrap();
    assert_eq!(world.acknowledged(), [5]);
    assert!(reports.try_recv().is_err());
}

/// The legacy Hub has no durable worker sequence on a wakeup. Its transport
/// ACK is separate from admission. It must never arm on a failed save.
#[tokio::test]
async fn a_hub_wake_request_is_not_armed_by_the_worker_ack() {
    let mut world = world();
    let (tx, armed) = tokio::sync::mpsc::channel(1);
    world.hub.set_scheduler_tx(tx);
    handle_frame(
        &world.runtime.shared,
        wake_request("old", 1),
        &mut world.sent,
    )
    .await
    .unwrap();
    let StoreWrite::UpsertWakeup {
        ack_id: Some(id), ..
    } = world.writes.try_recv().unwrap()
    else {
        panic!("expected a pending wakeup write")
    };
    assert_eq!(world.acknowledged(), [1]);
    assert!(!world.hub.has_wakeup("old"));
    world
        .hub
        .store_ack_sink()
        .complete(id, Err("failed".into()));
    tokio::task::yield_now().await;
    assert!(!world.hub.has_wakeup("old"));
    assert!(armed.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_slow_actor_wake_request_holds_later_acks_and_reuses_its_receipt() {
    let mut world = world();
    world
        .hub
        .show_actor("old", Some(crate::core::ActorView::default()));
    let mut reports = world.hub.listen_for_actors();
    let runtime = world.runtime.clone();
    for seq in [1, 2, 1] {
        handle_frame(&runtime.shared, wake_request("old", seq), &mut world.sent)
            .await
            .unwrap();
        assert!(world.acknowledged().is_empty());
    }
    let report = reports.try_recv().unwrap();
    assert!(reports.is_empty());
    report.stored.unwrap().send(()).unwrap();
    handle_frame(&runtime.shared, wake_request("old", 1), &mut world.sent)
        .await
        .unwrap();
    assert_eq!(world.acknowledged(), [1]);
    assert!(reports.is_empty());
}
