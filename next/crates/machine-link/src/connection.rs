mod absence;
mod calls;
mod delivery;
mod evidence;
mod floor;
mod refusal;
mod roll;
pub use floor::vendor;
pub mod execution;
mod silence;
mod snapshot;
use super::{Channel, Error, Ledger, wire};
use actor_contract::Outcome;
use aside::Mutex;
use clock::Instant;
use machine_wire::{
    ConnectionMode, Frame, MACHINE_PROTOCOL_VERSION as VERSION, MAX_FRAME_BYTES,
    MachineEnrollRequest, MachineEnrollResponse, MachineFrame, MachineHello, WorkerSnapshot,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Clone)]
pub struct Challenge {
    pub id: String,
    pub nonce: String,
    pub expires_at_ms: i64,
}

/// The service owns its keys. Enrollment consumes a one-time token atomically.
/// Verification checks the signed challenge against the enrolled identity
/// and consumes that challenge. No fallback to a key supplied by the peer.
pub trait Trust: Send {
    fn enroll(&mut self, request: MachineEnrollRequest) -> Result<MachineEnrollResponse, Error>;
    fn verify(&mut self, challenge: &Challenge, hello: &MachineHello) -> bool;
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Connection(u64);

#[derive(PartialEq)]
enum Phase {
    Closed,
    Inventory,
    Online,
}

struct Candidate {
    id: Connection,
    challenge: Challenge,
    socket: Box<dyn Channel>,
    created: Instant,
}

// A broker placeholder may replace a crashed worker in the inventory.
// Evidence that this launch could have run must outlive that snapshot.
struct SentStart {
    attempt: String,
    saw_worker: bool,
}

const MAX_WORKERS: usize = 64;
pub(super) struct Inner<L> {
    pub ledger: L,
    pub(super) machine: String,
    trust: Box<dyn Trust>,
    socket: Option<Box<dyn Channel>>,
    connection: Connection,
    serial: u64,
    execution_wake: Option<tasks::Signal>,
    candidate: Option<Candidate>,
    clock: Box<dyn Fn() -> Instant + Send>,
    last_frame: Instant,
    alarm: Option<tasks::Signal>,
    evidence: absence::Evidence,
    phase: Phase,
    calls: calls::Calls,
    tested_build: bool,
    starts: BTreeMap<String, SentStart>,
    writes: refusal::Writes,
    starting: BTreeSet<String>,
    rolls: roll::Rolls,
    workers: BTreeMap<String, WorkerSnapshot>,
    panels: BTreeMap<String, activity::Panel>,
    pending: Option<String>,
    controls: std::collections::VecDeque<delivery::Control>,
    changed: bool,
    /// A frame of its worker arrived. The claim is looked at again.
    moved: bool,
}

/// Owned by a single service instance. Its generation token fences callbacks
/// from sockets that have been replaced in the meantime.
pub struct Link<L: Ledger>(Arc<Shared<L>>);

struct Shared<L> {
    inner: Mutex<Inner<L>>,
    waiter: Mutex<Option<std::task::Waker>>,
}

impl<L: Ledger> Shared<L> {
    #[track_caller]
    fn with<T>(&self, f: impl FnOnce(&mut Inner<L>) -> Result<T, Error>) -> Result<T, Error> {
        let mut inner = self.inner.lock().map_err(|_| Error::Closed)?;
        let result = inner.expire().and_then(|()| f(&mut inner));
        if let Err(why) = &result {
            crate::black::note(format!(
                "with {} {} {why:?}",
                inner.machine,
                std::panic::Location::caller()
            ));
        }
        drop(inner);
        let wake = self.waiter.lock().map_err(|_| Error::Closed)?.take();
        if let Some(w) = wake {
            w.wake();
        }
        result
    }
}

impl<L: Ledger> Link<L> {
    pub fn new(machine: String, ledger: L, trust: impl Trust + 'static) -> Self {
        Self::with_clock(machine, ledger, trust, Instant::now)
    }
    /// Silence uses only local elapsed time. Challenge expiry still uses the
    /// service's own timestamps supplied to connect and receive.
    pub fn with_clock(
        machine: String,
        ledger: L,
        trust: impl Trust + 'static,
        clock: impl Fn() -> Instant + Send + 'static,
    ) -> Self {
        Self(Arc::new(Shared {
            inner: Mutex::new(Inner {
                ledger,
                machine,
                trust: Box::new(trust),
                socket: None,
                connection: Connection(0),
                serial: 0,
                execution_wake: None,
                candidate: None,
                last_frame: clock(),
                clock: Box::new(clock),
                alarm: None,
                evidence: Default::default(),
                phase: Phase::Closed,
                calls: Default::default(),
                tested_build: false,
                starts: BTreeMap::new(),
                writes: refusal::Writes::default(),
                starting: BTreeSet::new(),
                rolls: Default::default(),
                workers: BTreeMap::new(),
                panels: BTreeMap::new(),
                pending: None,
                controls: Default::default(),
                changed: false,
                moved: false,
            }),
            waiter: Mutex::new(None),
        }))
    }
    #[track_caller]
    pub(super) fn with<T>(
        &self,
        f: impl FnOnce(&mut Inner<L>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.0.with(f)
    }

    pub fn enroll(&self, request: MachineEnrollRequest) -> Result<MachineEnrollResponse, Error> {
        self.with(|i| {
            if i.phase != Phase::Closed
                || i.candidate.is_some()
                || request.token.is_empty()
                || request.public_key.is_empty()
                || request.encryption_public_key.is_empty()
            {
                return Err(Error::Untrusted);
            }
            i.trust.enroll(request)
        })
    }

    /// The candidate gets only a challenge. It cannot displace the current
    /// channel or extend its lifetime until its own Hello is verified.
    pub fn connect(
        &self,
        mut socket: impl Channel + 'static,
        challenge: Challenge,
        now: i64,
    ) -> Result<Connection, Error>
    where
        L: 'static,
    {
        self.with(|i| {
            if i.machine.is_empty()
                || challenge.id.is_empty()
                || challenge.nonce.is_empty()
                || now >= challenge.expires_at_ms
            {
                return Err(Error::Untrusted);
            }
            self.arm(i)?;
            self.arm_execution(i)?;
            self.register(i);
            i.serial = i.serial.checked_add(1).ok_or(Error::Limit)?;
            let id = Connection(i.serial);
            socket.control(&wire::encode(&MachineFrame::Challenge {
                challenge_id: challenge.id.clone(),
                nonce: challenge.nonce.clone(),
                expires_at_ms: challenge.expires_at_ms,
                proof_version: 3,
            })?)?;
            i.candidate = Some(Candidate {
                id,
                challenge,
                socket: Box::new(socket),
                created: (i.clock)(),
            });
            Ok(id)
        })
    }
    pub fn flush_reports(&self) -> Result<(), Error> {
        self.with(|i| i.retry_reports())
    }
    pub fn disconnect(&self, conn: Connection) -> Result<(), Error> {
        self.with(|i| {
            if i.candidate.as_ref().is_some_and(|c| c.id == conn) {
                i.candidate = None;
                return Ok(());
            }
            if i.connection != conn {
                return Err(Error::Stale);
            }
            i.close()
        })
    }

    pub fn receive(&self, conn: Connection, text: &str, now: i64) -> Result<(), Error> {
        self.with(|i| {
            if i.candidate.as_ref().is_some_and(|c| c.id == conn) {
                return i.accept(text, now);
            }
            if i.connection != conn {
                return Err(Error::Stale);
            }
            if i.phase == Phase::Closed {
                return Err(Error::Closed);
            }
            i.last_frame = (i.clock)();
            if text.len() <= MAX_FRAME_BYTES && text.starts_with(crate::FLOOR_PREFIX) {
                if !i
                    .socket
                    .as_mut()
                    .ok_or(Error::Closed)?
                    .floor_reply(text, now)
                {
                    i.ledger.keep("unknown frame")?;
                }
                return Ok(());
            }
            let result = i.receive(text);
            if let Err(why) = &result {
                crate::black::note(format!(
                    "receive {why:?} {}",
                    text.chars().take(300).collect::<String>()
                ));
            }
            if result.is_err() {
                i.close()?;
            }
            result
        })
    }
}

/// The one session that this frame is about.
fn about(frame: &Frame) -> Option<&str> {
    match frame {
        Frame::Snapshot { worker } => Some(&worker.session_id),
        Frame::CrashedWorkerDrained { session_id, .. }
        | Frame::CommandAck { session_id, .. }
        | Frame::WorkerEvent { session_id, .. } => Some(session_id),
        _ => None,
    }
}

fn session_of(frame: &MachineFrame) -> Option<&str> {
    match frame {
        MachineFrame::Runtime { frame } => about(frame),
        _ => None,
    }
}

impl<L: Ledger> Inner<L> {
    fn recover(&self) -> Result<(), Error> {
        let accounts = self.ledger.accounts(&self.machine)?;
        let authority = self.ledger.authority();
        let mut result = Ok(());
        for account in accounts {
            if authority.recover(&account).is_err() {
                result = Err(Error::Account);
            }
        }
        result
    }

