//! What becomes of a running turn when the Controller restarts.
//!
//! A restored Busy session waits until its Machine had the chance to report
//! the worker. A worker that still has the turn keeps it. Without one, the turn
//! either finished before the restart or was cut off, which the history tells.

use serde::{Deserialize, Serialize};

use super::{Never, Now, Outcome, Rules, Status};

/// A worker as its Machine reported it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Worker {
    Starting,
    Running,
    Busy,
    /// Takes no new prompt; it may still have a turn.
    Draining {
        turn: bool,
    },
    Exited,
    Crashed,
}

/// The status a restored session starts with. `wait`: a missing worker may
/// still be reported.
#[must_use]
pub fn restored_status(stored: Status, worker: Option<Worker>, wait: bool) -> Status {
    match (worker, stored) {
        (Some(Worker::Starting), _) => Status::Starting,
        (Some(Worker::Running | Worker::Draining { turn: false }), _) => Status::Running,
        (Some(Worker::Busy | Worker::Draining { turn: true }), _) => Status::Busy,
        (Some(Worker::Exited), _) => Status::Exited,
        (Some(Worker::Crashed), _) => Status::Crashed,
        (None, Status::Busy) if wait => Status::Busy,
        (None, Status::Busy) => Status::Interrupted,
        (None, Status::Exited | Status::Crashed | Status::Interrupted) => stored,
        (None, Status::Running | Status::Starting) => Status::Exited,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// The restored turn still waits for its worker.
    pub awaiting: bool,
    pub status: Status,
    /// Counts lifecycle changes. A decision taken under an older one is void.
    pub revision: u64,
    /// The revision under which the turn was reported cut off by a restart.
    pub cut_off: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// `settled`: the Machine had its chance to report its workers.
    GraceOver {
        settled: bool,
    },
    /// A worker with a live owner reported. `wait`: it has no turn, but may
    /// still repeat how the turn ended ([`Verdict::Wait`]).
    WorkerSeen {
        has_turn: bool,
        wait: bool,
    },
    StatusChanged {
        to: Status,
        by_restart: bool,
    },
    /// The end of the restored turn was reported after all.
    TurnEndReplayed,
    /// The history went with a Clear.
    Cleared,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    /// The worker still has the restored turn.
    TurnKept,
    /// The worker came back without it.
    TurnMissing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Effect {
    /// Look the turn up in the history ([`finished`]): change to `then` if it
    /// ended, otherwise report it cut off. Void once the revision changed.
    Judge { then: Status, revision: u64 },
    /// Only now the wait ends: until then a placeholder still cannot replace
    /// the Busy status.
    EndWait,
    /// Withdraw the interruption reported under this revision.
    Resume { revision: u64 },
}

impl State {
    fn advance(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

pub struct Restart;

impl Rules for Restart {
    const FAMILY: &'static str = "restart";
    const VERSION: u32 = 1;

    type State = State;
    type Command = Command;
    type Event = Event;
    type Effect = Effect;
    type Refusal = Never;

    fn decide(
        state: &State,
        command: Command,
        _now: Now,
    ) -> Result<Outcome<State, Event, Effect>, Never> {
        let mut next = *state;
        let busy = state.status == Status::Busy;
        Ok(match command {
            Command::GraceOver { settled } => {
                let outcome = Outcome::new(next);
                if !state.awaiting || (busy && !settled) {
                    outcome
                } else if busy {
                    outcome
                        .effect(Effect::Judge {
                            then: Status::Exited,
                            revision: state.revision,
                        })
                        .effect(Effect::EndWait)
                } else {
                    outcome.effect(Effect::EndWait)
                }
            }
            Command::WorkerSeen { has_turn, wait } => {
                if !state.awaiting || (busy && wait && !has_turn) {
                    return Ok(Outcome::new(next));
                }
                next.awaiting = false;
                if busy {
                    // Voids a judgement the end of the grace period took.
                    next.advance();
                }
                let outcome = Outcome::new(next);
                if has_turn {
                    outcome.event(Event::TurnKept)
                } else if busy {
                    outcome.event(Event::TurnMissing).effect(Effect::Judge {
                        then: Status::Running,
                        revision: next.revision,
                    })
                } else {
                    outcome.event(Event::TurnMissing)
                }
            }
            Command::StatusChanged { to, by_restart } => {
                if to != state.status || to == Status::Interrupted {
                    next.cut_off = None;
                    next.advance();
                }
                if to == Status::Interrupted && by_restart {
                    next.cut_off = Some(next.revision);
                }
                next.status = to;
                Outcome::new(next)
            }
            Command::TurnEndReplayed => match next.cut_off.take() {
                Some(revision) => Outcome::new(next).effect(Effect::Resume { revision }),
                None => Outcome::new(next),
            },
            Command::Cleared => {
                next.cut_off = None;
                next.advance();
                Outcome::new(next)
            }
        })
    }
}

/// What a held event says about the last turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trace {
    /// A prompt began.
    Prompt,
    Ended {
        normally: bool,
    },
    /// The worker became busy.
    Busy,
    Cleared,
    Other,
}

/// What is known about the turn of the last prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LastTurn {
    /// The agent finished it.
    Finished,
    /// It ended otherwise: cancelled, refused, out of tokens or failed.
    Stopped,
    /// Nothing says that it ended.
    Open,
}

/// The newest word on the last turn counts, and without its prompt nothing is
/// known.
pub fn last_turn(history: impl DoubleEndedIterator<Item = Trace>) -> LastTurn {
    let mut newest = None;
    for trace in history.rev() {
        let word = match trace {
            Trace::Prompt => return newest.unwrap_or(LastTurn::Open),
            Trace::Ended { normally: true } => LastTurn::Finished,
            Trace::Ended { normally: false } => LastTurn::Stopped,
            Trace::Busy | Trace::Cleared => LastTurn::Open,
            Trace::Other => continue,
        };
        newest.get_or_insert(word);
    }
    LastTurn::Open
}

/// What becomes of the turn of a worker that no longer has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Its end may still be repeated: nothing is decided yet.
    Wait,
    Finished,
    /// It is over and did not finish.
    Stopped,
    /// It will never end by itself.
    CutOff,
}

/// Whether the last turn is over. A recorded end counts at once. `repeats`:
/// events of that worker, which can hold the end, may still arrive.
#[must_use]
pub const fn verdict(last: LastTurn, repeats: bool) -> Verdict {
    match last {
        LastTurn::Finished => Verdict::Finished,
        LastTurn::Stopped => Verdict::Stopped,
        LastTurn::Open if repeats => Verdict::Wait,
        LastTurn::Open => Verdict::CutOff,
    }
}

/// How a session came to be interrupted, by the newest status in its history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Interruption {
    /// The Controller or the Machine restarted under an open turn.
    Restart,
    /// A stop, a reload, maintenance, a turn that had stopped before the
    /// restart, or a reason nobody recorded.
    Other,
}

/// Whether only a restart ended the turn, so that work may go on without a
/// person. `stop_asked`: somebody asked to stop that turn, and the restart
/// came before its end was reported.
#[must_use]
pub fn cut_off(status: Status, by: Interruption, stop_asked: bool) -> bool {
    status == Status::Interrupted && by == Interruption::Restart && !stop_asked
}

/// Whether the end of a turn is also the end of a stop that somebody asked for.
/// In an interrupted session it is only the late answer to that stop: what came
/// back undelivered still waits for a person.
#[must_use]
pub fn ends_stop(status: Status, normal: bool) -> bool {
    normal || status != Status::Interrupted
}

/// Whether a stop reason means that the agent finished on its own.
#[must_use]
pub fn ended_normally(stop_reason: &str) -> bool {
    matches!(
        stop_reason.to_ascii_lowercase().replace('_', "").as_str(),
        "endturn" | "done"
    )
}
