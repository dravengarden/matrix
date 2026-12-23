//! Moving a draft between a session and the Trash.
//!
//! The library owns the transfer and gives it an ID that is never used again.
//! It records the transfer, the session adds or gives away the draft, and the
//! library ends the transfer. The session stores its answer under the ID, in
//! the commit that changes the draft, so the library can ask for it after a
//! crash and never has to search for the draft.
//!
//! A session has one [`State`] for each transfer ID and keeps it until the
//! session itself is purged.

use serde::{Deserialize, Serialize};

use super::{Never, Now, Outcome, Rules};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Out of the Trash into the session.
    Take,
    /// Out of the session into the Trash.
    Give,
}

/// Why the draft did not move. The user sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// The session is in the Trash.
    Trashed,
    /// The library holds the session for another operation.
    Reserved,
    /// The session has no such draft to give.
    Missing,
    /// It has a draft with this ID already.
    Present,
    /// The draft came with a transfer that has not ended.
    Held,
    /// The draft is not the one that the library recorded. The session keeps
    /// it, or the Trash would show an older text than the user wrote.
    Changed,
    /// The library asked before the session was told to move it.
    NeverTold,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Answer {
    Moved,
    Refused { reason: Reason },
}

/// What the session remembers of one transfer. It never changes its answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// None if the session was only asked.
    pub moves: Option<Move>,
    pub answer: Answer,
    /// The library has acted on the answer.
    pub ended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Move {
    pub direction: Direction,
    /// Its `cmid`, or its row ID if it has none: the `cmid` outlives a restart.
    pub draft: String,
}

impl Record {
    /// The draft that nobody may touch until the transfer has ended. It could
    /// be gone from the session otherwise while the library still shows it.
    #[must_use]
    pub fn holds(&self) -> Option<&str> {
        let took = (self.moves.as_ref()).filter(|it| it.direction == Direction::Take);
        took.filter(|_| self.answer == Answer::Moved && !self.ended)
            .map(|it| it.draft.as_str())
    }

    /// The answer goes with the session, so a purge waits for the library,
    /// which ends a refused transfer as well.
    #[must_use]
    pub const fn blocks_purge(&self) -> bool {
        !self.ended
    }
}

/// The transfer as the session knows it. None if it never heard of it.
pub type State = Option<Record>;

/// The draft that the command names, as the session has it now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Row {
    Absent,
    Present,
    /// Present, and held by another transfer.
    Held,
    /// Present and free, but its text, content or schedule is not what the
    /// library recorded. Only the caller can compare them.
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    Move {
        #[serde(flatten)]
        it: Move,
        trashed: bool,
        reserved: bool,
        row: Row,
    },
    /// What became of it? An unknown transfer is refused from then on, or a
    /// late `Move` would still change the session after the library gave up.
    Ask,
    /// The library has acted on the answer. Unknown transfers stay unknown.
    End,
}

/// To carry out in the commit that stores the state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Effect {
    /// Add the draft that came with the command. It is held from now on.
    Add {
        draft: String,
    },
    Remove {
        draft: String,
    },
    /// The draft is free. One whose time came meanwhile follows the rule for a
    /// timer that is found late.
    Release {
        draft: String,
    },
}

pub struct Transfer;

impl Rules for Transfer {
    const FAMILY: &'static str = "transfer";
    const VERSION: u32 = 1;

    type State = State;
    type Command = Command;
    type Event = Never;
    type Effect = Effect;
    type Refusal = Never;

    /// Never refuses: a refusal is an answer, and answers are stored. After
    /// `Move` and `Ask` the answer is in the returned state.
    fn decide(
        state: &State,
        command: Command,
        _: Now,
    ) -> Result<Outcome<State, Never, Effect>, Never> {
        let answered = |moves, answer| {
            let ended = false;
            Outcome::new(Some(Record {
                moves,
                answer,
                ended,
            }))
        };
        Ok(match (command, state) {
            (Command::Move { .. } | Command::Ask, Some(_)) | (Command::End, None) => {
                Outcome::new(state.clone())
            }
            (Command::Ask, None) => {
                let reason = Reason::NeverTold;
                answered(None, Answer::Refused { reason })
            }
            (
                Command::Move {
                    it,
                    trashed,
                    reserved,
                    row,
                },
                None,
            ) => match refusal(it.direction, trashed, reserved, row) {
                Some(reason) => answered(Some(it), Answer::Refused { reason }),
                None => {
                    let draft = it.draft.clone();
                    let effect = match it.direction {
                        Direction::Take => Effect::Add { draft },
                        Direction::Give => Effect::Remove { draft },
                    };
                    answered(Some(it), Answer::Moved).effect(effect)
                }
            },
            (Command::End, Some(record)) => {
                let ended = Record {
                    ended: true,
                    ..record.clone()
                };
                let mut outcome = Outcome::new(Some(ended));
                outcome.effects.extend(record.holds().map(|draft| {
                    let draft = draft.to_owned();
                    Effect::Release { draft }
                }));
                outcome
            }
        })
    }
}

const fn refusal(direction: Direction, trashed: bool, reserved: bool, row: Row) -> Option<Reason> {
    match (direction, row) {
        _ if trashed => Some(Reason::Trashed),
        _ if reserved => Some(Reason::Reserved),
        (Direction::Take, Row::Absent) | (Direction::Give, Row::Present) => None,
        (Direction::Take, _) => Some(Reason::Present),
        (Direction::Give, Row::Absent) => Some(Reason::Missing),
        (Direction::Give, Row::Held) => Some(Reason::Held),
        (Direction::Give, Row::Changed) => Some(Reason::Changed),
    }
}

/// What somebody wants to do with drafts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Touch {
    Edit,
    Send,
    /// Set or remove its time.
    Schedule,
    Remove,
    /// Into the Trash or into another session.
    MoveAway,
    /// Its time came.
    Due,
    ClearAll,
    SendAll,
    /// Changes the place of the draft and nothing else.
    Reorder,
}

/// What happens to a held draft then.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Held {
    Refused,
    /// Until the transfer ends.
    Waits,
    /// The command does its work on the other drafts.
    LeftOut,
    Allowed,
}

#[must_use]
pub const fn touch_held(touch: Touch) -> Held {
    match touch {
        Touch::Edit | Touch::Send | Touch::Schedule | Touch::Remove | Touch::MoveAway => {
            Held::Refused
        }
        Touch::Due => Held::Waits,
        Touch::ClearAll | Touch::SendAll => Held::LeftOut,
        Touch::Reorder => Held::Allowed,
    }
}
