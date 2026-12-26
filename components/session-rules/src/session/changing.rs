//! What waits in a session goes to the session that takes over from it, and
//! comes back if somebody takes that back.
//!
//! The source holds itself for the change. The destination stores everything in
//! one commit, with its answer, and that decides ([`transfer`]). Then the source
//! gives its items away or goes on with them.

use serde::{Deserialize, Serialize};

use super::super::{
    Rules as _, Status, transfer,
    transfer::{Direction, Move, Row, Transfer},
    trash,
};
use super::items::position;
use super::{
    Command, Effect, Event, Item, Kind, New, Origin, Refusal, Release, State, Steered, Turn,
};

type Done = Result<(), Refusal>;

/// With this begins the name of a change, which holds the session in
/// [`State::reserved_by`].
pub const CHANGE: &str = "change/";

/// A change may be taken back only while nothing else happened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Back {
    /// The message ID of the first message.
    pub message: String,
    /// The items that came with it.
    pub carried: Vec<String>,
}

/// The first message for the new agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub new: New,
    pub origin: Option<Origin>,
    pub by: Origin,
}

/// Everything that goes over.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Load {
    /// None on the way back: the message returns to its author.
    pub message: Option<Message>,
    pub queue: Vec<Item>,
    pub drafts: Vec<Item>,
}

impl Load {
    /// Whether anything of it leaves without a person.
    #[must_use]
    pub fn has_automatic(&self) -> bool {
        let owner = |it: &Message| it.by.is_owner() && it.origin == Some(it.by.clone());
        self.message.as_ref().is_some_and(|it| !owner(it))
            || self.queue.iter().any(|item| !item.is_persons())
            || self.drafts.iter().any(|item| item.schedule.is_some())
    }
}

/// The queued item whose text the message has, and whether it still has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Consumed<'a> {
    pub id: &'a str,
    pub same_text: bool,
}

/// A notice stays with the session that has to hear it. Its own rules move it.
const fn stays(item: &Item) -> bool {
    matches!(item.kind, Kind::Notice)
}

impl State {
    /// The change that holds the session.
    #[must_use]
    pub fn change(&self) -> Option<&str> {
        (self.reserved_by.as_deref()).filter(|name| name.starts_with(CHANGE))
    }

    fn goes(&self, item: &Item, change: &str) -> bool {
        let held = |held: &Steered| held.id == item.id && held.operation == change;
        self.steered.iter().any(held)
    }

    /// What goes over with `change`, for `by`. The pause never does: what waited
    /// for it becomes a draft, except on the way `back`. The message is not one of
    /// the items.
    #[must_use]
    pub fn load(
        &self,
        change: &str,
        by: &Origin,
        back: bool,
        consumed: Option<Consumed<'_>>,
    ) -> Load {
        let draft = |item: &Item| {
            let mut item = item.clone();
            if !by.is_owner() {
                if item.origin.as_ref() != Some(by) {
                    item.cmid = None;
                }
                item.origin = Some(by.clone());
            }
            item.by = None;
            item.request = None;
            item
        };
        let mut load = Load::default();
        let goes = |item: &&Item| self.goes(item, change);
        load.drafts = self.drafts.iter().filter(goes).map(draft).collect();
        for item in self.queue.iter().filter(goes) {
            let same = |it: &Consumed<'_>| it.id == item.id;
            match consumed.filter(same) {
                Some(it) if it.same_text => {}
                // Somebody has edited it since.
                Some(_) => load.drafts.push(draft(item)),
                None if self.paused && !back => load.drafts.push(draft(item)),
                None => load.queue.push(Item {
                    request: None,
                    ..item.clone()
                }),
            }
        }
        load
    }
}

