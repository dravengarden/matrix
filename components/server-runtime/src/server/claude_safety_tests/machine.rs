//! A Machine broker that records the prompts it is asked to deliver. Its
//! workers belong to it, as detached workers do, so they outlive a Controller.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::json;
use tokio::net::UnixStream;
use tokio::sync::mpsc;

use crate::runtime_wire::{
    CoreCommand, Frame, FrameReader, PROTOCOL_VERSION, RuntimeEvent, StartSession, WorkerSnapshot,
    WorkerState, write_frame,
};

const EPOCH: &str = "worker-1";
/// Two rounds of the 2 s retry of held prompts, the slowest path to a send.
const QUIET: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Delivered {
    pub(super) session: String,
    pub(super) id: String,
    pub(super) text: String,
}

#[derive(Default)]
struct Worker {
    /// What it was started with, which it reports with every snapshot.
    launch: Option<StartSession>,
    turn: Option<String>,
    last_seq: u64,
    /// Events no Controller has acknowledged.
    unread: Vec<(u64, RuntimeEvent)>,
}

#[derive(Default)]
struct State {
    workers: BTreeMap<String, Worker>,
    delivered: Vec<Delivered>,
    /// Accept a prompt without telling the Controller.
    silent: bool,
    overlapping: usize,
    frames: Vec<String>,
    connection: Option<mpsc::UnboundedSender<Frame>>,
}

impl State {
    fn send(&self, frame: Frame) {
        if let Some(connection) = &self.connection {
            let _ = connection.send(frame);
        }
    }

    fn event(&mut self, session: &str, event: RuntimeEvent) {
        let worker = self.workers.get_mut(session).unwrap();
        worker.last_seq += 1;
        worker.unread.push((worker.last_seq, event.clone()));
        self.send(event_frame(
            session,
            worker_seq(&self.workers, session),
            event,
        ));
    }

    fn snapshot(&self, session: &str) -> WorkerSnapshot {
        let worker = &self.workers[session];
        let mut snapshot: WorkerSnapshot = serde_json::from_value(json!({
            "session_id": session, "worker_epoch": EPOCH, "generation": "test-generation",
            "state": if worker.turn.is_some() { "busy" } else { "running" },
            "agent_session_id": format!("native-{session}"),
            "native_thread_materialized": true,
            "config_options": [],
        }))
        .unwrap();
        snapshot.current_turn_id.clone_from(&worker.turn);
        snapshot.last_runtime_seq = worker.last_seq;
        snapshot.launch.clone_from(&worker.launch);
        snapshot
    }
}

fn worker_seq(workers: &BTreeMap<String, Worker>, session: &str) -> u64 {
    workers[session].last_seq
}

fn event_frame(session: &str, runtime_seq: u64, event: RuntimeEvent) -> Frame {
    Frame::WorkerEvent {
        agent_no: None,
        session_id: session.into(),
        worker_epoch: EPOCH.into(),
        runtime_seq,
        event,
        diagnostics: Vec::new(),
    }
}

#[derive(Clone, Default)]
pub(super) struct Machine(Arc<Mutex<State>>);

impl Machine {
    /// Stop (or start) answering prompts: the Controller cannot know whether
    /// a silent one ran.
    pub(super) fn set_silent(&self, silent: bool) {
        self.0.lock().silent = silent;
    }

    pub(super) fn delivered(&self) -> Vec<Delivered> {
        self.0.lock().delivered.clone()
    }

    /// Prompts that reached a worker which was still running a turn.
    pub(super) fn overlapping(&self) -> usize {
        self.0.lock().overlapping
    }

    pub(super) fn running(&self) -> usize {
        let state = self.0.lock();
        state.workers.values().filter(|w| w.turn.is_some()).count()
    }

    /// End every running turn at the same moment.
    pub(super) fn finish_all(&self) {
        let mut state = self.0.lock();
        let running: Vec<_> = state
            .workers
            .iter_mut()
            .filter_map(|(id, worker)| Some((id.clone(), worker.turn.take()?)))
            .collect();
        for (session, turn_id) in running {
            state.event(
                &session,
                RuntimeEvent::TurnEnded {
                    turn_id,
                    stop_reason: "EndTurn".into(),
                    usage: None,
                },
            );
            state.event(
                &session,
                RuntimeEvent::Status {
                    state: WorkerState::Running,
                    detail: None,
                },
            );
        }
    }

