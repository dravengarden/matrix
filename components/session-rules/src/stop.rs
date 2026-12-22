//! How the worker last stopped, and whether queued work may start it again.
//!
//! A worker put to sleep, or recycled after its wrap-up, may be started again
//! for the queue. One that crashed or refused may not: the failure stays on
//! record until a new turn starts, whatever is reported meanwhile.

use serde::{Deserialize, Serialize};

use super::{Never, Now, Outcome, Rules, Status};

/// Why the worker says it stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Hibernated,
    CleanRecycle,
    Other,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub hibernated: bool,
    pub recycled: bool,
    pub failed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusChanged {
    pub from: Status,
    pub to: Status,
    pub reason: Reason,
}

/// The two facts the Controller stores by themselves, when they changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Hibernated(bool),
    Failed(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// A clean stop does not erase the failure before it.
    FailureStays,
}

impl State {
    /// Whether queued work may start an exited worker again.
    #[must_use]
    pub const fn may_revive(self) -> bool {
        self.hibernated || self.recycled
    }

    /// After a restart, from what was stored. `last_stop` is the last status
    /// the held history records.
    #[must_use]
    pub fn restored(
        status: Status,
        hibernated: bool,
        failed: bool,
        last_stop: Option<(Status, Reason)>,
    ) -> Self {
        let failed = failed || status == Status::Crashed;
        let exited = status == Status::Exited;
        Self {
            hibernated: exited
                && (hibernated || last_stop == Some((Status::Exited, Reason::Hibernated))),
            recycled: !failed
                && exited
                && last_stop == Some((Status::Exited, Reason::CleanRecycle)),
            failed,
        }
    }
}

/// The one start after a failure that no person asked for, kept until an owner
/// acts or a turn ends normally.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Restart {
    /// The prompt that took it.
    pub cmid: String,
    /// The worker began to start for it.
    pub started: bool,
    /// Something else had to wait since, and the owner was told.
    pub held: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unasked {
    /// It restarts nothing that failed.
    Free,
    /// It is the one start after the failure.
    Counted,
    Held,
}

impl State {
    /// Whether a prompt that no person asked for (a wakeup, a scheduled draft,
    /// a completion notice) may start the worker. After a failure one may; if
    /// its worker fails as well, the rest wait. The same prompt goes again
    /// when it came back before the worker started.
    #[must_use]
    pub fn unasked(&self, status: Status, restart: Option<&Restart>, cmid: &str) -> Unasked {
        if !self.failed || !status.stopped() {
            return Unasked::Free;
        }
        match restart {
            None => Unasked::Counted,
            Some(restart) if restart.cmid == cmid && !restart.started => Unasked::Free,
            Some(_) => Unasked::Held,
        }
    }
}

pub struct Stop;

impl Rules for Stop {
    const FAMILY: &'static str = "stop";
    const VERSION: u32 = 1;

    type State = State;
    type Command = StatusChanged;
    type Event = Event;
    type Effect = Never;
    type Refusal = Refusal;

    fn decide(
        state: &State,
        command: StatusChanged,
        _now: Now,
    ) -> Result<Outcome<State, Event, Never>, Refusal> {
        let StatusChanged { from, to, reason } = command;
        let recycled = to == Status::Exited && reason == Reason::CleanRecycle;
        if recycled && (state.failed || from == Status::Crashed) {
            return Err(Refusal::FailureStays);
        }
        let next = State {
            hibernated: to == Status::Exited && reason == Reason::Hibernated,
            recycled,
            failed: match to {
                Status::Crashed => true,
                Status::Starting | Status::Busy => false,
                Status::Running | Status::Exited | Status::Interrupted => state.failed,
            },
        };
        let mut outcome = Outcome::new(next);
        if next.hibernated != state.hibernated {
            outcome = outcome.event(Event::Hibernated(next.hibernated));
        }
        if next.failed != state.failed {
            outcome = outcome.event(Event::Failed(next.failed));
        }
        Ok(outcome)
    }
}