    #[track_caller]
    fn close(&mut self) -> Result<(), Error> {
        crate::black::note(format!(
            "close {} {} pending {:?}",
            self.machine,
            std::panic::Location::caller(),
            self.pending
        ));
        let authenticated = matches!(self.phase, Phase::Online | Phase::Inventory);
        self.pending = None;
        self.controls.clear();
        self.calls.reset();
        if self.phase == Phase::Online
            && let Some(router) = self.ledger.execution()
        {
            router.offline(&self.line());
        }
        self.phase = Phase::Closed;
        self.socket = None;
        self.starts.clear();
        self.writes = refusal::Writes::default();
        self.starting.clear();
        self.rolls.clear();
        self.workers.clear();
        self.panels.clear();
        if authenticated {
            let closed = self.ledger.line_closed();
            self.recover()?;
            closed?;
        }
        Ok(())
    }

    fn write(&mut self, text: &str) -> Result<(), Error> {
        if self.pending.is_some() {
            return self.wait(delivery::Control::Protocol(text.to_string()));
        }
        let result = self.socket.as_mut().ok_or(Error::Closed)?.control(text);
        if result.is_err() {
            self.close()?;
        }
        result
    }

    fn send(&mut self, frame: MachineFrame) -> Result<(), Error> {
        self.write(&wire::encode(&frame)?)
    }

