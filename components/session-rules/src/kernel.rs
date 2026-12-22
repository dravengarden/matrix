//! The shape every rule family shares.

use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// The caller's clock when it admitted a command. Rules never read a clock, so
/// replaying a command with its recorded `Now` decides the same way again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Now {
    unix_ms: i64,
}

impl Now {
    #[must_use]
    pub const fn from_unix_ms(unix_ms: i64) -> Self {
        Self { unix_ms }
    }

    #[must_use]
    pub const fn unix_ms(self) -> i64 {
        self.unix_ms
    }

    /// The time since an earlier instant, zero when that one lies ahead.
    #[must_use]
    pub fn since(self, earlier: Self) -> Duration {
        let ms = self.unix_ms.saturating_sub(earlier.unix_ms);
        Duration::from_millis(u64::try_from(ms).unwrap_or(0))
    }
}

/// What a decision produced. The caller installs `state`, publishes `events`
/// and carries out `effects`, in that order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome<S, E, F> {
    pub state: S,
    pub events: Vec<E>,
    pub effects: Vec<F>,
}

impl<S, E, F> Outcome<S, E, F> {
    /// A decision that only replaces the state.
    #[must_use]
    pub const fn new(state: S) -> Self {
        Self {
            state,
            events: Vec::new(),
            effects: Vec::new(),
        }
    }

    #[must_use]
    pub fn event(mut self, event: E) -> Self {
        self.events.push(event);
        self
    }

    #[must_use]
    pub fn effect(mut self, effect: F) -> Self {
        self.effects.push(effect);
        self
    }
}

/// A type with no values: a family without effects, or one that never refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Never {}

/// Unwrap a decision that cannot be refused.
pub fn settled<T>(decision: Result<T, Never>) -> T {
    match decision {
        Ok(outcome) => outcome,
        Err(never) => match never {},
    }
}

/// One rule family. A refusal leaves the caller's state as it was, because
/// `decide` only borrows it.
pub trait Rules {
    /// Stable name of the family in a stored snapshot.
    const FAMILY: &'static str;
    /// Raised when a stored state can no longer be read as it is.
    const VERSION: u32;

    type State: Clone + PartialEq + Serialize + DeserializeOwned;
    type Command: Serialize + DeserializeOwned;
    type Event: Serialize + DeserializeOwned;
    type Effect: Serialize + DeserializeOwned;
    type Refusal: Serialize + DeserializeOwned;

    #[allow(clippy::type_complexity)]
    fn decide(
        state: &Self::State,
        command: Self::Command,
        now: Now,
    ) -> Result<Outcome<Self::State, Self::Event, Self::Effect>, Self::Refusal>;
}

/// A session's lifecycle status, spelled like the Controller's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Starting,
    Running,
    Busy,
    Exited,
    Crashed,
    Interrupted,
}

impl Status {
    /// No worker runs.
    #[must_use]
    pub const fn stopped(self) -> bool {
        matches!(self, Self::Exited | Self::Crashed | Self::Interrupted)
    }
}
