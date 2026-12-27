use super::{Error, Ledger, unknown};
use actor_contract::{
    Attempt, NotWritten, NotWrittenTag, Outcome, Page, WorkerEvent, WorkerEventTag, Written,
    WrittenTag,
};
use machine_wire::{RuntimeEvent, StartSession, WorkerSnapshot, WorkerState};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const MAX_SESSIONS: usize = 64;
const MAX_ATTEMPTS: usize = 4096;
const MAX_EVENTS: usize = 8192;
const MAX_BYTES: usize = 64 << 20;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Action {
    Start,
    Prompt(String),
    Cancel,
    Hibernate,
    StopSession,
    Permission {
        answer: String,
        request: String,
        option: String,
    },
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub attempt: Attempt,
    pub action: Action,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub account: String,
    pub epoch: u64,
    pub worker: Option<String>,
    pub launch: StartSession,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    request: Request,
    worker: Option<String>,
    outcome: Outcome,
    refusal: Option<String>,
    possible: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Stream {
    pub binding: Session,
    events: Vec<String>,
    #[serde(default)]
    private: BTreeSet<usize>,
    turn: Option<String>,
    permissions: BTreeSet<String>,
    held: bool,
    pub ready: Option<u64>,
}

/// A bounded projection of the ledger, including the receipts for this link.
/// No independent send queue. Never evict a receipt to make room for a write.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct History {
    revision: u64,
    sessions: BTreeMap<String, Stream>,
    attempts: BTreeMap<String, Record>,
    bytes: usize,
}

impl History {
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn outcome(&self, id: &str) -> Outcome {
        self.attempts
            .get(id)
            .map_or_else(unknown, |r| r.outcome.clone())
    }
    /// NotWritten.proof is the attempt token, never the refusal payload.
    pub fn proof(&self, id: &str) -> Option<&str> {
        self.attempts.get(id)?.refusal.as_deref()
    }
    pub fn request(&self, id: &str) -> Option<&Request> {
        self.attempts.get(id).map(|r| &r.request)
    }
    pub(crate) fn save<L: Ledger>(
        &mut self,
        ledger: &mut L,
        request: Option<&Request>,
    ) -> Result<L::Guard, Error> {
        self.revision = self.revision.checked_add(1).ok_or(Error::Limit)?;
        ledger.commit(self, request)
    }
    pub(crate) fn save_event<L: Ledger>(
        &mut self,
        ledger: &mut L,
        source: crate::Source<'_>,
    ) -> Result<(), Error> {
        self.revision = self.revision.checked_add(1).ok_or(Error::Limit)?;
        ledger.commit_event(self, source)
    }
    pub(crate) fn bind(&mut self, session: Session) -> Result<(), Error> {
        let id = &session.launch.session_id;
        if session.account.is_empty()
            || !id.starts_with("n-")
            || id.len() <= 2
            || session.worker.as_ref().is_some_and(String::is_empty)
            || session.launch.provider.is_empty()
            || session.launch.provider_version.is_empty()
            || session.launch.provider_generation_digest.is_empty()
            || session.launch.generation.is_empty()
        {
            return Err(Error::Protocol);
        }
        if let Some(old) = self.sessions.get_mut(id) {
            if old.binding == session {
                return Ok(());
            }
            if old.binding.worker.is_some()
                || session.worker.is_none()
                || old.binding.account != session.account
                || old.binding.epoch != session.epoch
                || old.binding.launch != session.launch
            {
                return Err(Error::Conflict);
            }
            old.binding = session;
            return Ok(());
        }
        if self.sessions.len() >= MAX_SESSIONS {
            return Err(Error::Limit);
        }
        self.sessions.insert(
            id.clone(),
            Stream {
                binding: session,
                events: vec![],
                private: BTreeSet::new(),
                turn: None,
                permissions: BTreeSet::new(),
                held: false,
                ready: None,
            },
        );
        Ok(())
    }
    pub(crate) fn stream(&self, id: &str) -> Result<&Stream, Error> {
        self.sessions.get(id).ok_or(Error::Stale)
    }
    pub(crate) fn reserve(&mut self, req: &Request, mut possible: bool) -> Result<bool, Error> {
        let a = &req.attempt;
        let stream = self.stream(&a.session)?;
        // The broker synthesizes ensure:<session> independently of our IDs.
        if a.attempt_id.starts_with("ensure:")
            || a.epoch != stream.binding.epoch
            || stream.held
            || self.attempts.contains_key(&a.attempt_id)
        {
            return Err(Error::Conflict);
        }
        if self.attempts.len() >= MAX_ATTEMPTS {
            return Err(Error::Limit);
        }
        let size = match &req.action {
            Action::Prompt(text) => text.len(),
            Action::Permission {
                answer,
                request,
                option,
            } => answer.len() + request.len() + option.len(),
            _ => 0,
        } + a.attempt_id.len()
            + a.session.len();
        if self.bytes + size > MAX_BYTES {
            return Err(Error::Limit);
        }
        for prior in self.attempts.values() {
            if let (
                Action::Permission {
                    answer, request, ..
                },
                Action::Permission {
                    answer: other,
                    request: old,
                    ..
                },
            ) = (&req.action, &prior.request.action)
                && (answer == other
                    || (prior.request.attempt.session == a.session && request == old))
            {
                return Err(Error::Conflict);
            }
            if prior.request.attempt.session != a.session {
                continue;
            }
            if prior.possible
                && matches!(prior.outcome, Outcome::Unknown(_))
                && matches!(
                    (&req.action, &prior.request.action),
                    (Action::Prompt(_), Action::Prompt(_))
                        | (Action::Start, Action::Start)
                        | (Action::Cancel, Action::Cancel)
                        | (
                            Action::Hibernate | Action::StopSession,
                            Action::Hibernate | Action::StopSession
                        )
                )
            {
                // Consume this ID even though another operation prevents I/O.
                // A late refusal of the earlier one cannot grant a new send.
                possible = false;
            }
        }
        self.attempts.insert(
            a.attempt_id.clone(),
            Record {
                request: req.clone(),
                worker: stream.binding.worker.clone(),
                outcome: unknown(),
                refusal: None,
                possible,
            },
        );
        self.bytes += size;
        Ok(possible)
    }

