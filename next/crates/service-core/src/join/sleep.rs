//! Only an idle, resumable worker can yield a place to another session.
use super::*;
use std::time::{Duration, Instant};

impl Joined {
    pub(super) fn idle_withdrawn(&self, session: &str) {
        let mut rt = self.runtime.lock().unwrap();
        rt.idle.remove(session);
        // Even under place pressure, give the Machine time to report work
        // that caused the refusal before considering a fresh decision.
        rt.retry_idle
            .insert(session.into(), Instant::now() + Duration::from_secs(2));
        drop(rt);
        self.changed(session);
        self.wake_dispatch();
    }

    pub(super) fn host_idle(&self, reg: &Registration) -> bool {
        self.recovered.is_some()
            && idle::permits_idle(&reg.provider)
            && !self.person_only(&reg.provider, Some(&reg.digest))
            && self.idle_plugins.contains(&reg.digest)
    }

    pub(crate) fn with_renewal_sleep(
        mut self,
        flag: Option<Arc<std::sync::atomic::AtomicBool>>,
    ) -> Self {
        self.renewal_sleep = flag;
        self
    }

    pub(crate) fn with_idle_delay(mut self, ms: Option<u64>) -> Self {
        self.idle_delay = ms.filter(|v| *v > 0).map(Duration::from_millis);
        self
    }

    pub(crate) fn with_everyday(mut self, everyday: matrix_config::Handle) -> Self {
        self.everyday = everyday;
        self
    }

    /// The everyday file, or service.json while the file does not name it.
    fn idle_delay(&self) -> Option<Duration> {
        if self
            .renewal_sleep
            .as_ref()
            .is_some_and(|s| s.load(std::sync::atomic::Ordering::Acquire))
        {
            return Some(Duration::from_secs(3));
        }
        let key = matrix_config::schema::SESSIONS_HIBERNATE_AFTER;
        let file = self.everyday.current();
        if file.source(key.path) != Some(matrix_config::Source::File) {
            return self.idle_delay;
        }
        Some(file.get(&key)).filter(|d| !d.is_zero())
    }

