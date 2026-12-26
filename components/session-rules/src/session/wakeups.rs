//! The one wakeup that the agent asked for: a message to itself, later. It is
//! no draft: no client sees it, and the latest one replaces the one before.

use serde::{Deserialize, Serialize};

use super::super::schedule;
use super::{Command, Context, Effect, Event, Item, Kind, Origin, Refusal, Turn};

/// Its text is a row of its own, like that of an item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wakeup {
    /// The item that it becomes.
    pub id: String,
    pub at_ms: i64,
}

/// Where a worker asked for a wakeup: its epoch, and the event in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    pub epoch: String,
    pub seq: u64,
}

impl Wakeup {
    /// What it is as a draft that only a person sends.
    #[must_use]
    pub fn item(&self) -> Item {
        Item {
            id: self.id.clone(),
            cmid: None,
            kind: Kind::Prompt,
            origin: Some(Origin::controller("schedule")),
            by: None,
            schedule: None,
            request: None,
        }
    }
}

type Done = Result<(), Refusal>;

impl Turn<'_> {
    pub(super) fn wakes_up(&mut self, command: Command) -> Done {
        match command {
            Command::ArmWakeup { id, at_ms, asked } => self.arm_wakeup(id, at_ms, asked),
            Command::WakeupDue { id, at_ms, cmid } => {
                self.wakeup_due(&id, at_ms, cmid);
                Ok(())
            }
            Command::RetireWakeup { id, at_ms } => {
                if self.is_wakeup_due(&id, at_ms) {
                    self.drop_wakeup();
                    self.events.push(Event::WakeupRetired);
                }
                Ok(())
            }
            Command::HumanTurn => {
                self.s.unattended = 0;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Also while a move into the Trash is only reserved: its end decides.
    fn arm_wakeup(&mut self, id: String, at_ms: i64, asked: Option<Asked>) -> Done {
        if self.s.trash.trashed.is_some() || self.s.trash.closing {
            return Err(Refusal::Trashed);
        }
        if let Some(asked) = asked {
            let heard = |last: &Asked| last.epoch == asked.epoch && last.seq >= asked.seq;
            if self.s.asked.as_ref().is_some_and(heard) {
                return Ok(());
            }
            self.s.asked = Some(asked);
        }
        self.drop_wakeup();
        self.put(&id);
        self.s.wakeup = Some(Wakeup { id, at_ms });
        self.effects.push(Effect::WakeUp { at_ms });
        Ok(())
    }

    fn drop_wakeup(&mut self) {
        if let Some(Wakeup { id, .. }) = self.s.wakeup.take() {
            self.effects.push(Effect::Drop { id });
        }
    }

    /// Whether this is the wakeup that is held, and it is this session's to end.
    fn is_wakeup_due(&self, id: &str, at_ms: i64) -> bool {
        let due = |held: &Wakeup| held.id == id && held.at_ms == at_ms;
        // One that a handoff took over is the other session's to settle.
        self.s.wakeup.as_ref().is_some_and(due)
            && self.refuse_trashed().is_ok()
            && self.facts.context != Context::TakenOver
    }

    /// Its time has come. It stays on record while the session is on its way to
    /// the Trash or waits for a person; whoever ends that arms it again.
    fn wakeup_due(&mut self, id: &str, at_ms: i64, cmid: String) {
        if !self.is_wakeup_due(id, at_ms) {
            return;
        }
        let count = self.s.unattended.saturating_add(1);
        // Another controller owns the conversation and refuses the prompt.
        let foreign = self.s.identity.managed || self.s.identity.automated;
        if schedule::unattended(self.s.unattended).is_none() || foreign {
            self.s.unattended = count;
            self.drop_wakeup();
            return;
        }
        if self.accepted(&cmid) {
            self.s.unattended = count;
            self.drop_wakeup();
            self.events.push(Event::Duplicate { cmid });
            return;
        }
        if !self.starts_unasked(Kind::Timer, Some(&cmid), false) {
            return;
        }
        let Some(held) = self.s.wakeup.take() else {
            return;
        };
        self.s.unattended = count;
        let by = Origin::controller("schedule");
        let item = Item {
            cmid: Some(cmid),
            kind: Kind::Timer,
            by: Some(by.clone()),
            ..held.item()
        };
        self.place(item, by, false, false, false);
    }

    /// The same as for the drafts in `wake_due`.
    pub(super) fn wakeup_is_due_again(&mut self) {
        let now = self.now.unix_ms();
        if let Some(at_ms) = (self.s.wakeup.as_ref()).map(|held| held.at_ms)
            && at_ms <= now
        {
            self.effects.push(Effect::WakeUp { at_ms });
        }
    }

    /// One that came due in the Trash becomes a draft. Whether there was one.
    pub(super) fn keep_missed_wakeup(&mut self) -> bool {
        let missed = |held: &mut Wakeup| schedule::missed(held.at_ms, self.now);
        if self.facts.context == Context::TakenOver {
            return false;
        }
        let Some(held) = self.s.wakeup.take_if(missed) else {
            return false;
        };
        self.s.drafts.push(held.item());
        true
    }
}
