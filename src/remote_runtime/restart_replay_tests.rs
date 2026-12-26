//! A turn that ended while no Controller was connected. Its worker reports
//! itself idle first and repeats the unacknowledged events, with the end of the
//! turn, right after that.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tokio::sync::mpsc;

use super::tests::snapshot;
use super::{Frame, RemoteRuntime, RuntimeEvent, WorkerSnapshot, WorkerState, handle_frame};
use crate::core::{
    BEFORE_THE_ROW, DispatchReq, Envelope, Event, Hub, QueuedMessage, REPEAT_LIMIT,
    RestoredSession, Status,
};
use crate::project_placement::{EgressConnection, RuntimeRestrictions, test_host};
use crate::prompt_origin::DeliveryOrigin;

mod disconnects;

const ID: &str = "restored";
const PROVIDERS: [&str; 2] = ["codex", "claude-code"];

struct World {
    hub: Hub,
    runtime: Arc<RemoteRuntime>,
    dispatches: mpsc::Receiver<DispatchReq>,
    /// The fake proof of the Machine lasts as long as this.
    _evidence: EgressConnection,
}

fn chunk(kind: &str, text: &str) -> serde_json::Value {
    json!({"sessionUpdate": kind, "content": {"type": "text", "text": text}})
}

/// A new Controller that restored a running turn and one waiting prompt.
fn restarted(provider: &str) -> World {
    restarted_with(provider, true)
}

fn restarted_with(provider: &str, holds_prompt: bool) -> World {
    let mut meta = crate::store::fixtures::session(ID);
    provider.clone_into(&mut meta.provider);
    meta.status = Status::Busy;
    let machine = format!("test-replay-{}", uuid::Uuid::new_v4().simple());
    meta.machine_id.clone_from(&machine);
    let events = [
        Event::Lifecycle {
            status: Status::Busy,
            detail: None,
        },
        Event::Update {
            update: if holds_prompt {
                chunk("user_message_chunk", "the question")
            } else {
                chunk("agent_message_chunk", "a long answer")
            },
        },
    ];
    let row = |(seq, event)| Envelope {
        session_id: ID.into(),
        seq,
        cmid: Some("first".into()),
        event,
    };
    let origin = DeliveryOrigin::controller("test".into());
    let hub = Hub::new();
    let (floor, prove) = test_host(&machine);
    let placed = [format!("claude-code={machine}")];
    hub.configure_runtime_restrictions(Arc::new(
        RuntimeRestrictions::with_test_inventory(&placed, &floor).unwrap(),
    ));
    let evidence = prove();
    hub.restore_reconciling_runtime(vec![RestoredSession {
        meta,
        log: (0..).zip(events).map(row).collect(),
        event_count: 2,
        reached_start: true,
        next_seq: 2,
        queue: vec![QueuedMessage {
            id: "q2".into(),
            text: "the next question".into(),
            content: vec![],
            cmid: Some("second".into()),
            schedule: None,
            origin: Some(origin.clone()),
            initiator: Some(origin),
            explicit: None,
        }],
        drafts: vec![],
        config_options: None,
        config_preferences: json!({}),
        mobile_review_state: serde_json::Value::Null,
        folder_id: None,
        last_event_at_ms: None,
    }]);
    let (tx, dispatches) = mpsc::channel(8);
    hub.set_dispatch_tx(tx);
    World {
        runtime: RemoteRuntime::for_test(hub.clone(), vec![]),
        hub,
        dispatches,
        _evidence: evidence,
    }
}

impl World {
    /// The inventory of a new connection: the worker lives and is idle.
    async fn idle_worker(&self) {
        self.worker(WorkerState::Running, None).await;
    }

    async fn worker(&self, state: WorkerState, turn: Option<&str>) {
        let worker = self.report(state, turn);
        super::update_worker_snapshots(&self.runtime.shared, vec![worker], super::PROTOCOL_VERSION)
            .await;
    }

    fn report(&self, state: WorkerState, turn: Option<&str>) -> WorkerSnapshot {
        let mut worker = snapshot(ID);
        worker.state = state;
        worker.current_turn_id = turn.map(str::to_owned);
        worker.last_runtime_seq = 12;
        let provider = self.hub.session_info(ID).unwrap().meta.provider;
        worker.launch.as_mut().unwrap().provider = provider;
        worker
    }

