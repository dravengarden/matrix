//! Fake workers on one side and a fake Controller on the other, both in frames.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::net::UnixStream;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use super::super::account_unit::new_registered_peer;
use super::super::tests::test_provider_store;
use super::super::{Broker, Controller, MachineBrokerArgs, SpawnMode, handle_core};
use super::{GAP, UNFINISHED};
use crate::runtime_wire::{
    Frame, PROTOCOL_VERSION, RuntimeEvent, StartSession, WorkerState, write_frame,
};

const LEASE: u64 = 7;

struct World {
    broker: Arc<Broker>,
    /// What the workers `a` and `b` are told.
    workers: [UnboundedReceiver<Frame>; 2],
    controller: UnboundedReceiver<Frame>,
}

/// Both workers have events up to 3, and the Controller acknowledged 1.
fn world() -> World {
    let broker = Arc::new(Broker::new(MachineBrokerArgs {
        socket: "/tmp/unused.sock".into(),
        worker_command: "/bin/false".into(),
        desired_generation: "gen-1".to_owned(),
        spawn_mode: SpawnMode::Direct,
        worker_environment: Default::default(),
        provider_store: test_provider_store(),
        worktree_root: std::path::PathBuf::from("/tmp/unused-worktrees").into(),
        configured_workspaces: None,
        worker_ready_timeout: Duration::from_millis(10),
        call_context_root: None,
        memory_relay: None,
        host_ipv4_only_egress: None,
    }));
    let (tx, controller) = unbounded_channel();
    *broker.controller.lock() = Some(Controller {
        lease: LEASE,
        tx,
        protocol: PROTOCOL_VERSION,
        outer_machine_protocol: None,
    });
    let workers = [("a", 1), ("b", 2)].map(|(id, connection)| {
        let (tx, frames) = unbounded_channel();
        let peer = new_registered_peer(id, "epoch", "gen-1", None, connection, tx, true, false);
        broker.workers.lock().insert(id.to_owned(), peer);
        frames
    });
    let mut world = World {
        broker,
        workers,
        controller,
    };
    for seq in 1..=3 {
        world.event("a", 1, seq);
        world.event("b", 2, seq);
    }
    for id in ["a", "b"] {
        let (id, epoch) = (id.to_owned(), "epoch".to_owned());
        world
            .broker
            .acknowledge_from_controller(LEASE, id, epoch, 1);
    }
    world.heard();
    world.told(0);
    world.told(1);
    world
}

impl World {
    fn event(&self, id: &str, connection: u64, runtime_seq: u64) {
        let event = RuntimeEvent::Update {
            update: serde_json::json!({"sessionUpdate": "agent_message_chunk"}),
            cmid: None,
        };
        let (session, epoch) = (id.to_owned(), "epoch".to_owned());
        self.broker
            .handle_worker_event(id, connection, session, epoch, runtime_seq, event, vec![]);
    }

    fn ask(&self, id: &str, now: Instant) -> bool {
        self.broker
            .replay_session_for_controller(LEASE, id, "epoch", now)
    }

    /// The events the Controller got since the last call.
    fn heard(&mut self) -> Vec<(String, u64)> {
        let mut heard = Vec::new();
        while let Ok(frame) = self.controller.try_recv() {
            if let Frame::WorkerEvent {
                session_id,
                runtime_seq,
                ..
            } = frame
            {
                heard.push((session_id, runtime_seq));
            }
        }
        heard
    }

    /// The snapshots the Controller got since the last call, each with its epoch
    /// and whether it says that the worker ended.
    fn snapshots(&mut self) -> Vec<(String, bool)> {
        let mut snapshots = Vec::new();
        while let Ok(frame) = self.controller.try_recv() {
            let Frame::Snapshot { worker } = frame else {
                panic!("only a snapshot: {frame:?}");
            };
            let ended = matches!(worker.state, WorkerState::Crashed | WorkerState::Exited);
            snapshots.push((worker.worker_epoch, ended));
        }
        snapshots
    }

    fn told(&mut self, worker: usize) -> Vec<Frame> {
        std::iter::from_fn(|| self.workers[worker].try_recv().ok()).collect()
    }
}

fn replay(id: &str, after_runtime_seq: u64) -> Frame {
    Frame::Replay {
        session_id: id.into(),
        worker_epoch: "epoch".into(),
        after_runtime_seq,
    }
}

#[tokio::test]
async fn one_session_repeats_what_was_not_acknowledged() {
    let mut world = world();
    let (machine, controller) = UnixStream::pair().unwrap();
    let (mut reader, _keep) = machine.into_split();
    let (_, mut writer) = controller.into_split();
    // The Controller's own idea of the position does not matter. The second
    // frame comes while the first replay runs.
    write_frame(&mut writer, &replay("a", 99)).await.unwrap();
    write_frame(&mut writer, &replay("a", 0)).await.unwrap();
    write_frame(&mut writer, &replay("unknown", 0))
        .await
        .unwrap();
    drop(writer);
    handle_core(world.broker.clone(), LEASE, &mut reader)
        .await
        .unwrap();
    // Nothing else, so no prompt, and nothing for the other worker.
    assert_eq!(world.told(0), [replay("a", 1)]);
    assert!(world.told(1).is_empty());

    // An event sent before the worker heard of it does not overtake.
    world.event("a", 1, 4);
    world.event("b", 2, 4);
    for seq in 2..=4 {
        world.event("a", 1, seq);
    }
    let of_a = [2, 3, 4].map(|seq| ("a".to_owned(), seq));
    let mut expected = vec![("b".to_owned(), 4)];
    expected.extend(of_a);
    assert_eq!(world.heard(), expected);
}

