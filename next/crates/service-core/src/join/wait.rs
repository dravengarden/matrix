//! Connection-local start status. Outcomes still come only from attempts.
use super::*;
use account_authority as ac;
use clock::Instant;
use clock::Instant as DeliveryInstant;
use std::time::Duration;

pub(super) const START_TIMEOUT: Duration = Duration::from_secs(30);

const DELIVERY_GRACE: Duration = Duration::from_secs(30);
const DELIVERY_STALL: Duration = Duration::from_secs(300);

// The deadline is only for offering a person End. It cannot change an
// outcome, retry a write, or release the worker. Repeated busy reports
// must not restart the five-minute clock.
pub(super) struct Flight {
    pub id: String,
    sent: DeliveryInstant,
    until: DeliveryInstant,
    working: bool,
    notified: bool,
    /// For the looks at a prompt before its first byte.
    pub claimed: Option<std::sync::Arc<super::machine::Claimed>>,
}

impl Flight {
    pub fn new(id: String) -> Self {
        let sent = DeliveryInstant::now();
        Self {
            id,
            sent,
            until: sent + DELIVERY_STALL,
            working: false,
            notified: false,
            claimed: None,
        }
    }
    pub fn quiet(&self, id: &str) -> bool {
        self.id == id && DeliveryInstant::now() < self.until
    }
    pub fn snapshot(&mut self, working: bool, now: DeliveryInstant) {
        if working {
            self.until = self.sent + DELIVERY_STALL;
        } else if self.working || now >= self.sent + DELIVERY_GRACE {
            // Early idle frames may already have been on the wire at send.
            self.until = self.sent + DELIVERY_GRACE;
        }
        self.working = working;
    }
    pub fn changed(&mut self, now: DeliveryInstant) -> bool {
        let due = now >= self.until;
        std::mem::replace(&mut self.notified, due) != due
    }
}

pub(super) struct Gap {
    proof: String,
    since: Instant,
    shown: bool,
}
/// Most gaps close by themselves. Only one that lasts is worth a word.
const LASTS: std::time::Duration = std::time::Duration::from_secs(3);

/// What the page says for a refusal of the line that passes.
fn gap_text(proof: &str) -> &'static str {
    match proof {
        "waiting-offline" => "its Machine is not connected",
        "waiting-execution" => "the workspace on the Machine with its files is not ready",
        "waiting-worker" => "its worker is not ready",
        "waiting-binding" => "its worker is not confirmed",
        "waiting-worker-limit" => "its Machine runs as many workers as it may",
        "waiting-floor" => "the network rule of its Machine is not confirmed",
        "waiting-options" => "the worker has not confirmed its options",
        "waiting-attempt" => "the outcome of an earlier message is open",
        "waiting-storage" => "the service cannot record it now",
        "waiting-write" => "the line to its Machine is busy",
        _ => "it cannot be sent yet",
    }
}

