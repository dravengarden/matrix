//! Drafts that come from another owner, or go to one: the Trash of the library
//! or another session. [`transfer`] has the rule for the answers.

use serde::{Deserialize, Serialize};

use super::super::{
    Rules as _,
    transfer::{self, Direction, Move, Row, Transfer},
};
use super::items::position;
use super::{Command, Effect, Event, Item, New, Origin, Refusal, Schedule, State, Turn};

type Done = Result<(), Refusal>;

/// A draft that nobody may touch until its transfer has ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldDraft {
    pub id: String,
    pub transfer: String,
    /// The session that is asked to take it. Nobody sees the draft here
    /// meanwhile. None: it came here, and its last owner has to hear of it.
    pub to: Option<String>,
}

/// What the other owner of a draft wants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Ask {
    /// Take this draft, and hold it until the end.
    Take {
        new: New,
        origin: Option<Origin>,
        schedule: Option<Schedule>,
    },
    /// Give this one away, if it still is what was copied.
    Give {
        /// Its message ID, or its item ID if it has none.
        draft: String,
        /// The item that was copied, and its time.
        id: String,
        schedule: Option<Schedule>,
        /// Whether the text is that of the copy. The caller compares.
        same_text: bool,
    },
    Answer,
    End,
}

/// How a transfer names a draft.
fn key<'a>(cmid: Option<&'a String>, id: &'a String) -> &'a str {
    cmid.unwrap_or(id)
}

impl State {
    /// Whether the draft waits for the end of a transfer.
    #[must_use]
    pub fn is_held(&self, id: &str) -> bool {
        self.held_drafts.iter().any(|held| held.id == id)
    }

    /// Whether another session is asked to take the draft.
    #[must_use]
    pub fn is_offered(&self, id: &str) -> bool {
        let offered = |held: &HeldDraft| held.id == id && held.to.is_some();
        self.held_drafts.iter().any(offered)
    }
}

