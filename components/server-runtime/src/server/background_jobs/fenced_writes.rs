//! Writes for a session that an actor has. The main Store refuses them
//! (`session_fence`), and trying again would not help.
use super::NonEventWriteOutcome;
pub(super) use crate::store::session_fence::is_fenced_session_error as is_fenced;

/// What a write with an answer of its own became.
pub(super) fn answered(outcome: &Result<bool, WriteError>) -> NonEventWriteOutcome {
    match outcome {
        Ok(_) => NonEventWriteOutcome::Committed,
        Err(WriteError { fenced: true, .. }) => NonEventWriteOutcome::Fenced,
        Err(_) => NonEventWriteOutcome::RetryableFailure,
    }
}

#[derive(Debug)]
pub(super) struct WriteError {
    pub(super) reason: String,
    fenced: bool,
}

impl WriteError {
    pub(super) fn after_retries(error: Option<anyhow::Error>, otherwise: &str) -> Self {
        Self {
            fenced: error.as_ref().is_some_and(is_fenced),
            reason: error.map_or_else(|| otherwise.to_owned(), |error| error.to_string()),
        }
    }
}

#[cfg(test)]
#[path = "fenced_writes_tests.rs"]
mod tests;
