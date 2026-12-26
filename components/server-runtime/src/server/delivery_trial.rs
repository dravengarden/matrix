//! Which sessions and which producers take part in the delivery trial.
//!
//! The list is positive: what is not named here does not enter. Nobody asks yet, and
//! nothing is admitted.
use std::fmt;

/// How something reaches a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// The owner sends a prompt through the ordinary submit of a client.
    OwnerPrompt,
    /// A background command of the session ended, and its stored notice is told.
    CommandNotice,
    /// Anything else, by name.
    Other(&'static str),
}

/// Why something does not enter. Said before anything is accepted or reserved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotInTrial(pub &'static str);

impl fmt::Display for NotInTrial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "not part of the delivery trial: {}", self.0)
    }
}

impl std::error::Error for NotInTrial {}

/// Whether this one session may move to its actor now.
///
/// # Errors
/// Always: no session is approved.
pub fn may_move(_session: &str) -> Result<(), NotInTrial> {
    Err(NotInTrial("no session is approved"))
}

/// Whether `route` may bring new work to a session of the trial.
///
/// # Errors
/// Always: no producer is approved.
pub fn may_enter(_session: &str, _route: Route) -> Result<(), NotInTrial> {
    Err(NotInTrial("no producer is approved"))
}