    pub(crate) fn report(
        &self,
        session: &str,
        id: &str,
        what: account_authority::Reported,
    ) -> Option<account_authority::Report> {
        let record = self.attempts.get(id)?;
        if !record.possible
            || record.request.attempt.session != session
            || !matches!(record.request.action, Action::Prompt(_))
        {
            return None;
        }
        Some(account_authority::Report {
            session: session.into(),
            id: id.into(),
            number: record.request.attempt.number,
            what,
        })
    }
    pub(crate) fn started(&mut self, session: &str) -> Result<account_authority::Report, Error> {
        let record = self
            .attempts
            .values()
            .find(|r| {
                r.possible
                    && r.request.attempt.session == session
                    && r.request.action == Action::Start
            })
            .ok_or(Error::Stale)?;
        let number = record.request.attempt.number;
        self.sessions.get_mut(session).ok_or(Error::Stale)?.ready = Some(number);
        Ok(account_authority::Report {
            session: session.into(),
            id: record.request.attempt.attempt_id.clone(),
            number,
            what: account_authority::Reported::Began,
        })
    }
    pub(crate) fn unsent(&mut self, id: &str, proof: &str) -> Result<(), Error> {
        let record = self.attempts.get_mut(id).ok_or(Error::Stale)?;
        record.possible = false;
        record.refusal = Some(proof.into());
        record.outcome = Outcome::NotWritten(NotWritten {
            tag: NotWrittenTag::NotWritten,
            proof: id.into(),
        });
        Ok(())
    }
    pub(crate) fn refuse(&mut self, session: &str, id: &str, proof: &str) -> Result<(), Error> {
        let Some(record) = self.attempts.get_mut(id) else {
            return Ok(());
        };
        if !record.possible
            || record.request.attempt.session != session
            || matches!(record.request.action, Action::Start)
        {
            return Ok(());
        }
        if matches!(record.outcome, Outcome::Written(_)) {
            return Err(Error::Conflict);
        }
        if matches!(record.outcome, Outcome::Unknown(_)) {
            if self.bytes + proof.len() > MAX_BYTES {
                return Err(Error::Limit);
            }
            self.bytes += proof.len();
            record.refusal = Some(proof.into());
            record.outcome = Outcome::NotWritten(NotWritten {
                tag: NotWrittenTag::NotWritten,
                proof: id.into(),
            });
        }
        Ok(())
    }

