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

/// A single non-retrying text write. Return only after the entire frame has
/// been written or the stream has been abandoned. Never buffer for reconnect.
pub trait Channel: Send {
    fn send(&mut self, text: &str) -> Result<(), Error>;
}

/// Atomic adapter for the service ledger. Load only the current, witnessed
/// machine revision. A commit replaces revision n with n+1 or refuses it.
/// For a request, check the committed attempt, exact payload, unique global
/// ID and current admission, recording possible delivery BEFORE returning.
/// A failed or ambiguous commit closes the channel. Hold the returned guard
/// through the final byte. On restart an open record is already Unknown.
pub trait Ledger: Send {
    type Guard;
    fn load(&self) -> Result<History, Error>;
    fn keep(&mut self, raw: &str) -> Result<(), Error>;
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
            state.bind(session)?;
            state.save(&mut inner.ledger, None)?;
            Ok(())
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
        self.with(|inner| inner.dispatch(&request))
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
        self.perform(attempt, Action::Start)
    }
    async fn write(&self, attempt: &Attempt, content: &str) -> Outcome {
        self.perform(attempt, Action::Prompt(content.into()))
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
