//! When an idle worker may be stopped so that the next prompt starts a renewed
//! context.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::super::Status;

/// What the session is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Busyness {
    pub status: Status,
    /// The turn failed, but its worker still runs and may be put to sleep.
    pub kept_after_failure: bool,
    pub in_flight: bool,
    /// The in-flight prompt has not reached its worker yet.
    pub in_preflight: bool,
    pub queued: usize,
    /// The worker reported that it holds no background work. False while it
    /// has reported nothing.
    pub worker_free: bool,
    pub background_tasks: bool,
    /// Closing, or a system session.
    pub excluded_from_dispatch: bool,
}

/// How long it has been idle, and with how much context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Idleness {
    pub idle: Duration,
    pub min_idle: Duration,
    /// `None` when the reading is history and the real size is unknown.
    pub context_tokens: Option<u64>,
    /// `None` renews any context size, even an unknown one.
    pub min_context_tokens: Option<u64>,
    /// The owner pays to keep this context cached, and nothing proved that
    /// the keepalive is inactive.
    pub kept_alive: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    PolicyChanged,
    Active,
    NotInPreflight,
    ContextTooSmall,
    RecentActivity,
    KeptAlive,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::PolicyChanged => "context renewal policy changed before hibernation",
            Self::Active => "session is active or has queued work",
            Self::NotInPreflight => "session is not idle with a prompt in preflight",
            Self::ContextTooSmall => "session context does not qualify for renewal",
            Self::RecentActivity => "session became active before hibernation",
            Self::KeptAlive => "session has explicit paid cache keepalive enabled",
        })
    }
}

impl Idleness {
    fn admit(self) -> Result<(), Refusal> {
        if self
            .min_context_tokens
            .is_some_and(|min| self.context_tokens.is_none_or(|held| held < min))
        {
            return Err(Refusal::ContextTooSmall);
        }
        if self.idle < self.min_idle {
            return Err(Refusal::RecentActivity);
        }
        if self.kept_alive {
            return Err(Refusal::KeptAlive);
        }
        Ok(())
    }
}

/// The sweep over idle sessions: nothing may be running or waiting.
pub fn admit_idle(session: Busyness, idleness: Idleness) -> Result<(), Refusal> {
    let kept = session.status == Status::Crashed && session.kept_after_failure;
    if !(session.status == Status::Running || kept)
        || session.in_flight
        || session.queued > 0
        || !session.worker_free
        || session.background_tasks
    {
        return Err(Refusal::Active);
    }
    idleness.admit()
}

/// The dispatcher already owns the next prompt. Its in-flight guard, and any
/// later queued work, survives the hibernation, but only while the prompt is
/// still in preflight and not yet with the worker.
pub fn admit_dispatch(session: Busyness, idleness: Idleness) -> Result<(), Refusal> {
    if session.status != Status::Running
        || !session.in_flight
        || !session.in_preflight
        || !session.worker_free
        || session.background_tasks
        || session.excluded_from_dispatch
    {
        return Err(Refusal::NotInPreflight);
    }
    idleness.admit()
}