    pub(super) fn lookup(&mut self, id: &str) -> Result<Outcome, Error> {
        let Some(r) = self.ledger.receipt(id)? else {
            return Ok(crate::unknown());
        };
        if matches!(r.outcome, Outcome::Unknown(_))
            && let Some(v) = self.ledger.view(&r.request.attempt.session)?
        {
            self.replay_bound(&r.request.attempt.session, &v)?;
        }
        Ok(r.outcome)
    }
    fn invalidate(&mut self, id: &str) {
        if self.pending.as_deref() == Some(id) {
            self.moved = true;
        }
    }

    pub(super) fn replay_bound(&mut self, id: &str, stream: &crate::View) -> Result<(), Error> {
        if self.phase == Phase::Online
            && let Some(worker) = self.workers.get(id)
            && stream.accepts(worker)
        {
            self.ledger.observe(stream, worker.last_runtime_seq)?;
            self.replay(id, worker.worker_epoch.clone(), stream.cursor())?;
        }
        Ok(())
    }

    fn replay(&mut self, session: &str, epoch: String, cursor: u64) -> Result<(), Error> {
        self.send(wire::runtime(Frame::Replay {
            session_id: session.into(),
            worker_epoch: epoch,
            after_runtime_seq: cursor,
        }))
    }

    fn accept(&mut self, text: &str, now: i64) -> Result<(), Error> {
        let Candidate {
            id,
            challenge: c,
            mut socket,
            ..
        } = self.candidate.take().ok_or(Error::Protocol)?;
        let Ok(MachineFrame::Hello { hello, .. }) =
            machine_wire::decode_from(machine_wire::FromPeer::Machine, text)
        else {
            return Err(Error::UnknownFrame);
        };
        if hello.machine_id != self.machine
            || hello.connection_mode != ConnectionMode::OutboundTls
            || hello.min_protocol > VERSION
            || hello.max_protocol < VERSION
            || hello.min_runtime_protocol > wire::RUNTIME
            || hello.max_runtime_protocol < wire::RUNTIME
            || now >= c.expires_at_ms
            || hello.challenge_id.as_ref() != Some(&c.id)
            || hello
                .challenge_signature
                .as_ref()
                .is_none_or(String::is_empty)
            || !self.trust.verify(&c, &hello)
        {
            socket.control(&wire::encode(&MachineFrame::Reject {
                reason: "handshake refused".into(),
            })?)?;
            return Err(Error::Untrusted);
        }
        self.close()?;
        self.recover()?;
        self.retry_reports()?;
        self.tested_build = hello.host_build == "0.1.0"
            && hello.max_protocol == 81
            && hello.max_runtime_protocol == 13;
        self.connection = id;
        self.socket = Some(socket);
        self.last_frame = (self.clock)();
        self.phase = Phase::Inventory;
        self.send(MachineFrame::Welcome {
            protocol: VERSION,
            controller_epoch: self.connection.0,
            heartbeat_interval_ms: 10_000,
            desired_components: [],
        })?;
        self.send(wire::hello())?;
        Ok(())
    }

    // Never acknowledge a rejected worker frame. Remove its route before
    // returning to the shared socket, including during a pending first byte.
    fn isolate(&mut self, id: &str) -> Result<(), Error> {
        self.invalidate(id);
        self.workers.remove(id);
        self.calls.remove(id);
        let old = match self.ledger.view(id) {
            // Its own record cannot be read, so there is none to mark.
            Err(Error::Conflict) => {
                self.ledger.unreadable(id);
                return Ok(());
            }
            old => old?,
        };
        if let Some(old) = old
            && !old.worker_fault
        {
            let mut held = old.clone();
            held.worker_fault = true;
            self.ledger.bind(&held, Some(&old), None)?;
        }
        Ok(())
    }

    fn retire(&mut self, id: &str) {
        self.starting.remove(id);
        self.workers.remove(id);
        self.calls.remove(id);
        self.evidence.ended(id);
    }

    fn obsolete_questions(&self, v: &crate::View, w: &WorkerSnapshot) -> Result<bool, Error> {
        Ok(!w.pending_permissions.is_empty()
            && v.accepts(w)
            && w.last_runtime_seq == v.cursor()
            && v.permissions.is_empty()
            && v.turn.is_none()
            && self.ledger.questions_ended(v, &w.pending_permissions)?)
    }

    /// A worker of the launch that was settled as not done.
    fn late(&self, v: &crate::View, w: &WorkerSnapshot) -> Result<bool, Error> {
        let launch = &v.binding.launch;
        Ok(wire::live(w)
            && v.exited
            && v.held
            && v.binding.worker.is_none()
            && matches!(launch.provider.as_str(), "codex" | "antigravity")
            && v.matches_launch(w)
            && self.undone(v)?)
    }
    fn was_late(&self, v: &crate::View) -> Result<bool, Error> {
        Ok(!v.exited
            && v.binding.worker.is_some()
            && v.ready.is_none()
            && v.turn.is_none()
            && self.undone(v)?)
    }
    fn undone(&self, v: &crate::View) -> Result<bool, Error> {
        Ok(self
            .ledger
            .start_for(&v.binding)?
            .is_some_and(|r| !r.reviewed && matches!(r.outcome, Outcome::NotWritten(_))))
    }

