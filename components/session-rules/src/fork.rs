//! The life of a native fork: a session that starts as a copy of another's
//! conversation. Its first worker forks the source's thread exactly once.

use serde::{Deserialize, Serialize};

use super::{Never, Now, Outcome, Rules};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Destination admission is still finishing lineage & settings setup; never launchable yet.
    Staging,
    /// The destination's first worker must still run `session/fork`.
    Pending,
    /// The forked thread exists; later launches resume it like any other.
    Forked,
    /// The fork's context was cleared; it is an ordinary session now.
    Discarded,
    /// Creation was admitted but its result could not carry the fork. The
    /// destination never forks, and its operation reports the refusal.
    Refused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// The mandatory setup is durable. Only a staged fork waits for it: one that
    /// was cleared or refused meanwhile stays that way.
    Activate,
    /// The destination's worker reported its native thread.
    ThreadCreated,
    /// The destination's context was cleared.
    Discard,
    /// Keep the lineage but never fork this destination.
    Refuse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Changed,
}

impl State {
    /// Whether the destination must not be launched or prompted yet.
    #[must_use]
    pub const fn holds_launch(&self) -> bool {
        matches!(self, Self::Staging)
    }

    /// Whether the next worker must fork the source. A destination that
    /// already has a thread resumes it instead, whatever was recorded.
    #[must_use]
    pub const fn forks_on_launch(&self, has_thread: bool) -> bool {
        matches!(self, Self::Pending) && !has_thread
    }
}

pub struct Fork;

impl Rules for Fork {
    const FAMILY: &'static str = "fork";
    const VERSION: u32 = 1;

    type State = State;
    type Command = Command;
    type Event = Event;
    type Effect = Never;
    type Refusal = Never;

    fn decide(
        state: &State,
        command: Command,
        _now: Now,
    ) -> Result<Outcome<State, Event, Never>, Never> {
        let next = match command {
            Command::Activate if *state == State::Staging => State::Pending,
            Command::Discard => State::Discarded,
            Command::Refuse => State::Refused,
            Command::ThreadCreated if *state == State::Pending => State::Forked,
            Command::Activate | Command::ThreadCreated => state.clone(),
        };
        let changed = next != *state;
        let outcome = Outcome::new(next);
        Ok(if changed {
            outcome.event(Event::Changed)
        } else {
            outcome
        })
    }
}
