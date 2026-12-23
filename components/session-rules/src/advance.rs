//! Who may change what runs a dormant session: one move to another agent, or
//! one recovery or deletion of its execution, never both.

use serde::{Deserialize, Serialize};

use super::{Never, Now, Outcome, Rules, Status};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// The operation that moves the session to another agent.
    pub operation: Option<String>,
    pub maintenance: bool,
}

impl State {
    /// Whether anything has the session: nothing else may change it for good
    /// until that ends.
    #[must_use]
    pub const fn taken(&self) -> bool {
        self.maintenance || self.operation.is_some()
    }
}

/// What a move has to find at rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Standing {
    pub status: Status,
    /// A prompt is queued, held back, on its way or running.
    pub prompt: bool,
    /// Its execution binding can no longer be read.
    pub unreadable_binding: bool,
    /// Closing, clearing, or in or on its way to the Trash.
    pub leaving: bool,
    /// Its history is being captured or its context edited.
    pub in_use: bool,
}

impl Standing {
    #[must_use]
    pub fn dormant(&self) -> bool {
        self.status == Status::Exited
            && !(self.prompt || self.unreadable_binding || self.leaving || self.in_use)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    Reserve {
        operation: String,
        standing: Standing,
    },
    /// Storage still has this move unfinished. It keeps its reservation even
    /// if the old worker looks active.
    Restore {
        operation: String,
    },
    Release {
        operation: String,
    },
    StartMaintenance,
    EndMaintenance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    NotDormant,
    /// Another move or a maintenance has the session.
    Taken,
}

pub struct Advance;

impl Rules for Advance {
    const FAMILY: &'static str = "advance";
    const VERSION: u32 = 1;

    type State = State;
    type Command = Command;
    type Event = Never;
    type Effect = Never;
    type Refusal = Refusal;

    fn decide(
        state: &State,
        command: Command,
        _now: Now,
    ) -> Result<Outcome<State, Never, Never>, Refusal> {
        let mut next = state.clone();
        match command {
            Command::Reserve { standing, .. } if !standing.dormant() => {
                return Err(Refusal::NotDormant);
            }
            Command::Reserve { operation, .. } | Command::Restore { operation } => {
                let other = (state.operation.as_ref()).is_some_and(|held| *held != operation);
                if state.maintenance || other {
                    return Err(Refusal::Taken);
                }
                next.operation = Some(operation);
            }
            Command::Release { operation } => {
                next.operation = next.operation.filter(|held| *held != operation);
            }
            Command::StartMaintenance => {
                if state.taken() {
                    return Err(Refusal::Taken);
                }
                next.maintenance = true;
            }
            Command::EndMaintenance => next.maintenance = false,
        }
        Ok(Outcome::new(next))
    }
}
