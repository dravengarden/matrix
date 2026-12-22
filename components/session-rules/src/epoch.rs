//! Which workers belong to the session's current native context.
//!
//! A worker's frames name its epoch but not the context it runs. Each epoch is
//! bound to the context in which it was first seen; discarding the context
//! fences every epoch bound to it. An epoch that reports a discarded native id
//! runs an old context, whenever it was first seen.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{Never, Now, Outcome, Rules};

/// Epochs kept per session. One beyond this is old enough that its worker no
/// longer emits frames; a discarded native id still fences it.
pub const EPOCHS_KEPT: usize = 32;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// The current context.
    generation: u64,
    epochs: BTreeMap<String, Bound>,
    /// Counts the bindings.
    bound: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct Bound {
    generation: u64,
    order: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// The native context is given up: every epoch seen so far is fenced.
    Discard,
    /// A worker reports. `discarded`: it names a native id given up earlier.
    Report { epoch: String, discarded: bool },
}

/// How a report's epoch stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Current,
    /// Bound to a context that was given up.
    Fenced,
    /// Current until this report named a discarded native id: any ownership
    /// it took while unidentified is void.
    Reclassified,
}

/// The broker's placeholder restates a declaration rather than a worker of
/// either context; only its native id can identify it.
fn placeholder(epoch: &str) -> bool {
    epoch.starts_with("broker-")
}

impl State {
    /// The verdict on a report that leaves the state as it is.
    #[must_use]
    pub fn known(&self, epoch: &str, discarded: bool) -> Option<Verdict> {
        let current = if placeholder(epoch) {
            !discarded
        } else if discarded {
            return None;
        } else {
            self.epochs.get(epoch)?.generation == self.generation
        };
        Some(if current {
            Verdict::Current
        } else {
            Verdict::Fenced
        })
    }

    fn bind(&mut self, epoch: String, generation: u64) {
        if self.epochs.len() >= EPOCHS_KEPT && !self.epochs.contains_key(&epoch) {
            self.forget_one();
        }
        self.bound = self.bound.wrapping_add(1);
        let order = self.bound;
        self.epochs.insert(epoch, Bound { generation, order });
    }

    /// Forget an older epoch of the current context first (reloads leave them
    /// behind; a later frame binds it to the same context again), never the
    /// newest one, which is the likely live owner. Only then the oldest
    /// fenced one.
    fn forget_one(&mut self) {
        let current = |bound: &Bound| bound.generation == self.generation;
        let newest = self
            .epochs
            .values()
            .filter(|bound| current(bound))
            .map(|bound| bound.order)
            .max();
        let victim = self
            .epochs
            .iter()
            .filter(|(_, bound)| Some(bound.order) != newest)
            .min_by_key(|(_, bound)| (!current(bound), **bound))
            .map(|(epoch, _)| epoch.clone());
        if let Some(victim) = victim {
            self.epochs.remove(&victim);
        }
    }
}

pub struct WorkerEpochs;

impl Rules for WorkerEpochs {
    const FAMILY: &'static str = "worker_epochs";
    const VERSION: u32 = 1;

    type State = State;
    type Command = Command;
    type Event = Verdict;
    type Effect = Never;
    type Refusal = Never;

    fn decide(
        state: &State,
        command: Command,
        _now: Now,
    ) -> Result<Outcome<State, Verdict, Never>, Never> {
        let mut next = state.clone();
        let verdict = match command {
            Command::Discard => {
                next.generation = next.generation.wrapping_add(1);
                return Ok(Outcome::new(next));
            }
            Command::Report { epoch, discarded } => {
                if let Some(verdict) = state.known(&epoch, discarded) {
                    verdict
                } else if discarded {
                    // Also an epoch first seen without its id: it runs the old
                    // context.
                    let was_current = state.known(&epoch, false) == Some(Verdict::Current);
                    next.bind(epoch, state.generation.wrapping_sub(1));
                    if was_current {
                        Verdict::Reclassified
                    } else {
                        Verdict::Fenced
                    }
                } else {
                    next.bind(epoch, state.generation);
                    Verdict::Current
                }
            }
        };
        Ok(Outcome::new(next).event(verdict))
    }
}
