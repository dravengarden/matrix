//! A Machine broker that records the prompts it is asked to deliver. Its
//! workers belong to it, as detached workers do, so they outlive a Controller.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::json;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;

use crate::runtime_wire::{
    BtwEventPayload, CoreCommand, Frame, FrameReader, PROTOCOL_VERSION, RuntimeEvent, StartSession,
    WorkerSnapshot, WorkerState, write_frame,
};

/// Two rounds of the 2 s retry of held prompts, the slowest path to a send.
const QUIET: Duration = Duration::from_secs(5);

/// The broker's own words, which the Controller reads.
const CRASHED_REFUSAL: &str =
    "unhanded: crashed worker is draining for rollout; retry on replacement";

/// The same, for a worker that is still there on another release.
const RELEASE_REFUSAL: &str = "session subscription cannot change through worker adoption";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Delivered {
    pub(super) session: String,
    pub(super) id: String,
    pub(super) text: String,
}

/// How a Machine reports a worker that failed while it started.
#[derive(Clone, Copy, Debug)]
pub(super) enum Reported {
    /// The worker connected and said so itself.
    ByWorker,
    /// Only the Machine's snapshot of the dead worker says it.
    BySnapshot,
}

#[derive(Default)]
struct Worker {
    /// What it was started with, which it reports with every snapshot.
    launch: Option<StartSession>,
    /// The provider's name of the conversation, a new one unless it was started
    /// to go on with one.
    native: String,
    /// How many workers the session had before this one.
    replaced: u32,
    crashed: bool,
    exit_detail: Option<String>,
    /// Its agent has ended. The worker stays until its events are acknowledged.
    ended: bool,
    /// Its process is gone, and its events with it. The Machine keeps only the
    /// session, under an epoch of its own from the next connection on.
    lost: bool,
    /// The Machine has nothing of it but the session.
    forgotten: bool,
    /// Not ready yet.
    starting: bool,
    /// Its agent ended because the Controller put it to sleep. The next prompt
    /// starts another one.
    asleep: bool,
    /// Its configuration, as an agent reports it.
    options: Vec<serde_json::Value>,
    turn: Option<String>,
    /// The echo of that turn's prompt with its message ID, until it was said.
    unseen: Option<(serde_json::Value, Option<String>)>,
    last_seq: u64,
    /// The last event of the worker before it.
    former_seq: u64,
    /// Events no Controller has acknowledged.
    unread: Vec<(u64, RuntimeEvent)>,
}

