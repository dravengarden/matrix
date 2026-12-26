//! A session on its way into the Trash, out of it, or to its deletion.

use super::super::{Rules, schedule, trash};
use super::{Command, Event, Item, Kind, Origin, Refusal, Release, Turn};

type Done = Result<(), Refusal>;

impl Turn<'_> {
    pub(super) fn close(&mut self, on: bool) -> Done {
        self.s.trash.closing = on;
        Ok(())
    }

    pub(super) fn refuse_trashed(&self) -> Done {
        if self.s.change().is_some() {
            return Err(Refusal::Stays(trash::Refusal::Changing));
        }
        if self.s.trash.refuses_work() || self.s.trash.closing {
            return Err(Refusal::Trashed);
        }
        Ok(())
    }

    /// What an operation of the library does to the session.
    pub(super) fn library(&mut self, command: Command) -> Done {
        match command {
            Command::Reserve {
                operation,
                changing,
                orchestrated,
                system,
                background,
            } => {
                let gate = self.s.gate(false);
                let standing = trash::Standing {
                    status: self.s.status,
                    changing: changing || gate.changing(),
                    orchestrated,
                    system,
                    in_flight: !gate.free,
                    background: background || self.s.has_work(),
                };
                self.reserve(operation, standing)
            }
            Command::Release { operation, to } => self.release(&operation, to),
            Command::KeepMissed => {
                self.s.restored = false;
                // It is told at the way into the Trash too.
                if !self.s.trash.refuses_work() {
                    self.keep_automatic();
                }
                self.keep_missed();
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// The same operation may ask again, and hears the same.
    pub(super) fn reserve(&mut self, operation: String, standing: trash::Standing) -> Done {
        match &self.s.reserved_by {
            Some(by) if *by == operation => return Ok(()),
            Some(_) => return Err(Refusal::Stays(trash::Refusal::Changing)),
            None => {}
        }
        let reserve = trash::Command::Reserve { standing };
        let decided = trash::Trash::decide(&self.s.trash, reserve, self.now);
        self.s.trash = decided.map_err(Refusal::Stays)?.state;
        self.s.reserved_by = Some(operation);
        Ok(())
    }

    /// Repeating it, or a word of an operation that has nothing reserved,
    /// changes nothing.
    pub(super) fn release(&mut self, operation: &str, to: Release) -> Done {
        if self.s.reserved_by.as_deref() != Some(operation) {
            return Ok(());
        }
        let restored = to == Release::Restore;
        // A restore ends the reservation first, and then leaves the Trash.
        let first = match to {
            Release::GiveUp | Release::Restore => trash::Command::GiveUp,
            Release::Trash { at_ms, with } => trash::Command::Commit { at_ms, with },
        };
        let ended = trash::Trash::decide(&self.s.trash, first, self.now);
        let ended = ended.map_err(Refusal::Stays)?;
        let mut next = ended.state;
        if restored {
            let decided = trash::Trash::decide(&next, trash::Command::Restore, self.now);
            next = decided.map_err(Refusal::Stays)?.state;
        }
        self.s.trash = next;
        self.s.reserved_by = None;
        if ended.events.contains(&trash::Event::WorkResumed) {
            self.wake_due();
        }
        if restored {
            // In this order, as in the Hub: the drafts stand in the same order.
            self.keep_automatic();
            self.keep_missed();
        }
        Ok(())
    }

    /// The restore is seen by the Hub's mark alone, and its word has not come. Nothing
    /// of the queue may leave before. A wakeup waits for that word, or for its time:
    /// it may belong to a session that took over.
    pub(super) fn settle_unseen_restore(&mut self, command: &Command) {
        if self.s.restored && *command != Command::KeepMissed {
            self.keep_automatic();
            if self.keep_missed_drafts() {
                self.events.push(Event::TimersMissed);
            }
            self.s.restored = self.s.wakeup.is_some();
        }
    }

    /// Only what a person sent stays in the queue of a restored session.
    fn keep_automatic(&mut self) {
        let by_person = |item: &Item| {
            let by = item.by.as_ref().or(item.origin.as_ref());
            by.is_some_and(Origin::is_owner) && (item.request.is_some() || !item.kind.unasked())
        };
        let moved: Vec<_> = (self.s.queue)
            .extract_if(.., |item| !by_person(item))
            .collect();
        if moved.is_empty() {
            return;
        }
        for mut item in moved {
            self.settle_notice(&item);
            if item.kind.unasked() {
                item.detach();
            }
            item.by = None;
            item.request = None;
            self.stop_editing(&item.id);
            self.s.drafts.push(item);
        }
        self.settle_requests();
        self.events.push(Event::AutomaticKept);
    }

    /// What came due in the Trash is not sent, then or later: only a person
    /// sends or schedules it again. The timers that are still ahead stay armed.
    fn keep_missed(&mut self) {
        let drafts = self.keep_missed_drafts();
        if self.keep_missed_wakeup() || drafts {
            self.events.push(Event::TimersMissed);
        }
    }

    /// Whether there was one.
    fn keep_missed_drafts(&mut self) -> bool {
        let mut missed = Vec::new();
        for draft in &mut self.s.drafts {
            let at_ms = draft.schedule.as_ref().map(|it| it.at_ms);
            if draft.kind != Kind::Recovery
                && at_ms.is_some_and(|at| schedule::missed(at, self.now))
            {
                draft.schedule = None;
                missed.push(draft.id.clone());
            }
        }
        self.s.deferred.retain(|id| !missed.contains(id));
        !missed.is_empty()
    }
}
