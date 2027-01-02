//! Only evidence scoped to the current binding can affect an attempt.
use super::{Inner, Ledger};
use crate::{Action, Error, PendingReport, Receipt, Session, Source, View};
use account_authority::{Failed, Reason, Report, Reported};
use actor_contract::{Attempt, Outcome};
use machine_wire::{RuntimeEvent as Event, WorkerState};

impl<L: Ledger> Inner<L> {
    pub(crate) fn bind(&mut self, session: Session) -> Result<(), Error> {
        let mut next = View::new(session)?;
        let id = next.binding.launch.session_id.clone();
        let prior = self.ledger.view(&id)?;
        if let Some(old) = &prior {
            // The host constructs the launch from placement. Supply only the
            // thread from the same persisted session and provider binding.
            let resume = old.exited && next.binding.epoch > old.binding.epoch;
            let thread = if resume {
                if old.missing_conversation() {
                    return Err(Error::Conflict);
                }
                old.native.as_ref().filter(|_| old.materialized)
            } else {
                old.binding.launch.agent_session_id.as_ref()
            };
            if let Some(id) = thread {
                if next
                    .binding
                    .launch
                    .agent_session_id
                    .as_ref()
                    .is_some_and(|other| other != id)
                {
                    return Err(Error::Conflict);
                }
                next.binding.launch.agent_session_id = Some(id.clone());
                next.thread(id, true);
            } else if resume && next.binding.launch.agent_session_id.is_some() {
                return Err(Error::Conflict);
            }
            if old.binding == next.binding {
                return self.replay_bound(&id, old);
            }
            if old.binding.account != next.binding.account
                || old.binding.launch.provider != next.binding.launch.provider
                || old.binding.launch.provider_account_id != next.binding.launch.provider_account_id
                || old.binding.launch.agent_no != next.binding.launch.agent_no
                || (old.binding.launch != next.binding.launch
                    && !(old.exited && next.binding.epoch > old.binding.epoch))
            {
                return Err(Error::Conflict);
            }
            if old.exited && next.binding.epoch > old.binding.epoch && next.binding.worker.is_none()
            {
                next.previous_worker = old
                    .binding
                    .worker
                    .clone()
                    .or_else(|| old.previous_worker.clone());
                // Keep an unknown start addressable until a person reviews it.
                if self
                    .ledger
                    .start_for(&old.binding)?
                    .is_some_and(|r| !r.reviewed && matches!(r.outcome, Outcome::Unknown(_)))
                {
                    return Err(Error::Conflict);
                }
            } else if !old.exited
                && old.binding.worker.is_none()
                && next.binding.worker.is_some()
                && old.retired_through.is_none()
                && next.binding.worker != old.previous_worker
                && self
                    .workers
                    .get(&id)
                    .is_none_or(|w| super::wire::live(w) && next.accepts(w))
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
        self.ledger.bind(&next, prior.as_ref(), None)?;
        self.invalidate(&id);
        if let Some(old) = prior.as_ref()
            && old.exited
            && self.workers.get(&id).is_some_and(|w| old.accepts(w))
        {
            self.workers.remove(&id);
        }
        self.replay_bound(&id, &next)
    }

    pub(super) fn report(view: &View, a: &Attempt, what: Reported) -> PendingReport {
        (
            view.binding.account.clone(),
            Report {
                session: a.session.clone(),
                id: a.attempt_id.clone(),
                number: a.number,
                what,
            },
        )
    }

    // A kill on either side of report() is safe. The authority deduplicates
    // by session, attempt ID and number. Drain in order before any ACK.
    pub(super) fn retry_reports(&mut self) -> Result<(), Error> {
        while let Some(pending) = self.ledger.pending_report()? {
            match self
                .ledger
                .authority()
                .report(&pending.0, pending.1.clone())
            {
                Ok(_) => self.ledger.reported(&pending)?,
                Err(Failed::Refused(r)) if r.why == Reason::Leaving && self.pending.is_some() => {
                    break;
                }
                Err(why) => {
                    crate::black::note(format!(
                        "report {why:?} of {:?} pending {:?}",
                        pending, self.pending
                    ));
                    return Err(Error::Account);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn confirm_gone(&mut self, binding: &Session) -> Result<(), Error> {
        let id = &binding.launch.session_id;
        let v = self.ledger.view(id)?.ok_or(Error::Stale)?;
        if self.phase != super::Phase::Online
            || self.pending.is_some()
            || v.worker_fault
            || &v.binding != binding
            || binding.worker.is_none()
            || self.workers.get(id).is_some_and(super::wire::live)
        {
            return Err(Error::Conflict);
        }
        self.worker_gone(&v)
    }

    pub(super) fn worker_gone(&mut self, v: &View) -> Result<(), Error> {
        if !v.exited {
            let mut next = v.clone();
            let report = self
                .exit(&mut next)?
                .map(|(a, what)| Self::report(v, &a, what));
            self.ledger.bind(&next, Some(v), report)?;
            if next.binding.launch.split_binding().is_some()
                && let Some(router) = self.ledger.execution()
            {
                router.worker(&self.line(), &next)?;
            }
        }
        self.retry_reports()
    }

    fn exit(&self, next: &mut View) -> Result<Option<(Attempt, Reported)>, Error> {
        next.exited = true;
        next.permissions.clear();
        next.end_refusal = None;
        next.unreachable = false;
        next.ready = None;
        next.held = true;
        Ok(self
            .ledger
            .start_for(&next.binding)?
            .map(|r| (r.request.attempt, Reported::Ended)))
    }

    pub(crate) fn confirm_review(&mut self, a: &Attempt) -> Result<(), Error> {
        let view = self.ledger.view(&a.session)?.ok_or(Error::Stale)?;
        let r = self.ledger.receipt(&a.attempt_id)?.ok_or(Error::Stale)?;
        if &r.request.attempt != a
            || view.worker_fault
            || a.epoch > view.binding.epoch
            || (a.epoch < view.binding.epoch && !matches!(r.request.action, Action::Prompt(_)))
            || match r.request.action {
                Action::Start => {
                    (view.binding.worker.is_some() && !view.exited)
                        || self.workers.get(&a.session).is_some_and(super::wire::live)
                }
                Action::Prompt(_) => {
                    a.epoch == view.binding.epoch && r.worker != view.binding.worker
                }
                _ => true,
            }
            || !matches!(r.outcome, Outcome::Unknown(_))
            || view.turn.is_some()
            || self.pending.as_ref() == Some(&a.session)
        {
            return Err(Error::Conflict);
        }
        if !r.reviewed {
            self.ledger
                .confirm_review(a, Self::report(&view, a, Reported::Ended))?;
        }
        self.retry_reports()
    }

    pub(super) fn control_reply(
        &mut self,
        session: &str,
        id: &str,
        missing: bool,
        text: &str,
    ) -> Result<(), Error> {
        let Some(r) = self.ledger.receipt(id)? else {
            return Ok(());
        };
        let a = &r.request.attempt;
        if a.session == session
            && !r.reviewed
            && matches!(r.outcome, Outcome::Unknown(_))
            && matches!(
                r.request.action,
                Action::Cancel
                    | Action::Permission { .. }
                    | Action::StopSession
                    | Action::Hibernate
            )
            && let Some(v) = self.ledger.view(session)?
            && a.epoch == v.binding.epoch
            && r.worker == v.binding.worker
        {
            if missing {
                if r.request.action == Action::Hibernate {
                    self.ledger.settle(a, &r.outcome, text, None)?;
                    // The same proof as an inventory without this worker.
                    if v.exited && !v.crashed {
                        self.ledger.hibernated(&v, v.cursor())?;
                    }
                    self.evidence
                        .acknowledged(session, id, (self.clock)(), self.connection);
                }
            } else {
                self.ledger.settle(
                    a,
                    &Outcome::Written(actor_contract::Written {
                        tag: actor_contract::WrittenTag::Written,
                    }),
                    text,
                    None,
                )?;
            }
        }
        Ok(())
    }

    fn prompt(&self, v: &View, id: &str) -> Result<Option<Receipt>, Error> {
        Ok(self.ledger.receipt(id)?.filter(|r| {
            r.request.attempt.session == v.binding.launch.session_id
                && r.request.attempt.epoch == v.binding.epoch
                && r.worker == v.binding.worker
                && matches!(r.request.action, Action::Prompt(_))
        }))
    }

    // The broker uses one ensure:<session> key across launches. Only a
    // complete write on this line can own its first negative reply. A
    // placeholder on reconnect is useful to the person, never a receipt.
    pub(super) fn start_failure(
        &mut self,
        session: &str,
        reason: &str,
        ack: Option<&str>,
    ) -> Result<(), Error> {
        if ack.is_some() {
            self.starting.remove(session);
            self.evidence.answered(session, (self.clock)());
        }
        let sent = ack.and_then(|_| self.starts.remove(session));
        let Some(v) = self.ledger.view(session)? else {
            return Ok(());
        };
        if v.worker_fault
            || v.ready.is_some()
            || (ack.is_none() && (v.binding.worker.is_some() || v.exited))
        {
            return Ok(());
        }
        let Some(r) = self.ledger.start_for(&v.binding)? else {
            return Ok(());
        };
        let a = &r.request.attempt;
        if r.reviewed
            || r.worker.is_some()
            || !matches!(r.outcome, Outcome::Unknown(_))
            || (ack.is_some()
                && sent
                    .as_ref()
                    .is_none_or(|start| start.attempt != a.attempt_id))
        {
            return Ok(());
        }
        let mut next = v.clone();
        next.start_failure = Some((a.attempt_id.clone(), reason.chars().take(384).collect()));
        if next != v {
            self.ledger.bind(&next, Some(&v), None)?;
        }
        let launch = &v.binding.launch;
        // The tested Machine itself rejects this exact directory before
        // dispatch to any worker. Provider proofs still require the tested
        // worker generation and login as well.
        let workspace = launch.execution_binding.is_none()
            && !launch.cwd.is_empty()
            && reason.strip_prefix(crate::UNTRUSTED_WORKSPACE) == Some(launch.cwd.as_str());
        let provider = launch.generation == "fixture"
            && !launch.provider_account_id.is_default()
            && launch.provider_auth_generation.is_some_and(|n| n > 0)
            && matches!(
                (launch.provider.as_str(), reason),
                ("codex", "session Provider auth replica is missing")
                    | ("antigravity", "machine_floor_missing_policy")
            );
        // The Machine looks up its worker program before any launch and has
        // no other one for a session bound to a named account.
        let program = !launch.provider_account_id.is_default()
            && reason.strip_prefix(crate::NO_WORKER_PROGRAM) == Some(launch.generation.as_str())
            && self.ledger.lost_starts()?.iter().any(|id| id == session);
        if let Some(raw) = ack
            && sent.is_some_and(|start| !start.saw_worker)
            && v.binding.worker.is_none()
            && !v.exited
            && !self.workers.get(session).is_some_and(super::wire::live)
            && self.tested_build
            && (workspace || provider || program)
        {
            self.ledger.settle(
                a,
                &super::delivery::not_written(&a.attempt_id),
                raw,
                Some(Self::report(&v, a, Reported::NotWritten)),
            )?;
            self.retry_reports()?;
        }
        Ok(())
    }

    pub(super) fn unhanded(
        &mut self,
        session: &str,
        id: &str,
        text: &str,
        reason: &str,
        first: bool,
    ) -> Result<(), Error> {
        let Some(view) = self.ledger.view(session)? else {
            return Ok(());
        };
        let receipt = self.ledger.receipt(id)?;
        let Some(r) = receipt else { return Ok(()) };
        let a = &r.request.attempt;
        if a.session != session
            || a.epoch != view.binding.epoch
            || r.request.action == Action::Start
            || r.worker != view.binding.worker
            || !matches!(r.outcome, Outcome::Unknown(_))
            || !super::refusal::proved(&r.request.action, &view.binding, reason, first)
            || r.reviewed
        {
            return Ok(());
        }
        let report = matches!(
            r.request.action,
            Action::Prompt(_) | Action::Steer { .. } | Action::Wrap { .. } | Action::Aside { .. }
        )
        .then(|| Self::report(&view, a, Reported::NotWritten));
        self.ledger.settle(
            a,
            &super::delivery::not_written(&a.attempt_id),
            text,
            report,
        )?;
        self.retry_reports()
    }

    pub(super) fn append(&mut self, v: &View, source: Source<'_>) -> Result<(), Error> {
        let mut next = v.clone();
        next.position = source.position;
        if let Some(worker) = self.workers.get(source.session) {
            // A returning worker may still list a previous turn's requests.
            // A new request always restores the guard.
            let ended = !worker.pending_permissions.is_empty()
                && v.permissions.is_empty()
                && v.turn.is_none()
                && !matches!(source.event, Some(Event::PermissionRequest { .. }))
                && self
                    .ledger
                    .questions_ended(v, &worker.pending_permissions)?;
            next.observe_controls(worker, ended);
        }
        let mut report = None;
        match source.event {
            Some(Event::AgentSessionId {
                agent_session_id,
                materialized,
            }) if !v.exited => {
                next.thread(agent_session_id, *materialized);
            }
            Some(
                Event::Ready { .. }
                | Event::Status {
                    state: WorkerState::Running,
                    ..
                },
            ) if !v.exited && v.ready.is_none() => {
                if let Some(Event::Ready {
                    agent_session_id: Some(id),
                }) = source.event
                {
                    next.thread(id, false);
                }
                if let Some(start) = self.ledger.start_for(&v.binding)?
                    && !start.reviewed
                    && !matches!(start.outcome, Outcome::NotWritten(_))
                {
                    self.starts.remove(&v.binding.launch.session_id);
                    next.start_failure = None;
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
                next.conversation = true;
                next.materialized = next.native.is_some();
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
                state: WorkerState::Exited,
                ..
            }) => {
                if self.planned(v) {
                    self.ledger.rolled(v, Some(source.position))?;
                }
                report = self.exit(&mut next)?;
            }
            Some(Event::Status {
                state: WorkerState::Crashed,
                ..
            }) => next.crashed = true,
            Some(Event::Status {
                state: WorkerState::Draining,
                ..
            }) => {
                next.held |= !(self.workers.get(source.session)).is_some_and(crate::wire::stays);
                // Replaced before it could say that it is ready. It did start.
                if v.ready.is_none()
                    && self.planned(v)
                    && let Some(start) = self.ledger.start_for(&v.binding)?
                    && !start.reviewed
                    && matches!(start.outcome, Outcome::Unknown(_))
                {
                    self.starts.remove(&v.binding.launch.session_id);
                    next.start_failure = None;
                    next.ready = Some(start.request.attempt.number);
                    report = Some((start.request.attempt, Reported::Began));
                }
            }
            _ => {}
        }
        let written = report
            .as_ref()
            .and_then(|(a, what)| (*what == Reported::Began).then_some(a));
        let pending = report.as_ref().map(|(a, what)| Self::report(v, a, *what));
        self.ledger
            .commit_with(source, v, &next, written, pending)?;
        if next.exited {
            self.retire(&v.binding.launch.session_id);
            let now = (self.clock)();
            (self.evidence).answered(&v.binding.launch.session_id, now);
        }
        if next.exited
            && !v.exited
            && next.binding.launch.split_binding().is_some()
            && let Some(router) = self.ledger.execution()
        {
            router.worker(&self.line(), &next)?;
        }
        self.retry_reports()
    }
}