#[derive(Default)]
pub(super) struct Runtime {
    // Last nonzero report on this line, scoped to a single worker.
    pub(super) background: BTreeMap<String, (String, u32)>,
    /// Where a worker asked questions it still lists, one for each session.
    pub(super) questions: BTreeMap<String, super::answers::Asked>,
    /// What a planner called the work of its child. It never changes.
    pub(super) tasks: BTreeMap<String, Option<String>>,
    /// Release switches begun by this process. Only for display.
    pub(super) updating: BTreeMap<String, Updating>,
    pub(super) credentials: super::renewed::Tracking,
    pub(super) goals: BTreeMap<String, control::Progress>,
    pub(super) direct: Option<super::direct::Permit>,
    pub(super) automation_wait: BTreeMap<String, automations::StartWait>,
    /// Since when the worker of a run has not confirmed its options.
    pub(super) automation_asked: BTreeMap<String, clock::Instant>,
    pub(super) waiting: BTreeMap<String, (String, String, Vec<String>)>,
    /// First starts that had a place on an account closed to agents.
    pub(super) closed_to_agents: BTreeMap<String, String>,
    /// Why the account does not let a prompt leave whose worker runs.
    pub(super) turns: BTreeMap<String, (String, String)>,
    // Only diagnostic suppression, never proof that a command took effect.
    pub(super) prompts: BTreeMap<String, Flight>,
    pub(super) ending: BTreeMap<String, Flight>,
    /// Workers going to sleep. Only for display, so the ledger does not have it.
    pub(super) asleep: BTreeMap<String, super::waking::Asleep>,
    /// Who holds the places while the caller of an ended call sleeps.
    pub(super) notice: Vec<String>,
    /// Why the notice for a sleeping caller waits.
    pub(super) notice_why: BTreeMap<String, &'static str>,
    pub(super) sent: BTreeMap<String, (String, Instant)>,
    pub(super) gates: BTreeMap<String, std::mem::Discriminant<StartGate>>,
    /// Why the next start or prompt of a session did not leave yet.
    pub(super) gaps: BTreeMap<String, Gap>,
    pub(super) retry_idle: BTreeMap<String, Instant>,
    pub(super) idle: BTreeMap<String, (String, u64, Instant)>,
    /// When to look again whether a session rested too long, and which did.
    pub(super) cache_look: BTreeMap<String, Instant>,
    pub(super) cache_due: std::collections::BTreeSet<String>,
    pub(super) person: BTreeMap<String, person_send::Sent>,
}

