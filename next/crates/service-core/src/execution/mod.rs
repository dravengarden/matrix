//! One owner per session. Drive this from the authenticated line dispatcher,
//! including disconnects and a periodic tick. Never route by a payload address.
use crate::join::ProviderKind;
use anyhow::{Result, ensure};
use clock::Instant;
use ledger::Journal;
use machine_wire::execution::{
    protocol::{self as p, Command, RuntimeReply, RuntimeRequest, Scope},
    *,
};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, time::Duration};

mod storage;
use storage::Admission;
pub(crate) use storage::{SCHEMA, Stopped, closed, go_on, review, stopping, wish};

mod network;
pub use machine_link::Line;
pub use network::Target;
pub(crate) use network::{Closing, Network};

/// Serialize generation changes with dispatch. A send is a bounded, immediate
/// admission to this exact line. Never move queued bytes to a successor.
pub trait Lines {
    fn current(&self, machine: &str) -> Option<Line>;
    fn send(&mut self, to: &Line, frame: Frame) -> bool;
    /// Whether one more command would be taken now.
    fn room(&self, _to: &Line) -> bool {
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Preparing,
    Prepared,
    Running,
    Dormant,
    Verifying,
    Recovering,
    Closing,
    Closed,
    Held(Reason),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reason {
    CodeOffline,
    WorkerOffline,
    InvalidBinding,
    UnconfirmedClose,
    UnknownCall,
    Interrupted,
    Storage,
    Capacity,
    Proof,
    Lost,
}

/// Commands of one session that wait for an answer.
const LIMIT: usize = 24;
/// A refusal that passes is not asked again before this.
const AGAIN: Duration = Duration::from_secs(5);
const DEADLINE: Duration = Duration::from_secs(60);
/// Longer than the code Machine waits with an answer.
const REPEAT: Duration = Duration::from_millis(p::MAX_WAIT_MS + 5_000);
// Workspace adapter budget plus 30 seconds for the response.
const PREPARE_DEADLINE: Duration = Duration::from_secs(360);

/// What a command that is over is known by.
enum Ended {
    Process(String),
    /// The operation that started it, or was to.
    Start(String),
}

struct Pending {
    since: Instant,
    kind: Kind,
    operation: Option<String>,
}
enum Kind {
    Verify,
    Recover(Box<RecoveryV1>),
    Prepare,
    Close,
    Call(Box<RuntimeReply>, Expected),
}
#[derive(Clone, Copy)]
enum Expected {
    Ready,
    Operation,
    Events,
}

pub struct Relay {
    db: Journal,
    service: String,
    session: String,
    intent: PreparationV1,
    code: Option<Line>,
    worker: Option<(Line, String)>,
    binding: Option<BindingV1>,
    state: State,
    pending: HashMap<String, Pending>,
    /// Commands that an answer or an event ended since the last look.
    ended: Vec<Ended>,
    again: Option<Instant>,
}

impl Relay {
    /// Use trusted launch metadata. A second owner cannot recreate this session.
    pub fn prepare(
        db: Journal,
        service: String,
        session: String,
        provider: ProviderKind,
        intent: PreparationV1,
        lines: &mut impl Lines,
    ) -> Result<Self> {
        ensure!(
            matches!(provider, ProviderKind::Codex | ProviderKind::Antigravity)
                || cfg!(feature = "claude-open") && provider == ProviderKind::Claude,
            "unsupported execution provider"
        );
        ensure!(
            session.starts_with("n-") && session.len() > 2 && p::valid_operation_id(&session),
            "invalid session"
        );
        ensure!(
            intent.validate().is_ok() && !service.is_empty(),
            "invalid preparation"
        );
        let mut relay = Self {
            db,
            service,
            session,
            intent,
            code: None,
            worker: None,
            binding: None,
            state: State::Preparing,
            pending: HashMap::new(),
            ended: Vec::new(),
            again: None,
        };
        relay.reserve()?;
        relay.code = lines
            .current(&relay.intent.machine_id)
            .filter(|l| l.machine == relay.intent.machine_id);
        let action = Action::Prepare {
            session_id: relay.session.clone(),
            workspace_id: relay.intent.workspace_id.clone(),
            runtime: relay.intent.runtime.clone(),
        };
        relay.dispatch(lines, action, Kind::Prepare)?;
        Ok(relay)
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// Only a committed, matching preparation can authorize session start.
    pub fn for_start(&self) -> Option<&BindingV1> {
        self.binding
            .as_ref()
            .filter(|_| self.state == State::Prepared)
    }

    /// Called once with the authenticated start receipt, never a worker request.
    pub fn activate(&mut self, lines: &impl Lines, line: Line, epoch: String) -> Result<()> {
        ensure!(
            self.for_start().is_some()
                && line.machine == self.intent.runtime.machine_id
                && !epoch.is_empty()
                && epoch.len() <= 256
                && current(lines, &line)
                && self.online(lines),
            "unconfirmed execution owner"
        );
        self.worker = Some((line, epoch));
        self.record(State::Running)
    }

    fn online(&self, lines: &impl Lines) -> bool {
        self.code.as_ref().is_some_and(|l| current(lines, l))
    }

    fn dispatch(&mut self, lines: &mut impl Lines, action: Action, kind: Kind) -> Result<()> {
        let id = self.db.read_with(|tx| {
            Ok(tx.query_row("SELECT lower(hex(randomblob(16)))", [], |r| {
                r.get::<_, String>(0)
            })?)
        });
        let request_id = match id {
            Ok(id) if !self.pending.contains_key(&id) => id,
            _ => {
                if let (Kind::Call(mut reply, expected), Some((line, _))) = (kind, &self.worker) {
                    reply.response = unknown(expected);
                    answer(lines, line, reply);
                }
                return self.hold(lines, Reason::Storage);
            }
        };
        let operation = match &action {
            Action::Call {
                command: Command::Invoke { invocation, .. },
                ..
            } => Some(invocation.operation_id.clone()),
            Action::Call {
                command: Command::Observe { operation_id, .. },
                ..
            } => Some(operation_id.clone()),
            _ => None,
        };
        // A worker repeats the same transport request at 30 seconds, and at
        // once when its Machine replays events. The first one is still on its
        // way then, and a lookup could overtake it and find nothing.
        // Retire the old correlation only after the longest wait is over and
        // the journal has admitted the lookup.
        if let Kind::Call(reply, _) = &kind {
            let same = |slot: &Pending| {
                slot.operation == operation
                    && matches!(&slot.kind,Kind::Call(old,_) if old.request_id==reply.request_id)
            };
            if self
                .pending
                .values()
                .any(|slot| same(slot) && slot.since.elapsed() < REPEAT)
            {
                return Ok(());
            }
            self.pending.retain(|_, slot| !same(slot));
        }
        let frame = Frame::Command {
            command: Control::Execution {
                request_id: request_id.clone(),
                request: Box::new(Request {
                    service_id: self.service.clone(),
                    machine_id: self.intent.machine_id.clone(),
                    action,
                }),
            },
        };
        self.pending.insert(
            request_id,
            Pending {
                operation,
                since: Instant::now(),
                kind,
            },
        );
        if !self.online(lines) || !self.code.as_ref().is_some_and(|l| lines.send(l, frame)) {
            self.hold(lines, Reason::CodeOffline)?;
        }
        Ok(())
    }

    pub fn request(
        &mut self,
        lines: &mut impl Lines,
        from: &Line,
        request: RuntimeRequest,
    ) -> Result<()> {
        let RuntimeRequest {
            session_id,
            worker_epoch,
            request_id,
            binding,
            command,
        } = request;
        let mut reply = Box::new(RuntimeReply {
            session_id,
            worker_epoch,
            request_id,
            scope: Scope::from_binding(&binding),
            response: Response::Refused {
                reason: Refusal::IdentityMismatch,
            },
        });
        if !current(lines, from) {
            return Ok(());
        }
        if reply.session_id != self.session || self.binding.as_ref() != Some(&binding) {
            answer(lines, from, reply);
            return Ok(());
        }
        // Describe can precede the first worker observation. Only the
        // authenticated start path may establish its epoch.
        if matches!(self.state, State::Prepared | State::Verifying)
            && from.machine == self.intent.runtime.machine_id
            && self
                .worker
                .as_ref()
                .is_none_or(|(line, e)| line == from && (e.is_empty() || *e == reply.worker_epoch))
        {
            reply.response = Response::Refused {
                reason: Refusal::Unavailable,
            };
            answer(lines, from, reply);
            return Ok(());
        }
        if !self
            .worker
            .as_ref()
            .is_some_and(|(l, e)| l == from && *e == reply.worker_epoch)
        {
            answer(lines, from, reply);
            return Ok(());
        }
        let refusal = if self.state == State::Held(Reason::Lost) {
            // It never comes back. The worker would repeat the request for
            // minutes otherwise, and its turn could not end before that.
            Refusal::EnvironmentLost
        } else if self.state != State::Running || !self.online(lines) {
            if self.state == State::Running {
                self.hold(lines, Reason::CodeOffline)?;
            }
            Refusal::Unavailable
        } else if self.pending.len() >= LIMIT {
            Refusal::Capacity
        } else if !p::valid_operation_id(&reply.request_id) {
            Refusal::InvalidRequest
        } else if !self.code.as_ref().is_some_and(|l| lines.room(l)) {
            // Nothing is recorded yet, so the worker may ask again. Later the
            // same lack of room would leave a command in doubt.
            Refusal::Capacity
        } else {
            match self.admit(command) {
                Ok(Admission::Send(command, expected)) => {
                    let action = Action::Call {
                        session_id: self.session.clone(),
                        binding: Box::new(binding),
                        command,
                    };
                    return self.dispatch(lines, action, Kind::Call(reply, expected));
                }
                Ok(Admission::Stopped) => {
                    // A definite answer. The worker would repeat a refusal as
                    // unavailable, and take any other for an unknown effect.
                    reply.response = Response::Call {
                        response: p::Response::Operation {
                            outcome: p::Outcome::Completed {
                                reply: serde_json::json!({"error": {
                                    "code": -32000,
                                    "message": "stopped; the command was not started",
                                }}),
                            },
                        },
                    };
                    answer(lines, from, reply);
                    return Ok(());
                }
                Ok(Admission::Invalid) => Refusal::InvalidRequest,
                Err(err) => {
                    reply.response = Response::Refused {
                        reason: Refusal::Unavailable,
                    };
                    answer(lines, from, reply);
                    self.hold(lines, Reason::Storage)?;
                    return Err(err);
                }
            }
        };
        reply.response = Response::Refused { reason: refusal };
        answer(lines, from, reply);
        Ok(())
    }

    /// Returns false for unrelated and stale replies. They cannot consume a slot.
    pub fn response(&mut self, lines: &mut impl Lines, from: &Line, event: Event) -> Result<bool> {
        let Event::ExecutionResponse {
            request_id,
            response,
        } = event;
        if self.code.as_ref() != Some(from) || !current(lines, from) {
            return Ok(false);
        }
        let Some(pending) = self.pending.remove(&request_id) else {
            return Ok(false);
        };
        let lost = matches!(
            *response,
            Response::Refused {
                reason: Refusal::EnvironmentLost
            } | Response::Call {
                response: p::Response::Refused {
                    reason: p::Refusal::EnvironmentLost
                }
            }
        );
        match (pending.kind, *response) {
            (Kind::Recover(intent), Response::Prepared { binding }) if intent.accepts(&binding) => {
                self.install_recovery(&intent, *binding)?;
            }
            (Kind::Recover(_), _) => self.hold(lines, Reason::Lost)?,
            (Kind::Verify, _) if lost => self.hold(lines, Reason::Lost)?,
            (
                Kind::Verify,
                Response::Call {
                    response: p::Response::Ready { scope, .. },
                },
            ) if self
                .binding
                .as_ref()
                .is_some_and(|b| Scope::from_binding(b) == scope)
                && self.worker.as_ref().is_some_and(|(w, _)| current(lines, w)) =>
            {
                let live = self.worker.as_ref().is_some_and(|(_, e)| !e.is_empty());
                self.record(if live {
                    State::Running
                } else {
                    State::Prepared
                })?;
            }
            (Kind::Verify, Response::Refused { reason }) if transient(reason) => {
                self.again = Some(Instant::now() + AGAIN);
                self.hold(lines, Reason::Interrupted)?;
            }
            (Kind::Verify, _) => self.hold(lines, Reason::Proof)?,
            (Kind::Prepare, Response::Prepared { binding })
                if self.intent.accepts(&binding)
                    && binding.revision == 1
                    && binding.workspace.worktree_id == self.session =>
            {
                self.binding = Some(*binding);
                self.record(State::Prepared)?;
            }
            (Kind::Prepare, Response::Refused { reason }) if transient(reason) => {
                self.hold(lines, passing(reason))?;
            }
            (Kind::Prepare, _) => self.hold(lines, Reason::InvalidBinding)?,
            (Kind::Close, Response::Closed) => self.record(State::Closed)?,
            (Kind::Close, _) => self.hold(lines, Reason::UnconfirmedClose)?,
            (Kind::Call(mut reply, expected), response) => {
                let valid = expected.accepts(&response, &reply.scope);
                self.note_ends(&response);
                // A repeat can arrive just after its answer left. The code
                // Machine forgets some finished commands at once and finds
                // nothing then. That is no new doubt, and a pause here would
                // give up every other call under way.
                let settled = matches!(
                    response,
                    Response::Call {
                        response: p::Response::Operation {
                            outcome: p::Outcome::Missing
                        }
                    }
                ) && match &pending.operation {
                    Some(op) => self.settled(op)?,
                    None => false,
                };
                if let Some(op) = pending.operation
                    && matches!(
                        response,
                        Response::Call {
                            response: p::Response::Operation {
                                outcome: p::Outcome::Completed { .. }
                            }
                        }
                    )
                {
                    self.completed(&op)?;
                    if let Response::Call {
                        response:
                            p::Response::Operation {
                                outcome: p::Outcome::Completed { reply },
                            },
                    } = &response
                        && reply.get("error").is_some()
                    {
                        // A start that was refused left nothing behind.
                        self.ended.push(Ended::Start(op));
                    }
                }
                reply.response = if valid { response } else { unknown(expected) };
                if let Some((line, _)) = &self.worker {
                    answer(lines, line, reply);
                }
                if lost {
                    self.hold(lines, Reason::Lost)?;
                } else if !valid && !settled {
                    self.hold(lines, Reason::UnknownCall)?;
                }
            }
        }
        Ok(true)
    }

    /// The session is deleted for good and its worker is gone. The Machine
    /// with the files ends what it keeps for it, or never begins it.
    fn close(&mut self, lines: &mut impl Lines) -> Result<()> {
        ensure!(
            self.pending.is_empty() && self.state != State::Closed,
            "execution still pending"
        );
        let session_id = self.session.clone();
        let action = match self.binding.clone() {
            Some(binding) => Action::Close {
                session_id,
                binding: Box::new(binding),
            },
            None => Action::AbandonPreparation {
                session_id,
                preparation: Box::new(self.intent.clone()),
            },
        };
        self.mark(State::Closing)?;
        self.dispatch(lines, action, Kind::Close)
    }

    fn note_ends(&mut self, response: &Response) {
        let Response::Call {
            response: p::Response::Events { events, .. },
        } = response
        else {
            return;
        };
        for event in events {
            // Only closed: what an exited shell left behind still runs.
            if event.message["method"] == "process/closed"
                && let Some(id) = event.message["params"]["processId"].as_str()
            {
                self.ended.push(Ended::Process(id.into()));
            }
        }
    }

    pub fn tick(&mut self, lines: &mut impl Lines, now: Instant) -> Result<()> {
        if matches!(self.state, State::Closed | State::Held(_)) {
            return Ok(());
        }
        if !self.online(lines) {
            return self.hold(lines, Reason::CodeOffline);
        }
        if self
            .worker
            .as_ref()
            .is_some_and(|(l, _)| !current(lines, l))
        {
            return self.hold(lines, Reason::WorkerOffline);
        }
        if self.pending.values().any(|p| {
            let limit = if matches!(p.kind, Kind::Prepare | Kind::Recover(_)) {
                PREPARE_DEADLINE
            } else {
                DEADLINE
            };
            now.saturating_duration_since(p.since) >= limit
        }) {
            self.hold(
                lines,
                match self.state {
                    State::Closing => Reason::UnconfirmedClose,
                    State::Preparing => Reason::Interrupted,
                    State::Verifying => Reason::Proof,
                    State::Recovering => Reason::Lost,
                    _ => Reason::UnknownCall,
                },
            )?;
        }
        Ok(())
    }

    fn hold(&mut self, lines: &mut impl Lines, reason: Reason) -> Result<()> {
        // A lost line says nothing about a close that is under way.
        let reason = if self.state == State::Closing && reason != Reason::Storage {
            Reason::UnconfirmedClose
        } else {
            reason
        };
        let result = self.record(State::Held(reason));
        for (_, pending) in self.pending.drain() {
            if let (Kind::Call(mut reply, expected), Some((line, _))) = (pending.kind, &self.worker)
            {
                reply.response = unknown(expected);
                answer(lines, line, reply);
            }
        }
        result
    }
}

/// As in the old service: the keeper may still be starting on a busy Machine.
fn transient(reason: Refusal) -> bool {
    matches!(reason, Refusal::Unavailable | Refusal::Capacity)
}
fn passing(reason: Refusal) -> Reason {
    if reason == Refusal::Capacity {
        Reason::Capacity
    } else {
        Reason::Interrupted
    }
}
fn current(lines: &impl Lines, line: &Line) -> bool {
    lines.current(&line.machine).as_ref() == Some(line)
}
fn answer(lines: &mut impl Lines, line: &Line, reply: Box<RuntimeReply>) {
    if current(lines, line) {
        lines.send(
            line,
            Frame::Runtime {
                frame: Runtime::ExecutionReply { reply },
            },
        );
    }
}
fn unknown(expected: Expected) -> Response {
    match expected {
        Expected::Operation => Response::Call {
            response: p::Response::Operation {
                outcome: p::Outcome::Unknown,
            },
        },
        _ => Response::Refused {
            reason: Refusal::Unavailable,
        },
    }
}
impl Expected {
    fn accepts(self, response: &Response, scope: &Scope) -> bool {
        match response {
            Response::Refused { .. } => true,
            Response::Call { response } => match response {
                p::Response::Ready { scope: actual, .. } => {
                    matches!(self, Self::Ready) && actual == scope
                }
                p::Response::Events { .. } => matches!(self, Self::Events),
                p::Response::Operation { outcome } => {
                    matches!(self, Self::Operation)
                        && !matches!(outcome, p::Outcome::Missing | p::Outcome::Unknown)
                }
                p::Response::Refused { .. } => true,
                _ => false,
            },
            _ => false,
        }
    }
}

pub(crate) fn reserved(db: &Journal, s: &str) -> Result<bool> {
    db.read_with(|tx| reserved_in(tx, s))
}
pub(crate) fn reserved_in(tx: &rusqlite::Transaction<'_>, s: &str) -> Result<bool> {
    if !tx
        .prepare_cached("SELECT 1 FROM sqlite_master WHERE name='execution_routes'")?
        .exists([])?
    {
        return Ok(false);
    }
    Ok(tx
        .prepare_cached("SELECT 1 FROM execution_routes WHERE session=?")?
        .exists([s])?)
}

#[cfg(test)]
pub(crate) mod tests;