    async fn idle(&self, runtime_seq: u64) {
        let idle = RuntimeEvent::Status {
            state: WorkerState::Running,
            detail: None,
        };
        self.event(runtime_seq, idle).await;
    }

    fn assert_waits(&mut self) {
        assert!(self.hub.awaits_repeats(ID));
        assert_eq!(self.hub.status(ID), Some(Status::Busy));
        assert!(self.interruptions().is_empty());
        assert!(
            self.dispatched().is_empty(),
            "nothing leaves while it waits"
        );
    }

    async fn event(&self, runtime_seq: u64, event: RuntimeEvent) {
        let frame = Frame::WorkerEvent {
            agent_no: None,
            session_id: ID.into(),
            worker_epoch: "epoch-1".into(),
            runtime_seq,
            event,
            diagnostics: vec![],
        };
        handle_frame(&self.runtime.shared, frame, &mut Vec::new())
            .await
            .unwrap();
    }

    async fn replay(&self, stop_reason: &str) {
        let update = chunk("agent_message_chunk", "the answer");
        self.event(10, RuntimeEvent::Update { cmid: None, update })
            .await;
        let ended = RuntimeEvent::TurnEnded {
            turn_id: "turn-1".into(),
            stop_reason: stop_reason.into(),
            usage: None,
        };
        self.event(11, ended).await;
        self.idle(12).await;
    }

    fn log(&self) -> Vec<Event> {
        let (log, _) = self.hub.snapshot(ID).unwrap();
        log.into_iter().map(|row| row.event.clone()).collect()
    }

    fn interruptions(&self) -> Vec<Option<String>> {
        let interruption = |event| match event {
            Event::Lifecycle {
                status: Status::Interrupted,
                detail,
            } => Some(detail),
            _ => None,
        };
        self.log().into_iter().filter_map(interruption).collect()
    }

    fn dispatched(&mut self) -> Vec<String> {
        std::iter::from_fn(|| self.dispatches.try_recv().ok())
            .map(|sent| sent.text)
            .collect()
    }
}

/// For both providers, and whichever way the end is spelled.
const ENDS: [(&str, &str); 4] = [
    ("codex", "end_turn"),
    ("claude-code", "EndTurn"),
    ("codex", "cancelled"),
    ("claude-code", "Cancelled"),
];

fn finished(reason: &str) -> bool {
    crate::core::normal_turn_completion(reason)
}

#[tokio::test]
async fn a_turn_whose_end_is_still_repeated_is_not_reported_as_cut_off() {
    for provider in PROVIDERS {
        let mut world = restarted(provider);
        world.idle_worker().await;
        world.assert_waits();
        world.replay("end_turn").await;
        assert!(world.interruptions().is_empty(), "{provider}");
        assert_eq!(world.dispatched(), ["the next question"], "{provider}");
        // A worker repeats what was not acknowledged.
        world.replay("end_turn").await;
        world.idle_worker().await;
        assert!(world.dispatched().is_empty(), "{provider}");
        assert!(world.interruptions().is_empty(), "{provider}");
        let log = world.log();
        let answers = log.iter().filter(|event| {
            matches!(event, Event::Update { update } if update["content"]["text"] == "the answer")
        });
        assert_eq!(answers.count(), 1, "{provider}");
        let ends = log.iter().filter(|e| matches!(e, Event::TurnEnd { .. }));
        assert_eq!(ends.count(), 1, "{provider}");
    }
}

/// The held history of a long turn no longer has its prompt.
#[tokio::test]
async fn a_repeated_end_counts_without_the_prompt_of_its_turn() {
    for (provider, reason) in ENDS {
        let mut world = restarted_with(provider, false);
        world.idle_worker().await;
        world.assert_waits();
        world.replay(reason).await;
        assert!(!world.hub.is_reported_cut_off(ID), "{provider} {reason}");
        if finished(reason) {
            assert!(world.interruptions().is_empty(), "{provider} {reason}");
            assert_eq!(world.dispatched(), ["the next question"]);
        } else {
            assert_eq!(world.interruptions().len(), 1, "{provider} {reason}");
            assert!(world.dispatched().is_empty(), "{provider} {reason}");
        }
    }
}