impl Joined {
    /// `None` once nothing is in the way any more.
    pub(super) fn note_gap(&self, s: &str, proof: Option<&str>) {
        // A place, the pacing or the account. The start says which.
        let proof = proof.filter(|p| *p != "waiting-admission");
        let mut rt = self.runtime.lock().unwrap();
        let changed = match proof {
            None => rt.gaps.remove(s).is_some_and(|g| g.shown),
            Some(proof) => match rt.gaps.get_mut(s) {
                Some(g) if g.proof == proof => {
                    let due = !g.shown && g.since.elapsed() >= LASTS;
                    g.shown |= due;
                    due
                }
                _ => rt
                    .gaps
                    .insert(
                        s.into(),
                        Gap {
                            proof: proof.into(),
                            since: Instant::now(),
                            shown: false,
                        },
                    )
                    .is_some_and(|g| g.shown),
            },
        };
        drop(rt);
        if changed {
            self.changed(s);
        }
    }
    pub(super) fn gap(&self, s: &str) -> Option<&'static str> {
        let rt = self.runtime.lock().unwrap();
        rt.gaps
            .get(s)
            .filter(|g| g.shown)
            .map(|g| gap_text(&g.proof))
    }
    pub(super) fn delivery_wait(&self, s: &str, id: &str) -> bool {
        self.runtime
            .lock()
            .unwrap()
            .prompts
            .get(s)
            .is_some_and(|f| f.quiet(id))
    }
    // Only for an unresolved prompt pinned to this worker. An End can
    // be requested while work is stalled, but the wire still waits for idle.
    pub(super) fn defer_end(
        &self,
        tx: &rusqlite::Transaction<'_>,
        v: &machine_link::View,
        id: &str,
    ) -> Result<bool> {
        if v.turn.is_some() || v.uncertain_effect || !v.permissions.is_empty() {
            return Ok(false);
        }
        let s = &v.binding.launch.session_id;
        match v.end_refusal.as_deref() {
            // A background task is independent of the pending turn. A
            // matching late idle report can expose the offer as usual.
            Some("session has background work in progress") => {
                return Ok(!self.delivery_wait(s, id));
            }
            Some("session has queued prompts" | "session is busy" | "session is starting") => {}
            _ => return Ok(false),
        }
        let effect = {
            let rt = self.runtime.lock().unwrap();
            if rt
                .prompts
                .get(s)
                .is_some_and(|f| f.id == id && f.sent.elapsed() >= DELIVERY_STALL)
            {
                return Ok(true);
            }
            rt.ending
                .get(s)
                .filter(|f| f.sent.elapsed() >= DELIVERY_STALL)
                .map(|f| f.id.clone())
        };
        let Some(effect) = effect else {
            return Ok(false);
        };
        Ok(tx.query_row("SELECT EXISTS(SELECT 1 FROM service_ends WHERE session=? AND epoch=? AND worker=? AND target=? AND effect=?)",
            (s,v.binding.epoch,v.end_epoch(),id,effect),|r|r.get(0))?)
    }
    pub fn disconnected(&self) {
        let (person, asleep): (_, Vec<_>) = {
            let mut rt = self.runtime.lock().unwrap();
            let old = std::mem::take(&mut *rt);
            rt.prompts = old.prompts;
            rt.ending = old.ending;
            rt.asleep = old.asleep;
            // What was read of a worker stays true on its next line.
            rt.questions = old.questions;
            let grace = DeliveryInstant::now() + DELIVERY_GRACE;
            let rt = &mut *rt;
            for f in rt.prompts.values_mut().chain(rt.ending.values_mut()) {
                if !f.notified {
                    f.until = grace.min(f.sent + DELIVERY_STALL);
                }
            }
            (old.person, rt.asleep.keys().cloned().collect())
        };
        for session in person.keys().chain(&asleep) {
            self.changed(session);
        }
        if !self.notices.wanted() {
            return;
        }
        // The socket owner holds the presence lock. Read the affected names
        // off the async thread, without marking any worker as exited.
        let service = self.clone();
        tasks::blocking(move || {
            let sessions = service.db.read_with(|tx| {
                let mut rows = tx.prepare("SELECT session FROM service_runs WHERE exited=0")?;
                let mut names = Vec::new();
                for row in rows.query_map([], |r| r.get::<_, String>(0))? {
                    let id = row?;
                    if Self::registration_in(tx, &id)?
                        .is_some_and(|r| r.account().unwrap_or(&service.original) == service.scope)
                    {
                        names.push(id);
                    }
                }
                Ok(names)
            });
            if let Ok(names) = sessions {
                for id in names {
                    service.changed(&id);
                }
            }
        });
    }
    pub(super) fn wait_for(
        &self,
        a: &ac::Attempt,
        state: &ac::State,
        reopening: bool,
        r: &ac::Refusal,
    ) {
        let mut holders = Vec::new();
        let reason = match r.why {
            ac::Reason::SessionsAtOnce => {
                holders = state
                    .sessions
                    .iter()
                    .filter(|(_, s)| s.start.is_some())
                    .map(|(k, _)| k.clone())
                    .collect();
                format!(
                    "Waiting for a free start place. Occupied by {}",
                    holders.join(", ")
                )
            }
            ac::Reason::Pace | ac::Reason::StartsPerHour => {
                let why = if r.why == ac::Reason::StartsPerHour {
                    if a.by != ac::By::Person {
                        "hourly start limit, of which the last 5 are kept for people"
                    } else {
                        "hourly start limit"
                    }
                } else if reopening {
                    "start pacing after restart"
                } else {
                    "start pacing"
                };
                format!(
                    "Waiting for {why}. Next check in {} ms.",
                    r.again_ms.unwrap_or(1000)
                )
            }
            _ => return,
        };
        self.runtime.lock().unwrap().waiting.insert(
            a.session.clone(),
            (a.id.clone(), reason.chars().take(512).collect(), holders),
        );
    }
    /// The same for a turn, `None` once it is permitted.
    pub(super) fn turn_waits(&self, a: &ac::Attempt, state: &ac::State, r: Option<&ac::Refusal>) {
        let reason = r.map(|r| match r.why {
            ac::Reason::TurnsAtOnce => {
                let busy = state
                    .sessions
                    .iter()
                    .filter(|(_, s)| s.turn.is_some())
                    .map(|(k, _)| k.as_str())
                    .collect::<Vec<_>>();
                format!("Waiting for a free turn. Occupied by {}", busy.join(", "))
            }
            ac::Reason::Spent => {
                "Waiting for points for turns that no person sends. None are left.".into()
            }
            ac::Reason::PersonNeeded => "Waiting for a message from a person.".into(),
            ac::Reason::Held { .. } => "Account is on hold.".into(),
            ac::Reason::CrashLoop => "Waiting for the end of the crash brake.".into(),
            _ => "Waiting for the account to permit its turn.".into(),
        });
        let next = reason.map(|text| (a.id.clone(), text.chars().take(512).collect()));
        let mut rt = self.runtime.lock().unwrap();
        let old = match next.clone() {
            Some(next) => rt.turns.insert(a.session.clone(), next),
            None => rt.turns.remove(&a.session),
        };
        drop(rt);
        if old != next {
            self.changed(&a.session);
        }
    }
    /// Only a call shows it: its caller must see that nothing runs.
    pub(super) fn waiting_turn(&self, s: &str) -> Result<Option<Start>> {
        let Some((attempt, reason)) = self.runtime.lock().unwrap().turns.get(s).cloned() else {
            return Ok(None);
        };
        let held = self.db.read_with(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_calls JOIN service_ops
                 ON session=child AND id='command:'||prompt
                 WHERE child=?1 AND state='open' AND attempt=?2)
                 AND NOT EXISTS(SELECT 1 FROM attempts WHERE attempt_id=?2)",
                (s, attempt),
                |r| r.get::<_, bool>(0),
            )?)
        })?;
        Ok(held.then_some(Start::Pending(Pending {
            tag: PendingTag::Waiting,
            reason,
        })))
    }
    pub(super) fn waiting_start(&self, s: &str, id: &str) -> Option<Start> {
        let rt = self.runtime.lock().unwrap();
        let (attempt, reason, _) = rt.waiting.get(s)?;
        (attempt == id).then(|| {
            Start::Pending(Pending {
                tag: PendingTag::Waiting,
                reason: reason.clone(),
            })
        })
    }
    pub(super) fn live_start(&self, s: &str, id: &str) -> bool {
        self.runtime
            .lock()
            .unwrap()
            .sent
            .get(s)
            .is_some_and(|(a, t)| a == id && t.elapsed() < START_TIMEOUT)
    }
}