    pub(crate) fn append(
        &mut self,
        session: &str,
        worker: &str,
        seq: u64,
        event: Option<&RuntimeEvent>,
        raw: &str,
    ) -> Result<(), Error> {
        let stream = self.sessions.get_mut(session).ok_or(Error::Stale)?;
        if stream.binding.worker.as_deref() != Some(worker) {
            return Err(Error::Stale);
        }
        if seq != stream.cursor() + 1 {
            return Err(Error::Cursor);
        }
        if stream.events.len() >= MAX_EVENTS || self.bytes + raw.len() > MAX_BYTES {
            return Err(Error::Limit);
        }
        stream.events.push(raw.into());
        self.bytes += raw.len();
        let Some(event) = event else {
            stream.private.insert(stream.events.len() - 1);
            return Ok(());
        };
        match event {
            RuntimeEvent::TurnStarted {
                turn_id,
                command_id,
            } => {
                if stream.turn.as_ref().is_some_and(|id| id != turn_id) {
                    stream.held = true;
                }
                stream.turn = Some(turn_id.clone());
                if let Some(record) = self.attempts.get_mut(command_id)
                    && record.possible
                    && record.request.attempt.session == session
                    && record.worker.as_deref() == Some(worker)
                    && matches!(record.request.action, Action::Prompt(_))
                    && turn_id == command_id
                {
                    if matches!(record.outcome, Outcome::NotWritten(_)) {
                        return Err(Error::Conflict);
                    }
                    record.outcome = Outcome::Written(Written {
                        tag: WrittenTag::Written,
                    });
                }
            }
            RuntimeEvent::CommandRejected { command_id, .. }
            | RuntimeEvent::UndeliveredPrompt { command_id, .. } => {
                if self
                    .attempts
                    .get(command_id)
                    .is_some_and(|r| r.worker.as_deref() == Some(worker))
                {
                    self.refuse(session, command_id, raw)?;
                }
            }
            RuntimeEvent::TurnEnded { turn_id, .. } if stream.turn.as_ref() == Some(turn_id) => {
                stream.turn = None;
                stream.permissions.clear();
            }
            RuntimeEvent::PermissionRequest { request_id, .. } => {
                stream.permissions.insert(request_id.clone());
            }
            RuntimeEvent::PermissionResolved { request_id, .. } => {
                stream.permissions.remove(request_id);
            }
            RuntimeEvent::Status { state, .. }
                if !matches!(
                    state,
                    WorkerState::Running | WorkerState::Busy | WorkerState::Starting
                ) =>
            {
                stream.held = true
            }
            _ => {}
        }
        Ok(())
    }
    pub(crate) fn page(&self, session: &str, cursor: &str) -> Result<Page, Error> {
        let stream = self.stream(session)?;
        let start = if cursor.is_empty() {
            0
        } else {
            cursor.parse::<usize>().map_err(|_| Error::Cursor)?
        };
        let rows = stream.events.get(start..).ok_or(Error::Cursor)?;
        let mut budget = 1_048_576 - 128;
        let mut events = Vec::new();
        let mut next = start;
        for raw in rows {
            if stream.private.contains(&next) {
                next += 1;
                continue;
            }
            if events.len() == 64 {
                break;
            }
            // The follow cursor is opaque. Source positions belong to the
            // private transcript input and cannot serve as session numbers.
            let mut value: serde_json::Value =
                serde_json::from_str(raw).map_err(|_| Error::Storage)?;
            value["frame"]
                .as_object_mut()
                .ok_or(Error::Storage)?
                .remove("runtime_seq")
                .ok_or(Error::Storage)?;
            let event = WorkerEvent {
                tag: WorkerEventTag::WorkerEvent,
                payload: value.to_string(),
            };
            let bytes = serde_json::to_vec(&event)
                .map_err(|_| Error::Storage)?
                .len()
                + 1;
            if bytes > budget {
                break;
            }
            budget -= bytes;
            events.push(event);
            next += 1;
        }
        if next == start && !rows.is_empty() {
            return Err(Error::Limit);
        }
        Ok(Page {
            cursor: next.to_string(),
            events,
        })
    }
}

impl Stream {
    pub fn cursor(&self) -> u64 {
        self.events.len() as u64
    }
    pub fn duplicate(&self, seq: u64, text: &str) -> bool {
        seq.checked_sub(1)
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| self.events.get(i))
            .is_some_and(|old| {
                old == text
                    || matches!(
                        (serde_json::from_str::<serde_json::Value>(old),serde_json::from_str::<serde_json::Value>(text)),
                        (Ok(original),Ok(replay)) if original==replay
                    )
            })
    }
    pub fn accepts(&self, s: &WorkerSnapshot) -> bool {
        self.binding.worker.as_ref() == Some(&s.worker_epoch)
            && s.session_id == self.binding.launch.session_id
            && s.agent_no == self.binding.launch.agent_no
            && s.generation == self.binding.launch.generation
            && s.launch
                .as_ref()
                .is_none_or(|launch| launch == &self.binding.launch)
    }
    pub fn turn(&self) -> Option<&str> {
        self.turn.as_deref()
    }
    pub fn requested(&self, id: &str) -> bool {
        self.permissions.contains(id)
    }
}