#[derive(Default)]
struct State {
    workers: BTreeMap<String, Worker>,
    /// Running, but not connected to the Machine again.
    apart: BTreeMap<String, Worker>,
    /// They run, but the broker does not know them.
    unregistered: BTreeMap<String, Worker>,
    /// What a session's worker is started from when the Controller resets it,
    /// as after a new sign-in or a crash. Kept without a worker too.
    staged: BTreeMap<String, StartSession>,
    delivered: Vec<Delivered>,
    /// Accept a prompt without telling the Controller.
    silent: bool,
    /// Lose a prompt on the way to its worker.
    loses_prompts: bool,
    /// It says that it asked the agent to end the turn.
    confirms_cancels: bool,
    /// The command of the last one.
    lost_prompt: Option<String>,
    /// Every prompt is refused, for this reason.
    refuses: Option<&'static str>,
    refusals: usize,
    /// When each of them was refused, with its message ID.
    refused_at: Vec<(String, Instant)>,
    /// Keep every event of a worker from the Controller until it connects anew.
    holds_events: bool,
    /// Every later event than this one is lost on the way to the Controller.
    loses_events_after: Option<u64>,
    /// Still answer commands while it does.
    answers: bool,
    /// Lose every acknowledgement of an event, so that it is sent again.
    loses_acks: bool,
    /// Those that were lost: session and sequence.
    lost_acks: Vec<(String, u64)>,
    /// How many requests to repeat the events of one session are dropped.
    drops_replays: usize,
    /// Those requests, with the session.
    replays: Vec<String>,
    /// Receive a launch and do nothing, as a Machine that dies over it.
    loses_launches: bool,
    /// The last one that it lost.
    lost_launch: Option<StartSession>,
    /// Report a new worker only when the next prompt has come, and before its answer:
    /// the prompt was written for the last worker.
    reports_with_prompt: bool,
    /// The session of a worker that is not reported yet.
    unreported: Option<String>,
    /// The same for the replacement of a worker.
    loses_resets: bool,
    /// When each session was asked to start a worker, also a lost one.
    asked_to_start: Vec<(String, Instant)>,
    overlapping: usize,
    /// Workers started or replaced.
    launches: usize,
    /// Starts refused because the session still had a worker of another release.
    refused_for_release: usize,
    /// Messages for a turn that was running.
    steered: usize,
    /// Turns the Controller asked to cancel.
    cancelled: usize,
    /// Questions beside a running turn.
    asked_aside: usize,
    /// What the Machine answers a stop or Clear of one: accepted by default.
    stops_aside: AsideStop,
    /// Those it did not answer: session and command.
    late_stops: Vec<(String, String)>,
    /// Receive a question and answer nothing.
    silent_aside: bool,
    /// How many of those it received.
    stopped_aside: usize,
    refused_starts: BTreeMap<String, (Reported, String)>,
    frames: Vec<String>,
    /// The kind of each command and its session.
    commands: Vec<String>,
    connection: Option<mpsc::UnboundedSender<Frame>>,
    /// Where it takes further connections.
    socket: Option<PathBuf>,
    /// Frames of an earlier one are lost with it.
    connections: usize,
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
        let last = self.loses_events_after;
        if self.holds_events || last.is_some_and(|last| worker.last_seq > last) {
            return;
        }
        let frame = event_frame(session, worker, worker.last_seq, event);
        self.send(frame);
    }

    /// The worker repeats what no Controller has acknowledged.
    fn repeat_unread(&self, session: &str) {
        let worker = &self.workers[session];
        for (seq, event) in &worker.unread {
            self.send(event_frame(session, worker, *seq, event.clone()));
        }
    }

    /// The worker of `session` finds the broker again, which has it repeat its
    /// events before anything new.
    fn register(&mut self, session: String, worker: Worker) {
        self.workers.insert(session.clone(), worker);
        let worker = Box::new(self.snapshot(&session));
        self.send(Frame::Snapshot { worker });
        if !self.holds_events {
            self.repeat_unread(&session);
        }
    }

    /// Start a worker, in place of the session's last one.
    fn start(&mut self, session: &str, mut launch: StartSession) {
        launch.adopt_only = false;
        self.launches += 1;
        let replaced = self
            .workers
            .get(session)
            .map_or(0, |last| last.replaced + 1);
        let former_seq = self.workers.get(session).map_or(0, |last| last.last_seq);
        let native = launch
            .agent_session_id
            .clone()
            .unwrap_or_else(|| match replaced {
                0 => format!("native-{session}"),
                _ => format!("native-{session}-{replaced}"),
            });
        let worker = Worker {
            launch: Some(launch),
            native,
            replaced,
            former_seq,
            ..Worker::default()
        };
        self.workers.insert(session.to_owned(), worker);
    }

    /// A worker echoes every prompt before its agent gets it, so a turn that ends has
    /// an echo.
    fn finish(&mut self, session: &str) {
        let worker = self.workers.get_mut(session).unwrap();
        if let Some((update, cmid)) = worker.unseen.take() {
            self.event(session, RuntimeEvent::Update { update, cmid });
        }
        self.end_turn(session);
    }

    fn end_turn(&mut self, session: &str) {
        let worker = self.workers.get_mut(session).unwrap();
        let turn_id = worker.turn.take().unwrap();
        self.event(
            session,
            RuntimeEvent::TurnEnded {
                turn_id,
                stop_reason: "EndTurn".into(),
                usage: None,
            },
        );
        self.event(
            session,
            RuntimeEvent::Status {
                state: WorkerState::Running,
                detail: None,
            },
        );
    }

    fn snapshot(&self, session: &str) -> WorkerSnapshot {
        let worker = &self.workers[session];
        let mut snapshot: WorkerSnapshot = serde_json::from_value(json!({
            "session_id": session, "worker_epoch": epoch(worker), "generation": "test-generation",
            "state": match worker.turn {
                Some(_) => "busy",
                None if worker.crashed => "crashed",
                None if worker.ended => "exited",
                None if worker.starting => "starting",
                None => "running",
            },
            "agent_session_id": worker.native,
            "native_thread_materialized": true,
            "config_options": worker.options,
            // An idle worker says that no background task keeps it.
            "supports_current_turn": true, "delivery_controls": {"version": 1},
            "btw": {
                "supported": true, "streaming": true, "multi_turn": true, "cancel": true,
                "promote_native": false,
            },
            "reports_worker_pins": true, "worker_pinned_background_tasks": 0,
        }))
        .unwrap();
        snapshot.current_turn_id.clone_from(&worker.turn);
        snapshot.exit_detail.clone_from(&worker.exit_detail);
        snapshot.last_runtime_seq = worker.last_seq;
        snapshot.launch.clone_from(&worker.launch);
        if worker.forgotten {
            snapshot.worker_epoch = format!("broker-{session}");
            snapshot.last_runtime_seq = 0;
        }
        snapshot
    }

    /// From now on the Machine reports the sessions of lost workers under an
    /// epoch of its own, in every answer.
    fn forget_lost_workers(&mut self) {
        for worker in self.workers.values_mut() {
            worker.forgotten = worker.lost;
        }
    }
}

fn epoch(worker: &Worker) -> String {
    format!("worker-{}", worker.replaced)
}