#[test]
fn replays_of_a_session_are_apart() {
    let mut world = world();
    let start = Instant::now();
    assert!(world.ask("a", start));
    assert!(!world.ask("a", start + GAP), "it still runs");
    assert!(world.ask("b", start), "the other session has its own limit");
    for seq in 2..=3 {
        world.event("a", 1, seq);
    }
    assert!(!world.ask("a", start + GAP / 2), "too early");
    assert!(world.ask("a", start + GAP));
    // This one never finishes.
    assert!(!world.ask("a", start + GAP + UNFINISHED / 2));
    assert!(world.ask("a", start + GAP + UNFINISHED));
    assert_eq!(world.told(0), vec![replay("a", 1); 3]);
    assert_eq!(world.told(1), [replay("b", 1)]);
}

#[test]
fn only_the_current_controller_and_a_live_worker_count() {
    let mut world = world();
    let now = Instant::now();
    let broker = &world.broker;
    assert!(!broker.replay_session_for_controller(LEASE - 1, "a", "epoch", now));
    assert!(!broker.replay_session_for_controller(LEASE, "a", "older", now));
    broker.workers.lock().get_mut("a").unwrap().welcomed = false;
    assert!(!world.ask("a", now), "it gets one with its welcome");
    broker.workers.lock().get_mut("a").unwrap().welcomed = true;
    broker.cancelled_sessions.lock().insert("a".to_owned());
    assert!(!world.ask("a", now), "it is deleted");
    broker.cancelled_sessions.lock().clear();
    let (id, epoch) = ("a".to_owned(), "epoch".to_owned());
    broker.acknowledge_from_controller(LEASE, id, epoch, 3);
    assert!(!world.ask("a", now), "nothing is missing");
    world.broker.controller.lock().take();
    assert!(!world.ask("b", now));
    let told = world.told(0);
    assert!(told.iter().all(|frame| matches!(frame, Frame::Ack { .. })));
    assert!(world.told(1).is_empty());
}

#[test]
fn a_replay_that_came_with_the_connection_is_not_doubled() {
    let mut world = world();
    Broker::arm_all_worker_replays_locked(&mut world.broker.workers.lock());
    world.told(0);
    let start = Instant::now();
    assert!(!world.ask("a", start));
    assert!(world.told(0).is_empty());
    assert!(world.ask("a", start + UNFINISHED), "it never finished");
}

/// Only the snapshot: no worker is started, stopped or asked for anything.
#[test]
fn a_request_for_a_worker_that_is_gone_is_answered_with_the_snapshot() {
    let mut world = world();
    let start = Instant::now();
    let session: StartSession = serde_json::from_value(serde_json::json!({
        "session_id": "a", "provider": "claude-code", "cwd": "/tmp", "generation": "gen-1",
        "agent_session_id": null, "system": false,
    }))
    .unwrap();
    (world.broker.sessions.lock()).insert("a".to_owned(), session);

    // Another one took its place.
    let broker = Arc::clone(&world.broker);
    let ask = |epoch: &str, now| broker.replay_session_for_controller(LEASE, "a", epoch, now);
    assert!(!ask("older", start));
    assert_eq!(world.snapshots(), [("epoch".to_owned(), false)]);

    let worker = broker.workers.lock().remove("a");
    for state in [WorkerState::Crashed, WorkerState::Exited] {
        let start = start + GAP * if state == WorkerState::Crashed { 1 } else { 2 };
        broker.session_states.lock().insert("a".to_owned(), state);
        assert!(!ask("epoch", start));
        assert!(!ask("epoch", start + GAP / 2));
        assert_eq!(world.snapshots(), [("broker-a".to_owned(), true)], "once");
    }
    // It may still come back after the Machine's own restart.
    broker.session_states.lock().remove("a");
    assert!(!ask("epoch", start + GAP * 3));
    assert_eq!(world.snapshots(), [("broker-a".to_owned(), false)]);

    // Neither an unknown nor a deleted session is told, nor an old Controller.
    let later = start + GAP * 4;
    assert!(!world.ask("unknown", later));
    assert!(!broker.replay_session_for_controller(LEASE - 1, "a", "epoch", later));
    broker.cancelled_sessions.lock().insert("a".to_owned());
    assert!(!ask("epoch", later));
    assert!(world.snapshots().is_empty());

    assert!(broker.launching.lock().is_empty());
    assert!(broker.pending_commands.lock().is_empty());
    assert_eq!(broker.workers.lock().len(), 1, "only the other session's");
    assert!(world.told(0).is_empty() && world.told(1).is_empty());
    drop(worker);
}
