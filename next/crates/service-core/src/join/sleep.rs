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
        // A Machine that is short of memory says so itself.
        let short = self.short_of_memory().unwrap_or(false);
        if !self.offers.automations
            && !self.offers.renewal
            && self.idle_delay().is_none()
            && !short
            && owners.is_empty()
            && leaving.is_empty()
        {
            return;
        }
        let candidates = link.idle_workers();
        {
            let mut rt = self.runtime.lock().unwrap();
            rt.idle.retain(|s, (w, _, _)| {
                candidates.iter().any(|(id, worker)| id == s && w == worker)
            });
            rt.cache_look
                .retain(|s, _| candidates.iter().any(|(id, _)| id == s));
            rt.cache_due
                .retain(|s| candidates.iter().any(|(id, _)| id == s));
        }
        let mut owners = self.yielding(owners).unwrap_or_default();
        let mut pressure = !owners.is_empty();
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
        // A worker that is dead frees its place in any case.
        if pressure && self.keeps_places().unwrap_or(false) {
            pressure = false;
            owners.clear();
        }
        if pressure {
            owners = self.rested_long(owners).unwrap_or_default();
            pressure = !owners.is_empty();
        }
        let mut candidates = candidates;
        let wanted = short
            .then(|| self.memory_turn(&candidates).unwrap_or_default())
            .flatten();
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
            let memory = !leaving && wanted.as_ref() == Some(&s);
            let place = pressure && owners.contains(&s);
            let rested = !leaving && self.renewal_due(&s);
            if !leaving && !memory && !rested && self.idle_delay().is_none() && !place {
                continue;
            }
            let slept = self.sleep_one(&s, &w, place || memory, leaving, rested);
            if memory {
                self.memory_told(&s, &w, matches!(slept, Ok(true)));
            }
            match slept {
                Ok(true) => pressure = false,
                Ok(false) => {}
                Err(_) => {
                    self.runtime.lock().unwrap().idle.remove(&s);
                }
            }
        }
    }

    fn yielding(&self, owners: Vec<String>) -> Result<Vec<String>> {
        if owners.is_empty() {
            return Ok(owners);
        }
        self.db.read_with(|tx| {
            let mut local = Vec::new();
            for s in owners {
                // A shared account lists holders on every Machine. The
                // worker binding names the route for this specific place.
                if machine::view(tx, &s)?.is_none_or(|v| v.binding.account != self.scope) {
                    continue;
                }
                // Wait for an End that can still free a place here.
                if self.end_under_way(tx, &s)? {
                    return Ok(Vec::new());
                }
                local.push(s);
            }
            Ok(local)
        })
    }

    /// Who was idle for longest gives its place first, and a caller with a
    /// call that runs or has yet to be told of its end after all others.
    /// Otherwise a caller and its child would take the place from each other
    /// while a third session does not need its own.
    pub(super) fn last_used(&self, s: &str) -> Result<(bool, u64)> {
        self.db.read_with(|tx| {
            Ok(tx.query_row(
                // Only what is open or owed now, never the past of the session.
                "SELECT EXISTS(SELECT 1 FROM agent_calls INDEXED BY agent_call_active WHERE state='open' AND caller=?1
                 UNION ALL SELECT 1 FROM agent_calls INDEXED BY agent_call_due WHERE notice='owed' AND caller=?1
                 UNION ALL SELECT 1 FROM agent_watches INDEXED BY agent_watch_open WHERE state='open' AND caller=?1
                 UNION ALL SELECT 1 FROM agent_watches INDEXED BY agent_watch_due WHERE notice='owed' AND caller=?1),
                 coalesce((SELECT changed FROM service_activity WHERE session=?1),0)",
                [s],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
    }

    fn sleep_one(
        &self,
        s: &str,
        w: &str,
        pressure: bool,
        leaving: bool,
        rested: bool,
    ) -> Result<bool> {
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
        let rests = (pressure || rested)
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
        if !pressure && !leaving && !rested && !self.idle_delay().is_some_and(|d| age >= d) {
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

#[test]
fn unanswered_end_only_reserves_a_yield_on_its_own_machine() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = Journal::create(&dir.path().join("db"), &dir.path().join("stamp"))?;
    Joined::install_events(&db)?;
    db.write_with(|tx| {
        for (s, scope) in [("n-near", "first"), ("n-away", "second")] {
            let view = machine_link::View::new(machine_link::Session {
                account: scope.into(),
                epoch: 1,
                worker: Some("worker".into()),
                launch: machine_wire::StartSession {
                    session_id: s.into(),
                    provider: "antigravity".into(),
                    provider_version: "1".into(),
                    provider_generation_digest: "digest".into(),
                    generation: "worker".into(),
                    provider_auth_generation: Some(1),
                    ..Default::default()
                },
            })
            .unwrap();
            tx.execute(
                "INSERT INTO link_views VALUES(?,?)",
                (s, serde_json::to_vec(&view)?),
            )?;
        }
        tx.execute(
            "INSERT INTO service_ends VALUES('n-away',1,'worker','worker','open',0)",
            [],
        )?;
        Ok(())
    })?;
    let service =
        |scope: &str| Joined::new(db.clone(), Arc::default(), scope.into()).hosted("first");
    let holders = || vec!["n-away".to_owned(), "n-near".to_owned()];
    assert_eq!(service("first").yielding(holders())?, ["n-near"]);
    assert!(service("second").yielding(holders())?.is_empty());
    assert!(service("first").yielding(vec!["n-away".into()])?.is_empty());
    Ok(())
}
