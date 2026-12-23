//! A session's way into the Trash, back out of it, and to its deletion.
//!
//! A move is reserved first: the session takes no new work while storage
//! commits, but readers still see it where it was. Sessions that went together
//! are one batch under the session the owner chose; they come back and are
//! deleted together, except those that left the batch on their own.

use serde::{Deserialize, Serialize};

use super::{Never, Now, Outcome, Rules, Status};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// A move into the Trash is reserved but not committed.
    pub moving: bool,
    pub trashed: Option<Trashed>,
    /// It is being deleted permanently.
    pub closing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trashed {
    pub at_ms: i64,
    /// The session it went with; none for one that was chosen itself.
    pub with: Option<String>,
}

/// What can keep a session out of the Trash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)] // Independent facts about one session.
pub struct Standing {
    pub status: Status,
    /// Another change of the session is not finished yet.
    pub changing: bool,
    /// Its parent runs it.
    pub orchestrated: bool,
    pub system: bool,
    /// It has a prompt on its way or running.
    pub in_flight: bool,
    pub background: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    Reserve {
        standing: Standing,
    },
    Commit {
        at_ms: i64,
        with: Option<String>,
    },
    /// The reserved move was given up.
    GiveUp,
    Restore,
    /// Delete it permanently. `seen`: only if it is still in the Trash since
    /// then.
    ClaimDeletion {
        seen: Option<i64>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    /// The session takes work again: what fell due meanwhile is due now.
    WorkResumed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    Changing,
    Closing,
    Orchestrated,
    System,
    Working,
    Background,
    NotTrashed,
}

/// Reads as the end of a sentence about the session.
impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Changing => "is being changed; retry in a moment",
            Self::Closing => "is being deleted",
            Self::Orchestrated => "is an orchestrated child managed by its parent session",
            Self::System => "is a system session",
            Self::Working => "is working; stop it first",
            Self::Background => "has background work running; stop it first",
            Self::NotTrashed => "is not in Trash",
        })
    }
}

impl Standing {
    /// Why the session cannot go now. A crashed system session may: nothing
    /// else would remove it.
    #[must_use]
    fn refusal(&self) -> Option<Refusal> {
        [
            (self.orchestrated, Refusal::Orchestrated),
            (
                self.system && self.status != Status::Crashed,
                Refusal::System,
            ),
            (
                self.in_flight || self.status == Status::Busy,
                Refusal::Working,
            ),
            (self.background, Refusal::Background),
        ]
        .into_iter()
        .find_map(|(applies, refusal)| applies.then_some(refusal))
    }
}

impl State {
    /// Whether the session is in the Trash or on its way there: it takes no
    /// work and starts no worker.
    #[must_use]
    pub const fn refuses_work(&self) -> bool {
        self.moving || self.trashed.is_some()
    }
}

pub struct Trash;

impl Rules for Trash {
    const FAMILY: &'static str = "trash";
    const VERSION: u32 = 1;

    type State = State;
    type Command = Command;
    type Event = Event;
    type Effect = Never;
    type Refusal = Refusal;

    fn decide(
        state: &State,
        command: Command,
        _now: Now,
    ) -> Result<Outcome<State, Event, Never>, Refusal> {
        let mut next = state.clone();
        match command {
            Command::Reserve { standing } => {
                if standing.changing {
                    return Err(Refusal::Changing);
                }
                if state.closing {
                    return Err(Refusal::Closing);
                }
                if let Some(refusal) = standing.refusal() {
                    return Err(refusal);
                }
                next.moving = true;
            }
            Command::Commit { at_ms, with } => {
                next.moving = false;
                next.trashed = Some(Trashed { at_ms, with });
            }
            Command::GiveUp => {
                next.moving = false;
                let resumed = next.trashed.is_none();
                let outcome = Outcome::new(next);
                return Ok(if resumed {
                    outcome.event(Event::WorkResumed)
                } else {
                    outcome
                });
            }
            Command::Restore => {
                if state.trashed.is_none() {
                    return Err(Refusal::NotTrashed);
                }
                if state.closing {
                    return Err(Refusal::Closing);
                }
                next.trashed = None;
            }
            Command::ClaimDeletion { seen } => {
                let since = state.trashed.as_ref().map(|trashed| trashed.at_ms);
                if state.moving || since.is_none() || seen.is_some_and(|seen| since != Some(seen)) {
                    return Err(Refusal::NotTrashed);
                }
                if state.closing {
                    return Err(Refusal::Closing);
                }
                next.closing = true;
            }
        }
        Ok(Outcome::new(next))
    }
}

/// A session in the Trash, compared with others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row<'a> {
    pub id: &'a str,
    pub owner: Option<&'a str>,
    pub trashed_at_ms: Option<i64>,
    pub with: Option<&'a str>,
}

impl Row<'_> {
    /// Whether this session went into the Trash with `root` and is still
    /// there since then. One that was restored and trashed again is not.
    #[must_use]
    pub fn went_with(&self, root: &Row<'_>) -> bool {
        self.id != root.id
            && self.with == Some(root.id)
            && self.trashed_at_ms.is_some()
            && self.trashed_at_ms == root.trashed_at_ms
            && self.owner == root.owner
    }
}
