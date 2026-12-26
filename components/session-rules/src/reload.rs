//! A Provider reload and its way back.
//!
//! A reload stores the new pin together with a record of the old one, then
//! stops the worker. While no stop can have reached the Machine, the record
//! restores the old pin for a worker that survived. Afterwards only the
//! Machine's own refusal of that exact stop does. Whatever storage answered
//! late or not at all is read back before anything is undone.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Never, Now, Outcome, Rules};

/// How far the stop of the old worker got, stored with the record so that a
/// restarted Controller never undoes a stop that may have arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// The new pin and this record are stored; no stop was sent.
    #[default]
    BeforeStopAttempt,
    /// Stored before the stop was written to the Machine.
    StopAttempted,
}

/// The stored record of the release a reload left. `B` is the Provider's
/// behaviour contract, which the rules only carry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rollback<B> {
    #[serde(default)]
    pub operation_id: String,
    pub version: String,
    pub digest: String,
    pub behavior: Option<B>,
    pub target_version: String,
    pub target_digest: String,
    #[serde(default)]
    pub phase: Phase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_command_id: Option<String>,
}

impl<B: Clone> Rollback<B> {
    /// The record once a stop is about to leave, or `None` when an earlier one
    /// already did. The phase is recorded once per reload: a later reset that
    /// supersedes it sends a second stop, whose refusal must not undo the
    /// first.
    #[must_use]
    pub fn with_stop(&self, command_id: &str) -> Option<Self> {
        (self.phase == Phase::BeforeStopAttempt).then(|| Self {
            phase: Phase::StopAttempted,
            stop_command_id: Some(command_id.to_owned()),
            ..self.clone()
        })
    }
}

impl<B> Rollback<B> {
    #[must_use]
    pub fn targets(&self, version: &str, digest: &str) -> bool {
        self.target_version == version && self.target_digest == digest
    }

    #[must_use]
    pub fn returns_to(&self, version: &str, digest: &str) -> bool {
        self.version == version && self.digest == digest
    }

    /// Whether undoing is safe. `refused_stop` names a stop the Machine
    /// refused before it had any effect.
    #[must_use]
    pub fn allows_rollback(&self, refused_stop: Option<&str>) -> bool {
        match self.phase {
            Phase::BeforeStopAttempt => true,
            Phase::StopAttempted => {
                refused_stop.is_some() && self.stop_command_id.as_deref() == refused_stop
            }
        }
    }

    /// What storage holds, as far as this reload can tell.
    #[must_use]
    pub fn stored(&self, version: &str, digest: &str, record: Option<&Value>) -> Stored {
        let operation = record
            .and_then(|record| record.get("operation_id"))
            .and_then(Value::as_str);
        Stored {
            at_target: self.targets(version, digest),
            at_previous: self.returns_to(version, digest),
            same_operation: !self.operation_id.is_empty()
                && operation == Some(self.operation_id.as_str()),
        }
    }
}

/// The pin and record read back from storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stored {
    pub at_target: bool,
    pub at_previous: bool,
    pub same_operation: bool,
}

/// Whether storage holds the new pin and the record.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Commit {
    #[default]
    Waiting,
    Confirmed,
    /// Nothing was stored, so the Controller may forget the reload.
    Rejected {
        reason: String,
    },
    /// Storage may hold it; it must be read back first.
    Unknown {
        reason: String,
    },
}

/// Whether the reload is being undone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Undo {
    #[default]
    Idle,
    /// The old pin is queued for storage.
    InFlight,
    /// Its answer never came; it must be read back.
    Uncertain,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub commit: Commit,
    pub undo: Undo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// Storage answered whether the transaction applied.
    Answered {
        applied: bool,
    },
    /// Storage failed, or its answer was lost.
    AnswerLost {
        reason: String,
    },
    /// Storage was read back after a lost answer.
    ReadBack {
        stored: Stored,
    },
    UndoUncertain,
    /// The undo ended without restoring the old pin.
    UndoReleased,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// What this answer says about the commit.
    Settled { commit: Commit },
    /// Storage holds neither this reload nor the pin it left.
    Superseded,
}