impl Turn<'_> {
    pub(super) fn changes_hands(&mut self, command: Command) -> Done {
        match command {
            Command::HandOver { change, back } => self.hand_over(change, back.as_ref()),
            Command::TakeOver {
                change,
                load,
                known,
            } => self.take_load(change, *load, known),
            Command::HandedOver { change, moved } => self.handed_over(&change, moved),
            _ => Ok(()),
        }
    }

    /// Hold the session. The same change may ask again.
    fn hand_over(&mut self, change: String, back: Option<&Back>) -> Done {
        if self.s.change() == Some(&change) {
            return Ok(());
        }
        let changing = || Refusal::Stays(trash::Refusal::Changing);
        if !change.starts_with(CHANGE) || self.s.reserved_by.is_some() {
            return Err(changing());
        }
        // The new session may be in the Trash when somebody takes its messages back.
        // One that is being deleted keeps them.
        if back.is_none() || self.s.trash.moving {
            self.refuse_trashed()?;
        }
        if self.s.identity.managed {
            return Err(Refusal::Controlled);
        }
        let starts = self.s.status == Status::Starting && back.is_none();
        if starts || self.s.status == Status::Busy || !self.s.gate(false).free {
            return Err(Refusal::NotIdle);
        }
        let used = self.s.delivery_hold.is_some() || !self.s.steered.is_empty();
        if used {
            return Err(Refusal::Steered);
        }
        if !self.s.held_drafts.is_empty() {
            return Err(Refusal::Held);
        }
        if let Some(back) = back {
            self.only_waits(back)?;
        }
        let standing = trash::Standing {
            status: self.s.status,
            changing: self.s.gate(false).changing(),
            orchestrated: false,
            system: false,
            in_flight: false,
            background: self.s.has_work(),
        };
        self.reserve(change.clone(), standing)?;
        let all = self.s.queue.iter().chain(&self.s.drafts);
        let held = all.filter(|item| !stays(item)).map(|item| Steered {
            id: item.id.clone(),
            operation: change.clone(),
            cancelled: false,
            shown: false,
        });
        self.s.steered = held.collect();
        Ok(())
    }

    /// The message still waits, and nothing that did not come with it.
    fn only_waits(&self, back: &Back) -> Done {
        let is = |item: &Item| item.cmid.as_ref() == Some(&back.message);
        let mut queue = self.s.queue.iter();
        let known = |item: &Item| is(item) || stays(item) || back.carried.contains(&item.id);
        if !self.s.queue.iter().any(is) || !queue.all(known) {
            return Err(Refusal::NotCurrent);
        }
        Ok(())
    }

    fn take_load(&mut self, change: String, load: Load, known: transfer::State) -> Done {
        if known.is_none() {
            if self.s.identity.managed {
                return Err(Refusal::Controlled);
            }
            let used = |it: &Message| it.new.cmid.as_deref().is_none_or(|id| self.accepted(id));
            if load.message.as_ref().is_some_and(used) {
                return Err(Refusal::IdInUse);
            }
        }
        let trash = &self.s.trash;
        let it = Move {
            direction: Direction::Take,
            draft: change.clone(),
        };
        let command = transfer::Command::Move {
            it,
            trashed: trash.trashed.is_some() || trash.closing,
            reserved: trash.moving || self.s.reserved_by.is_some(),
            row: Row::Absent,
        };
        let out = match Transfer::decide(&known, command, self.now) {
            Ok(out) => out,
            Err(never) => match never {},
        };
        let Some(record) = out.state else {
            return Ok(());
        };
        if !out.effects.is_empty() {
            self.unpack(load)?;
        }
        if known.as_ref() != Some(&record) {
            let (transfer, record) = (change.clone(), record.clone());
            self.effects.push(Effect::Remember { transfer, record });
        }
        let transfer = change;
        self.events
            .push(Event::TransferAnswered { transfer, record });
        Ok(())
    }

    /// The message goes first, and the other prompts wait for its turn.
    fn unpack(&mut self, load: Load) -> Done {
        let Load {
            message,
            queue,
            drafts,
        } = load;
        // It leaves at once only while nothing else waits.
        if let Some(Message { new, origin, by }) = message {
            self.submit(new, origin, by, true, false)?;
        }
        for item in queue {
            let item = self.comes(item)?;
            self.s.queue.push(item);
        }
        for item in drafts {
            let item = self.comes(item)?;
            if let Some(at_ms) = item.schedule.as_ref().map(|it| it.at_ms) {
                let id = item.id.clone();
                self.effects.push(Effect::Wake { id, at_ms });
            }
            self.s.drafts.push(item);
        }
        self.drain_automatic();
        Ok(())
    }

    /// Every item gets in, or the change is refused: the source gives away what it
    /// had. Clients name their messages, so the name of an item can be taken here,
    /// also by the first message. The item loses its name then.
    fn comes(&mut self, mut item: Item) -> Result<Item, Refusal> {
        let sent = self.s.sent.iter().map(|sent| &sent.item);
        let mut all = self.s.queue.iter().chain(&self.s.drafts).chain(sent);
        if all.clone().any(|it| it.id == item.id) {
            return Err(Refusal::IdInUse);
        }
        if item.cmid.is_some() && all.any(|it| it.cmid == item.cmid) {
            item.cmid = None;
        }
        self.put(&item.id);
        Ok(item)
    }

    /// The other session has the items, or certainly never gets them.
    fn handed_over(&mut self, change: &str, moved: bool) -> Done {
        if self.s.change() != Some(change) {
            return Ok(());
        }
        let held = std::mem::take(&mut self.s.steered);
        for held in &held {
            if !moved {
                if held.shown {
                    self.park(&held.id);
                }
            } else if let Some(at) = position(&self.s.queue, &held.id) {
                self.take_queued(at);
            } else if let Some(at) = position(&self.s.drafts, &held.id) {
                let item = self.take_draft(at);
                self.dropped(&item);
            }
        }
        self.release(change, Release::GiveUp)?;
        self.settle_requests();
        self.drain_automatic();
        self.fire_deferred();
        Ok(())
    }
}