// Only Host::prepare can return this signal, before the Pack sees the
// command. A restart may already have evaluated a staged decision.
#[derive(Debug)]
struct Ahead;

impl std::fmt::Display for Ahead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(BUSY)
    }
}

tokio::task_local! {
    /// The dispatcher is in the part of its pass that tells callers. It cannot
    /// wait for an input there: no other task takes one.
    pub(super) static IN_PASS: ();
}

pub(super) fn check_head(db: &Journal, actor: &str, now: u64, unstaged: bool) -> Result<()> {
    match db.next(actor, now)? {
        None => Ok(()),
        Some(_) if unstaged => bail!(Ahead),
        Some(_) => bail!(BUSY),
    }
}

impl Joined {
    // A result or a worker's event can come in between wait_for_input and lane
    // entry. Release the lane to it, then rebuild admission with fresh state,
    // still holding the original operation's submission guard. A page repeats a
    // busy answer twice only, so that is left for a session that never rests.
    pub(super) async fn admit<T, F: Future<Output = Result<T>>>(
        &self,
        session: &str,
        admit: impl Fn() -> F,
    ) -> Result<T> {
        let mut tries = 1;
        loop {
            match admit().await {
                Err(e) if e.is::<Ahead>() && tries < 8 => {
                    tries += 1;
                    if !self.blocked(session)? {
                        self.wait_for_input(&key(session)).await?;
                    }
                }
                other => return other,
            }
        }
    }
}

#[cfg(test)]
#[tasks::test]
async fn a_command_waits_for_an_input_that_won_the_lane() -> Result<()> {
    let written = a::Input::EffectResult(a::EffectResult {
        tag: a::EffectResultTag::EffectResult,
        attempt_id: "first".into(),
        outcome: a::Outcome::Written(a::Written {
            tag: a::WrittenTag::Written,
        }),
    });
    let event = a::Input::WorkerEvent(a::WorkerEvent {
        tag: a::WorkerEventTag::WorkerEvent,
        payload: "{}".into(),
    });
    for input in [written, event] {
        won_the_lane(input).await?;
    }
    Ok(())
}

