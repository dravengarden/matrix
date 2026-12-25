//! A pause, and the one that only a person ends.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::super::queue;
use super::{Origin, Refusal, State, Turn};

/// Why a pause is more than the wish of whoever asked for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseReason {
    /// The queue may have prompts that the agent already got.
    MayHaveBeenSent,
    /// A later release wrote it, and it stays as it is. A person looks first here
    /// as well, and the session does not move before that.
    #[serde(untagged)]
    Unknown(Value),
}

pub(super) fn read<'de, D: Deserializer<'de>>(from: D) -> Result<Option<PauseReason>, D::Error> {
    let known = Value::from("may_have_been_sent");
    let written = Option::<Value>::deserialize(from)?;
    Ok(written.map(|written| match written {
        written if written == known => PauseReason::MayHaveBeenSent,
        written => PauseReason::Unknown(written),
    }))
}

impl State {
    #[must_use]
    pub const fn is_paused(&self) -> bool {
        self.paused || self.pause_reason.is_some()
    }

    /// The queue for somebody who may be a person.
    pub(super) fn queue_for(&self, person: bool) -> queue::Queue {
        queue::Queue {
            held: !person && self.pause_reason.is_some(),
            ..self.queue_facts()
        }
    }
}

impl Turn<'_> {
    pub(super) fn pause(&mut self, on: bool) -> Result<(), Refusal> {
        if on {
            self.s.paused = true;
        } else if self.s.pause_reason.is_some() {
            return Err(Refusal::NeedsPerson);
        } else {
            self.resume();
        }
        Ok(())
    }

    pub(super) fn resume(&mut self) {
        if self.s.is_paused() {
            (self.s.paused, self.s.pause_reason) = (false, None);
            self.drain_automatic();
        }
    }

    /// Whoever wants to send past the pause must be a person then.
    pub(super) fn passes_pause(&self, by: &Origin) -> Result<(), Refusal> {
        if self.s.pause_reason.is_some() && !by.is_owner() {
            return Err(Refusal::NeedsPerson);
        }
        Ok(())
    }
}
