//! Capturing a session's history for a fork or handoff, against a concurrent
//! Clear and against rows that never reached storage.

use serde::{Deserialize, Serialize};

use super::{Now, Outcome, Rules};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// Captures in progress. Clear waits for all of them.
    pub captures: usize,
    /// A Clear is committing.
    pub clearing: bool,
    /// The sequence the next event gets.
    pub next_seq: u64,
    /// The first event since the last Clear that storage refused.
    pub unstored_from: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// Capture the history before `before`, or all of it.
    Capture {
        before: Option<u64>,
    },
    /// The capture committed or was given up.
    Release,
    StorageRefused {
        seq: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// The capture holds every event before `before`.
    Captured { before: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Effect {
    /// Later output must not be merged into the rows before `before`.
    Freeze { before: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    Clearing,
    HistoryNotStored,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Clearing => {
                "This session is clearing its conversation; retry once Clear finishes"
            }
            Self::HistoryNotStored => {
                "Recent transcript events could not be queued durably; wait or refresh before forking"
            }
        })
    }
}

pub struct Lineage;

impl Rules for Lineage {
    const FAMILY: &'static str = "lineage";
    const VERSION: u32 = 1;

    type State = State;
    type Command = Command;
    type Event = Event;
    type Effect = Effect;
    type Refusal = Refusal;

    fn decide(
        state: &State,
        command: Command,
        _now: Now,
    ) -> Result<Outcome<State, Event, Effect>, Refusal> {
        let mut next = *state;
        match command {
            Command::Capture { before } => {
                if state.clearing {
                    return Err(Refusal::Clearing);
                }
                let before = before.map_or(state.next_seq, |cut| cut.min(state.next_seq));
                if state.unstored_from.is_some_and(|seq| seq < before) {
                    return Err(Refusal::HistoryNotStored);
                }
                next.captures = state.captures.saturating_add(1);
                let outcome = Outcome::new(next).event(Event::Captured { before });
                Ok(if before > 0 {
                    outcome.effect(Effect::Freeze { before })
                } else {
                    outcome
                })
            }
            Command::Release => {
                next.captures = state.captures.saturating_sub(1);
                Ok(Outcome::new(next))
            }
            Command::StorageRefused { seq } => {
                next.unstored_from = Some(state.unstored_from.map_or(seq, |first| first.min(seq)));
                Ok(Outcome::new(next))
            }
        }
    }
}