    fn snapshot(&mut self, mut worker: WorkerSnapshot, initial: bool) -> Result<(), Error> {
        execution::forget_reviewed(&self.ledger, &mut worker);
        self.evidence.snapshot(&worker);
        let id = worker.session_id.clone();
        if worker.worker_epoch == format!("broker-{id}") {
            self.evidence.placeholder(&worker, (self.clock)());
            if worker.state == machine_wire::WorkerState::Crashed
                && let Some(detail) = &worker.exit_detail
            {
                self.start_failure(&id, detail, None)?;
            }
            self.invalidate(&id);
            self.workers.remove(&id);
            if let Some(old) = self.ledger.view(&id)?
                && old.binding.worker.is_some()
                && !old.exited
                && !old.unreachable
            {
                let mut missing = old.clone();
                missing.unreachable = true;
                self.ledger.bind(&missing, Some(&old), None)?;
            }
            return Ok(());
        }
        let Some(old) = self.ledger.view(&id)? else {
            // An unplaced worker must still prevent a conflicting start.
            if !wire::live(&worker) {
                if self.workers.get(&id).is_some_and(|w| {
                    w.worker_epoch == worker.worker_epoch
                        && w.last_runtime_seq <= worker.last_runtime_seq
                }) {
                    self.retire(&id);
                }
            } else if self.workers.len() < MAX_WORKERS || self.workers.contains_key(&id) {
                self.workers.insert(id, worker);
            }
            return Ok(());
        };
        if old.previous_worker.as_ref() == Some(&worker.worker_epoch) {
            return Ok(());
        }
        if self.rolled(&old, &worker)? {
            return Ok(());
        }
        // A worker can attach after the inventory that missed it.
        let old = if !initial && old.unreachable {
            self.ledger.rejoined(&worker)?;
            self.ledger.view(&id)?.ok_or(Error::Conflict)?
        } else {
            old
        };
        if let Some(start) = self.starts.get_mut(&id) {
            start.saw_worker = true;
        }
        self.invalidate(&id);
        // Wait for its full snapshot, like for a worker the inventory missed.
        if old.unreachable && old.outruns(&worker) {
            return Ok(());
        }
        if worker.worker_epoch.is_empty()
            || self.workers.get(&id).is_some_and(|prior| {
                initial
                    || (prior.worker_epoch == worker.worker_epoch
                        && prior.last_runtime_seq > worker.last_runtime_seq)
            })
        {
            return self.isolate(&id);
        }
        if wire::live(&worker)
            && !old.exited
            && !self.workers.contains_key(&id)
            && self.workers.len() >= MAX_WORKERS
        {
            let mut held = old.clone();
            held.worker_fault = true;
            held.worker_limit = true;
            if held != old {
                self.ledger.bind(&held, Some(&old), None)?;
            }
            return Ok(());
        }
        let mut bound = old.clone();
        bound.worker_limit = false;
        if bound.binding.worker.is_none() {
            let late = self.late(&bound, &worker)?;
            if !wire::live(&worker) || (bound.exited && !late) {
                bound.retired_through = Some(worker.last_runtime_seq);
                if bound != old {
                    self.ledger.bind(&bound, Some(&old), None)?;
                }
                self.retire(&id);
                return Ok(());
            }
            if late {
                // Listed again, so that a person can end it. It stays held.
                bound.exited = false;
            } else if !self
                .ledger
                .start_for(&bound.binding)?
                .is_some_and(|r| !r.reviewed && !matches!(r.outcome, Outcome::NotWritten(_)))
            {
                return self.isolate(&id);
            }
            bound.binding.worker = Some(worker.worker_epoch.clone());
        }
        if old.binding.worker.is_none() {
            bound.start_failure = None;
        }
        if !bound.accepts(&worker) {
            return self.isolate(&id);
        }
        if !bound.exited
            && worker.last_runtime_seq >= bound.position
            && let Some(native) = &worker.agent_session_id
        {
            bound.thread(native, worker.native_thread_materialized != Some(false));
        }
        let ended = self.obsolete_questions(&old, &worker)?;
        bound.observe_controls(&worker, ended);
        bound.retired_through = (!wire::live(&worker)).then_some(worker.last_runtime_seq);
        bound.worker_fault = false;
        bound.unreachable = !bound.exited && !wire::live(&worker);
        if bound != old || bound.turn.is_some() {
            self.ledger.bind(&bound, Some(&old), None)?;
        }
        // A routine snapshot on the original line could have been sent
        // before the command. Use reconnect inventory or a returning worker.
        // Even then the Machine may be stopping this worker for an idle End,
        // and a prompt would be lost with it. So ask for that End once more.
        let mut ask = None;
        if (initial || old.unreachable)
            && worker.state == machine_wire::WorkerState::Running
            && worker.last_runtime_seq >= bound.position
            && !bound.exited
            && !bound.crashed
        {
            ask = self.unanswered_sleep(&bound)?;
            if ask.is_none() {
                self.ledger.idle_returned(&bound, None)?;
            }
        }
        // The worker can publish Exited before the broker confirms hibernation.
        // The matching terminal snapshot is proof even in a new inventory.
        if worker.state == machine_wire::WorkerState::Exited
            && worker.exit_detail.as_deref() == Some("hibernated")
        {
            self.ledger.hibernated(&bound, worker.last_runtime_seq)?;
            self.retry_reports()?;
        }
        if let Some(router) = self.ledger.execution()
            && bound.binding.launch.split_binding().is_some()
        {
            router.worker(&self.line(), &bound)?;
        }
        if bound.exited || !wire::live(&worker) {
            self.ledger
                .background(&bound.binding, &worker.worker_epoch, None);
            self.retire(&id);
            self.ledger.observe(&bound, worker.last_runtime_seq)?;
            return self.replay(&id, worker.worker_epoch, bound.cursor());
        }
        if worker.last_runtime_seq >= bound.position {
            self.ledger.background(
                &bound.binding,
                &worker.worker_epoch,
                worker.background_tasks,
            );
            self.ledger.worker_activity(
                &bound,
                worker.current_turn_id.is_some()
                    || worker.pending_prompt_count > 0
                    || worker.state != machine_wire::WorkerState::Running
                    || worker.native_cycle_active
                    || worker.native_cycle_id.is_some(),
            )?;
        }
        self.starting.remove(&id);
        self.workers.insert(id.clone(), worker);
        self.install_calls(&bound)?;
        self.replay_bound(&id, &bound)?;
        ask.map_or(Ok(()), |command| {
            self.send(wire::runtime(Frame::CoreCommand { command }))
        })
    }