#[tokio::test]
async fn a_repeated_cancelled_end_holds_the_queue() {
    for (provider, asked) in [
        ("codex", false),
        ("codex", true),
        ("claude-code", false),
        ("claude-code", true),
    ] {
        let mut world = restarted(provider);
        if asked {
            world.hub.note_stop_asked(ID);
        }
        world.idle_worker().await;
        world.assert_waits();
        world.replay("cancelled").await;
        world.idle_worker().await;
        assert_eq!(world.hub.status(ID), Some(Status::Interrupted));
        let rows = world.interruptions();
        assert_eq!(rows.len(), 1, "{provider}: {rows:?}");
        assert!(!world.hub.is_reported_cut_off(ID), "{provider}: {rows:?}");
        assert!(world.dispatched().is_empty(), "{provider}");
    }
}

/// Without this a prompt would leave although the turn has not ended.
#[tokio::test]
async fn an_older_idle_edge_does_not_free_the_waiting_slot() {
    for provider in PROVIDERS {
        let mut world = restarted(provider);
        world.idle_worker().await;
        world.idle(9).await;
        world.assert_waits();
        world.replay("end_turn").await;
        assert_eq!(world.dispatched(), ["the next question"], "{provider}");
    }
}

/// Neither a prompt that comes back nor a new one leaves before the turn is
/// judged, and an interruption holds them after it.
#[tokio::test]
async fn prompts_that_arrive_meanwhile_wait_too() {
    for provider in PROVIDERS {
        let mut world = restarted(provider);
        world.idle_worker().await;
        let origin = Some(DeliveryOrigin::controller("test".into()));
        let (cmid, by) = (Some("returned".into()), origin.clone());
        world
            .hub
            .requeue_prompt(ID, "came back".into(), vec![], cmid, origin, by);
        let _ = world
            .hub
            .submit_automatic(ID, "new".into(), "new".into(), "schedule");
        world.assert_waits();
        world.idle(12).await;
        assert!(world.hub.is_reported_cut_off(ID), "{provider}");
        assert!(world.dispatched().is_empty(), "{provider}");
    }
}

