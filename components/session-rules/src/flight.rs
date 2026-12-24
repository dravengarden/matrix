//! The one prompt a session may have on its way or running.
//!
//! A dispatch takes the slot under a new epoch. It stays `pending` until the
//! worker has the prompt, and the slot is free again when the turn it started
//! ends. The end is reported twice (the turn's own end, then Busy to Running);
//! the latch lets only the first free the slot, because by the second the next
//! prompt may already have taken it.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use super::{Never, Now, Outcome, Rules, Status};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub taken: bool,
    /// Counts the dispatches. A late answer to an old one does not match.
    pub epoch: u64,
    /// The dispatch whose prompt has not reached the worker yet.
    pub pending: Option<u64>,
    /// This turn's end was already seen.
    pub ended: bool,
    /// The running turn, when the worker names it.
    pub turn: Option<String>,
}

/// Whose return or failure frees the slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    /// The caller holds the current dispatch, whatever its epoch.
    Current,
    Epoch(u64),
    /// Named only by its message id; the epoch it was last dispatched under.
    Message(Option<u64>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// A prompt leaves. The caller checked that the slot is free.
    Dispatch,
    /// The worker has the prompt of this dispatch, or it will never get it.
    HandedOver {
        epoch: u64,
    },
    /// The prompt came back or was given up.
    Return {
        owner: Owner,
    },
    /// A reconnected worker still holds a prompt this Controller did not send.
    WorkerHoldsPrompt,
    TurnStarted {
        turn: String,
    },
    /// The worker's own view of the running turn.
    TurnObserved {
        turn: Option<String>,
    },
    TurnEnded {
        turn: Option<String>,
    },
    StatusChanged {
        from: Status,
        to: Status,
    },
    /// The worker stopped cleanly, but an earlier failure stays on record.
    StoppedAfterFailure,
    /// The native context was given up, and a prompt the worker has with it.
    /// One still on its way did not reach that context and keeps the slot.
    ContextDiscarded,
    /// The turn of this dispatch is over, as somebody else saw it.
    Over {
        epoch: u64,
    },
    /// The worker reports that it is idle while `epoch` was in flight.
    WorkerIdle {
        status: Status,
        epoch: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    /// The slot is free: the next prompt may be considered.
    Freed,
    /// A different turn than the last one runs now.
    TurnReplaced,
    /// The queue copy kept for this dispatch is no longer needed.
    CopyExpired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// It concerns another dispatch or turn than the current one.
    NotCurrent,
}

impl State {
    /// The epoch of a prompt that runs, rather than being on its way.
    #[must_use]
    pub fn running(&self) -> Option<u64> {
        (self.taken && self.pending.is_none()).then_some(self.epoch)
    }

    #[must_use]
    pub fn free(&self) -> bool {
        !self.taken && self.pending.is_none()
    }

    /// Whether an end reported now can be that of the current prompt's turn.
    /// Until that turn starts it is an earlier end, reported again.
    #[must_use]
    pub const fn awaits_end(&self) -> bool {
        !self.ended && self.pending.is_none()
    }

    /// Whether the queue copy of the dispatch under `epoch` still has to be
    /// stored: until the worker has the prompt, a restart sends it from there.
    #[must_use]
    pub const fn keeps_copy(&self, epoch: u64) -> bool {
        self.taken && epoch == self.epoch
    }

    fn release(&mut self) {
        self.taken = false;
        self.pending = None;
    }

    fn owned_by(&self, owner: Owner) -> bool {
        match owner {
            Owner::Current => true,
            Owner::Epoch(epoch) | Owner::Message(Some(epoch)) => epoch == self.epoch,
            Owner::Message(None) => false,
        }
    }

    /// The end of a turn without a prompt on its way to the worker.
    fn end(&mut self) -> bool {
        if self.pending.is_some() {
            return false;
        }
        self.release();
        self.ended = true;
        true
    }

    fn change_status(&mut self, from: Status, to: Status) -> bool {
        // A fresh Busy edge is the authoritative start of the next turn.
        // Starting to Running never frees the slot: a revived worker can still
        // have the prompt queued.
        if to == Status::Busy && from != Status::Busy {
            self.ended = false;
        }
        let completed = from == Status::Busy && to == Status::Running && !self.ended;
        let stopped = to.stopped();
        if stopped || (completed && self.pending.is_none()) {
            self.turn = None;
        }
        (completed || stopped) && self.end()
    }
}

pub struct Flight;

impl Rules for Flight {
    const FAMILY: &'static str = "flight";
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
        let mut events = Vec::new();
        match command {
            Command::Dispatch => {
                next.epoch = next.epoch.wrapping_add(1);
                next.taken = true;
                next.pending = Some(next.epoch);
            }
            Command::HandedOver { epoch } => {
                if next.pending != Some(epoch) {
                    return Err(Refusal::NotCurrent);
                }
                next.pending = None;
            }
            Command::Return { owner } => {
                if !next.owned_by(owner) {
                    return Err(Refusal::NotCurrent);
                }
                next.release();
                events.extend([Event::Freed, Event::CopyExpired]);
            }
            Command::WorkerHoldsPrompt => {
                if !next.taken {
                    next.epoch = next.epoch.wrapping_add(1);
                    next.taken = true;
                    next.ended = false;
                }
            }
            Command::TurnStarted { turn } => {
                if next.turn.as_ref() != Some(&turn) {
                    events.push(Event::TurnReplaced);
                }
                next.turn = Some(turn);
                next.ended = false;
            }
            Command::TurnObserved { turn } => {
                if next.turn != turn {
                    events.push(Event::TurnReplaced);
                }
                next.turn = turn;
            }
            Command::TurnEnded { turn } => {
                if let (Some(ended), Some(active)) = (&turn, &next.turn)
                    && ended != active
                {
                    return Err(Refusal::NotCurrent);
                }
                next.turn = None;
                if next.awaits_end() {
                    next.end();
                    events.extend([Event::CopyExpired, Event::Freed]);
                }
            }
            Command::StatusChanged { from, to } => {
                if next.change_status(from, to) {
                    events.push(Event::Freed);
                }
            }
            Command::StoppedAfterFailure => {
                if next.end() {
                    next.turn = None;
                    events.push(Event::Freed);
                }
            }
            Command::Over { epoch } => {
                if next.running() != Some(epoch) {
                    return Err(Refusal::NotCurrent);
                }
                next.end();
                next.turn = None;
                events.push(Event::Freed);
            }
            Command::ContextDiscarded => next.taken = next.pending.is_some(),
            Command::WorkerIdle { status, epoch } => {
                if status != Status::Running || next.running() != Some(epoch) {
                    return Err(Refusal::NotCurrent);
                }
                next.end();
                next.turn = None;
                events.push(Event::Freed);
            }
        }
        let mut outcome = Outcome::new(next);
        outcome.events = events;
        Ok(outcome)
    }
}