#[cfg(test)]
async fn won_the_lane(result: a::Input) -> Result<()> {
    use std::cell::Cell;
    let tmp = tempfile::tempdir()?;
    let db = Journal::create(&tmp.path().join("db"), &tmp.path().join("stamp"))?;
    Joined::install_events(&db)?;
    let service = Joined::new(db, Arc::default(), "one".into()).hosted("one");
    let actor = key("n-a");
    let raw = rusqlite::Connection::open(tmp.path().join("db/ledger.sqlite"))?;
    let runs = Cell::new(0);
    let evaluations = Cell::new(0);
    let pending = service.admit("n-a", || async {
        runs.set(runs.get() + 1);
        if runs.get() == 1 {
            // The preceding turn starts after the initial empty read.
            assert!(service.db.next(&actor, 0)?.is_none());
            raw.execute("INSERT INTO deliveries(recipient,input_id,due_at_ms,payload) VALUES(?,'result',0,?)", (&actor, serde_json::to_vec(&result)?))?;
            assert!(!check_head(&service.db, &actor, 0, false).unwrap_err().is::<Ahead>());
        }
        check_head(&service.db, &actor, 0, true)?;
        evaluations.set(evaluations.get() + 1);
        Ok(())
    });
    let dispatch = async {
        service.dispatch.notified().await;
        assert_eq!(evaluations.get(), 0);
        raw.execute(
            "DELETE FROM deliveries WHERE recipient=? AND input_id='result'",
            [&actor],
        )?;
        service.recovered();
        Ok::<_, anyhow::Error>(())
    };
    clock::timeout(Duration::from_secs(3), async {
        tokio::try_join!(pending, dispatch)
    })
    .await??;
    assert_eq!((runs.get(), evaluations.get()), (2, 1));
    // Identical text from another guard carries no proof of non-evaluation.
    let denied: Result<()> = service
        .admit("n-a", || async {
            evaluations.set(evaluations.get() + 1);
            bail!(BUSY)
        })
        .await;
    assert_eq!(denied.unwrap_err().to_string(), BUSY);
    assert_eq!(evaluations.get(), 2);
    Ok(())
}

#[test]
fn delivery_deadline_needs_late_idle_or_a_long_stall() {
    let mut f = Flight::new("attempt".into());
    let start = f.sent;
    let at = |s| start + Duration::from_secs(s);
    f.snapshot(false, at(1));
    assert!(!f.changed(at(31)));
    f.snapshot(false, at(32));
    assert!(f.changed(at(32)));
    assert!(!f.changed(at(33)));
    f.snapshot(true, at(34));
    assert!(f.changed(at(34)));
    for s in 35..300 {
        f.snapshot(true, at(s));
        assert!(!f.changed(at(s)));
    }
    assert!(f.changed(at(300)));
    assert!(!f.changed(at(301)));
}

#[test]
fn a_gap_that_lasts_is_named() {
    let root = tempfile::tempdir().unwrap();
    let db = Journal::create(&root.path().join("db"), &root.path().join("stamp")).unwrap();
    let service = Joined::new(db, Arc::default(), "fixture".into());
    service.note_gap("n-a", Some("waiting-offline"));
    assert_eq!(service.gap("n-a"), None, "most close at once");
    let long = || {
        let mut rt = service.runtime.lock().unwrap();
        rt.gaps.get_mut("n-a").unwrap().since -= LASTS;
    };
    long();
    service.note_gap("n-a", Some("waiting-offline"));
    assert_eq!(service.gap("n-a"), Some("its Machine is not connected"));
    service.note_gap("n-a", Some("waiting-floor"));
    assert_eq!(service.gap("n-a"), None);
    long();
    service.note_gap("n-a", Some("waiting-floor"));
    assert!(service.gap("n-a").is_some());
    service.note_gap("n-a", None);
    assert_eq!(service.gap("n-a"), None);
}
