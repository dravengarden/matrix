//! Messages for the running turn: one that joins it, and one that ends it and
//! takes the next turn.

use super::super::{queue, request};
use super::items::position;
use super::{Command, Item, New, Origin, Refusal, Turn};

type Done = Result<(), Refusal>;

impl Turn<'_> {
    pub(super) fn joins_the_turn(&mut self, command: Command) -> Done {
        match command {
            Command::HoldDelivery { operation } => self.hold_delivery(operation),
            Command::ReleaseDelivery {
                operation,
                by_person,
            } => self.release_delivery(&operation, by_person),
            Command::ReplaceTurn { new, by } => self.replace_turn(new, by),
            Command::Steer {
                id: Some(id),
                operation,
            } => self.steer_item(&id, operation),
            Command::Steer {
                id: None,
                operation,
            } => self.steer_new(&operation),
            Command::Steered {
                operation,
                delivered,
            } => self.steer_ended(&operation, delivered),
            _ => Ok(()),
        }
    }

    /// A message ID that names no other prompt of this session.
    fn unused(&self, cmid: &str) -> Done {
        if self.accepted(cmid) {
            return Err(Refusal::IdInUse);
        }
        Ok(())
    }

    /// A message of its own joins the turn. No row stands for it, so only its
    /// message ID is taken.
    fn steer_new(&self, operation: &str) -> Done {
        self.refuse_trashed()?;
        self.unused(operation)
    }

    /// An item joins the turn. It may do so under its own message ID.
    fn steer_item(&mut self, id: &str, operation: String) -> Done {
        let own = |items: &[Item]| {
            let at = position(items, id);
            at.is_some_and(|at| items[at].cmid.as_ref() == Some(&operation))
        };
        if !own(&self.s.queue) && !own(&self.s.drafts) {
            self.unused(&operation)?;
        }
        self.steer(id, operation)
    }

    /// Nothing else leaves until the message of `operation` did, or it is
    /// released.
    fn hold_delivery(&mut self, operation: String) -> Done {
        self.refuse_trashed()?;
        if self.s.identity.managed || self.s.identity.automated {
            return Err(Refusal::Controlled);
        }
        match &self.s.delivery_hold {
            Some(held) if *held == operation && self.s.unresolved.is_none() => return Ok(()),
            Some(_) => return Err(Refusal::Steered),
            None => self.unused(&operation)?,
        }
        self.s.delivery_hold = Some(operation);
        Ok(())
    }

    /// Only the operation that holds the queue releases it.
    fn release_delivery(&mut self, operation: &str, by_person: bool) -> Done {
        if (self.s.delivery_hold.as_deref()).is_some_and(|held| held != operation) {
            return Err(Refusal::NotCurrent);
        }
        if self.s.unresolved.is_some() && !by_person {
            return Err(Refusal::NotCurrent);
        }
        // After a restore what waits may have been sent, so the release sends nothing.
        if operation.starts_with("restore:") {
            self.wait_for_person();
        }
        self.s.delivery_hold = None;
        if let Some(row) = self.s.unresolved.take().and_then(|of| of.row) {
            self.park(&row);
        }
        self.drain_automatic();
        Ok(())
    }

    /// The turn is over, and the message that ended it takes the next one, also
    /// through a pause. It is refused, and the hold stays, until the session
    /// has heard that the turn ended.
    fn replace_turn(&mut self, new: New, by: Origin) -> Done {
        let owns = self.s.delivery_hold.is_some() && self.s.delivery_hold == new.cmid;
        if !owns || self.s.unresolved.is_some() {
            return Err(Refusal::NotCurrent);
        }
        self.refuse_trashed()?;
        self.passes_pause(&by)?;
        let gate = self.s.gate(self.facts.unread);
        let context = || self.facts.context.allows(new.cmid.as_deref());
        if !queue::interrupts(gate, owns, context) {
            return Err(Refusal::NotIdle);
        }
        self.s.delivery_hold = None;
        let id = new.id.clone();
        self.submit_first(new, Some(by.clone()), by, true)?;
        // Without a way to the worker it is first in the queue, still asked for.
        if let Some(head) = self.s.queue.first_mut()
            && head.id == id
        {
            head.request = Some(request::Request { command: None });
        }
        // The message may have been taken before.
        self.drain_automatic();
        Ok(())
    }
}
