mod delivery;
mod evidence;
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
    pending: Option<String>,
    reports: std::collections::VecDeque<(String, account_authority::Report)>,
    controls: std::collections::VecDeque<delivery::Control>,
    changed: bool,
}

/// Owned by a single service instance. Its generation token fences callbacks
/// from sockets that have been replaced in the meantime.
pub struct Link<L: Ledger>(Mutex<Inner<L>>, Mutex<Option<std::task::Waker>>);

impl<L: Ledger> Link<L> {
    pub fn new(machine: String, ledger: L, trust: impl Trust + 'static) -> Self {
        Self(
            Mutex::new(Inner {
                ledger,
                machine,
                trust: Box::new(trust),
                socket: None,
                connection: Connection(0),
                challenge: None,
                phase: Phase::Closed,
                workers: BTreeMap::new(),
                pending: None,
                reports: Default::default(),
                controls: Default::default(),
                changed: false,
            }),
            Mutex::new(None),
        )
    }

    pub(super) fn with<T>(
        &self,
        f: impl FnOnce(&mut Inner<L>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut inner = self.0.lock().map_err(|_| Error::Closed)?;
        let result = f(&mut inner);
        drop(inner);
        let wake = self.1.lock().map_err(|_| Error::Closed)?.take();
        if let Some(w) = wake {
            w.wake();
        }
        result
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
        self.pending = None;
        self.controls.clear();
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
        if self.pending.is_some() {
            self.controls
                .push_back(delivery::Control::Protocol(text.to_string()));
            return Ok(());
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
            self.changed = true;
        }
    }

    pub(super) fn replay_bound(&mut self, id: &str, stream: &crate::View) -> Result<(), Error> {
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
        self.invalidate(&id);
        let cursor = self
            .ledger
            .view(&id)?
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
            Ok(MachineFrame::Hello { hello, .. }) if self.phase == Phase::Challenge => {
                self.accept(hello, now)
            }
            Ok(MachineFrame::Runtime {
                frame: Frame::Welcome { workers, .. },
            }) if self.phase == Phase::Inventory => {
                // A missing worker or empty replay cannot settle an open attempt.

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

    fn runtime(&mut self, frame: Frame, text: &str) -> Result<(), Error> {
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
                    self.unhanded(&session_id, &command_id, text)?;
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
                match &event {
                    machine_wire::RuntimeEvent::ConfigOptions { .. }
                    | machine_wire::RuntimeEvent::ContextUsage { .. }
                    | machine_wire::RuntimeEvent::ScheduleWakeup { .. }
                    | machine_wire::RuntimeEvent::Unknown { .. } => None,
                    other => Some(other),
                },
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
        let Some(worker) = self.workers.get_mut(&session_id) else {
            return self.ledger.keep(text);
        };
        if worker.worker_epoch != worker_epoch || worker.agent_no != agent_no {
            self.ledger.keep(text)?;
            return Err(Error::Stale);
        }
        let Some(stream) = self.ledger.view(&session_id)? else {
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
        let source = crate::Source {
            session: &session_id,
            epoch: &worker_epoch,
            position: runtime_seq,
            raw: text,
            event,
        };
        if runtime_seq <= cursor {
            if !self.ledger.duplicate(&source)? {
                self.ledger.keep(text)?;
                return Err(Error::Conflict);
            }
        } else {
            self.invalidate(&session_id);
            self.append(&stream, source)?;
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