    /// Whether the Machine receives `count` prompts within a minute.
    pub(super) async fn wait_for(&self, count: usize) -> bool {
        let reached = tokio::time::timeout(Duration::from_secs(60), async {
            while self.0.lock().delivered.len() < count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        reached.await.is_ok()
    }

    /// The latest frames the Controller sent, for a failure message.
    pub(super) fn frames(&self) -> Vec<String> {
        self.0.lock().frames.iter().rev().take(8).cloned().collect()
    }

    /// Everything delivered once nothing has arrived for a while.
    pub(super) async fn settled(&self) -> Vec<Delivered> {
        loop {
            let before = self.delivered();
            tokio::time::sleep(QUIET).await;
            if self.delivered() == before {
                return before;
            }
        }
    }

    pub(super) fn drop_connection(&self) {
        self.0.lock().connection = None;
    }

    /// The Controller's end of a new connection.
    pub(super) fn connect(&self) -> UnixStream {
        let (controller, broker) = UnixStream::pair().unwrap();
        let (sender, mut outgoing) = mpsc::unbounded_channel();
        self.0.lock().connection = Some(sender);
        let (reader, mut writer) = broker.into_split();
        let machine = self.clone();
        tokio::spawn(async move {
            let mut reader = FrameReader::new(reader);
            loop {
                tokio::select! {
                    frame = outgoing.recv() => {
                        let Some(frame) = frame else { return };
                        if write_frame(&mut writer, &frame).await.is_err() { return }
                    }
                    frame = reader.next() => {
                        let Ok(Some(frame)) = frame else { return };
                        machine.receive(frame);
                    }
                }
            }
        });
        controller
    }

    fn receive(&self, frame: Frame) {
        let mut state = self.0.lock();
        state
            .frames
            .push(format!("{frame:?}").chars().take(200).collect());
        match frame {
            Frame::Hello { .. } => {
                let workers = state.workers.keys().map(|id| state.snapshot(id)).collect();
                state.send(Frame::Welcome {
                    protocol: PROTOCOL_VERSION,
                    controller_epoch: 1,
                    workers,
                });
                // The broker has every worker repeat what no Controller has
                // acknowledged, right after the welcome.
                for (session, worker) in &state.workers {
                    for (seq, event) in &worker.unread {
                        state.send(event_frame(session, *seq, event.clone()));
                    }
                }
            }
            Frame::Heartbeat => state.send(Frame::Heartbeat),
            Frame::Ack {
                session_id,
                runtime_seq,
                ..
            } => {
                if let Some(worker) = state.workers.get_mut(&session_id) {
                    worker.unread.retain(|(seq, _)| *seq > runtime_seq);
                }
            }
            Frame::CoreCommand { command } => command_received(&mut state, command),
            _ => {}
        }
    }
}

fn acknowledge(state: &State, session_id: String, command_id: String) {
    state.send(Frame::CommandAck {
        busy: None,
        session_id,
        command_id,
        accepted: true,
        reason: None,
    });
}

fn command_received(state: &mut State, command: CoreCommand) {
    match command {
        CoreCommand::EnsureSession { session } => {
            let id = session.session_id.clone();
            if !session.adopt_only {
                state.workers.entry(id.clone()).or_insert_with(|| Worker {
                    launch: Some(session),
                    ..Worker::default()
                });
            }
            acknowledge(state, id.clone(), format!("ensure:{id}"));
            if state.workers.contains_key(&id) {
                state.send(Frame::Snapshot {
                    worker: Box::new(state.snapshot(&id)),
                });
            }
        }
        CoreCommand::Prompt {
            session_id,
            command_id,
            turn_id,
            content,
            cmid,
            ..
        } => {
            let text = content
                .iter()
                .filter_map(|block| block["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            state.delivered.push(Delivered {
                session: session_id.clone(),
                id: cmid.unwrap_or_default(),
                text,
            });
            if state.silent {
                return;
            }
            let worker = state.workers.get_mut(&session_id).unwrap();
            let busy = worker.turn.replace(turn_id.clone()).is_some();
            state.overlapping += usize::from(busy);
            acknowledge(state, session_id.clone(), command_id.clone());
            state.event(
                &session_id,
                RuntimeEvent::TurnStarted {
                    turn_id,
                    command_id,
                },
            );
            state.event(
                &session_id,
                RuntimeEvent::Status {
                    state: WorkerState::Busy,
                    detail: None,
                },
            );
        }
        _ => {}
    }
}
