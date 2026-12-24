//! A user's Clear: when it may begin, what waits while its write commits, and
//! which native contexts and workers stay discarded.

use serde::{Deserialize, Serialize};

use super::{Never, Now, Outcome, Rules};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// A Clear is committing: queued prompts wait and steering is refused.
    pub clearing: bool,
    /// The Clears begun so far, also those that failed.
    pub begun: u64,
}

/// What a Clear has to respect.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Standing {
    /// Moving to another agent, in or on its way to the Trash, or known only
    /// by its summary.
    pub unavailable: bool,
    /// Forks and handoffs that capture the history now.
    pub captures: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    Begin {
        standing: Standing,
    },
    /// The Clear failed, or it committed and the worker's replacement was
    /// requested.
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    Unavailable,
    Captured,
}

impl Refusal {
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Unavailable => "session unavailable for Clear",
            Self::Captured => {
                "A fork or handoff is capturing this session's history; retry Clear in a moment"
            }
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason())
    }
}

impl State {
    /// What a write remembers to notice a later Clear; none while one commits.
    #[must_use]
    pub fn epoch(&self) -> Option<u64> {
        (!self.clearing).then_some(self.begun)
    }
}

pub struct Clear;

impl Rules for Clear {
    const FAMILY: &'static str = "clear";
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
        let mut next = *state;
        match command {
            Command::Begin { standing } => {
                if standing.unavailable || state.clearing {
                    return Err(Refusal::Unavailable);
                }
                if standing.captures > 0 {
                    return Err(Refusal::Captured);
                }
                next.clearing = true;
                next.begun += 1;
            }
            Command::End => next.clearing = false,
        }
        Ok(Outcome::new(next))
    }
}

/// Discarded workers kept per session; an older one is long replaced or gone.
pub const WORKERS_KEPT: usize = 8;

/// Discarded native contexts kept per session, at least. Every agent the
/// session had may hold a context of its own.
#[must_use]
pub fn natives_kept(agents: u32) -> usize {
    let agents = usize::try_from(agents).unwrap_or(1);
    agents.saturating_mul(2).max(8)
}

/// Add an id to the discarded ones, newest last, and forget the oldest.
pub fn discard(discarded: &mut Vec<String>, id: Option<String>, kept: usize) {
    if let Some(id) = id
        && !discarded.contains(&id)
    {
        discarded.push(id);
    }
    let excess = discarded.len().saturating_sub(kept);
    discarded.drain(..excess);
}
