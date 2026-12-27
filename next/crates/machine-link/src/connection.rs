mod delivery;
mod opaque;
use super::{Channel, Error, Ledger, wire};
use actor_contract::Outcome;
use machine_wire::{
    ConnectionMode, Frame, MACHINE_PROTOCOL_VERSION as VERSION, MAX_FRAME_BYTES,
    MachineEnrollRequest, MachineEnrollResponse, MachineFrame, MachineHello, WorkerSnapshot,
};
use std::collections::BTreeMap;
use std::sync::Mutex;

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
    Challenge,
    Inventory,
    Online,
}

pub(super) struct Inner<L> {
    pub ledger: L,
    machine: String,
    trust: Box<dyn Trust>,
    socket: Option<Box<dyn Channel>>,
    connection: Connection,
    challenge: Option<Challenge>,
    phase: Phase,
    workers: BTreeMap<String, WorkerSnapshot>,
    pending: bool,
    changed: bool,
}

/// Owned by a single service instance. Its generation token fences callbacks
/// from sockets that have been replaced in the meantime.
pub struct Link<L: Ledger>(Mutex<Inner<L>>);

impl<L: Ledger> Link<L> {
    pub fn new(machine: String, ledger: L, trust: impl Trust + 'static) -> Self {
        Self(Mutex::new(Inner {
            ledger,
            machine,
            trust: Box::new(trust),
            socket: None,
            connection: Connection(0),
            challenge: None,
            phase: Phase::Closed,
            workers: BTreeMap::new(),
            pending: false,
            changed: false,
        }))
    }