fn event_frame(session: &str, worker: &Worker, runtime_seq: u64, event: RuntimeEvent) -> Frame {
    Frame::WorkerEvent {
        agent_no: None,
        session_id: session.into(),
        worker_epoch: epoch(worker),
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

    /// Lose (or stop losing) every prompt before a worker has it.
    pub(super) fn confirm_cancels(&self) {
        self.0.lock().confirms_cancels = true;
    }

    pub(super) fn lose_prompts(&self, lose: bool) {
        self.0.lock().loses_prompts = lose;
    }

    /// Refuse (or stop refusing) every prompt, and say so twice.
    pub(super) fn refuse_prompts(&self, reason: Option<&'static str>) {
        self.0.lock().refuses = reason;
    }

    pub(super) fn refusals(&self) -> usize {
        self.0.lock().refusals
    }

    /// When the prompt `id` was refused.
    pub(super) fn refused_at(&self, id: &str) -> Vec<Instant> {
        let state = self.0.lock();
        let of = state.refused_at.iter().filter(|(refused, _)| refused == id);
        of.map(|(_, at)| *at).collect()
    }

    /// The agent of `session` has failed, and the Controller has not heard it.
    pub(super) fn crash_unheard(&self, session: &str) {
        self.0.lock().workers.get_mut(session).unwrap().crashed = true;
    }

    /// Report every new worker between the next prompt and its answer.
    pub(super) fn report_with_prompt(&self) {
        self.0.lock().reports_with_prompt = true;
    }

    /// The Machine refuses this command only now.
    pub(super) fn refuse_late(&self, session: &str, command: &str) {
        self.refuse_late_for(session, command, "the worker takes no prompt");
    }

    pub(super) fn refuse_late_for(&self, session: &str, command: &str, reason: &str) {
        self.0.lock().send(Frame::CommandAck {
            busy: None,
            session_id: session.into(),
            command_id: command.into(),
            accepted: false,
            reason: Some(reason.into()),
        });
    }

    pub(super) fn lost_prompt(&self) -> Option<String> {
        self.0.lock().lost_prompt.clone()
    }

    /// Workers go on, but the Controller hears nothing until it connects anew.
    pub(super) fn hold_events(&self, hold: bool) {
        self.0.lock().holds_events = hold;
    }

    /// Lose every event after `last` on the way to the Controller, or none. The
    /// worker keeps them.
    pub(super) fn lose_events_after(&self, last: Option<u64>) {
        self.0.lock().loses_events_after = last;
    }

    /// Hold no more events, and send those of `session` over this connection.
    pub(super) fn send_held(&self, session: &str) {
        let mut state = self.0.lock();
        state.holds_events = false;
        state.repeat_unread(session);
    }

    /// The Controller hears that its commands arrived, also while it hears of
    /// no event.
    pub(super) fn answer_commands(&self, answer: bool) {
        self.0.lock().answers = answer;
    }

    pub(super) fn lose_acks(&self, lose: bool) {
        self.0.lock().loses_acks = lose;
    }

    /// Drop the next requests to repeat events without an answer, as a Machine
    /// does that just repeated them. One from before `Frame::Replay` was
    /// accepted drops all.
    pub(super) fn drop_replays(&self, count: usize) {
        self.0.lock().drops_replays = count;
    }

    /// The sessions whose events the Controller requested again.
    pub(super) fn replays(&self) -> Vec<String> {
        self.0.lock().replays.clone()
    }

    /// How often the last event of `session` was acknowledged in vain.
    pub(super) fn lost_acks(&self, session: &str) -> usize {
        let state = self.0.lock();
        let last = state.workers[session].last_seq;
        let lost = state.lost_acks.iter();
        lost.filter(|(id, seq)| id == session && *seq >= last)
            .count()
    }

    /// The events of `session` that are not acknowledged.
    pub(super) fn unread(&self, session: &str) -> usize {
        self.0.lock().workers[session].unread.len()
    }

    pub(super) fn last_seq(&self, session: &str) -> u64 {
        self.0.lock().workers[session].last_seq
    }

    pub(super) fn connections(&self) -> usize {
        self.0.lock().connections
    }

    /// A worker that nobody asked for here, idle and configured like this.
    pub(super) fn run_idle(&self, session: &str, options: Vec<serde_json::Value>) {
        let mut state = self.0.lock();
        let worker = Worker {
            options,
            ..Worker::default()
        };
        state.workers.insert(session.to_owned(), worker);
        let worker = Box::new(state.snapshot(session));
        state.send(Frame::Snapshot { worker });
    }

    /// The worker of `session` writes a message.
    pub(super) fn say(&self, session: &str, id: &str, text: &str) {
        let update = json!({
            "sessionUpdate": "agent_message_chunk", "messageId": id,
            "content": {"type": "text", "text": text},
        });
        let cmid = None;
        let event = RuntimeEvent::Update { update, cmid };
        self.0.lock().event(session, event);
    }

    /// The agent of `session` asks to be woken in a minute.
    pub(super) fn ask_wakeup(&self, session: &str, text: &str) {
        let event = RuntimeEvent::ScheduleWakeup {
            delay_seconds: 60,
            prompt: text.into(),
        };
        self.0.lock().event(session, event);
    }

    /// The worker of `session` repeats the prompt that it runs.
    pub(super) fn echo(&self, session: &str, id: &str, text: &str) {
        let update = json!({
            "sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": text},
        });
        let cmid = Some(id.to_owned());
        let mut state = self.0.lock();
        let worker = state.workers.get_mut(session).unwrap();
        worker.unseen.take_if(|(_, unseen)| *unseen == cmid);
        state.event(session, RuntimeEvent::Update { update, cmid });
    }

    /// The agent of `session` ends as it should. Its worker stays for the
    /// events that no Controller has acknowledged.
    pub(super) fn end_agent(&self, session: &str) {
        let mut state = self.0.lock();
        state.workers.get_mut(session).unwrap().ended = true;
        let exited = RuntimeEvent::Status {
            state: WorkerState::Exited,
            detail: None,
        };
        state.event(session, exited);
        state.send(Frame::Snapshot {
            worker: Box::new(state.snapshot(session)),
        });
    }

    /// The process of the session's worker ends, and its events are lost.
    pub(super) fn lose_worker(&self, session: &str) {
        let mut state = self.0.lock();
        let worker = state.workers.get_mut(session).unwrap();
        (worker.crashed, worker.lost, worker.turn) = (true, true, None);
        worker.unread.clear();
        state.send(Frame::Snapshot {
            worker: Box::new(state.snapshot(session)),
        });
    }

    /// The Machine started again, and the worker has not found it yet.
    pub(super) fn part_worker(&self, session: &str) {
        let mut state = self.0.lock();
        let worker = state.workers.remove(session).unwrap();
        state.apart.insert(session.to_owned(), worker);
    }

    /// The turn of a parted worker ends, which only it knows.
    pub(super) fn finish_apart(&self, session: &str) {
        let mut state = self.0.lock();
        let connection = state.connection.take();
        let worker = state.apart.remove(session).unwrap();
        state.workers.insert(session.to_owned(), worker);
        state.finish(session);
        let worker = state.workers.remove(session).unwrap();
        state.apart.insert(session.to_owned(), worker);
        state.connection = connection;
    }

    pub(super) fn rejoin_worker(&self, session: &str) {
        let mut state = self.0.lock();
        let worker = state.apart.remove(session).unwrap();
        state.register(session.to_owned(), worker);
    }

    /// The worker of `session` says that it crashed, and nothing of its turn.
    pub(super) fn crash_worker(&self, session: &str) {
        let mut state = self.0.lock();
        let worker = state.workers.get_mut(session).unwrap();
        (worker.crashed, worker.turn) = (true, None);
        state.event(
            session,
            RuntimeEvent::Status {
                state: WorkerState::Crashed,
                detail: None,
            },
        );
    }

    /// The worker of `session` is of `release`, whoever started it.
    pub(super) fn is_of_release(&self, session: &str, release: &str) {
        let mut state = self.0.lock();
        let worker = state.workers.get_mut(session).unwrap();
        worker.launch.as_mut().unwrap().provider_version = release.into();
    }

    /// Lose the last event of `session`, as a worker's damaged buffer would.
    pub(super) fn lose_last_event(&self, session: &str) {
        let mut state = self.0.lock();
        state.workers.get_mut(session).unwrap().unread.pop();
    }

    /// Every event of `session` counts as acknowledged.
    pub(super) fn forget_events(&self, session: &str) {
        let mut state = self.0.lock();
        state.workers.get_mut(session).unwrap().unread.clear();
    }

    /// The worker of `session` returns a prompt it never ran, so it never echoes it.
    pub(super) fn return_prompt(&self, session: &str, command_id: &str, id: &str, text: &str) {
        let mut state = self.0.lock();
        let worker = state.workers.get_mut(session).unwrap();
        worker
            .unseen
            .take_if(|(_, unseen)| unseen.as_deref() == Some(id));
        state.event(
            session,
            RuntimeEvent::UndeliveredPrompt {
                command_id: command_id.into(),
                cmid: Some(id.into()),
                content: vec![json!({"type": "text", "text": text})],
                error: "the worker stopped first".into(),
            },
        );
    }

    /// The worker before the present one returns the last lost prompt, which it never ran.
    pub(super) fn return_lost_prompt(&self, session: &str, id: &str) {
        let state = self.0.lock();
        let worker = &state.workers[session];
        let event = RuntimeEvent::UndeliveredPrompt {
            command_id: state.lost_prompt.clone().expect("a prompt was lost"),
            cmid: Some(id.into()),
            content: Vec::new(),
            error: "the worker stopped first".into(),
        };
        state.send(Frame::WorkerEvent {
            agent_no: None,
            session_id: session.into(),
            worker_epoch: format!("worker-{}", worker.replaced - 1),
            runtime_seq: worker.former_seq + 1,
            event,
            diagnostics: Vec::new(),
        });
    }

    /// Lose (or stop losing) every launch: no worker, and no answer.
    pub(super) fn lose_launches(&self, lose: bool) {
        self.0.lock().loses_launches = lose;
    }

    /// The launch that was lost starts its worker after all, and nobody hears of it
    /// before the next connection.
    pub(super) fn launch_late(&self) {
        let mut state = self.0.lock();
        let launch = state.lost_launch.take().expect("a launch was lost");
        state.start(&launch.session_id.clone(), launch);
    }

    /// Lose (or stop losing) every request to replace a worker.
    pub(super) fn lose_resets(&self, lose: bool) {
        self.0.lock().loses_resets = lose;
    }

    /// Every worker is gone, and nothing reports it.
    pub(super) fn lose_workers(&self) {
        let mut state = self.0.lock();
        state.workers.clear();
        state.staged.clear();
    }

    /// The broker starts anew and knows nothing. Its workers go on.
    pub(super) fn restart_broker(&self) {
        let mut state = self.0.lock();
        state.unregistered = std::mem::take(&mut state.workers);
        state.staged.clear();
    }

    /// Those workers have found the new broker.
    pub(super) fn register_workers(&self) {
        let mut state = self.0.lock();
        for (session, worker) in std::mem::take(&mut state.unregistered) {
            assert!(!state.workers.contains_key(&session), "a second worker");
            state.register(session, worker);
        }
    }

    pub(super) fn asked_to_start(&self) -> Vec<(String, Instant)> {
        self.0.lock().asked_to_start.clone()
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
        let running = state.workers.iter().filter(|(_, w)| w.turn.is_some());
        let running: Vec<_> = running.map(|(id, _)| id.clone()).collect();
        for session in running {
            state.finish(&session);
        }
    }

    pub(super) fn finish(&self, session: &str) {
        self.0.lock().finish(session);
    }

    /// The same, but the echo of its prompt never comes.
    pub(super) fn finish_unseen(&self, session: &str) {
        let mut state = self.0.lock();
        state.workers.get_mut(session).unwrap().unseen = None;
        state.end_turn(session);
    }

    /// End the session's turn with an error, and its worker with it.
    pub(super) fn fail(&self, session: &str, error: &str) {
        let mut state = self.0.lock();
        let worker = state.workers.get_mut(session).unwrap();
        let turn_id = worker.turn.take().unwrap();
        worker.crashed = true;
        worker.exit_detail = Some(error.into());
        state.event(
            session,
            RuntimeEvent::TurnEnded {
                turn_id,
                stop_reason: format!("error: {error}"),
                usage: None,
            },
        );
        state.event(
            session,
            RuntimeEvent::Status {
                state: WorkerState::Crashed,
                detail: Some(error.into()),
            },
        );
    }

    /// The worker of `session` fails with `detail` before it is ready.
    pub(super) fn refuse_start(&self, session: &str, how: Reported, detail: &str) {
        let refusal = (how, detail.to_owned());
        self.0.lock().refused_starts.insert(session.into(), refusal);
    }

    /// What the session's worker was started with.
    pub(super) fn launched(&self, session: &str) -> Option<StartSession> {
        self.0.lock().workers.get(session)?.launch.clone()
    }

    pub(super) fn launches(&self) -> usize {
        self.0.lock().launches
    }

    /// The worker of `session` was started on another release than the session's.
    pub(super) fn started_on(&self, session: &str, version: &str) {
        let mut state = self.0.lock();
        let worker = state.workers.get_mut(session).unwrap();
        worker.launch.as_mut().unwrap().provider_version = version.into();
    }

    pub(super) fn refused_for_release(&self) -> usize {
        self.0.lock().refused_for_release
    }

    pub(super) fn steered(&self) -> usize {
        self.0.lock().steered
    }

    pub(super) fn cancelled(&self) -> usize {
        self.0.lock().cancelled
    }

    pub(super) fn asked_aside(&self) -> usize {
        self.0.lock().asked_aside
    }

    pub(super) fn stop_aside(&self, answer: AsideStop) {
        self.0.lock().stops_aside = answer;
    }

    /// The Machine accepts every stop or Clear that it has not answered.
    pub(super) fn answer_late_stops(&self) {
        let mut state = self.0.lock();
        for (session, command) in std::mem::take(&mut state.late_stops) {
            acknowledge(&state, session, command);
        }
    }

    pub(super) fn silence_aside(&self) {
        self.0.lock().silent_aside = true;
    }

    pub(super) fn stopped_aside(&self) -> usize {
        self.0.lock().stopped_aside
    }

    /// The worker of `session` says this about a question beside its turn.
    pub(super) fn tell_aside(&self, session: &str, ids: (&str, &str), event: BtwEventPayload) {
        let state = self.0.lock();
        state.send(Frame::BtwEvent {
            session_id: session.into(),
            worker_epoch: epoch(&state.workers[session]),
            request_id: ids.0.into(),
            conversation_id: ids.1.into(),
            event,
        });
    }

    /// Whether the Machine receives `count` prompts within a minute.
    pub(super) async fn wait_for(&self, count: usize) -> bool {
        self.wait_within(count, Duration::from_secs(60)).await
    }

    pub(super) async fn wait_within(&self, count: usize, limit: Duration) -> bool {
        let reached = tokio::time::timeout(limit, async {
            while self.0.lock().delivered.len() < count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        reached.await.is_ok()
    }

    /// The latest frames the Controller sent, for a failure message.
    pub(super) fn frames(&self) -> Vec<String> {
        self.0
            .lock()
            .frames
            .iter()
            .rev()
            .take(30)
            .cloned()
            .collect()
    }

    /// Every command the Controller sent, without what differs from run to run.
    pub(super) fn commands(&self) -> Vec<String> {
        self.0.lock().commands.clone()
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

    /// After driving retry timers, leave the Controller running on real time.
    /// SQLite threads and the Unix socket need a chance to expose a late send
    /// before a restart or a person's next action can hide it.
    pub(super) async fn after_drive(&self) -> Vec<Delivered> {
        self.real_quiet(Duration::from_millis(1_500)).await
    }

    /// Keep the last window of each actor Controller open for the full five
    /// seconds. Actor delivery retries use wall time (one second, then two
    /// more), so advancing Tokio alone would miss the second retry.
    pub(super) async fn after_actor_drive(&self) -> Vec<Delivered> {
        self.real_quiet(QUIET).await
    }

    async fn real_quiet(&self, quiet: Duration) -> Vec<Delivered> {
        let start = Instant::now();
        while let Some(left) = quiet.checked_sub(start.elapsed()) {
            tokio::time::sleep(left).await;
        }
        self.delivered()
    }

    pub(super) fn drop_connection(&self) {
        self.0.lock().connection = None;
    }

    /// From now on a Controller can connect again by itself, as to a broker.
    pub(super) fn listen(&self, socket: PathBuf) {
        let listener = UnixListener::bind(&socket).unwrap();
        self.0.lock().socket = Some(socket);
        let machine = self.clone();
        tokio::spawn(async move {
            while let Ok((broker, _)) = listener.accept().await {
                machine.serve(broker);
            }
        });
    }

    /// Where a runtime connects again when its connection ends.
    pub(super) fn socket(&self) -> PathBuf {
        let socket = self.0.lock().socket.clone();
        socket.unwrap_or_else(|| "/nonexistent/broker.sock".into())
    }

    /// The Controller's end of a new connection.
    pub(super) fn connect(&self) -> UnixStream {
        let (controller, broker) = UnixStream::pair().unwrap();
        self.serve(broker);
        controller
    }

    fn serve(&self, broker: UnixStream) {
        let (sender, mut outgoing) = mpsc::unbounded_channel();
        let current = {
            let mut state = self.0.lock();
            state.connection = Some(sender);
            state.connections += 1;
            state.connections
        };
        let (reader, mut writer) = broker.into_split();
        let machine = self.clone();
        tokio::spawn(async move {
            let mut reader = FrameReader::new(reader);
            // Apart, as in the broker: both sides may write much at once.
            let write = async {
                while let Some(frame) = outgoing.recv().await {
                    if write_frame(&mut writer, &frame).await.is_err() {
                        return;
                    }
                }
            };
            let read = async {
                while let Ok(Some(frame)) = reader.next().await {
                    if machine.0.lock().connections != current {
                        return;
                    }
                    machine.receive(frame);
                }
            };
            tokio::select! {
                () = write => {}
                () = read => {}
            }
        });
    }

    fn receive(&self, frame: Frame) {
        let mut state = self.0.lock();
        state.frames.push(describe(&frame));
        if let Frame::CoreCommand { command } = &frame {
            let command = serde_json::to_value(command).unwrap();
            state.commands.push(kind(&command));
        }
        match frame {
            Frame::Hello { .. } => {
                state.forget_lost_workers();
                let workers = state.workers.keys().map(|id| state.snapshot(id)).collect();
                state.send(Frame::Welcome {
                    protocol: PROTOCOL_VERSION,
                    controller_epoch: 1,
                    workers,
                });
                // The broker has every worker repeat what no Controller has
                // acknowledged, right after the welcome.
                if !state.holds_events {
                    for session in state.workers.keys() {
                        state.repeat_unread(session);
                    }
                }
            }
            Frame::Heartbeat => state.send(Frame::Heartbeat),
            Frame::Ack {
                session_id,
                runtime_seq,
                ..
            } => {
                if state.loses_acks {
                    state.lost_acks.push((session_id, runtime_seq));
                } else if let Some(worker) = state.workers.get_mut(&session_id) {
                    worker.unread.retain(|(seq, _)| *seq > runtime_seq);
                }
            }
            Frame::Replay {
                session_id,
                worker_epoch,
                ..
            } => {
                state.replays.push(session_id.clone());
                if state.drops_replays > 0 {
                    state.drops_replays -= 1;
                    return;
                }
                if state.workers.get(&session_id).is_some_and(|one| one.lost) {
                    state.forget_lost_workers();
                    let worker = Box::new(state.snapshot(&session_id));
                    return state.send(Frame::Snapshot { worker });
                }
                let worker = state.workers.get(&session_id);
                let worker = worker.filter(|worker| epoch(worker) == worker_epoch);
                for (seq, event) in worker.iter().flat_map(|worker| &worker.unread) {
                    let worker = worker.unwrap();
                    state.send(event_frame(&session_id, worker, *seq, event.clone()));
                }
            }
            Frame::CoreCommand { command } => command_received(&mut state, command),
            _ => {}
        }
    }
}

/// The names in `command` and its session, without IDs, times and texts.
fn kind(command: &serde_json::Value) -> String {
    let session = command.pointer("/session/session_id");
    let session = session.or_else(|| command.get("session_id"));
    format!("{} {session:?}", command["command"].as_str().unwrap())
}

fn describe(frame: &Frame) -> String {
    let Frame::CoreCommand {
        command: CoreCommand::EnsureSession { session },
    } = frame
    else {
        return format!("{frame:?}").chars().take(200).collect();
    };
    format!(
        "Ensure {} adopt_only {} signed in {:?} then {:?}",
        session.session_id,
        session.adopt_only,
        session.provider_auth_generation,
        session.provider_credential_auth_generation
    )
}

/// Whether the worker that `command` has just started fails, as configured.
fn fails_to_start(state: &mut State, id: &str, command: String) -> bool {
    let refusal = state.refused_starts.get(id).cloned();
    if let Some((how, detail)) = refusal.clone() {
        fail_start(state, id.to_owned(), command, how, detail);
    }
    refusal.is_some()
}

fn fail_start(state: &mut State, id: String, command: String, how: Reported, detail: String) {
    let snapshot = |state: &State| Frame::Snapshot {
        worker: Box::new(state.snapshot(&id)),
    };
    state.workers.get_mut(&id).unwrap().starting = true;
    state.send(snapshot(state));
    acknowledge(state, id.clone(), command);
    let worker = state.workers.get_mut(&id).unwrap();
    worker.crashed = true;
    worker.exit_detail = Some(detail.clone());
    match how {
        Reported::ByWorker => state.event(
            &id,
            RuntimeEvent::Status {
                state: WorkerState::Crashed,
                detail: Some(detail),
            },
        ),
        Reported::BySnapshot => state.send(snapshot(state)),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum AsideStop {
    #[default]
    Accepted,
    Refused,
    /// The Controller hears nothing.
    Lost,
}

fn acknowledge(state: &State, session_id: String, command_id: String) {
    if state.holds_events && !state.answers {
        return;
    }
    state.send(Frame::CommandAck {
        busy: None,
        session_id,
        command_id,
        accepted: true,
        reason: None,
    });
}

fn report_unreported(state: &mut State) {
    if let Some(id) = state.unreported.take() {
        state.send(Frame::Snapshot {
            worker: Box::new(state.snapshot(&id)),
        });
        acknowledge(state, id.clone(), format!("ensure:{id}"));
    }
}

fn command_received(state: &mut State, command: CoreCommand) {
    match command {
        CoreCommand::EnsureSession { session } => {
            let id = session.session_id.clone();
            if !session.adopt_only {
                if !state.workers.contains_key(&id) {
                    state
                        .asked_to_start
                        .push((id.clone(), tokio::time::Instant::now().into_std()));
                }
                if state.loses_launches {
                    state.lost_launch = Some(session);
                    return;
                }
                let gone = |worker: &Worker| worker.crashed || worker.asleep;
                let other =
                    |launch: &StartSession| launch.provider_version != session.provider_version;
                let old = state.workers.get(&id).filter(|worker| !gone(worker));
                if old.is_some_and(|old| old.launch.as_ref().is_some_and(other)) {
                    state.refused_for_release += 1;
                    return state.send(Frame::CommandAck {
                        busy: None,
                        session_id: id.clone(),
                        command_id: format!("ensure:{id}"),
                        accepted: false,
                        reason: Some(RELEASE_REFUSAL.into()),
                    });
                }
                if state.workers.get(&id).is_none_or(gone) {
                    state.start(&id, session);
                    if fails_to_start(state, &id, format!("ensure:{id}")) {
                        return;
                    }
                    if state.reports_with_prompt {
                        state.unreported = Some(id);
                        return;
                    }
                }
            } else {
                state.staged.insert(id.clone(), session);
            }
            // The broker reports the worker it has before it accepts.
            if state.workers.contains_key(&id) {
                state.send(Frame::Snapshot {
                    worker: Box::new(state.snapshot(&id)),
                });
            }
            acknowledge(state, id.clone(), format!("ensure:{id}"));
        }
        CoreCommand::StopSession {
            session_id,
            command_id,
        } if command_id.starts_with("reset-") => {
            if state.loses_resets {
                return;
            }
            let staged = state.staged.remove(&session_id).unwrap();
            if !state.workers.contains_key(&session_id) {
                let asked = (session_id.clone(), tokio::time::Instant::now().into_std());
                state.asked_to_start.push(asked);
            }
            state.start(&session_id, staged);
            if fails_to_start(state, &session_id, command_id.clone()) {
                return;
            }
            acknowledge(state, session_id.clone(), command_id);
            state.send(Frame::Snapshot {
                worker: Box::new(state.snapshot(&session_id)),
            });
        }
        CoreCommand::HibernateSession {
            session_id,
            command_id,
            ..
        } => {
            // As the broker does, only without a turn.
            let worker = state.workers.get_mut(&session_id);
            let Some(worker) = worker.filter(|one| one.turn.is_none() && !one.crashed) else {
                return;
            };
            (worker.ended, worker.asleep) = (true, true);
            acknowledge(state, session_id.clone(), command_id);
            let exited = RuntimeEvent::Status {
                state: WorkerState::Exited,
                detail: None,
            };
            state.event(&session_id, exited);
            state.send(Frame::Snapshot {
                worker: Box::new(state.snapshot(&session_id)),
            });
        }
        CoreCommand::Steer { .. } => state.steered += 1,
        CoreCommand::CancelTurn {
            session_id,
            command_id,
            cmid,
            ..
        } => {
            state.cancelled += 1;
            if state.confirms_cancels {
                acknowledge(state, session_id.clone(), command_id);
                let update = json!({
                    "sessionUpdate": crate::runtime_wire::STEERING_RESULT_UPDATE,
                    "cmid": cmid, "outcome": "cancel_requested",
                });
                state.event(&session_id, RuntimeEvent::Update { update, cmid: None });
            }
        }
        CoreCommand::BtwAsk {
            session_id,
            command_id,
            ..
        } => {
            state.asked_aside += 1;
            if state.silent_aside {
                return;
            }
            acknowledge(state, session_id, command_id);
        }
        CoreCommand::BtwCancel {
            session_id,
            command_id,
            ..
        }
        | CoreCommand::BtwDiscard {
            session_id,
            command_id,
            ..
        } => {
            state.stopped_aside += 1;
            if state.stops_aside == AsideStop::Lost {
                state.late_stops.push((session_id, command_id));
            } else {
                state.send(Frame::CommandAck {
                    busy: None,
                    session_id,
                    command_id,
                    accepted: state.stops_aside == AsideStop::Accepted,
                    reason: None,
                });
            }
        }
        CoreCommand::Prompt { command_id, .. } if state.loses_prompts => {
            report_unreported(state);
            state.lost_prompt = Some(command_id);
        }
        CoreCommand::Prompt {
            session_id,
            command_id,
            turn_id,
            content,
            cmid,
            ..
        } => {
            report_unreported(state);
            let text = content
                .iter()
                .filter_map(|block| block["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            // The broker hands no prompt to a worker that has crashed.
            if state.workers.get(&session_id).is_some_and(|w| w.crashed) {
                return state.send(Frame::CommandAck {
                    busy: None,
                    session_id,
                    command_id,
                    accepted: false,
                    reason: Some(CRASHED_REFUSAL.into()),
                });
            }
            let refuses = state.refuses;
            // Behind an unclear refusal the agent may have the prompt.
            if refuses.is_none_or(|reason| reason.starts_with("delivery_ambiguous:")) {
                state.delivered.push(Delivered {
                    session: session_id.clone(),
                    id: cmid.clone().unwrap_or_default(),
                    text,
                });
            }
            if let Some(reason) = refuses {
                state.refusals += 1;
                let id = cmid.unwrap_or_default();
                state.refused_at.push((id, Instant::now()));
                for _ in 0..2 {
                    state.send(Frame::CommandAck {
                        busy: None,
                        session_id: session_id.clone(),
                        command_id: command_id.clone(),
                        accepted: false,
                        reason: Some(reason.into()),
                    });
                }
                return;
            }
            let echo = json!({
                "sessionUpdate": "user_message_chunk", "content": content.first(),
            });
            if state.silent {
                state.lost_prompt = Some(command_id);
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
            if state.holds_events {
                state.event(&session_id, RuntimeEvent::Update { update: echo, cmid });
            } else {
                state.workers.get_mut(&session_id).unwrap().unseen = Some((echo, cmid));
            }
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

#[test]
fn delivery_a0_a_finished_turn_has_shown_its_prompt_once() {
    let echoes = |end: fn(&Machine)| {
        let machine = Machine::default();
        let worker = Worker {
            turn: Some("turn".into()),
            unseen: Some((json!({"text": "hello"}), Some("message".into()))),
            ..Worker::default()
        };
        machine.0.lock().workers.insert("session".into(), worker);
        end(&machine);
        let state = machine.0.lock();
        let unread = &state.workers["session"].unread;
        assert!(state.workers["session"].turn.is_none());
        let is_echo = |event: &RuntimeEvent| matches!(event, RuntimeEvent::Update { .. });
        unread.iter().filter(|(_, event)| is_echo(event)).count()
    };
    assert_eq!(echoes(|machine| machine.finish("session")), 1);
    assert_eq!(echoes(Machine::finish_all), 1);
    let said = |machine: &Machine| {
        machine.echo("session", "message", "hello");
        machine.finish("session");
    };
    assert_eq!(echoes(said), 1);
    assert_eq!(echoes(|machine| machine.finish_unseen("session")), 0);
}
