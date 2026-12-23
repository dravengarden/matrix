//! Work a session's worker does besides its turn: how much of it is shown, and
//! whether it keeps the worker from being replaced.
//!
//! Two sources count it. The worker reports a level, the task ledger has rows;
//! a row can describe work the level already contains.

use serde::{Deserialize, Serialize};

use super::{Never, Now, Outcome, Rules, Status};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// The worker's own count.
    pub level: Option<u32>,
    pub live: bool,
    /// This worker tells work that pins it from other work.
    reports_pins: bool,
    pins: Option<u32>,
    rows: Rows,
    /// Counts the changes of the ledger's rows.
    pub watermark: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rows {
    pub all: u32,
    /// Those the worker's level contains too.
    pub of_worker: u32,
    /// Those that only wait.
    pub passive: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// The worker's full state.
    Snapshot {
        connected: bool,
        status: Status,
        level: Option<u32>,
        reports_pins: bool,
        /// None when the worker leaves it open: it counts as pinned.
        pins: Option<u32>,
    },
    /// The worker's count changed.
    Level {
        count: u32,
        pins: Option<u32>,
    },
    /// The worker's context was given up. `exited`: the worker too.
    Reset {
        exited: bool,
    },
    StatusChanged {
        to: Status,
    },
    Live {
        live: bool,
    },
    Rows {
        rows: Rows,
        changed: bool,
    },
}

impl State {
    /// None: unknown, so the worker counts as pinned while it lives.
    #[must_use]
    pub const fn pins(&self) -> Option<u32> {
        self.pins
    }

    #[must_use]
    pub fn pinned(&self) -> bool {
        self.live && self.pins != Some(0)
    }

    #[must_use]
    pub fn count(&self) -> u32 {
        let level = self.level.unwrap_or_default();
        let unlisted = level.saturating_sub(self.rows.of_worker);
        self.rows.all.saturating_add(unlisted)
    }

    #[must_use]
    pub fn passive(&self) -> u32 {
        self.rows.passive.min(self.count())
    }

    /// Background work belongs to one live worker. A crashed session can keep
    /// its worker, so only a start or an end clears the work.
    #[must_use]
    pub const fn follows(status: Status) -> bool {
        !matches!(status, Status::Running | Status::Busy)
    }

    fn reset(&mut self, exited: bool) {
        self.level = Some(0);
        self.pins = if exited { Some(0) } else { None };
        self.live &= !exited;
    }
}

pub struct Background;

impl Rules for Background {
    const FAMILY: &'static str = "background";
    const VERSION: u32 = 1;

    type State = State;
    type Command = Command;
    type Event = Never;
    type Effect = Never;
    type Refusal = Never;

    fn decide(
        state: &State,
        command: Command,
        _now: Now,
    ) -> Result<Outcome<State, Never, Never>, Never> {
        let mut next = *state;
        match command {
            Command::Snapshot {
                connected,
                status,
                level,
                reports_pins,
                pins,
            } => {
                next.live = connected && !matches!(status, Status::Exited | Status::Crashed);
                next.reports_pins = reports_pins;
                next.pins = pins;
                if status == Status::Exited {
                    next.level = Some(0);
                    next.pins = Some(0);
                } else if level.is_some() {
                    next.level = level;
                }
            }
            Command::Level { count, pins } => {
                next.level = Some(count);
                next.pins = if state.reports_pins {
                    pins
                } else {
                    Some(count)
                };
            }
            Command::Reset { exited } => next.reset(exited),
            Command::StatusChanged { to } => match to {
                Status::Starting => next.reset(false),
                Status::Exited | Status::Interrupted => next.reset(true),
                Status::Crashed => next.live = false,
                Status::Running | Status::Busy => {}
            },
            Command::Live { live } => next.live = live,
            Command::Rows { rows, changed } => {
                next.rows = rows;
                if changed {
                    next.watermark = next.watermark.saturating_add(1);
                }
            }
        }
        Ok(Outcome::new(next))
    }
}