    pub(super) fn sleep_workers<L: machine_link::Ledger>(
        &self,
        link: &machine_link::Link<L>,
        pending: &[String],
    ) {
        let owners = {
            let mut runtime = self.runtime.lock().unwrap();
            runtime
                .sent
                .retain(|_, (_, t)| t.elapsed() < super::wait::START_TIMEOUT);
            let now = tokio::time::Instant::now();
            let rt = &mut *runtime;
            for (session, flight) in rt.prompts.iter_mut().chain(&mut rt.ending) {
                if flight.changed(now) {
                    self.changed(session);
                }
            }
            runtime.gates.retain(|s, _| pending.contains(s));
            runtime
                .retry_idle
                .retain(|_, until| *until > Instant::now());
            runtime.waiting.retain(|s, _| pending.contains(s));
            runtime
                .waiting
                .values()
                .find(|(_, _, holders)| !holders.is_empty())
                .map(|(_, _, holders)| holders.clone())
                // Starts that were accepted already go first.
                .unwrap_or_else(|| runtime.notice.clone())
        };
        // They end at once, those in Trash also with waiting prompts or after a stop.
        let mut leaving = self.leaving_workers().unwrap_or_default();
        leaving.extend(self.clearing_workers().unwrap_or_default());
        if !self.offers.automations
            && self.idle_delay().is_none()
            && owners.is_empty()
            && leaving.is_empty()
        {
            return;
        }
        let candidates = link.idle_workers();
        self.runtime
            .lock()
            .unwrap()
            .idle
            .retain(|s, (w, _, _)| candidates.iter().any(|(id, worker)| id == s && w == worker));
        // Wait for an End already in progress before asking for another place.
        let mut pressure = !owners.is_empty() && !owners.iter().any(|s|{
            self.db.read_with(|tx|Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_ends JOIN service_runs USING(session,epoch) WHERE session=?)",
                [s],|r|r.get::<_,bool>(0))?)).unwrap_or(true)
        });
        // The dispatcher ends no crashed worker as an idle one.
        for s in &leaving {
            let _ = self.end_dead(s);
        }
        if pressure {
            for s in &owners {
                if self.abandoned(s).unwrap_or(false) && self.end_dead(s).unwrap_or(false) {
                    pressure = false;
                    break;
                }
            }
        }
        let mut candidates = candidates;
        if pressure {
            candidates.sort_by_cached_key(|(s, _)| self.last_used(s).unwrap_or((true, u64::MAX)));
        }
        for (s, w) in candidates {
            let leaving = leaving.contains(&s);
            if !leaving
                && self.offers.automations
                && s.starts_with("n-auto-")
                && self.end_unused(&s, &w).unwrap_or(true)
            {
                continue;
            }
            if !leaving && self.idle_delay().is_none() && (!pressure || !owners.contains(&s)) {
                continue;
            }
            match self.sleep_one(&s, &w, pressure && owners.contains(&s), leaving) {
                Ok(true) => pressure = false,
                Ok(false) => {}
                Err(_) => {
                    self.runtime.lock().unwrap().idle.remove(&s);
                }
            }
        }
    }

    /// Who was idle for longest gives its place first, and a caller with a
    /// call that runs or has yet to be told of its end after all others.
    /// Otherwise a caller and its child would take the place from each other
    /// while a third session does not need its own.
    fn last_used(&self, s: &str) -> Result<(bool, u64)> {
        self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_calls WHERE caller=?1 AND (state='open' OR notice='owed')
                 UNION ALL SELECT 1 FROM agent_watches WHERE caller=?1 AND (state='open' OR notice='owed')),
                 coalesce((SELECT changed FROM service_activity WHERE session=?1),0)",
                [s],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
    }

    fn sleep_one(&self, s: &str, w: &str, pressure: bool, leaving: bool) -> Result<bool> {
        let v = self
            .db
            .read_with(|tx| machine::view(tx, s))?
            .context("worker absent")?;
        let b = &v.binding;
        ensure!(
            b.account == self.scope
                && b.worker.as_deref() == Some(w)
                && v.turn.is_none()
                && v.permissions.is_empty()
                && !v.exited
                && !v.crashed
                && !v.worker_fault
                && !v.unreachable
                && !v.held
                && !v.uncertain_effect
                && v.ready.is_some()
                && v.end_refusal.is_none()
                && !v.missing_conversation(),
            "worker busy"
        );
        let reg = self.registration(s)?;
        ensure!(
            leaving || (self.host_idle(&reg) && self.issue(s, &reg)?.is_none()),
            "automatic restart unavailable"
        );
        let actor = key(s);
        let turn = self.db.read(&actor, None)?.context("missing session")?;
        let state: Value = serde_json::from_str(&turn.proposal.state)?;
        let c = &state["cursor"];
        // After a stop only a person's next prompt starts the worker again.
        // Until then it must not keep a place that another session waits for.
        let rests = pressure
            && state["paused_by_stop"] == true
            && c["stop_id"].is_null()
            && c["queue"] == json!([]);
        ensure!(
            c["phase"] == "ready"
                && c["current"].is_null()
                && (leaving
                    || rests
                    || (c["stopped"] != true && (c["queue"] == json!([]) || self.parked(s)?)))
                && state["decisions"] == json!([]),
            "session busy"
        );
        let age = {
            let mut runtime = self.runtime.lock().unwrap();
            if runtime.retry_idle.contains_key(s) {
                return Ok(false);
            }
            let entry = runtime
                .idle
                .entry(s.into())
                .or_insert_with(|| (w.into(), v.position, Instant::now()));
            if entry.0 != w || entry.1 != v.position {
                *entry = (w.into(), v.position, Instant::now());
            }
            entry.2.elapsed()
        };
        if !pressure && !leaving && !self.idle_delay().is_some_and(|d| age >= d) {
            return Ok(false);
        }
        let target = self
            .db
            .read_with(|tx| anyway::latest(tx, s, &v))?
            .context("missing worker target")?;
        let operation = format!("idle:{}", b.epoch);
        let q = EndWorker {
            tag: EndWorkerTag::EndWorker,
            operation: operation.clone(),
            session: s.into(),
            attempt_id: target,
        };
        self.enqueue_end(&q, &v, operation, |tx| {
            // A future lookup timer is not queued work. Any due input,
            // concurrent command or unprocessed frame invalidates this choice.
            let p = transcript::Stream::new(s, w)?.position(tx)?;
            ensure!(
                !leaving || manage::leaving(tx, s)? || clearing::waits(tx, s)?,
                "wanted again"
            );
            ensure!(
                p.through == v.position
                    && p.observed == v.position
                    && tx.query_row(
                        "SELECT (SELECT max(revision) FROM log WHERE actor=?1)=?2
 AND NOT EXISTS(SELECT 1 FROM deliveries WHERE recipient=?1 AND consumed IS NULL AND due_at_ms<=?6)
 AND NOT EXISTS(SELECT 1 FROM service_ends WHERE session=?3 AND epoch=?4)
 AND EXISTS(SELECT 1 FROM service_runs WHERE session=?3 AND epoch=?4 AND worker=?5 AND exited=0)
 AND NOT EXISTS(SELECT 1 FROM service_cursor WHERE session=?3 AND active IS NOT NULL)",
                        (&actor, turn.expected_rev + 1, s, b.epoch, w, (self.now)()),
                        |r| r.get::<_, bool>(0)
                    )?,
                "worker changed"
            );
            Ok(())
        })?;
        Ok(true)
    }
}