#[tokio::test]
async fn the_last_event_without_an_end_settles_the_turn() {
    for provider in PROVIDERS {
        let mut world = restarted(provider);
        world.idle_worker().await;
        let update = chunk("agent_message_chunk", "half an answer");
        let update = RuntimeEvent::Update { cmid: None, update };
        world.event(11, update).await;
        world.assert_waits();
        world.idle(12).await;
        assert!(world.hub.is_reported_cut_off(ID), "{provider}");
        assert_eq!(world.interruptions().len(), 1, "{provider}");
        assert!(world.dispatched().is_empty(), "{provider}");
        // It has nothing left to repeat.
        world.idle_worker().await;
        assert_eq!(world.interruptions().len(), 1, "{provider}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_worker_that_repeats_nothing_is_judged_in_time() {
    for provider in PROVIDERS {
        let mut world = restarted(provider);
        world.idle_worker().await;
        tokio::time::sleep(REPEAT_LIMIT.saturating_sub(Duration::from_secs(1))).await;
        world.assert_waits();
        // Neither a new report nor a new connection starts the time again.
        world.idle_worker().await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(world.hub.is_reported_cut_off(ID), "{provider}");
        assert!(!world.hub.runtime_reconciliation_pending(), "{provider}");
        assert_eq!(world.interruptions().len(), 1, "{provider}");
        tokio::time::sleep(2 * REPEAT_LIMIT).await;
        assert_eq!(world.interruptions().len(), 1, "{provider}");
        assert!(world.dispatched().is_empty(), "{provider}");
    }
}

#[tokio::test(start_paused = true)]
async fn an_end_that_comes_too_late_corrects_the_history() {
    for (provider, reason) in ENDS {
        let mut world = restarted(provider);
        world.hub.note_stop_asked(ID);
        world.idle_worker().await;
        tokio::time::sleep(REPEAT_LIMIT + Duration::from_secs(1)).await;
        assert!(world.hub.is_reported_cut_off(ID), "{provider} {reason}");
        world.replay(reason).await;
        assert!(!world.hub.is_reported_cut_off(ID), "{provider} {reason}");
        let rows = world.interruptions();
        if finished(reason) {
            assert_eq!(rows.len(), 1, "{provider} {reason}: {rows:?}");
            assert_eq!(world.dispatched(), ["the next question"]);
        } else {
            assert_eq!(rows.len(), 2, "{provider} {reason}: {rows:?}");
            assert_eq!(world.hub.status(ID), Some(Status::Interrupted));
            assert!(world.dispatched().is_empty(), "{provider} {reason}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_worker_that_has_the_turn_after_all_keeps_it() {
    for provider in PROVIDERS {
        let mut world = restarted(provider);
        world.idle_worker().await;
        world.worker(WorkerState::Busy, Some("turn-1")).await;
        assert!(!world.hub.runtime_reconciliation_pending(), "{provider}");
        tokio::time::sleep(2 * REPEAT_LIMIT).await;
        assert_eq!(world.hub.status(ID), Some(Status::Busy), "{provider}");
        assert!(world.interruptions().is_empty(), "{provider}");
        assert!(world.dispatched().is_empty(), "{provider}");
    }
}

/// The wait belongs to one turn: a session that stopped, and works again before
/// the time is over, is not judged by it.
#[tokio::test(start_paused = true)]
async fn a_later_turn_is_not_judged_by_an_older_wait() {
    for provider in PROVIDERS {
        let world = restarted(provider);
        world.idle_worker().await;
        world.hub.set_status(ID, Status::Starting, None);
        world.hub.set_status(ID, Status::Busy, None);
        tokio::time::sleep(2 * REPEAT_LIMIT).await;
        assert_eq!(world.hub.status(ID), Some(Status::Busy), "{provider}");
        assert!(world.interruptions().is_empty(), "{provider}");
    }
}

#[tokio::test]
async fn an_end_that_is_repeated_first_needs_no_wait() {
    for (provider, reason) in ENDS {
        let mut world = restarted(provider);
        world.replay(reason).await;
        world.idle_worker().await;
        assert!(!world.hub.runtime_reconciliation_pending());
        assert!(!world.hub.is_reported_cut_off(ID), "{provider} {reason}");
        assert!(world.dispatched().len() <= 1, "{provider} {reason}");
    }
}

/// The first report comes while the sweep that found none is at work.
#[tokio::test]
async fn a_sweep_does_not_judge_a_worker_that_has_just_reported() {
    for provider in PROVIDERS {
        let mut world = restarted(provider);
        let idle = world.report(WorkerState::Running, None);
        let hub = world.hub.clone();
        let interrupted = hub.finalize_settled_runtime_reconciliation(|_| {
            assert!(hub.accept_runtime_snapshot(&idle, true));
            true
        });
        assert!(interrupted.is_empty(), "{provider}");
        world.assert_waits();
        world.replay("end_turn").await;
        assert!(world.interruptions().is_empty(), "{provider}");
        assert_eq!(world.dispatched(), ["the next question"], "{provider}");
    }
}

/// The time is over and the history has no end; before the row about it is
/// written, the end arrives.
#[tokio::test(start_paused = true)]
async fn an_end_that_arrives_with_the_judgement_still_counts() {
    for (provider, reason) in ENDS {
        let mut world = restarted(provider);
        world.idle_worker().await;
        tokio::time::advance(REPEAT_LIMIT).await;
        let (hub, normal) = (world.hub.clone(), finished(reason));
        let (joined, ending) = std::sync::mpsc::channel();
        BEFORE_THE_ROW.set(Some(Box::new(move || {
            let end = std::thread::spawn(move || {
                hub.restored_turn_ended(ID, normal);
                hub.end_turn(ID, Some("turn-1"), normal);
            });
            // Enough to end, unless it has to wait for the judgement.
            std::thread::sleep(Duration::from_millis(200));
            joined.send(end).unwrap();
        })));
        world.hub.end_late_repeats(ID);
        ending.try_recv().unwrap().join().unwrap();
        assert!(!world.hub.is_reported_cut_off(ID), "{provider} {reason}");
        let (status, sent) = if normal {
            (Status::Running, vec!["the next question"])
        } else {
            (Status::Interrupted, vec![])
        };
        assert_eq!(world.hub.status(ID), Some(status), "{provider} {reason}");
        assert_eq!(world.dispatched(), sent, "{provider} {reason}");
    }
}