    fn receive(&mut self, text: &str) -> Result<(), Error> {
        if text.len() > MAX_FRAME_BYTES {
            return Err(Error::Limit);
        }
        let frame = machine_wire::decode_report(text);
        // Optional protocol messages must not tear down an authenticated line.
        // Retain only a fixed marker. Unknown data may contain private fields.
        if let Ok(MachineFrame::Event {
            event: event @ machine_wire::MachineEvent::ManagedCall { .. },
        }) = frame
        {
            return self.call(event);
        }
        if let Err(ref rejected) = frame
            && rejected.rule == machine_wire::Rule::Size
            && let Some(machine_wire::MachineEvent::ManagedCall { request_id, .. }) =
                machine_wire::oversized_call(text)
        {
            return self.call_reply(request_id, calls::refused("invalid_argument"));
        }
        match &frame {
            _ if self.phase == Phase::Online && execution::routes(&frame, text) => {
                return self.execution_frame(text);
            }
            Err(_) if machine_wire::extension(text, &self.machine) => {
                return self.ledger.keep("unknown frame");
            }
            Ok(MachineFrame::Event { event }) if event.private_reply() => return Ok(()),
            // A reading of the Machine's load, every 20 seconds for as long as it
            // runs. Nothing reads it later, so it never becomes a record.
            Ok(MachineFrame::Event {
                event: machine_wire::MachineEvent::HostResources { .. },
            }) => return Ok(()),
            Err(_) => {
                self.ledger.keep("invalid frame")?;
                return Err(Error::UnknownFrame);
            }
            _ => {}
        }
        if self
            .ledger
            .execution()
            .is_some_and(|r| r.code_only(&self.machine))
        {
            match &frame {
                Ok(MachineFrame::Runtime {
                    frame: Frame::Welcome { workers, .. },
                }) if workers.is_empty() => {}
                Ok(MachineFrame::Event { .. }) => return self.ledger.keep(text),
                Ok(
                    MachineFrame::Runtime {
                        frame: Frame::Heartbeat {},
                    }
                    | MachineFrame::Heartbeat { .. },
                ) => return Ok(()),
                _ => return Err(Error::Untrusted),
            }
        }
        // Even a sealed epoch can report a refusal. Fence the account before
        // consuming the event as late evidence or advancing its stream.
        if let Ok(ref decoded) = frame {
            let refusals = match (
                self.ledger.refusals(&self.machine, decoded),
                session_of(decoded),
            ) {
                (Err(Error::Conflict), Some(id)) => return self.isolate(id),
                (refusals, _) => refusals?,
            };
            for (account, signal) in refusals {
                self.ledger
                    .authority()
                    .signal(&account, signal)
                    .map_err(|_| Error::Account)?;
            }
        }
        if let Ok(MachineFrame::Runtime {
            frame:
                Frame::WorkerEvent {
                    session_id,
                    worker_epoch,
                    ..
                },
        }) = &frame
        {
            self.evidence.seen(session_id);
            match self.ledger.late(session_id, worker_epoch, text) {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(Error::Conflict) => return self.isolate(session_id),
                Err(error) => return Err(error),
            }
        }
        match frame {
            Ok(MachineFrame::Runtime {
                frame: Frame::Welcome { workers, .. },
            }) if self.phase == Phase::Inventory => {
                // The link lock covers the complete inventory. Enable replay
                // for each matched worker before accepting further frames.
                self.evidence.inventory(self.last_frame, &workers);
                self.ledger.inventory(&workers)?;
                self.phase = Phase::Online;
                if let Some(router) = self.ledger.execution() {
                    router.online(
                        self.line(),
                        self.execution_wake.clone().ok_or(Error::Closed)?,
                    )?;
                }
                for worker in workers {
                    let id = worker.session_id.clone();
                    let result = self.snapshot(worker, true);
                    self.session_result(&id, result)?;
                }
                Ok(())
            }
            Ok(MachineFrame::Event { .. }) => self.ledger.keep(text),
            Ok(MachineFrame::Runtime {
                frame: Frame::Heartbeat {},
            }) => Ok(()),
            Ok(MachineFrame::Heartbeat { .. }) if self.phase == Phase::Online => {
                self.settle_absent()?;
                self.settle_asleep()?;
                self.retry_rolls()
            }
            Ok(MachineFrame::Heartbeat { .. }) => Ok(()),
            Ok(MachineFrame::Runtime {
                frame: Frame::WorkerEvent { .. },
            }) if self.phase == Phase::Inventory => self.ledger.keep(text),
            Ok(MachineFrame::Runtime { frame }) if self.phase == Phase::Online => {
                self.runtime(frame, text)
            }
            _ => {
                self.ledger.keep(text)?;
                Err(Error::UnknownFrame)
            }
        }
    }

