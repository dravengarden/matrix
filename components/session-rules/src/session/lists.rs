//! Edits of the queue and the drafts.

use super::super::{queue, schedule};
use super::changing::CHANGE;
use super::items::{Steered, has_cmid, position, reorder};
use super::{
    Delivery, Editor, Effect, Event, Item, Kind, New, Origin, Refusal, Schedule, Sent, Stage, Text,
    Turn,
};

type Done = Result<(), Refusal>;

impl Turn<'_> {
    pub(super) fn put(&mut self, id: &str) {
        self.effects.push(Effect::Put { id: id.to_owned() });
    }

    pub(super) fn dropped(&mut self, item: &Item) {
        self.effects.push(Effect::Drop {
            id: item.id.clone(),
        });
    }

    pub(super) fn stop_editing(&mut self, id: &str) {
        self.s.editing.take_if(|editor| editor.id == id);
    }

    pub(super) fn refuse(&self, edit: queue::Edit, id: Option<&str>) -> Done {
        // The third thing an edit respects comes with the handoff, which this
        // module does not know yet.
        let respects = edit.respects();
        if respects.trash {
            self.refuse_trashed()?;
        }
        match id.filter(|_| respects.steered) {
            Some(id) => self.refuse_steered(id),
            None => Ok(()),
        }
    }

    pub(super) fn refuse_steered(&self, id: &str) -> Done {
        self.refuse_held(id)?;
        if self.s.is_steered(id) {
            return Err(Refusal::Steered);
        }
        Ok(())
    }

    /// Whether a message was made of this item that may have reached the agent.
    fn is_unresolved(&self, id: &str) -> bool {
        let row = self.s.unresolved.as_ref().and_then(|of| of.row.as_ref());
        row.is_some_and(|row| row == id)
    }

    /// Hold an item for `operation`, so that neither the queue, a timer nor an
    /// edit takes it meanwhile.
    pub(super) fn steer(&mut self, id: &str, operation: String) -> Done {
        self.refuse_trashed()?;
        self.refuse_held(id)?;
        if self.is_unresolved(id) {
            return Err(Refusal::Steered);
        }
        let other = |held: &Steered| held.id == id && held.operation != operation;
        if self.s.steered.iter().any(other) {
            return Err(Refusal::Steered);
        }
        // Its first row may still reach the agent, and keeps a cancel.
        let used = |held: &Steered| held.id != id && held.operation == operation;
        if self.s.steered.iter().any(used) {
            return Err(Refusal::IdInUse);
        }
        let known = |items: &[Item]| position(items, id).is_some();
        if !known(&self.s.queue) && !known(&self.s.drafts) {
            return Err(Refusal::Missing);
        }
        let same = |held: &&Steered| held.id == id;
        let before = self.s.steered.iter().find(same);
        let (cancelled, shown) = before.map_or((false, false), |it| (it.cancelled, it.shown));
        self.s.steered.retain(|held| held.operation != operation);
        self.s.steered.push(Steered {
            id: id.to_owned(),
            operation,
            cancelled,
            shown,
        });
        Ok(())
    }

    pub(super) fn steer_ended(&mut self, operation: &str, delivered: bool) -> Done {
        let found = |held: &Steered| held.operation == operation && !self.is_unresolved(&held.id);
        let at = self.s.steered.iter().position(found);
        let steered = self.s.steered.remove(at.ok_or(Refusal::NotCurrent)?);
        let (id, cancelled) = (steered.id, steered.cancelled);
        let queued = position(&self.s.queue, &id);
        if delivered {
            if let Some(at) = queued {
                self.left.joined.extend(self.s.queue[at].cmid.clone());
                self.take_queued(at);
            } else if let Some(at) = position(&self.s.drafts, &id) {
                let item = self.take_draft(at);
                self.dropped(&item);
            }
        } else if queued.is_some() && steered.shown {
            self.park(&id);
        } else if let Some(at) = queued.filter(|_| cancelled) {
            let cmid = self.s.queue[at].cmid.clone();
            self.take_queued(at);
            self.cancelled(cmid);
        }
        if queued.is_some() {
            self.settle_requests();
            self.drain_automatic();
        }
        if !delivered {
            self.fire_deferred();
        }
        Ok(())
    }

    /// The text of this item may have reached the agent: only a person sends it now.
    pub(super) fn park(&mut self, id: &str) {
        let cancelled = |held: &Steered| held.id == id && held.cancelled;
        let cancelled = self.s.steered.iter().any(cancelled);
        let item = if let Some(at) = position(&self.s.queue, id) {
            let item = self.s.queue.remove(at);
            self.settle_notice(&item);
            self.stop_editing(id);
            self.s.steered.retain(|held| held.id != id);
            item
        } else if let Some(at) = position(&self.s.drafts, id) {
            self.take_draft(at)
        } else {
            return;
        };
        let cmid = item.cmid.clone().filter(|_| cancelled);
        (self.events).extend(cmid.map(|cmid| Event::CancelUncertain { cmid }));
        self.s.drafts.push(Item {
            kind: Kind::Recovery,
            by: None,
            schedule: None,
            request: None,
            ..item
        });
        self.events.push(Event::Parked { id: id.to_owned() });
        self.settle_requests();
    }

    pub(super) fn settle_notice(&mut self, item: &Item) -> bool {
        let notice = item.cmid.clone().filter(|_| item.kind == Kind::Notice);
        let settled = notice.is_some();
        self.events
            .extend(notice.map(|cmid| Event::NoticeSettled { cmid }));
        settled
    }

    /// Take a queued item out for good.
    pub(super) fn take_queued(&mut self, at: usize) {
        let item = self.s.queue.remove(at);
        self.settle_notice(&item);
        self.stop_editing(&item.id);
        self.s.steered.retain(|held| held.id != item.id);
        self.dropped(&item);
    }

    pub(super) fn remove_queued(&mut self, id: &str) -> Done {
        self.refuse(queue::Edit::Remove, Some(id))?;
        let at = position(&self.s.queue, id).ok_or(Refusal::Missing)?;
        self.take_queued(at);
        self.drain_automatic();
        Ok(())
    }

    pub(super) fn cancel_queued(&mut self, cmid: &str) -> Done {
        let found = |item: &Item| item.cmid.as_deref() == Some(cmid);
        let at = self.s.queue.iter().position(found);
        let Some(at) = at else {
            return self.cancel_sent(cmid);
        };
        self.refuse(queue::Edit::Cancel, None)?;
        let item = &self.s.queue[at];
        let (id, prompt) = (&item.id, item.kind == Kind::Prompt);
        if prompt && self.is_unresolved(id) {
            return Err(Refusal::TooLate);
        }
        if let Some(held) = self.s.steered.iter_mut().find(|held| held.id == *id) {
            // What another session may have by now cannot be taken back here.
            if !prompt || held.operation.starts_with(CHANGE) {
                return Err(Refusal::Steered);
            }
            held.cancelled = true;
            let cmid = cmid.to_owned();
            self.events.push(Event::CancelNoted { cmid });
            return Ok(());
        }
        self.take_queued(at);
        self.drain_automatic();
        Ok(())
    }

    /// The prompt is on its way and cannot be taken back there, but it may come
    /// back unsent.
    fn cancel_sent(&mut self, cmid: &str) -> Done {
        let this = |sent: &&mut Sent| sent.item.cmid.as_deref() == Some(cmid);
        let sent = self.s.sent.as_mut().filter(this).ok_or(Refusal::Missing)?;
        match sent.stage {
            _ if sent.item.kind != Kind::Prompt => Err(Refusal::Missing),
            Stage::Delivered => Err(Refusal::Missing),
            Stage::Unconfirmed => Err(Refusal::TooLate),
            Stage::Leaving => {
                sent.cancelled = true;
                let cmid = cmid.to_owned();
                self.events.push(Event::CancelNoted { cmid });
                Ok(())
            }
        }
    }

    pub(super) fn cancelled(&mut self, cmid: Option<String>) {
        (self.events).extend(cmid.map(|cmid| Event::Cancelled { cmid }));
    }

    pub(super) fn edit_queued(&mut self, id: &str, text: Text, by: Origin) -> Done {
        self.refuse(queue::Edit::Rewrite, Some(id))?;
        let at = position(&self.s.queue, id).ok_or(Refusal::Missing)?;
        if text == Text::Empty {
            self.take_queued(at);
        } else {
            let before = self.s.queue[at].clone();
            let settled = self.settle_notice(&before);
            let item = &mut self.s.queue[at];
            // Another author's text is another prompt. A timer stays one, so
            // that it still waits after a failed automatic start.
            let foreign = item.origin.as_ref() != Some(&by) || item.by.as_ref() != Some(&by);
            if settled || (foreign && item.kind != Kind::Timer) {
                item.detach();
                // Nothing tries to send another prompt by itself.
                self.s.came_back.take_if(|back| back.id == id);
            }
            let item = &mut self.s.queue[at];
            item.origin = Some(by.clone());
            item.by = Some(by);
            self.put(id);
        }
        self.drain_automatic();
        Ok(())
    }

    /// The first item that neither a steer nor a transfer holds.
    fn first_free(&self, items: &[Item]) -> Option<usize> {
        let free = |item: &Item| !self.s.is_steered(&item.id) && !self.s.is_held(&item.id);
        items.iter().position(free)
    }

    pub(super) fn clear_queue(&mut self) -> Done {
        self.refuse(queue::Edit::ClearAll, None)?;
        while let Some(at) = self.first_free(&self.s.queue) {
            self.take_queued(at);
        }
        // An editor of a scheduled draft or a steered row stays.
        let (queue, drafts) = (&self.s.queue, &self.s.drafts);
        self.s.editing.take_if(|editor| {
            position(drafts, &editor.id).is_none() && position(queue, &editor.id).is_none()
        });
        Ok(())
    }

    pub(super) fn reorder_queue(&mut self, order: &[String]) -> Done {
        self.refuse(queue::Edit::Reorder, None)?;
        reorder(&mut self.s.queue, order);
        self.settle_requests();
        self.drain_automatic();
        Ok(())
    }

    pub(super) fn queued_to_draft(&mut self, id: &str, by: Origin) -> Done {
        self.refuse(queue::Edit::MoveToDrafts, Some(id))?;
        let at = position(&self.s.queue, id).ok_or(Refusal::Missing)?;
        let mut item = self.s.queue.remove(at);
        if self.settle_notice(&item) {
            item.detach();
        }
        if !by.is_owner() {
            if item.origin.as_ref() != Some(&by) {
                item.detach();
            }
            item.origin = Some(by);
        }
        item.by = None;
        self.stop_editing(id);
        self.s.drafts.push(item);
        self.settle_requests();
        self.drain_automatic();
        Ok(())
    }

    fn new_draft(&mut self, new: New, by: Origin, schedule: Option<Schedule>) {
        self.put(&new.id);
        self.s.drafts.push(Item {
            id: new.id,
            cmid: new.cmid,
            kind: new.kind,
            origin: Some(by),
            by: None,
            schedule,
            request: None,
        });
    }

    pub(super) fn add_draft(&mut self, new: New, by: Origin) -> Done {
        if self.s.identity.automated {
            return Err(Refusal::Controlled);
        }
        self.refuse_trashed()?;
        if let Some(cmid) = new.cmid.clone()
            && has_cmid(&self.s.drafts, &cmid)
        {
            self.events.push(Event::Duplicate { cmid });
            return Ok(());
        }
        self.new_draft(new, by, None);
        Ok(())
    }

    pub(super) fn take_draft(&mut self, at: usize) -> Item {
        let item = self.s.drafts.remove(at);
        self.s.deferred.retain(|id| *id != item.id);
        self.s.steered.retain(|held| held.id != item.id);
        self.s.held_drafts.retain(|held| held.id != item.id);
        self.s.untouched.retain(|draft| draft.id != item.id);
        self.stop_editing(&item.id);
        item
    }

    pub(super) fn edit_draft(&mut self, id: &str, text: Text, by: Origin) -> Done {
        self.refuse_trashed()?;
        self.refuse_steered(id)?;
        let at = position(&self.s.drafts, id).ok_or(Refusal::Missing)?;
        if text == Text::Empty {
            let item = self.take_draft(at);
            self.dropped(&item);
            return Ok(());
        }
        self.s.untouched.retain(|draft| draft.id != id);
        let item = &mut self.s.drafts[at];
        if item.origin.as_ref() != Some(&by) && item.kind != Kind::Recovery {
            item.detach();
        }
        item.origin = Some(by);
        item.by = None;
        self.put(id);
        Ok(())
    }

    pub(super) fn remove_draft(&mut self, id: &str) -> Done {
        self.refuse_trashed()?;
        self.refuse_held(id)?;
        let at = position(&self.s.drafts, id).ok_or(Refusal::Missing)?;
        let item = self.take_draft(at);
        self.dropped(&item);
        Ok(())
    }

    pub(super) fn clear_drafts(&mut self) -> Done {
        self.refuse_trashed()?;
        while let Some(at) = self.first_free(&self.s.drafts) {
            let item = self.take_draft(at);
            self.dropped(&item);
        }
        Ok(())
    }

    pub(super) fn reorder_drafts(&mut self, order: &[String]) -> Done {
        self.refuse_trashed()?;
        reorder(&mut self.s.drafts, order);
        Ok(())
    }

    pub(super) fn schedule_draft(
        &mut self,
        id: Option<&str>,
        new: New,
        at_ms: i64,
        delivery: Delivery,
        by: Origin,
    ) -> Done {
        if self.s.identity.automated {
            return Err(Refusal::Controlled);
        }
        self.refuse_trashed()?;
        let schedule = Some(Schedule {
            at_ms,
            delivery,
            by: Some(by.clone()),
        });
        let named = id.and_then(|id| position(&self.s.drafts, id));
        let at = named.or_else(|| {
            let cmid = new.cmid.as_deref()?;
            let found = |item: &Item| item.cmid.as_deref() == Some(cmid);
            self.s.drafts.iter().position(found)
        });
        let id = if let Some(at) = at {
            self.refuse_steered(&self.s.drafts[at].id)?;
            let item = &mut self.s.drafts[at];
            if item.kind == Kind::Recovery {
                return Err(Refusal::Missing);
            }
            item.by = None;
            item.schedule = schedule;
            let id = item.id.clone();
            if new.text == Text::Given {
                item.origin = Some(by);
                self.put(&id);
            }
            self.s.deferred.retain(|deferred| *deferred != id);
            id
        } else {
            let id = new.id.clone();
            self.new_draft(new, by, schedule);
            id
        };
        self.effects.push(Effect::Wake { id, at_ms });
        Ok(())
    }

    pub(super) fn unschedule_draft(&mut self, id: &str) -> Done {
        self.refuse_trashed()?;
        self.refuse_steered(id)?;
        let at = position(&self.s.drafts, id).ok_or(Refusal::Missing)?;
        if self.s.drafts[at].schedule.take().is_none() {
            return Err(Refusal::Missing);
        }
        self.s.deferred.retain(|deferred| deferred != id);
        Ok(())
    }

    fn draft_facts(&self, id: &str) -> schedule::Draft {
        let draft = position(&self.s.drafts, id).map(|at| &self.s.drafts[at]);
        schedule::Draft {
            fire_at_ms: draft.and_then(|item| Some(item.schedule.as_ref()?.at_ms)),
            in_use: self.s.editing.as_ref().is_some_and(|open| open.id == id)
                || self.s.is_steered(id)
                || self.s.is_held(id),
        }
    }

    pub(super) fn draft_due(&mut self, id: &str, at_ms: Option<i64>) -> Done {
        if self.s.identity.managed || self.s.identity.automated {
            return Err(Refusal::Controlled);
        }
        self.refuse_trashed()?;
        let draft = self.draft_facts(id);
        let due = draft.due(at_ms, self.now);
        if due != schedule::DraftDue::Defer {
            self.s.deferred.retain(|deferred| deferred != id);
        } else if !self.s.deferred.iter().any(|deferred| deferred == id) {
            self.s.deferred.push(id.to_owned());
        }
        let at = position(&self.s.drafts, id);
        let (Some(at), schedule::DraftDue::Send) = (at, due) else {
            return Ok(());
        };
        let cmid = format!("{}{id}", self.s.identity.timer_prefix);
        if self.s.drafts[at].kind == Kind::Recovery || has_cmid(&self.s.queue, &cmid) {
            return Ok(());
        }
        if !self.starts_unasked(Kind::Timer, Some(&cmid), false) {
            return Ok(());
        }
        let mut item = self.take_draft(at);
        let schedule = item.schedule.take();
        let front = (schedule.as_ref()).is_some_and(|it| it.delivery == Delivery::Front);
        let by = match schedule.and_then(|it| it.by) {
            Some(Origin::Owner) => Origin::controller("schedule_owner"),
            Some(other) => other,
            None => Origin::controller("schedule_unverified"),
        };
        item.cmid = Some(cmid);
        item.kind = Kind::Timer;
        item.by = Some(by.clone());
        self.place(item, by, front, false, false);
        Ok(())
    }

    pub(super) fn send_draft(
        &mut self,
        id: &str,
        cmid: Option<String>,
        front: bool,
        by: Origin,
    ) -> Done {
        if self.s.identity.managed {
            return Err(Refusal::Controlled);
        }
        self.refuse_trashed()?;
        self.refuse_steered(id)?;
        let at = position(&self.s.drafts, id).ok_or(Refusal::Missing)?;
        let recovery = self.s.drafts[at].kind == Kind::Recovery;
        if recovery && (cmid.is_none() || cmid == self.s.drafts[at].cmid) {
            // Its own ID names the prompt that may have been sent.
            return Err(Refusal::IdInUse);
        }
        let new = cmid.is_some();
        let cmid = cmid.or_else(|| self.s.drafts[at].cmid.clone());
        if cmid.as_deref().is_some_and(|cmid| self.taken(cmid, at)) {
            return Err(Refusal::IdInUse);
        }
        if self.refuses_draft(at, cmid.as_deref(), front, &by) {
            return Err(Refusal::StartsFail);
        }
        if new {
            let draft = &mut self.s.drafts[at];
            let kind = std::mem::replace(&mut draft.kind, Kind::Prompt);
            if !by.is_owner() {
                let own = draft.cmid.clone();
                self.starts_unasked(kind, own.as_deref(), true);
            }
        }
        if self.activate(at, cmid, front, by) {
            self.owner_turn();
        }
        Ok(())
    }

    /// Whether another prompt than the draft at `at` has this message ID.
    fn taken(&self, cmid: &str, at: usize) -> bool {
        let other = |(i, item): (usize, &Item)| i != at && item.cmid.as_deref() == Some(cmid);
        self.facts.knows(cmid)
            || has_cmid(&self.s.queue, cmid)
            || self.s.drafts.iter().enumerate().any(other)
            || self.on_its_way(cmid)
    }

    pub(super) fn send_all_drafts(&mut self, by: &Origin) -> Done {
        if self.s.identity.managed || self.s.identity.automated {
            return Err(Refusal::Controlled);
        }
        self.refuse_trashed()?;
        let mut at = 0;
        let mut owner = false;
        while at < self.s.drafts.len() {
            let item = &self.s.drafts[at];
            let cmid = item.cmid.clone();
            if item.kind == Kind::Recovery
                || self.s.is_steered(&item.id)
                || self.s.is_held(&item.id)
                || cmid.as_deref().is_some_and(|cmid| self.taken(cmid, at))
                || self.refuses_draft(at, cmid.as_deref(), false, by)
            {
                at += 1;
                continue;
            }
            owner |= self.activate(at, cmid, false, by.clone());
        }
        // Only now: every draft goes ahead of the automatic prompts that wait.
        if owner {
            self.owner_turn();
        }
        Ok(())
    }

    /// Whether the owner sends words of their own. The caller says what follows.
    fn activate(&mut self, at: usize, cmid: Option<String>, front: bool, by: Origin) -> bool {
        let mut item = self.take_draft(at);
        item.cmid = cmid;
        item.schedule = None;
        item.by = Some(by.clone());
        let owner = item.origin.as_ref().is_some_and(Origin::is_owner) && by.is_owner();
        let passes = self.passes_notices(owner);
        self.place(item, by, front, passes, true);
        owner
    }

    pub(super) fn edit(&mut self, id: Option<String>, token: Option<String>) -> Done {
        let holds = id.is_some();
        if holds {
            self.refuse_trashed()?;
        }
        self.s.editing = id.map(|id| Editor { id, token });
        self.editing_changed();
        if holds {
            let epoch = self.s.editing_epoch;
            self.events.push(Event::Editing { epoch });
        }
        Ok(())
    }

    pub(super) fn abandon_edit(&mut self, id: &str, epoch: u64) -> Done {
        let open = self.s.editing.as_ref();
        if self.s.editing_epoch != epoch || open.is_none_or(|open| open.id != id) {
            return Err(Refusal::NotCurrent);
        }
        self.s.editing = None;
        self.editing_changed();
        Ok(())
    }

    fn editing_changed(&mut self) {
        self.s.editing_epoch = self.s.editing_epoch.wrapping_add(1);
        let open = self.s.editing.as_ref();
        if open.is_none_or(|open| position(&self.s.drafts, &open.id).is_some()) {
            self.drain_automatic();
        }
        self.fire_deferred();
    }

    /// Scheduled drafts that came due while they were in use.
    pub(super) fn fire_deferred(&mut self) {
        for id in std::mem::take(&mut self.s.deferred) {
            match self.draft_facts(&id).released(self.now) {
                schedule::DraftDue::Defer => self.s.deferred.push(id),
                // Cannot be refused for what this command did not check: a
                // session in the Trash or under control keeps its drafts.
                schedule::DraftDue::Send => drop(self.draft_due(&id, None)),
                schedule::DraftDue::Stale => {}
            }
        }
    }
}
