//! Connection-local start status. Outcomes still come only from attempts.
use super::*;
use account_authority as ac;
use std::time::{Duration, Instant};
use tokio::time::Instant as DeliveryInstant;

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

#[derive(Default)]
pub(super) struct Runtime {
    // Last nonzero report on this line, scoped to a single worker.
    pub(super) background: BTreeMap<String, (String, u32)>,
    /// What a planner called the work of its child. It never changes.
    pub(super) tasks: BTreeMap<String, Option<String>>,
    /// Release switches begun by this process. Only for display.
    pub(super) updating: BTreeMap<String, Updating>,
    pub(super) credentials: super::renewed::Tracking,
    pub(super) goals: BTreeMap<String, control::Progress>,
    pub(super) direct: Option<super::direct::Permit>,
    pub(super) automation_wait: BTreeMap<String, automations::StartWait>,
    pub(super) waiting: BTreeMap<String, (String, String, Vec<String>)>,
    /// First starts that had a place on an account closed to agents.
    pub(super) closed_to_agents: BTreeMap<String, String>,
    // Only diagnostic suppression, never proof that a command took effect.
    pub(super) prompts: BTreeMap<String, Flight>,
    pub(super) ending: BTreeMap<String, Flight>,
    /// Who holds the places while the caller of an ended call sleeps.
    pub(super) notice: Vec<String>,
    /// Why the notice for a sleeping caller waits.
    pub(super) notice_why: BTreeMap<String, &'static str>,
    pub(super) sent: BTreeMap<String, (String, Instant)>,
    pub(super) gates: BTreeMap<String, std::mem::Discriminant<StartGate>>,
    pub(super) retry_idle: BTreeMap<String, Instant>,
    pub(super) idle: BTreeMap<String, (String, u64, Instant)>,
    /// When to look again whether a session rested too long, and which did.
    pub(super) cache_look: BTreeMap<String, Instant>,
    pub(super) cache_due: std::collections::BTreeSet<String>,
    pub(super) person: BTreeMap<String, person_send::Sent>,
}

impl Joined {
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
        let person = {
            let mut rt = self.runtime.lock().unwrap();
            let old = std::mem::take(&mut *rt);
            rt.prompts = old.prompts;
            rt.ending = old.ending;
            let grace = DeliveryInstant::now() + DELIVERY_GRACE;
            let rt = &mut *rt;
            for f in rt.prompts.values_mut().chain(rt.ending.values_mut()) {
                if !f.notified {
                    f.until = grace.min(f.sent + DELIVERY_STALL);
                }
            }
            old.person
        };
        for session in person.keys() {
            self.changed(session);
        }
        if self.notices.receiver_count() == 0 {
            return;
        }
        // The socket owner holds the presence lock. Read the affected names
        // off the async thread, without marking any worker as exited.
        let service = self.clone();
        tokio::task::spawn_blocking(move || {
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
                let rule = self.place_rule();
                let occupied = format!(
                    "Waiting for a free start place. Occupied by {}",
                    holders.join(", ")
                );
                // The rule stays whole behind a long list.
                (occupied.chars().take(512 - rule.len())).collect::<String>() + &rule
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
    /// Why an idle session among the holders does not give its place yet.
    fn place_rule(&self) -> String {
        let Ok(Some(rest)) = self.rest_before_place() else {
            return String::new();
        };
        let minutes = rest.as_secs().div_ceil(60);
        let (count, unit) = match minutes {
            0 => return String::new(),
            m if m % 60 == 0 => (m / 60, "hour"),
            m => (m, "minute"),
        };
        let many = if count == 1 { "" } else { "s" };
        format!(". An idle session gives its place after {count} {unit}{many} of rest.")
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
struct WrittenAhead;

impl std::fmt::Display for WrittenAhead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(BUSY)
    }
}

pub(super) fn check_head(db: &Journal, actor: &str, now: u64, unstaged: bool) -> Result<()> {
    match db.next(actor, now)? {
        None => Ok(()),
        Some((_, a::Input::EffectResult(r)))
            if unstaged && matches!(r.outcome, a::Outcome::Written(_)) =>
        {
            bail!(WrittenAhead)
        }
        Some(_) => bail!(BUSY),
    }
}

impl Joined {
    // Settlement can enqueue a result between wait_for_input and lane entry.
    // Release the lane to the dispatcher, then rebuild admission once with
    // fresh state, still holding the original operation's submission guard.
    pub(super) async fn admit_prompt<T, F: Future<Output = Result<T>>>(
        &self,
        session: &str,
        admit: impl Fn() -> F,
    ) -> Result<T> {
        match admit().await {
            Err(e) if e.is::<WrittenAhead>() => {
                self.wait_for_input(&key(session)).await?;
                admit().await
            }
            other => other,
        }
    }
}

#[tokio::test]
async fn prompt_waits_for_a_result_that_won_the_lane() -> Result<()> {
    use std::cell::Cell;
    let tmp = tempfile::tempdir()?;
    let db = Journal::create(&tmp.path().join("db"), &tmp.path().join("stamp"))?;
    let service = Joined::new(db, Arc::default(), "one".into()).hosted("one");
    let actor = key("n-a");
    let result = a::Input::EffectResult(a::EffectResult {
        tag: a::EffectResultTag::EffectResult,
        attempt_id: "first".into(),
        outcome: a::Outcome::Written(a::Written {
            tag: a::WrittenTag::Written,
        }),
    });
    let raw = rusqlite::Connection::open(tmp.path().join("db/ledger.sqlite"))?;
    let runs = Cell::new(0);
    let evaluations = Cell::new(0);
    let pending = service.admit_prompt("n-a", || async {
        runs.set(runs.get() + 1);
        if runs.get() == 1 {
            // The preceding turn starts after the initial empty read.
            assert!(service.db.next(&actor, 0)?.is_none());
            raw.execute("INSERT INTO deliveries(recipient,input_id,due_at_ms,payload) VALUES(?,'result',0,?)", (&actor, serde_json::to_vec(&result)?))?;
            assert!(!check_head(&service.db, &actor, 0, false).unwrap_err().is::<WrittenAhead>());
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
    tokio::time::timeout(Duration::from_secs(3), async {
        tokio::try_join!(pending, dispatch)
    })
    .await??;
    assert_eq!((runs.get(), evaluations.get()), (2, 1));
    // Identical text from another guard carries no proof of non-evaluation.
    let denied: Result<()> = service
        .admit_prompt("n-a", || async {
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
