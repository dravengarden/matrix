//! Only an idle, resumable worker can yield a place to another session.
use super::{capacity::WAKE_PROTECTION, *};
use matrix_config::schema as keys;
use std::time::{Duration, Instant};

struct Used {
    /// It waits for the end of a call.
    caller: bool,
    /// It was started by one. With a minimum idle time it goes first.
    child: bool,
    changed: u64,
}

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
        let (owners, on_machine) = {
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
            runtime.on_machine.retain(|s| pending.contains(s));
            runtime.woken.retain(|_, at| at.elapsed() < WAKE_PROTECTION);
            let own = runtime
                .waiting
                .iter()
                .find(|(s, (_, _, holders))| {
                    !holders.is_empty() && !runtime.on_machine.contains(*s)
                })
                .map(|(_, (_, _, holders))| holders.clone());
            let on_machine = !runtime.on_machine.is_empty();
            // Starts that were accepted already go first.
            let owners = match own {
                None if !on_machine => runtime.notice.clone(),
                own => own.unwrap_or_default(),
            };
            (owners, on_machine)
        };
        // A full Machine takes the place of any of its accounts. One of them
        // chooses at a time, so one waiting start costs one place.
        let machine = self.capacity.clone();
        let choice = machine.as_ref().and_then(|c| c.choice.try_lock().ok());
        let foreign = |s: &String| !self.owns(s).unwrap_or(true);
        let mut shared = owners.iter().any(foreign);
        let owners = machine.as_ref().map_or(owners.clone(), |c| {
            c.keep(&self.scope, pending);
            let all = c.pressed(&self.scope, on_machine || shared);
            match choice {
                Some(_) if owners.is_empty() => {
                    shared = true;
                    all
                }
                None if shared => vec![],
                _ => owners,
            }
        });
        let short = choice.is_some() && machine.as_ref().is_some_and(|c| c.short(&self.everyday));
        // They end at once, those in Trash also with waiting prompts or after a stop.
        let mut leaving = self.leaving_workers().unwrap_or_default();
        leaving.extend(self.clearing_workers().unwrap_or_default());
        if !self.offers.automations
            && self.idle_delay().is_none()
            && owners.is_empty()
            && !short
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
        let mut ending = owners.clone();
        ending.retain(|s|{
            self.db.read_with(|tx|Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM service_ends JOIN service_runs USING(session,epoch) WHERE session=?)",
                [s],|r|r.get::<_,bool>(0))?)).unwrap_or(true)
        });
        // Of another account it may never finish: its worker is unreachable
        // or its outcome waits for a person.
        let ends = match &machine {
            Some(c) if shared => {
                ending.retain(|s| {
                    let view = self.db.read_with(|tx| machine::view(tx, s));
                    !matches!(view, Ok(Some(v)) if v.unreachable)
                });
                c.ending(&owners, &ending)
            }
            _ => !ending.is_empty(),
        };
        let mut pressure = !owners.is_empty() && !ends;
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
        let mut released = false;
        // Off, a place is given at once: the limits of an account are low, and
        // a minimum would make the next session wait for all of it.
        let least = self
            .everyday
            .get(&keys::SESSIONS_RECLAIM_ON_CAPACITY)
            .then(|| self.everyday.get(&keys::SESSIONS_RECLAIM_MIN_IDLE));
        if pressure || short {
            candidates.sort_by_cached_key(|(s, _)| {
                let u = self.last_used(s).unwrap_or(Used {
                    caller: true,
                    child: false,
                    changed: u64::MAX,
                });
                (u.caller, (short || least.is_some()) && !u.child, u.changed)
            });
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
            let gives = pressure && owners.contains(&s) && self.idle_enough(&s, least);
            let short = short && !released && {
                let key = &keys::SESSIONS_MEMORY_RECLAIM_MIN_IDLE;
                self.idle_enough(&s, Some(self.everyday.get(key)))
            };
            if !leaving && self.idle_delay().is_none() && !gives && !short {
                continue;
            }
            match self.sleep_one(&s, &w, gives || short, leaving) {
                Ok(true) => {
                    pressure = false;
                    if short && let Some(c) = &machine {
                        c.releasing(&s);
                        released = true;
                    }
                }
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
    fn last_used(&self, s: &str) -> Result<Used> {
        self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_calls WHERE caller=?1 AND (state='open' OR notice='owed')),
                 EXISTS(SELECT 1 FROM agent_calls WHERE child=?1),
                 coalesce((SELECT changed FROM service_activity WHERE session=?1),0)",
                [s],
                |r| {
                    Ok(Used {
                        caller: r.get(0)?,
                        child: r.get(1)?,
                        changed: r.get(2)?,
                    })
                },
            )?)
        })
    }

    /// Without any event for `least`, and not woken a short time ago.
    fn idle_enough(&self, s: &str, least: Option<Duration>) -> bool {
        let Some(least) = least else { return true };
        !self.runtime.lock().unwrap().woken.contains_key(s)
            && self.last_used(s).is_ok_and(|u| {
                Duration::from_millis((self.now)().saturating_sub(u.changed)) >= least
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
