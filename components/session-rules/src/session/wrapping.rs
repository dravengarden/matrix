//! Wrap-up: a person asks the agent to come to an end, because this message of
//! theirs is next. The row goes to the front, and nothing is stopped. Whether the
//! agent is told so is no matter of these rules: without it the message waits for
//! the end of the turn.

use serde::{Deserialize, Serialize};

use super::items::position;
use super::{Command, Origin, Turn};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    Paused,
    /// Only a person asks, and only for a message that they wrote.
    NotOwner,
    /// Some row is open in an editor, or this one is in that of somebody else.
    Editing,
}

impl Refusal {
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Paused => "Queue is paused",
            Self::NotOwner => "Only your own messages can request wrap-up",
            Self::Editing => "Finish editing queued message first",
        }
    }
}

impl Turn<'_> {
    pub(super) fn wraps_up(&mut self, command: Command) -> Result<(), super::Refusal> {
        match command {
            Command::WrapUp {
                id,
                cmid,
                by,
                token,
            } => self.wrap_up(&id, cmid, by, token.as_deref()),
            _ => Ok(()),
        }
    }

    /// `cmid` is the new message ID of a draft, and `token` that of the editor in
    /// which the person has this row open.
    fn wrap_up(
        &mut self,
        id: &str,
        cmid: Option<String>,
        by: Origin,
        token: Option<&str>,
    ) -> Result<(), super::Refusal> {
        let refused = |refusal| Err(super::Refusal::WrapUp(refusal));
        if self.s.identity.managed || self.s.identity.automated {
            return Err(super::Refusal::Controlled);
        }
        self.refuse_trashed()?;
        if self.s.is_paused() {
            return refused(Refusal::Paused);
        }
        self.refuse_steered(id)?;
        let queued = position(&self.s.queue, id);
        let item = match queued {
            Some(at) => &self.s.queue[at],
            None => &self.s.drafts[position(&self.s.drafts, id).ok_or(super::Refusal::Missing)?],
        };
        if !by.is_owner() || !item.origin.as_ref().is_some_and(Origin::is_owner) {
            return refused(Refusal::NotOwner);
        }
        if let Some(open) = &self.s.editing {
            let own = open.id == id && open.token.is_some() && open.token.as_deref() == token;
            if !own {
                return refused(Refusal::Editing);
            }
        }
        let Some(at) = queued else {
            self.send_draft(id, cmid, true, by)?;
            self.s.editing = None;
            return Ok(());
        };
        self.s.editing = None;
        let mut item = self.s.queue.remove(at);
        item.by = Some(by.clone());
        // A stopped worker is not started for it, and what waited first with a
        // request keeps that if this message leaves before it.
        let allowed = self.facts.context.allows(item.cmid.as_deref());
        if self.facts.open && allowed && self.s.gate(self.facts.unread).ready(false) {
            item.request = None;
            self.send(item, by, true);
        } else {
            self.s.queue.insert(0, item);
        }
        self.settle_requests();
        self.owner_turn();
        Ok(())
    }
}