/// How many dispatches are remembered to recognize a repeated send.
pub const REMEMBERED: usize = 64;

/// A recent dispatch. That it left and that it arrived are separate facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dispatched {
    pub cmid: String,
    pub epoch: u64,
    pub echoed: bool,
}

/// Remember that `cmid` left under `epoch`. The first record of an id stays;
/// the oldest one makes room.
pub fn remember(recent: &mut VecDeque<Dispatched>, cmid: &str, epoch: u64) {
    if recent.iter().any(|seen| seen.cmid == cmid) {
        return;
    }
    if recent.len() >= REMEMBERED {
        recent.pop_front();
    }
    recent.push_back(Dispatched {
        cmid: cmid.to_owned(),
        epoch,
        echoed: false,
    });
}

/// Forget a returned prompt, so that it can leave again. With an epoch only
/// that dispatch of it. Returns whether another dispatch of it remains.
pub fn forget(recent: &mut VecDeque<Dispatched>, cmid: &str, epoch: Option<u64>) -> bool {
    recent.retain(|seen| !(seen.cmid == cmid && epoch.is_none_or(|epoch| seen.epoch == epoch)));
    recent.iter().any(|seen| seen.cmid == cmid)
}

/// Who returns a prompt known by `epoch`, or only by its message id.
#[must_use]
pub fn owner(
    recent: &VecDeque<Dispatched>,
    cmid: Option<&str>,
    epoch: Option<u64>,
    current: u64,
) -> Owner {
    epoch.map_or_else(
        || {
            Owner::Message(
                recent
                    .iter()
                    .any(|seen| Some(seen.cmid.as_str()) == cmid && seen.epoch == current)
                    .then_some(current),
            )
        },
        Owner::Epoch,
    )
}
