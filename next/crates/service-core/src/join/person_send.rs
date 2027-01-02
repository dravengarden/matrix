//! A person's own send opens the one start and the one prompt it asked for.
//! It lives in memory only. After a restart, a lost line of either Machine, a
//! sign-out, a closed gate or a long wait the command stays readable and
//! unsent, and only the same kind of act by a person opens it again. No queue
//! ever forms.
use super::*;
use clock::Instant;
use machine_link::Action;
use std::time::Duration;

/// Enough for the start spacing and for the workspace on the code Machine.
pub(super) const WINDOW: Duration = Duration::from_secs(300);
pub(super) const PREFIX: &str = "unsent:";

pub(super) struct Sent {
    at: Instant,
    source: String,
    /// The lines of both Machines at that moment.
    lines: u64,
    browser: crate::http::Browser,
}

/// The command behind a start or a prompt, whatever input let it go.
pub(super) fn source(effect: &a::Effect, item: &str) -> Result<String> {
    if effect.kind != "write_prompt" {
        return Ok(item.to_owned());
    }
    let data: Value = serde_json::from_str(&effect.payload)?;
    let prompt = data["prompt"]["prompt"]
        .as_str()
        .context("missing prompt")?;
    Ok(command(prompt))
}

// An End receipt or a session flag alone is not process-exit evidence.
// Refusal frames must reach the actor before the place can be reused.
fn still_open(tx: &rusqlite::Transaction<'_>, name: &str) -> Result<bool> {
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_runs WHERE session=?1 AND exited=0)
        OR EXISTS(SELECT 1 FROM attempts WHERE destination=?1 AND outcome IS NULL)",
        [name],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(true);
    }
    if let Some(v) = machine::view(tx, name)?
        && let Some(worker) = v.binding.worker.as_deref()
    {
        if !v.exited {
            return Ok(true);
        }
        let pos = transcript::Stream::new(name, worker)?.position(tx)?;
        if pos.through != pos.received || pos.received != pos.observed {
            return Ok(true);
        }
    }
    use crate::execution::{Reason, State};
    if tx
        .prepare("SELECT 1 FROM sqlite_master WHERE name='execution_sessions'")?
        .exists([])?
    {
        let mut q = tx.prepare("SELECT state FROM execution_sessions WHERE session=?")?;
        if let Some(r) = q.query([name])?.next()? {
            let state: State = serde_json::from_slice(&r.get::<_, Vec<u8>>(0)?)?;
            if matches!(
                state,
                State::Closing | State::Held(Reason::UnconfirmedClose)
            ) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

impl Joined {
    /// Only a shorter time than the fixed one.
    #[must_use]
    pub fn with_person_window(mut self, window: Duration) -> Self {
        self.person_window = window.min(WINDOW);
        self
    }

    pub(super) fn only_person(&self, reg: &Registration) -> bool {
        // Person-only callers for other providers do not imply a Claude handover.
        if !self.person_only(&reg.provider, Some(&reg.digest)) {
            return false;
        }
        (provider::protected(&reg.provider) && !self.gateway_key(reg))
            || self.provider_kinds.get(&reg.digest) == Some(&ProviderKind::Claude)
    }

    fn sendable(&self, session: &str, reg: &Registration) -> Result<()> {
        ensure!(
            matches!((self.gate)(session), StartGate::Open),
            "not accepted: start waiting for admission"
        );
        ensure!(
            self.floor_reason(reg).is_none(),
            "not accepted: Machine route not confirmed"
        );
        ensure!(
            (self.execution.as_ref()).is_none_or(|r| r.both_online(session)),
            "not accepted: Machine offline"
        );
        let now = Instant::now();
        let asked = self
            .runtime
            .lock()
            .unwrap()
            .person
            .iter()
            .any(|(other, sent)| {
                other != session && now.duration_since(sent.at) < self.person_window
            });
        let running = self.db.read_with(|tx| {
            let mut rows = tx.prepare("SELECT session FROM service_runs WHERE session<>?")?;
            let names = rows
                .query_map([session], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            for name in names {
                if Self::registration_in(tx, &name)?.is_some_and(|r| self.only_person(&r))
                    && still_open(tx, &name)?
                {
                    return Ok(true);
                }
            }
            Ok(false)
        })?;
        ensure!(
            !asked && !running,
            "not accepted: another session of this account is open, end its worker first"
        );
        Ok(())
    }

    /// A worker without a recorded end, or something sent without a known one.
    /// Only for the accounts that move between two services.
    ///
    /// # Errors
    /// The ledger cannot be read.
    pub fn unproven_work(&self) -> Result<bool> {
        let (names, open) = self.db.read_with(|tx| {
            let mut rows = tx.prepare("SELECT session FROM service_sessions")?;
            let all = rows
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            let (mut names, mut open) = (Vec::new(), false);
            for name in all {
                if !Self::registration_in(tx, &name)?.is_some_and(|r| self.only_person(&r)) {
                    continue;
                }
                open |= still_open(tx, &name)?;
                names.push(name);
            }
            Ok((names, open))
        })?;
        for name in names {
            let Some(turn) = self.db.read(&key(&name), None)? else {
                continue;
            };
            let state: Value = serde_json::from_str(&turn.proposal.state)?;
            if matches!(
                state["cursor"]["phase"].as_str(),
                Some("uncertain" | "running" | "writing" | "recovering")
            ) {
                return Ok(true);
            }
        }
        Ok(open)
    }

    /// Before anything is stored. A refused send leaves nothing behind.
    pub(super) fn check_person_send(
        &self,
        session: &str,
        reg: &Registration,
        request: &Request,
    ) -> Result<()> {
        if !self.only_person(reg)
            || !matches!(
                request,
                Request::Create(_) | Request::Prompt(_) | Request::Resume(_)
            )
        {
            return Ok(());
        }
        self.sendable(session, reg)?;
        if matches!(request, Request::Prompt(_)) {
            let turn = self
                .db
                .read(&key(session), None)?
                .context("unknown session")?;
            let state: Value = serde_json::from_str(&turn.proposal.state)?;
            let cursor = &state["cursor"];
            ensure!(
                cursor["phase"] == "ready"
                    && cursor["current"].is_null()
                    && cursor["queue"].as_array().is_some_and(Vec::is_empty),
                "not accepted: wait until the session is ready, nothing is queued here"
            );
        }
        Ok(())
    }

    pub(super) fn person_sent(
        &self,
        session: &str,
        reg: &Registration,
        request: &Request,
        id: &str,
    ) -> Result<()> {
        if self.only_person(reg)
            && matches!(
                request,
                Request::Create(_) | Request::Prompt(_) | Request::Resume(_)
            )
        {
            self.mark_person_send(session, id.to_owned(), Self::live_action(request)?);
        }
        Ok(())
    }

    fn live_action(request: &Request) -> Result<crate::http::Browser> {
        crate::http::action(request)
            .context("not accepted: a fresh signed-in action for this command is required")
    }

    fn mark_person_send(&self, session: &str, source: String, browser: crate::http::Browser) {
        let lines = self.line_changes();
        self.runtime.lock().unwrap().person.insert(
            session.into(),
            Sent {
                at: Instant::now(),
                source,
                lines,
                browser: browser.clone(),
            },
        );
        // Do not keep the journal locked after the last service owner exits.
        let runtime = Arc::downgrade(&self.runtime);
        let notices = self.notices.clone();
        let window = self.person_window;
        let session = session.to_owned();
        tasks::spawn(async move {
            loop {
                clock::sleep(Duration::from_secs(1)).await;
                let Some(runtime) = runtime.upgrade() else {
                    return;
                };
                let same = |s: &Sent| Arc::ptr_eq(&s.browser.0, &browser.0);
                if !runtime
                    .lock()
                    .unwrap()
                    .person
                    .get(&session)
                    .is_some_and(same)
                {
                    return;
                }
                let valid = (browser.0)();
                let mut rt = runtime.lock().unwrap();
                if rt
                    .person
                    .get(&session)
                    .is_some_and(|s| same(s) && (!valid || s.at.elapsed() >= window))
                {
                    rt.person.remove(&session);
                    notices.send(session);
                    return;
                }
            }
        });
    }

    pub(super) fn forget_send(&self, session: &str) {
        self.runtime.lock().unwrap().person.remove(session);
    }

    fn line_changes(&self) -> u64 {
        self.execution.as_ref().map_or(0, |r| r.changes())
    }

    /// The person signed out. What still waits here is not sent for them.
    pub fn person_left(&self) {
        for service in self.members.values().map(|(_, s)| s).chain([self]) {
            let sent = std::mem::take(&mut service.runtime.lock().unwrap().person);
            for session in sent.keys() {
                service.changed(session);
            }
        }
    }

    // MachineJournal also reserves again at claim. Recheck synchronously,
    // including between polls, without holding the runtime lock during I/O.
    fn browser_present(&self, browser: &crate::http::Browser) -> bool {
        if !(browser.0)() {
            self.person_left();
            return false;
        }
        true
    }

    fn fresh(&self, session: &str, source: &str) -> bool {
        let Some(browser) = self
            .runtime
            .lock()
            .unwrap()
            .person
            .get(session)
            .map(|s| s.browser.clone())
        else {
            return false;
        };
        if !self.browser_present(&browser) {
            return false;
        }
        let lines = self.line_changes();
        self.runtime
            .lock()
            .unwrap()
            .person
            .get(session)
            .is_some_and(|sent| {
                sent.at.elapsed() < self.person_window
                    && sent.lines == lines
                    && sent.source == source
                    && Arc::ptr_eq(&sent.browser.0, &browser.0)
            })
    }

    // Keep the identity of this grant across claim and socket backpressure.
    // The account lease already owns the authority lock here.
    pub(super) fn first_byte(&self, session: &str, source: &str) -> crate::http::Browser {
        let service = self.clone();
        let browser = self
            .runtime
            .lock()
            .unwrap()
            .person
            .get(session)
            .map(|s| s.browser.clone());
        let session = session.to_owned();
        let source = source.to_owned();
        crate::http::Browser(Arc::new(move || {
            service.fresh(&session, &source)
                && service
                    .runtime
                    .lock()
                    .unwrap()
                    .person
                    .get(&session)
                    .is_some_and(|s| {
                        browser
                            .as_ref()
                            .is_some_and(|b| Arc::ptr_eq(&s.browser.0, &b.0))
                    })
        }))
    }

    /// The last question before the writer. A closed gate also ends the send,
    /// so its opening alone cannot start anything.
    pub(super) fn person_send_open(
        &self,
        session: &str,
        reg: &Registration,
        action: &Action,
        source: &str,
    ) -> bool {
        if !matches!(action, Action::Start | Action::Prompt(_)) || !self.only_person(reg) {
            return true;
        }
        if !matches!((self.gate)(session), StartGate::Open) {
            self.forget_send(session);
            return false;
        }
        let fresh = self.fresh(session, source);
        if !fresh && self.outdated(session) {
            self.changed(session);
        }
        fresh
    }

    /// Drops a send that time or a line has ended, so the page hears of it once.
    fn outdated(&self, session: &str) -> bool {
        let lines = self.line_changes();
        let person = &mut self.runtime.lock().unwrap().person;
        let ended = person
            .get(session)
            .is_some_and(|sent| sent.lines != lines || sent.at.elapsed() >= self.person_window);
        ended && person.remove(session).is_some()
    }

    /// One send is one use. What follows it needs another act of a person.
    pub(super) fn person_send_used(&self, session: &str, action: &Action, outcome: &a::Outcome) {
        if matches!(action, Action::Prompt(_))
            || matches!(action, Action::Start) && matches!(outcome, a::Outcome::NotWritten(_))
        {
            self.forget_send(session);
        }
    }

    /// The first unclaimed command, and whether it is still a start.
    fn unsent(&self, session: &str) -> Result<Option<(String, bool)>> {
        let actor = key(session);
        let mut cursor = 0;
        loop {
            let page = self.db.unclaimed(cursor, 64)?;
            if page.is_empty() {
                return Ok(None);
            }
            for row in page {
                cursor = row.cursor;
                if row.actor != actor
                    || !matches!(row.effect.kind.as_str(), "start_worker" | "write_prompt")
                {
                    continue;
                }
                return Ok(Some((
                    source(&row.effect, &row.item)?,
                    row.effect.kind == "start_worker",
                )));
            }
        }
    }

    pub(super) fn unsent_issue(
        &self,
        session: &str,
        reg: &Registration,
    ) -> Result<Option<InputIssue>> {
        if !self.only_person(reg) {
            return Ok(None);
        }
        let Some((source, _)) = self.unsent(session)? else {
            return Ok(None);
        };
        if self.fresh(session, &source) {
            return Ok(None);
        }
        Ok(Some(InputIssue {
            input_id: format!("{PREFIX}{source}"),
            state: IssueState::Held,
            reason: "Not sent. The connection, the service or the account changed after your request. Nothing is sent by itself. Retry sends it once.".into(),
        }))
    }

    /// No worker ever took this start. A workspace that lost its line waits for
    /// the same Retry, which checks the workspace again before the start.
    pub(super) fn unsent_start(
        &self,
        session: &str,
        reg: &Registration,
    ) -> Result<Option<InputIssue>> {
        if !self.only_person(reg) || !self.unsent(session)?.is_some_and(|(_, start)| start) {
            return Ok(None);
        }
        self.unsent_issue(session, reg)
    }

    /// A person's Retry of exactly the command that is shown as unsent.
    pub(super) fn retry_unsent(
        &self,
        session: &str,
        owner: &Principal,
        q: &Reevaluate,
        record: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<()>,
    ) -> Result<()> {
        let source = q
            .input_id
            .strip_prefix(PREFIX)
            .context("wrong held input")?;
        ensure!(owner.signed_in(), "person required");
        let reg = self.registration(session)?;
        ensure!(
            self.only_person(&reg) && self.unsent(session)?.is_some_and(|(s, _)| s == source),
            "wrong held input"
        );
        self.sendable(session, &reg)?;
        ensure!(!self.blocked(session)?, "session held");
        let browser = Self::live_action(&Request::Reevaluate(q.clone()))?;
        self.db.write_with(record)?;
        self.mark_person_send(session, source.to_owned(), browser);
        self.wake_dispatch();
        Ok(())
    }
}

#[cfg(test)]
mod browser_tests;
