//! A request to send a row now that has to wait.
//!
//! The row keeps the request, at the head only, together with the client
//! command that made it. When the request ends (sent, displaced or removed)
//! the command leaves a receipt, so a client that lost the reply and repeats
//! the command sends nothing twice.

mod receipts;
mod wait;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Never, Now, Outcome, Rules};
pub use receipts::{CLOCK_SKEW_MS, MAX_COMMAND_BYTES, MAX_RECEIPTS, REPLAY_HORIZON_MS, Receipts};
pub use wait::{
    FOR_PERSON_FIELD, Head, NOT_STORED, RETRY_FIELD, TARGET_REASON, awaits_target, for_person,
    is_not_stored, next_wait, retires, returned_dispatch, without_legacy,
};

/// The request a row carries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// The client command that made it, when it named one.
    pub command: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// The command the head carried at the last queue write. Once no row
    /// carries it, it ended.
    pub held: Option<String>,
    /// The message id a request left under, and its command: if the prompt
    /// comes back, the row gets the command back.
    pub dispatched: Option<(String, String)>,
    /// A dispatch ended a command. Its receipt is written after the queue
    /// that lost the row, so a crash in between leaves it replayable.
    pub receipt_last: bool,
    /// The session waits for its execution Machine.
    pub awaits_target: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// The queue is about to be stored: the commands of rows that lost their
    /// request, and the one the head carries.
    QueueChanged {
        displaced: Vec<String>,
        head: Option<String>,
    },
    /// The head left as `cmid`, on the request of `command`.
    Dispatched {
        cmid: String,
        command: Option<String>,
    },
    /// The prompt `cmid` is queued again. `first` when it is the head,
    /// `requested` when it left on request.
    Returned {
        cmid: Option<String>,
        first: bool,
        requested: bool,
        /// The row already carries a request of its own.
        occupied: bool,
    },
    ReceiptsWritten,
    WaitChanged {
        awaits_target: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// The returned row carries this request again.
    Restored { request: Request },
}

/// What happens to the receipts, in this order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Effect {
    /// The command ended: remember it.
    End { command: String },
    /// It waits again: forget that it ended.
    Reopen { command: String },
}

pub struct Requests;

impl Rules for Requests {
    const FAMILY: &'static str = "request";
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
        let mut outcome = Outcome::new(state.clone());
        let next = &mut outcome.state;
        let end = |command| Effect::End { command };
        match command {
            Command::QueueChanged { displaced, head } => {
                outcome.effects.extend(displaced.into_iter().map(end));
                let last = std::mem::replace(&mut next.held, head);
                if last != next.held {
                    outcome.effects.extend(last.map(end));
                }
            }
            Command::Dispatched { cmid, command } => {
                next.dispatched = command.clone().map(|command| (cmid, command));
                next.receipt_last |= command.is_some();
                outcome.effects.extend(command.map(end));
            }
            Command::Returned {
                cmid,
                first,
                requested,
                occupied,
            } => {
                let command = next
                    .dispatched
                    .take_if(|(left, _)| cmid.as_ref() == Some(left))
                    .map(|(_, command)| command);
                if requested && first && !occupied {
                    let reopened = command.clone().map(|command| Effect::Reopen { command });
                    outcome.effects.extend(reopened);
                    let request = Request { command };
                    outcome.events.push(Event::Restored { request });
                }
            }
            Command::ReceiptsWritten => next.receipt_last = false,
            Command::WaitChanged { awaits_target } => next.awaits_target = awaits_target,
        }
        Ok(outcome)
    }
}

/// A stored row, as far as a restored request concerns it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub id: String,
    pub request: Option<Request>,
}

/// Rebuild the bookkeeping after a restart, and correct the rows' requests.
/// Returns whether a row changed, so that the queue is written with it.
#[must_use]
pub fn restore(
    receipts: &mut Receipts,
    wait: Option<&Value>,
    rows: &mut [Row],
    now: Now,
) -> (State, bool) {
    let mut corrected = false;
    // Receipts are written ahead of the queue that ended them: a head whose
    // command already ended lost that later queue write.
    if let Some(head) = rows.first_mut()
        && let Some(Request {
            command: Some(command),
        }) = &head.request
        && receipts.knows(command, now)
    {
        head.request = None;
        corrected = true;
    }
    // A wait stored before requests moved onto rows names its row: that head
    // takes the request back once. A command that already ended stays ended.
    if let Some(legacy) = wait::legacy(wait)
        && (legacy.command.as_ref()).is_none_or(|command| !receipts.knows(command, now))
    {
        let request = Request {
            command: legacy.command.clone(),
        };
        match rows.first_mut() {
            Some(head) if legacy.names(&head.id) && head.request.as_ref() == Some(&request) => {}
            Some(head) if legacy.names(&head.id) && head.request.is_none() => {
                head.request = Some(request);
                corrected = true;
            }
            _ => {
                if let Some(command) = legacy.command {
                    receipts.end(command, now);
                }
            }
        }
    }
    // Only the head carries a request; a displaced one ends here.
    for row in rows.iter_mut().skip(1) {
        if let Some(request) = row.request.take() {
            if let Some(command) = request.command {
                receipts.end(command, now);
            }
            corrected = true;
        }
    }
    let held = (rows.first())
        .and_then(|head| head.request.as_ref())
        .and_then(|request| request.command.clone());
    let state = State {
        held,
        awaits_target: wait.is_some_and(awaits_target),
        ..State::default()
    };
    (state, corrected)
}
