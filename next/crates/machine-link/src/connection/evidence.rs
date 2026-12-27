//! Only evidence scoped to the current binding can affect an attempt.
use super::{Inner, Ledger};
use crate::{Action, Error, Receipt, Session, Source, View};
use account_authority::{Failed, Reason, Report, Reported};
use actor_contract::{Attempt, Outcome};
use machine_wire::{RuntimeEvent as Event, WorkerState};

impl<L: Ledger> Inner<L> {
    pub(crate) fn bind(&mut self, session: Session) -> Result<(), Error> {
        let mut next = View::new(session)?;
        let id = next.binding.launch.session_id.clone();
        let prior = self.ledger.view(&id)?;
        if let Some(old) = &prior {
            if old.binding == next.binding {
                return self.replay_bound(&id, old);
            }
            if old.binding.account != next.binding.account
                || old.binding.launch != next.binding.launch
            {
                return Err(Error::Conflict);
            }
            if old.exited && next.binding.epoch > old.binding.epoch && next.binding.worker.is_none()
            {
                // A fresh start requires an explicit new epoch after a terminal event.
            } else if !old.exited
                && old.binding.worker.is_none()
                && next.binding.worker.is_some()
                && old.binding.epoch == next.binding.epoch
            {
                next = View {
                    binding: next.binding,
                    ..old.clone()
                };
            } else {
                return Err(Error::Conflict);
            }
        }
        self.ledger.bind(&next, prior.as_ref())?;
        self.invalidate(&id);
        if prior.as_ref().is_some_and(|v| v.exited) {
            self.workers.remove(&id);
        }
        self.replay_bound(&id, &next)
    }

    fn report(&mut self, view: &View, a: &Attempt, what: Reported) -> Result<(), Error> {
        let account = &view.binding.account;
        let report = Report {
            session: a.session.clone(),
            id: a.attempt_id.clone(),
            number: a.number,
            what,
        };
        // A receipt can race the last poll of the very send it describes.
        // Preserve order even if another event arrives before the retry.
        if self.reports.is_empty() {
            match self.ledger.authority().report(account, report.clone()) {
                Ok(_) => return Ok(()),
                Err(Failed::Refused(r)) if r.why == Reason::Leaving && self.pending.is_some() => {}
                Err(_) => return Err(Error::Account),
            }
        }
        self.reports.push_back((account.clone(), report));
        Ok(())
    }

    /// The sender calls this after dropping the send future, before any ACK.
    pub(super) fn retry_reports(&mut self) -> Result<(), Error> {
        while let Some((account, report)) = self.reports.front() {
            self.ledger
                .authority()
                .report(account, report.clone())
                .map_err(|_| Error::Account)?;
            self.reports.pop_front();
        }
        Ok(())
    }

    pub(crate) fn confirm_review(&mut self, a: &Attempt) -> Result<(), Error> {
        let view = self.ledger.view(&a.session)?.ok_or(Error::Stale)?;
        let r = self.prompt(&view, &a.attempt_id)?.ok_or(Error::Stale)?;
        if &r.request.attempt != a
            || !matches!(r.outcome, Outcome::Unknown(_))
            || view.turn.is_some()
            || self.pending.as_ref() == Some(&a.session)
        {
            return Err(Error::Conflict);
        }
        self.ledger.confirm_review(a)?;
        self.report(&view, a, Reported::Ended)
    }

    fn prompt(&self, v: &View, id: &str) -> Result<Option<Receipt>, Error> {
        Ok(self.ledger.receipt(id)?.filter(|r| {
            r.request.attempt.session == v.binding.launch.session_id
                && r.request.attempt.epoch == v.binding.epoch
                && r.worker == v.binding.worker
                && matches!(r.request.action, Action::Prompt(_))
        }))
    }

    pub(super) fn unhanded(&mut self, session: &str, id: &str, text: &str) -> Result<(), Error> {
        let Some(view) = self.ledger.view(session)? else {
            return Ok(());
        };
        let start = id == format!("ensure:{session}");
        let receipt = if start {
            if view.ready.is_some() || view.binding.worker.is_some() {
                return Ok(());
            }
            self.ledger.start_for(&view.binding)?
        } else {
            self.ledger.receipt(id)?
        };
        let Some(r) = receipt else { return Ok(()) };
        let a = &r.request.attempt;
        if a.session != session
            || a.epoch != view.binding.epoch
            || start != (r.request.action == Action::Start)
            || r.worker != view.binding.worker
            || !matches!(r.outcome, Outcome::Unknown(_))
            || r.reviewed
        {
            return Ok(());
        }
        self.ledger
            .settle(a, &super::delivery::not_written(&a.attempt_id), text)?;
        if matches!(r.request.action, Action::Prompt(_) | Action::Start) {
            self.report(&view, a, Reported::NotWritten)?;
        }
        Ok(())
    }

    pub(super) fn append(&mut self, v: &View, source: Source<'_>) -> Result<(), Error> {
        let mut next = v.clone();
        next.position = source.position;
        let mut report = None;
        match source.event {
            Some(Event::Ready { .. }) if !v.exited => {
                if let Some(start) = self.ledger.start_for(&v.binding)?
                    && !matches!(start.outcome, Outcome::NotWritten(_))
                {
                    next.ready = Some(start.request.attempt.number);
                    report = Some((start.request.attempt, Reported::Began));
                }
            }
            Some(Event::TurnStarted {
                turn_id,
                command_id,
            }) => {
                if v.turn.as_ref().is_some_and(|id| id != turn_id) {
                    next.held = true;
                }
                next.turn = Some(turn_id.clone());
                if turn_id == command_id
                    && let Some(r) = self.prompt(v, command_id)?
                {
                    if matches!(r.outcome, Outcome::NotWritten(_)) || r.reviewed {
                        next.held = true;
                    } else {
                        report = Some((r.request.attempt, Reported::Began));
                    }
                }
            }
            Some(Event::TurnEnded { turn_id, .. }) if v.turn() == Some(turn_id) => {
                next.turn = None;
                next.permissions.clear();
                if let Some(r) = self.prompt(v, turn_id)? {
                    report = Some((r.request.attempt, Reported::Ended));
                }
            }
            Some(Event::PermissionRequest { request_id, .. }) => {
                next.permissions.insert(request_id.clone());
            }
            Some(Event::PermissionResolved { request_id, .. }) => {
                next.permissions.remove(request_id);
            }
            Some(Event::Status {
                state: WorkerState::Exited | WorkerState::Crashed,
                ..
            }) => {
                next.exited = true;
                next.ready = None;
                next.held = true;
                if let Some(start) = self.ledger.start_for(&v.binding)? {
                    report = Some((start.request.attempt, Reported::Ended));
                }
            }
            Some(Event::Status {
                state: WorkerState::Draining,
                ..
            }) => next.held = true,
            _ => {}
        }
        let written = report
            .as_ref()
            .and_then(|(a, what)| (*what == Reported::Began).then_some(a));
        self.ledger.commit_with(source, v, &next, written)?;
        if let Some((a, what)) = report {
            self.report(v, &a, what)?;
        }
        Ok(())
    }
}
