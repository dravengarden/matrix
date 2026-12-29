//! A person's own send opens the one start and the one prompt it asked for.
//! It lives in memory only. After a restart, a lost line of either Machine, a
//! sign-out, a closed gate or a long wait the command stays readable and
//! unsent, and only the same kind of act by a person opens it again. No queue
//! ever forms.
use super::*;
use machine_link::Action;
use std::time::{Duration, Instant};

/// Enough for the start spacing and for the workspace on the code Machine.
pub(super) const WINDOW: Duration = Duration::from_secs(300);
pub(super) const PREFIX: &str = "unsent:";

pub(super) struct Sent {
    at: Instant,
    /// `None` after Resume, which names no command of its own.
    source: Option<String>,
    /// The lines of both Machines at that moment.
    lines: u64,
    browser: Option<crate::http::Browser>,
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

impl Joined {
    /// Only a shorter time than the fixed one.
    #[must_use]
    pub fn with_person_window(mut self, window: Duration) -> Self {
        self.person_window = window.min(WINDOW);
        self
    }

    pub(super) fn only_person(&self, reg: &Registration) -> bool {
        // Person-only callers for other providers do not imply a Claude handover.
        provider::protected(&reg.provider)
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
            self.execution.as_ref().is_none_or(|r| r.lines().1),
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
            let mut rows = tx.prepare(
                "SELECT DISTINCT session FROM service_runs WHERE exited=0 AND session<>?",
            )?;
            let names = rows
                .query_map([session], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            for name in names {
                if Self::registration_in(tx, &name)?.is_some_and(|r| self.only_person(&r)) {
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
                open |= tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM service_runs WHERE session=?1 AND exited=0)
                     OR EXISTS(SELECT 1 FROM attempts a JOIN effects e ON e.effect_id=a.attempt_id
                      JOIN log l USING(receipt) WHERE l.actor=?2 AND a.outcome IS NULL)",
                    (&name, key(&name)),
                    |r| r.get::<_, bool>(0),
                )?;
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
    ) {
        let source = match request {
            Request::Create(_) | Request::Prompt(_) => Some(id.to_owned()),
            Request::Resume(_) => None,
            _ => return,
        };
        if self.only_person(reg) {
            self.mark_person_send(session, source);
        }
    }

    fn mark_person_send(&self, session: &str, source: Option<String>) {
        let lines = self.line_changes();
        let browser = crate::http::BROWSER.try_with(Clone::clone).ok().flatten();
        self.runtime.lock().unwrap().person.insert(
            session.into(),
            Sent {
                at: Instant::now(),
                source,
                lines,
                browser: browser.clone(),
            },
        );
        if let Some(browser) = browser {
            let service = self.clone();
            let session = session.to_owned();
            tokio::spawn(async move {
                // An idle browser need not have any stream left to close.
                loop {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    let pending = service
                        .runtime
                        .lock()
                        .unwrap()
                        .person
                        .get(&session)
                        .is_some_and(|s| {
                            s.at.elapsed() < service.person_window
                                && s.browser
                                    .as_ref()
                                    .is_some_and(|b| Arc::ptr_eq(&b.0, &browser.0))
                        });
                    if !pending || !service.browser_present(Some(&browser)) {
                        return;
                    }
                }
            });
        }
    }

    pub(super) fn forget_send(&self, session: &str) {
        self.runtime.lock().unwrap().person.remove(session);
    }

    fn line_changes(&self) -> u64 {
        self.execution.as_ref().map_or(0, |r| r.lines().0)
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
    fn browser_present(&self, browser: Option<&crate::http::Browser>) -> bool {
        if browser.is_some_and(|b| !(b.0)()) {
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
        if !self.browser_present(browser.as_ref()) {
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
                    && sent.source.as_deref().is_none_or(|s| s == source)
                    && match (&sent.browser, &browser) {
                        (Some(a), Some(b)) => Arc::ptr_eq(&a.0, &b.0),
                        (None, None) => true,
                        _ => false,
                    }
            })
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
        input: &str,
        record: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<()>,
    ) -> Result<()> {
        let source = input.strip_prefix(PREFIX).context("wrong held input")?;
        ensure!(owner.signed_in(), "person required");
        let reg = self.registration(session)?;
        ensure!(
            self.only_person(&reg) && self.unsent(session)?.is_some_and(|(s, _)| s == source),
            "wrong held input"
        );
        self.sendable(session, &reg)?;
        ensure!(!self.blocked(session)?, "session held");
        self.db.write_with(record)?;
        self.mark_person_send(session, Some(source.to_owned()));
        self.wake_dispatch();
        Ok(())
    }
}

#[cfg(test)]
mod browser_tests;