    pub(super) fn session_result(
        &mut self,
        id: &str,
        result: Result<(), Error>,
    ) -> Result<(), Error> {
        match result {
            Err(Error::Conflict | Error::Stale | Error::Limit | Error::Cursor)
                if self.phase != Phase::Closed =>
            {
                self.isolate(id)
            }
            other => other,
        }
    }

    fn runtime(&mut self, frame: Frame, text: &str) -> Result<(), Error> {
        let Some(id) = about(&frame).map(str::to_owned) else {
            return self.handle(frame, text);
        };
        let result = self.handle(frame, text);
        self.session_result(&id, result)
    }

    fn handle(&mut self, frame: Frame, text: &str) -> Result<(), Error> {
        match frame {
            Frame::Snapshot { worker } => self.snapshot(*worker, false),
            Frame::BtwEvent {
                session_id,
                worker_epoch,
                request_id,
                conversation_id,
                event,
            } => {
                if conversation_id == "account-windows-v1" {
                    if let machine_wire::SideEvent::Status { status } = event
                        && status.len() <= 512
                        && let Some(w) = self.workers.get(&session_id)
                        && w.worker_epoch == worker_epoch
                        && let Ok(Some(v)) = self.ledger.view(&session_id)
                        && v.accepts(w)
                        && !v.exited
                        && !v.worker_fault
                    {
                        self.ledger.windows(&v.binding, &request_id, &status);
                    }
                    return Ok(());
                }
                if request_id == conversation_id
                    && request_id.starts_with("aside:")
                    && self
                        .workers
                        .get(&session_id)
                        .is_some_and(|w| w.worker_epoch == worker_epoch)
                {
                    if self.panels.len() >= self.workers.len() {
                        self.panels.retain(|id, _| self.workers.contains_key(id));
                    }
                    self.panels.entry(session_id.clone()).or_default().observe(
                        &worker_epoch,
                        &request_id,
                        &event,
                    );
                }
                if request_id == conversation_id
                    && request_id.starts_with("aside:")
                    && self
                        .workers
                        .get(&session_id)
                        .is_some_and(|w| w.worker_epoch == worker_epoch)
                    && matches!(
                        event,
                        machine_wire::SideEvent::Completed { .. }
                            | machine_wire::SideEvent::Cancelled
                            | machine_wire::SideEvent::Error { .. }
                    )
                {
                    self.ledger
                        .side_result(&session_id, &worker_epoch, &request_id, &event)?;
                    self.retry_reports()?;
                    self.send(wire::runtime(Frame::CoreCommand {
                        command: machine_wire::CoreCommand::BtwDiscard {
                            session_id,
                            worker_epoch,
                            command_id: format!("discard:{request_id}"),
                            conversation_id,
                        },
                    }))?;
                }
                Ok(())
            }
            Frame::CrashedWorkerDrained {
                session_id,
                worker_epoch,
                agent_no,
            } => {
                let Some(v) = self.ledger.view(&session_id)? else {
                    return self.ledger.keep(text);
                };
                if v.exited
                    || !v.crashed
                    || v.binding.worker.as_ref() != Some(&worker_epoch)
                    || v.binding.launch.agent_no != agent_no
                    || self
                        .workers
                        .get(&session_id)
                        .is_some_and(|w| !v.accepts(w) || w.last_runtime_seq != v.cursor())
                {
                    return self.ledger.keep(text);
                }
                self.ledger.hibernated(&v, v.cursor())?;
                self.retire(&session_id);
                self.invalidate(&session_id);
                self.retry_reports()
            }
            Frame::CommandAck {
                session_id,
                command_id,
                accepted,
                reason,
                ..
            } => {
                if self.roll_answer(&session_id, &command_id, accepted) {
                    return Ok(());
                }
                if command_id == format!("ensure:{session_id}") {
                    if !accepted {
                        self.ledger.keep(text)?;
                        self.start_failure(
                            &session_id,
                            reason
                                .as_deref()
                                .unwrap_or("Start refused without a reason"),
                            Some(text),
                        )?;
                    }
                    return Ok(());
                }
                let first = self.writes.answered(&session_id, &command_id);
                if accepted {
                    return self.control_reply(&session_id, &command_id, false, text);
                }
                self.ledger.keep(text)?;
                // Only the broker's pre-stop refusals establish that this
                // hibernation did not proceed. Missing and ambiguous stay open.
                if command_id.starts_with("end:idle:")
                    && matches!(
                        reason.as_deref(),
                        Some(
                            "session is busy"
                                | "session has queued prompts"
                                | "session is starting"
                                | "session is waiting for a permission decision"
                                | "session has background work in progress"
                                | "session has a queued prompt"
                        )
                    )
                    && let Some(v) = self.ledger.view(&session_id)?
                {
                    self.ledger.idle_returned(&v, Some(&command_id))?;
                    return Ok(());
                }
                if let Some(old) = self.ledger.view(&session_id)?
                    && (reason.as_deref() == Some("no live worker attached for session")
                        || (old.unreachable
                            && reason.as_deref() == Some("session has no live worker")))
                    && !old.exited
                    && old.crashed
                    && self.ledger.receipt(&command_id)?.is_some_and(|r| {
                        r.request.action == crate::Action::Hibernate
                            && !r.reviewed
                            && matches!(r.outcome, actor_contract::Outcome::Unknown(_))
                            && r.request.attempt.session == session_id
                            && r.request.attempt.epoch == old.binding.epoch
                            && r.worker == old.binding.worker
                    })
                {
                    self.workers.remove(&session_id);
                    self.invalidate(&session_id);
                    if !old.unreachable {
                        let mut missing = old.clone();
                        missing.unreachable = true;
                        self.ledger.bind(&missing, Some(&old), None)?;
                    }
                    self.control_reply(&session_id, &command_id, true, text)?;
                    self.evidence
                        .detached(&session_id, &command_id, self.connection);
                    return Ok(());
                }
                if reason.as_deref() == Some("session has no live worker") {
                    return self.control_reply(&session_id, &command_id, true, text);
                }
                let Some(reason) = reason else { return Ok(()) };
                self.unhanded(&session_id, &command_id, text, &reason, first)
            }
            Frame::WorkerEvent {
                agent_no,
                session_id,
                worker_epoch,
                runtime_seq,
                event,
                ..
            } => self.worker_event(
                agent_no,
                session_id,
                worker_epoch,
                runtime_seq,
                &event,
                text,
            ),
            _ => {
                self.ledger.keep(text)?;
                Err(Error::Protocol)
            }
        }
    }
    fn worker_event(
        &mut self,
        agent_no: Option<u32>,
        session_id: String,
        worker_epoch: String,
        runtime_seq: u64,
        event: &machine_wire::RuntimeEvent,
        text: &str,
    ) -> Result<(), Error> {
        use machine_wire::RuntimeEvent as E;
        if self.rolls.is(&session_id, &worker_epoch) {
            // This replacement has no Service start. Its events can change
            // eligibility for sleep, never the bound worker's transcript.
            if let Some(w) = self.workers.get_mut(&session_id)
                && w.worker_epoch == worker_epoch
                && w.agent_no == agent_no
                && runtime_seq > w.last_runtime_seq
            {
                snapshot::observe(w, event);
                execution::forget_reviewed(&self.ledger, w);
                w.last_runtime_seq = runtime_seq;
            }
            return Ok(());
        }
        let options = match event {
            E::ConfigOptions { options } => Some(options),
            _ => None,
        };
        // Keep context counters for the ledger without letting them
        // establish an execution binding or alter the worker snapshot.
        let context = matches!(event, E::ContextUsage { .. }).then_some(event);
        let event = match event {
            E::ConfigOptions { .. }
            | E::ContextUsage { .. }
            | E::ScheduleWakeup { .. }
            | E::Unknown { .. } => None,
            other => Some(other),
        };
        if let Some(start) = self.starts.get_mut(&session_id) {
            start.saw_worker = true;
        }
        if !self.workers.contains_key(&session_id)
            && let Some(event) = event
        {
            self.execution_event(&session_id, agent_no, &worker_epoch, event)?;
        }
        let Some(stream) = self.ledger.view(&session_id)? else {
            return self.ledger.keep(text);
        };
        let mut worker = self.workers.get_mut(&session_id);
        if let Some(w) = worker.as_deref_mut() {
            if w.worker_epoch != worker_epoch || w.agent_no != agent_no {
                self.ledger.keep(text)?;
                return Err(Error::Stale);
            }
            if stream.binding.worker.is_none() {
                return self.ledger.keep(text);
            }
            if !stream.accepts(w) {
                self.ledger.keep(text)?;
                return Err(Error::Stale);
            }
            w.last_runtime_seq = w.last_runtime_seq.max(runtime_seq);
        } else if !(stream.exited || stream.retired_through.is_some())
            || stream.worker_fault
            || stream.binding.worker.as_ref() != Some(&worker_epoch)
            || stream.binding.launch.agent_no != agent_no
        {
            return self.ledger.keep(text);
        }
        let cursor = stream.cursor();
        if runtime_seq > cursor.saturating_add(1) {
            // What is missing may be a turn of its own or a crash.
            self.invalidate(&session_id);
            self.ledger.observe(&stream, runtime_seq)?;
            return self.replay(&session_id, worker_epoch, cursor);
        }
        let source = crate::Source {
            session: &session_id,
            epoch: &worker_epoch,
            position: runtime_seq,
            raw: text,
            event: event.or(context),
        };
        if runtime_seq <= cursor {
            if !self.ledger.duplicate(&source)? {
                self.ledger.keep(text)?;
                return Err(Error::Conflict);
            }
        } else {
            // A worker reports one change of its options twice. The second
            // report must not refuse a prompt that waited for the first.
            let mut background = None;
            let mut repeated = false;
            if let Some(worker) = worker {
                if let Some(e) = event
                    && runtime_seq >= worker.last_runtime_seq
                {
                    let before = worker.background_tasks;
                    snapshot::observe(worker, e);
                    execution::forget_reviewed(&self.ledger, worker);
                    if before != worker.background_tasks {
                        background = Some(worker.background_tasks);
                    }
                }
                if let Some(o) = options {
                    repeated = worker.config_options.replace(o.clone()).as_ref() == Some(o);
                }
            }
            if !repeated {
                self.invalidate(&session_id);
            }
            self.append(&stream, source)?;
            if let Some(count) = background {
                self.ledger
                    .background(&stream.binding, &worker_epoch, count);
            }
        }
        self.send(wire::runtime(Frame::Ack {
            session_id,
            worker_epoch,
            runtime_seq: cursor.max(runtime_seq),
        }))
    }
}

impl<L: Ledger> Drop for Link<L> {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.0.inner.lock() {
            let _ = inner.close();
        }
    }
}

fn idle(w: &WorkerSnapshot) -> bool {
    w.state == machine_wire::WorkerState::Running
        && w.current_turn_id.is_none()
        && w.pending_prompt_count == 0
        && !w.drain_requested
        && !w.native_cycle_active
        && w.native_cycle_id.is_none()
        && w.background_tasks == Some(0)
        && (!w.reports_worker_pins || w.worker_pinned_background_tasks == Some(0))
        && w.uncertain_effect.is_none()
        && !w.crashed_drain_active
}

impl<L: Ledger> Link<L> {
    /// Candidates only. The native session must also have no queued work.
    pub fn idle_workers(&self) -> Vec<(String, String)> {
        self.with(|i| {
            if i.phase != Phase::Online {
                return Ok(Vec::new());
            }
            let mut result = Vec::new();
            for (session, worker) in &i.workers {
                if !idle(worker) {
                    continue;
                }
                if !worker.pending_permissions.is_empty() {
                    let Some(view) = i.ledger.view(session)? else {
                        continue;
                    };
                    if !i.obsolete_questions(&view, worker)? {
                        continue;
                    }
                    // A reconnect may have preceded the follower's commit of
                    // service_end. Refresh the stored guard once proof exists.
                    let mut next = view.clone();
                    next.observe_controls(worker, true);
                    if next != view {
                        i.ledger.bind(&next, Some(&view), None)?;
                    }
                }
                result.push((session.clone(), worker.worker_epoch.clone()));
            }
            Ok(result)
        })
        .unwrap_or_default()
    }
    /// Never queue automatic hibernation behind a write. Recheck all background
    /// work (even unpinned tasks) under the same lock as the normal control.
    pub fn hibernate_idle(&self, a: &actor_contract::Attempt) -> Outcome {
        if !super::valid(a) {
            return super::unknown();
        }
        self.with(|i| {
            if i.pending.is_some() || !i.workers.get(&a.session).is_some_and(idle) {
                return Ok(delivery::not_written("waiting-worker"));
            }
            i.control(&super::Request {
                attempt: a.clone(),
                action: super::Action::Hibernate,
            })
        })
        .unwrap_or_else(|_| super::unknown())
    }
}

mod activity;

// Protocol 81 has an ephemeral, epoch-targeted control lane. Only workers
// that advertised this reserved control can be selected. It has no replay,
// no question payload, no turn, and no fallback to another worker.
impl<L: Ledger> Link<L> {
    /// How many workers of this account live here now, of those that `counts`.
    pub fn live_workers(
        &self,
        scope: &str,
        counts: impl Fn(&crate::Session) -> bool,
    ) -> Result<usize, Error> {
        self.with(|i| {
            let mut live = 0;
            for (id, w) in &i.workers {
                if !matches!(
                    w.state,
                    machine_wire::WorkerState::Running | machine_wire::WorkerState::Busy
                ) {
                    continue;
                }
                live += usize::from(i.ledger.view(id)?.is_some_and(|v| {
                    v.binding.account == scope && !v.exited && counts(&v.binding)
                }));
            }
            Ok(live)
        })
    }
    pub fn read_windows(
        &self,
        scope: &str,
        generation: u64,
        reserve: impl Fn(&crate::Session) -> Result<Option<String>, Error>,
    ) -> Result<bool, Error> {
        self.with(|i| {
            if i.phase != Phase::Online || i.pending.is_some() {
                return Ok(false);
            }
            for (id, w) in &i.workers {
                if !matches!(
                    w.state,
                    machine_wire::WorkerState::Running | machine_wire::WorkerState::Busy
                ) || w.drain_requested
                    || !w.btw.as_ref().is_some_and(|b| b.supported)
                {
                    continue;
                }
                let Some(v) = i.ledger.view(id)? else {
                    continue;
                };
                if v.binding.account != scope
                    || v.binding.launch.provider_auth_generation != Some(generation)
                    || v.worker_fault
                    || v.unreachable
                    || v.exited
                    || !v.accepts(w)
                    || v.outruns(w)
                {
                    continue;
                }
                i.floor(i.required(&v.binding.launch)?)
                    .map_err(|_| Error::Untrusted)?;
                let Some(command_id) = reserve(&v.binding)? else {
                    continue;
                };
                i.send(wire::runtime(Frame::CoreCommand {
                    command: machine_wire::CoreCommand::BtwDiscard {
                        session_id: id.clone(),
                        worker_epoch: w.worker_epoch.clone(),
                        command_id,
                        conversation_id: "account-windows-v1".into(),
                    },
                }))?;
                return Ok(true);
            }
            Ok(false)
        })
    }
}