impl Turn<'_> {
    pub(super) fn draft_moves(&mut self, command: Command) -> Done {
        match command {
            Command::Transfer {
                transfer,
                ask,
                known,
            } => self.transfer(transfer, known, ask),
            Command::OfferDraft { id, transfer, to } => self.offer(&id, transfer, to),
            Command::OfferEnded { transfer, moved } => {
                self.offer_ended(&transfer, moved);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub(super) fn refuse_held(&self, id: &str) -> Done {
        if self.s.is_held(id) {
            return Err(Refusal::Held);
        }
        Ok(())
    }

    fn row_to_take(&self, new: &New) -> Result<Row, Refusal> {
        if self.s.identity.managed || self.s.identity.automated {
            return Err(Refusal::Controlled);
        }
        let named = key(new.cmid.as_ref(), &new.id);
        let is = |item: &Item| item.id == new.id || key(item.cmid.as_ref(), &item.id) == named;
        let sent = self.s.sent.iter().map(|sent| &sent.item);
        let there = self.s.queue.iter().chain(&self.s.drafts).chain(sent);
        Ok(if there.into_iter().any(is) {
            Row::Present
        } else {
            Row::Absent
        })
    }

    fn row_to_give(
        &self,
        draft: &str,
        copied: (&str, Option<&Schedule>, bool),
    ) -> Result<Row, Refusal> {
        let is = |item: &&Item| item.id == draft || item.cmid.as_deref() == Some(draft);
        let Some(item) = self.s.drafts.iter().find(is) else {
            return Ok(Row::Absent);
        };
        if self.s.is_held(&item.id) {
            return Ok(Row::Held);
        }
        if self.s.is_steered(&item.id) {
            return Err(Refusal::Steered);
        }
        let time = |it: Option<&Schedule>| it.map(|it| (it.at_ms, it.delivery));
        let (id, schedule, same_text) = copied;
        let same = item.id == id && time(item.schedule.as_ref()) == time(schedule) && same_text;
        Ok(if same { Row::Present } else { Row::Changed })
    }

    /// `known` is what the session answered under this ID before.
    fn transfer(&mut self, id: String, known: transfer::State, ask: Ask) -> Done {
        let moves = |direction, draft: &str, row| {
            let draft = draft.to_owned();
            let trash = &self.s.trash;
            transfer::Command::Move {
                it: Move { direction, draft },
                trashed: trash.trashed.is_some() || trash.closing,
                reserved: trash.moving || self.s.reserved_by.is_some(),
                row,
            }
        };
        let command = match &ask {
            // Answered already, whatever the session has now.
            Ask::Take { .. } | Ask::Give { .. } if known.is_some() => transfer::Command::Ask,
            Ask::Take { new, .. } => {
                let row = self.row_to_take(new)?;
                moves(Direction::Take, key(new.cmid.as_ref(), &new.id), row)
            }
            Ask::Give {
                draft,
                id,
                schedule,
                same_text,
            } => {
                let row = self.row_to_give(draft, (id, schedule.as_ref(), *same_text))?;
                moves(Direction::Give, draft, row)
            }
            Ask::Answer => transfer::Command::Ask,
            Ask::End => transfer::Command::End,
        };
        let out = match Transfer::decide(&known, command, self.now) {
            Ok(out) => out,
            Err(never) => match never {},
        };
        for step in out.effects {
            match (step, &ask) {
                (
                    transfer::Effect::Add { .. },
                    Ask::Take {
                        new,
                        origin,
                        schedule,
                    },
                ) => {
                    self.take_over(&id, new, origin.clone(), schedule.clone());
                }
                (transfer::Effect::Remove { .. }, Ask::Give { id, .. }) => self.leaves(id),
                (transfer::Effect::Release { .. }, _) => self.let_go(&id),
                (transfer::Effect::Add { .. } | transfer::Effect::Remove { .. }, _) => {}
            }
        }
        if let Some(record) = out.state {
            if known.as_ref() != Some(&record) {
                let (transfer, record) = (id.clone(), record.clone());
                self.effects.push(Effect::Remember { transfer, record });
            }
            let answered = Event::TransferAnswered {
                transfer: id,
                record,
            };
            self.events.push(answered);
        }
        Ok(())
    }

    fn take_over(
        &mut self,
        transfer: &str,
        new: &New,
        origin: Option<Origin>,
        schedule: Option<Schedule>,
    ) {
        self.put(&new.id);
        if let Some(at_ms) = schedule.as_ref().map(|it| it.at_ms) {
            let id = new.id.clone();
            self.effects.push(Effect::Wake { id, at_ms });
        }
        self.s.held_drafts.push(HeldDraft {
            id: new.id.clone(),
            transfer: transfer.to_owned(),
            to: None,
        });
        self.s.drafts.push(Item {
            id: new.id.clone(),
            cmid: new.cmid.clone(),
            kind: new.kind,
            origin,
            by: None,
            schedule,
            request: None,
        });
    }

    fn leaves(&mut self, id: &str) {
        if let Some(at) = position(&self.s.drafts, id) {
            let item = self.take_draft(at);
            self.dropped(&item);
        }
    }

    fn let_go(&mut self, transfer: &str) {
        self.s.held_drafts.retain(|held| held.transfer != transfer);
        self.fire_deferred();
    }

    /// Ask the session `to` to take a draft. The answer comes with
    /// [`Self::offer_ended`].
    fn offer(&mut self, id: &str, transfer: String, to: String) -> Done {
        self.refuse_trashed()?;
        let at = position(&self.s.drafts, id).ok_or(Refusal::Missing)?;
        let id = self.s.drafts[at].id.clone();
        let same = |held: &HeldDraft| held.id == id && held.transfer == transfer;
        if self.s.held_drafts.iter().any(same) {
            return Ok(());
        }
        self.refuse_steered(&id)?;
        self.stop_editing(&id);
        let to = Some(to);
        self.s.held_drafts.push(HeldDraft { id, transfer, to });
        Ok(())
    }

    /// The other session has the draft, or certainly never gets it. Also in the
    /// Trash, or the draft would be there twice.
    fn offer_ended(&mut self, transfer: &str, moved: bool) {
        let mut held = self.s.held_drafts.iter();
        let Some(held) = held.find(|held| held.transfer == transfer && held.to.is_some()) else {
            return;
        };
        if moved {
            let id = held.id.clone();
            self.leaves(&id);
        } else {
            self.let_go(transfer);
        }
    }
}