    pub(super) fn with<T>(
        &self,
        f: impl FnOnce(&mut Inner<L>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut inner = self.0.lock().map_err(|_| Error::Closed)?;
        f(&mut inner)
    }

    pub fn enroll(&self, request: MachineEnrollRequest) -> Result<MachineEnrollResponse, Error> {
        self.with(|i| {
            if i.phase != Phase::Closed
                || request.token.is_empty()
                || request.public_key.is_empty()
                || request.encryption_public_key.is_empty()
            {
                return Err(Error::Untrusted);
            }
            i.trust.enroll(request)
        })
    }

    pub fn connect(
        &self,
        socket: impl Channel + 'static,
        challenge: Challenge,
        now: i64,
    ) -> Result<Connection, Error> {
        self.with(|i| {
            if i.phase != Phase::Closed {
                return Err(Error::Conflict);
            }
            if i.machine.is_empty()
                || challenge.id.is_empty()
                || challenge.nonce.is_empty()
                || now >= challenge.expires_at_ms
            {
                return Err(Error::Untrusted);
            }
            i.connection.0 = i.connection.0.checked_add(1).ok_or(Error::Limit)?;
            i.socket = Some(Box::new(socket));
            i.phase = Phase::Challenge;
            i.send(MachineFrame::Challenge {
                challenge_id: challenge.id.clone(),
                nonce: challenge.nonce.clone(),
                expires_at_ms: challenge.expires_at_ms,
                proof_version: 3,
            })?;
            i.challenge = Some(challenge);
            Ok(i.connection)
        })
    }
    pub fn disconnect(&self, conn: Connection) -> Result<(), Error> {
        self.with(|i| {
            if i.connection != conn {
                return Err(Error::Stale);
            }
            i.close()
        })
    }

    pub fn receive(&self, conn: Connection, text: &str, now: i64) -> Result<(), Error> {
        self.with(|i| {
            if i.connection != conn {
                return Err(Error::Stale);
            }
            if i.phase == Phase::Closed {
                return Err(Error::Closed);
            }
            let result = i.receive(text, now);
            if result.is_err() {
                i.close()?;
            }
            result
        })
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

    fn close(&mut self) -> Result<(), Error> {
        let authenticated = matches!(self.phase, Phase::Online | Phase::Inventory);
        self.pending = false;
        self.phase = Phase::Closed;
        self.socket = None;
        self.challenge = None;
        self.workers.clear();
        if authenticated {
            self.recover()?;
        }
        Ok(())
    }

    fn write(&mut self, text: &str) -> Result<(), Error> {
        if self.pending {
            return Err(Error::Conflict);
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
        let state = self.ledger.load()?;
        let result = state.outcome(id);
        if matches!(result, Outcome::Unknown(_))
            && self.phase == Phase::Online
            && let Some(req) = state.request(id)
            && let Some(worker) = self.workers.get(&req.attempt.session)
            && let Ok(stream) = state.stream(&worker.session_id)
            && stream.accepts(worker)
        {
            self.replay(&worker.session_id.clone(), stream.cursor())?;
        }
        Ok(result)
    }

    pub(super) fn replay_bound(
        &mut self,
        id: &str,
        stream: &crate::history::Stream,
    ) -> Result<(), Error> {
        if self.phase == Phase::Online
            && self
                .workers
                .get(id)
                .is_some_and(|worker| stream.accepts(worker))
        {
            self.replay(id, stream.cursor())?;
        }
        Ok(())
    }

    fn replay(&mut self, session: &str, cursor: u64) -> Result<(), Error> {
        let worker = self.workers.get(session).ok_or(Error::Stale)?;
        self.send(wire::runtime(Frame::Replay {
            session_id: session.into(),
            worker_epoch: worker.worker_epoch.clone(),
            after_runtime_seq: cursor,
        }))
    }

    fn accept(&mut self, hello: MachineHello, now: i64) -> Result<(), Error> {
        let c = self.challenge.take().ok_or(Error::Protocol)?;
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
            self.send(MachineFrame::Reject {
                reason: "handshake refused".into(),
            })?;
            return Err(Error::Untrusted);
        }
        self.recover()?;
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

    fn snapshot(&mut self, worker: WorkerSnapshot, initial: bool) -> Result<(), Error> {
        let id = worker.session_id.clone();
        if worker.worker_epoch.is_empty()
            || self.workers.get(&id).is_some_and(|old| {
                initial
                    || (old.worker_epoch == worker.worker_epoch
                        && old.last_runtime_seq > worker.last_runtime_seq)
            })
        {
            return Err(Error::Conflict);
        }
        if !self.workers.contains_key(&id) && self.workers.len() >= 64 {
            return Err(Error::Limit);
        }
        let state = self.ledger.load()?;
        let cursor = state
            .stream(&id)
            .ok()
            .filter(|s| s.accepts(&worker))
            .map(|s| s.cursor());
        self.workers.insert(id.clone(), worker);
        if let Some(cursor) = cursor {
            self.replay(&id, cursor)?;
        }
        Ok(())
    }

    fn receive(&mut self, text: &str, now: i64) -> Result<(), Error> {
        if text.len() > MAX_FRAME_BYTES {
            return Err(Error::Limit);
        }
        let frame = machine_wire::decode_from(machine_wire::FromPeer::Machine, text);
        if self.phase != Phase::Challenge
            && let Ok(ref decoded) = frame
            && let Some((account, signal)) = self.ledger.refusal(&self.machine, decoded)?
        {
            self.ledger
                .authority()
                .signal(&account, signal)
                .map_err(|_| Error::Account)?;
        }
        match frame {
            Err(rejected)
                if rejected.rule == machine_wire::Rule::Shape && self.phase != Phase::Challenge =>
            {
                match opaque::decode(text) {
                    Some(opaque::Observation::Machine) => self.ledger.keep(text),
                    Some(opaque::Observation::Worker {
                        agent_no,
                        session_id,
                        worker_epoch,
                        runtime_seq,
                    }) => self.worker_event(
                        agent_no,
                        session_id,
                        worker_epoch,
                        runtime_seq,
                        None,
                        text,
                    ),
                    None => {
                        self.ledger.keep(text)?;
                        Err(Error::UnknownFrame)
                    }
                }
            }
            Ok(MachineFrame::Hello { hello, .. }) if self.phase == Phase::Challenge => {
                self.accept(hello, now)
            }
            Ok(MachineFrame::Runtime {
                frame: Frame::Welcome { workers, .. },
            }) if self.phase == Phase::Inventory => {
                // A missing worker or empty replay cannot settle an open attempt.
                self.ledger.load()?;
                for worker in workers {
                    self.snapshot(worker, true)?;
                }
                self.phase = Phase::Online;
                Ok(())
            }
            Ok(MachineFrame::Event { .. }) if self.phase != Phase::Challenge => {
                self.ledger.keep(text)
            }
            Ok(MachineFrame::Runtime {
                frame: Frame::Heartbeat {},
            }) if self.phase != Phase::Challenge => Ok(()),
            Ok(MachineFrame::Heartbeat { .. }) if self.phase != Phase::Challenge => Ok(()),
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

    fn report(
        &self,
        state: &crate::History,
        report: Option<account_authority::Report>,
    ) -> Result<(), Error> {
        if let Some(report) = report {
            let account = &state.stream(&report.session)?.binding.account;
            self.ledger
                .authority()
                .report(account, report)
                .map_err(|_| Error::Account)?;
        }
        Ok(())
    }

    fn runtime(&mut self, frame: Frame, text: &str) -> Result<(), Error> {
        self.changed = true;
        match frame {
            Frame::Snapshot { worker } => self.snapshot(*worker, false),
            Frame::CommandAck {
                session_id,
                command_id,
                accepted,
                reason,
                ..
            } => {
                if !accepted {
                    self.ledger.keep(text)?;
                    if !reason
                        .as_deref()
                        .is_some_and(|r| r.starts_with("unhanded:"))
                    {
                        return Ok(());
                    }
                    let mut state = self.ledger.load()?;
                    let report = state.report(
                        &session_id,
                        &command_id,
                        account_authority::Reported::NotWritten,
                    );
                    state.refuse(&session_id, &command_id, text)?;
                    self.report(&state, report)?;
                    state.save(&mut self.ledger, None)?;
                }
                Ok(())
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
                Some(&event),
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
        event: Option<&machine_wire::RuntimeEvent>,
        text: &str,
    ) -> Result<(), Error> {
        let mut state = self.ledger.load()?;
        let Some(worker) = self.workers.get_mut(&session_id) else {
            return self.ledger.keep(text);
        };
        if worker.worker_epoch != worker_epoch || worker.agent_no != agent_no {
            self.ledger.keep(text)?;
            return Err(Error::Stale);
        }
        let Ok(stream) = state.stream(&session_id) else {
            return self.ledger.keep(text);
        };
        if stream.binding.worker.is_none() {
            return self.ledger.keep(text);
        }
        if !stream.accepts(worker) {
            self.ledger.keep(text)?;
            return Err(Error::Stale);
        }
        let cursor = stream.cursor();
        worker.last_runtime_seq = worker.last_runtime_seq.max(runtime_seq);
        if runtime_seq > cursor + 1 {
            return self.replay(&session_id, cursor);
        }
        if runtime_seq <= cursor {
            if !stream.duplicate(runtime_seq, text) {
                self.ledger.keep(text)?;
                return Err(Error::Conflict);
            }
        } else {
            use account_authority::Reported;
            use machine_wire::RuntimeEvent::*;
            let report = match event {
                Some(Ready { .. }) => Some(state.started(&session_id)?),
                Some(TurnStarted {
                    turn_id,
                    command_id,
                }) if turn_id == command_id => {
                    state.report(&session_id, command_id, Reported::Began)
                }
                Some(TurnEnded { turn_id, .. }) if stream.turn() == Some(turn_id) => {
                    state.report(&session_id, turn_id, Reported::Ended)
                }
                _ => None,
            };
            state.append(&session_id, &worker_epoch, runtime_seq, event, text)?;
            self.report(&state, report)?;
            state.save_event(
                &mut self.ledger,
                crate::Source {
                    session: &session_id,
                    epoch: &worker_epoch,
                    position: runtime_seq,
                    raw: text,
                    event,
                },
            )?;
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
        if let Ok(inner) = self.0.get_mut() {
            let _ = inner.close();
        }
    }
}
