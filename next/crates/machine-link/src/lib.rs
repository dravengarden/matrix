//! One authenticated text channel per machine. The socket owner feeds frames
//! in order and drops the channel on error. No command queue or automatic retry.
//! The ledger adapter owns durability and account admission. Successful socket
//! submission alone says nothing about the outcome of a turn.
mod connection;
mod history;
mod wire;

use actor_contract::{AnswerPermission, Attempt, Outcome, Page, Unknown, UnknownTag, WorkerLink};
pub use connection::{Challenge, Connection, Link, Trust};
pub use history::{Action, History, Request, Session};

use account_authority::{Authority, Clock, Signal, Store};
use std::sync::Arc;

/// One non-buffering text stream. A short write continues the same frame.
/// Only protocol and stop/permission controls use the immediate path.
pub trait Channel: account_authority::Stream + Send {
    fn control(&mut self, text: &str) -> Result<(), Error>;
}

/// A nonblocking last look at the session admission. Held through the last byte.
pub trait Gate: Send + Sync {
    fn valid(&self) -> bool;
}

/// Evidence from the native committed attempt, never from a caller's payload.
/// The duration comes from the account's effective write policy.
pub struct Admission {
    pub account: String,
    pub provider: String,
    pub provider_account_id: machine_wire::ProviderAccountId,
    pub place: account_authority::Place,
    pub login: u64,
    pub by: account_authority::By,
    pub groups: Option<std::collections::BTreeSet<String>>,
    pub write_ms: u64,
}

/// Private transcript input. Only the transcript assigns session numbers to
/// accepted events. Keep the source position alongside them for replay.
pub struct Source<'a> {
    pub session: &'a str,
    pub epoch: &'a str,
    pub position: u64,
    pub raw: &'a str,
    /// None is private, opaque evidence. Never interpret it as a command result.
    pub event: Option<&'a machine_wire::RuntimeEvent>,
}

/// Atomic adapter for the service ledger. Load only the current, witnessed
/// machine revision. A commit replaces revision n with n+1 or refuses it.
/// For a request, check the committed attempt, exact payload, unique global
/// ID and current admission, recording possible delivery BEFORE returning.
/// A failed or ambiguous commit closes the channel. Hold the returned guard
/// through the final byte. On restart an open record is already Unknown.
pub trait Ledger: Send {
    type Guard: Gate;
    type Accounts: Store;
    type Time: Clock;
    fn authority(&self) -> Arc<Authority<Self::Accounts, Self::Time>>;
    /// All accounts placed here, including ones with no current worker.
    fn accounts(&self, machine: &str) -> Result<Vec<String>, Error>;
    fn admission(&self, request: &Request) -> Result<Admission, Error>;
    /// Classify against the pinned program rules. Check the source and
    /// placement, never interpret an arbitrary error string as authority.
    fn refusal(
        &self,
        machine: &str,
        frame: &machine_wire::MachineFrame,
    ) -> Result<Option<(String, Signal)>, Error>;
    fn load(&self) -> Result<History, Error>;
    /// Private evidence log. Never print the raw frame.
    fn keep(&mut self, raw: &str) -> Result<(), Error>;
    /// Commit the source and any transcript effects with this revision before
    /// ACK. Standalone links retain the original frame in History alone.
    fn commit_event(&mut self, next: &History, source: Source<'_>) -> Result<(), Error> {
        if source.event.is_none() {
            self.keep(source.raw)?;
        }
        self.commit(next, None).map(drop)
    }
    fn commit(&mut self, next: &History, request: Option<&Request>) -> Result<Self::Guard, Error>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Closed,
    Protocol,
    Untrusted,
    Stale,
    Conflict,
    Limit,
    Storage,
    Account,
    Cursor,
    UnknownFrame,
}

fn valid<T: serde::Serialize + serde::de::DeserializeOwned>(input: &T) -> bool {
    serde_json::to_vec(input).is_ok_and(|bytes| actor_contract::decode::<T>(&bytes).is_ok())
}

fn unknown() -> Outcome {
    Outcome::Unknown(Unknown {
        tag: UnknownTag::Unknown,
    })
}

impl<L: Ledger> Link<L> {
    /// Provision a session from the service's checked placement. The numeric
    /// attempt epoch and the worker's opaque epoch are distinct.
    pub fn bind(&self, session: Session) -> Result<(), Error> {
        self.with(|inner| {
            let mut state = inner.ledger.load()?;
            let id = session.launch.session_id.clone();
            state.bind(session)?;
            state.save(&mut inner.ledger, None)?;
            inner.replay_bound(&id, state.stream(&id)?)
        })
    }
    fn perform(&self, attempt: &Attempt, action: Action) -> Outcome {
        if !valid(attempt) {
            return unknown();
        }
        let request = Request {
            attempt: attempt.clone(),
            action,
        };
        self.with(|inner| inner.control(&request))
            .unwrap_or_else(|_| unknown())
    }
    pub fn hibernate(&self, attempt: &Attempt) -> Outcome {
        self.perform(attempt, Action::Hibernate)
    }
    pub fn stop_session(&self, attempt: &Attempt) -> Outcome {
        self.perform(attempt, Action::StopSession)
    }
}

impl<L: Ledger> WorkerLink for Link<L> {
    type Error = Error;
    async fn start(&self, attempt: &Attempt) -> Outcome {
        self.deliver(attempt, Action::Start).await
    }
    async fn write(&self, attempt: &Attempt, content: &str) -> Outcome {
        self.deliver(attempt, Action::Prompt(content.into())).await
    }
    async fn stop(&self, attempt: &Attempt) -> Outcome {
        self.perform(attempt, Action::Cancel)
    }
    async fn answer(&self, answer: &AnswerPermission) -> Outcome {
        if !valid(answer) {
            return unknown();
        }
        self.perform(
            &answer.attempt,
            Action::Permission {
                answer: answer.answer_id.clone(),
                request: answer.request_id.clone(),
                option: answer.option_id.clone(),
            },
        )
    }
    async fn lookup(&self, id: &str) -> Outcome {
        self.with(|inner| inner.lookup(id))
            .unwrap_or_else(|_| unknown())
    }
    async fn follow(&self, session: &str, cursor: &str) -> Result<Page, Error> {
        self.with(|inner| inner.ledger.load()?.page(session, cursor))
    }
}