impl State {
    /// Take in one answer. A confirmation is final, and a rejection gives way
    /// to nothing but a confirmation.
    fn settle(&mut self, commit: Commit) {
        let keeps = match (&self.commit, &commit) {
            (_, Commit::Confirmed) => false,
            (Commit::Confirmed, _) => true,
            (Commit::Rejected { .. }, other) => !matches!(other, Commit::Rejected { .. }),
            _ => false,
        };
        if !keeps {
            self.commit = commit;
        }
    }
}

pub struct Reload;

impl Rules for Reload {
    const FAMILY: &'static str = "provider_reload";
    const VERSION: u32 = 1;

    type State = State;
    type Command = Command;
    type Event = Event;
    type Effect = Never;
    type Refusal = Never;

    fn decide(
        state: &State,
        command: Command,
        _now: Now,
    ) -> Result<Outcome<State, Event, Never>, Never> {
        let mut next = state.clone();
        let settled = match command {
            Command::Answered { applied: true } => Commit::Confirmed,
            Command::Answered { applied: false } => Commit::Rejected {
                reason: "atomic Provider reload transaction did not apply".into(),
            },
            Command::AnswerLost { reason } => Commit::Unknown { reason },
            Command::ReadBack { stored } => match stored {
                Stored {
                    at_target: true,
                    same_operation: true,
                    ..
                } => Commit::Confirmed,
                Stored {
                    at_previous: true,
                    same_operation: false,
                    ..
                } => Commit::Rejected {
                    reason: "reconciled against SQL: Provider reload transaction did not commit"
                        .into(),
                },
                _ => return Ok(Outcome::new(next).event(Event::Superseded)),
            },
            Command::UndoUncertain => {
                next.undo = Undo::Uncertain;
                return Ok(Outcome::new(next));
            }
            Command::UndoReleased => {
                next.undo = Undo::Idle;
                return Ok(Outcome::new(next));
            }
        };
        next.settle(settled.clone());
        Ok(Outcome::new(next).event(Event::Settled { commit: settled }))
    }
}

/// Whether a surviving worker of the old release must not move the pin back by
/// itself: the reload is being undone, or its stop may have arrived.
#[must_use]
pub fn fences_pin(phase: Phase, undo: Undo) -> bool {
    undo != Undo::Idle || phase == Phase::StopAttempted
}

/// Whether a restarted Controller may undo a reload it only knows from
/// storage (`restored`). A live reload is never taken for an interrupted one.
#[must_use]
pub fn recovers_after_restart(phase: Phase, undo: Undo, restored: bool) -> bool {
    restored && !fences_pin(phase, undo)
}

/// Whether no stop of this reload can reach the old worker any more, once the
/// connection that would bring it is gone. One that left may have arrived, so
/// that takes until the Machine must be done with it (`waited`).
#[must_use]
pub fn stop_is_lost(phase: Phase, undo: Undo, waited: bool) -> bool {
    undo == Undo::Idle && (phase == Phase::BeforeStopAttempt || waited)
}

/// How an undo without an answer ends once storage was read back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Uncertain {
    StillPending,
    Restore,
    Superseded,
}

/// `same_binding` says that the login and the surviving worker still are the
/// ones the undo was prepared for.
#[must_use]
pub const fn settle_uncertain(stored: Stored, same_binding: bool) -> Uncertain {
    if stored.at_target {
        Uncertain::StillPending
    } else if same_binding && stored.at_previous && !stored.same_operation {
        Uncertain::Restore
    } else {
        Uncertain::Superseded
    }
}

/// What cancelling a reload does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cancel {
    /// Restore the old pin for the surviving worker.
    Undo,
    /// Keep the new pin.
    Keep {
        /// The announced update ended without its new worker.
        end_update: bool,
        /// The record can never be used again.
        forget_record: bool,
    },
}

/// `target_active` says that the session still has the reload's pin,
/// `recorded` that a usable record exists, and `worker_kept` that its exact
/// worker survived. After a Clear there is no conversation to return to.
#[must_use]
pub const fn cancel(
    cleared: bool,
    target_active: bool,
    recorded: bool,
    worker_kept: bool,
) -> Cancel {
    if !cleared && target_active && recorded && worker_kept {
        Cancel::Undo
    } else {
        Cancel::Keep {
            end_update: target_active,
            forget_record: recorded && target_active,
        }
    }
}
