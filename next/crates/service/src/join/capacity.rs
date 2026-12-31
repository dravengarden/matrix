//! What one Machine takes, over all accounts that have it: the number of worker
//! places and whether it is draining, as it reports them, and its memory. A
//! start that does not fit waits; opening a session is never refused.
//!
//! The rules and times are those of the old Service: `resource_block` in
//! `session_maintenance.rs`, `session_reclaim.rs` and `memory_reclaim.rs`.
use matrix_config::{Handle, schema as keys};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// A session woken within this time never gives its place to another one.
pub(super) const WAKE_PROTECTION: Duration = Duration::from_mins(10);
/// A report older than this no longer describes the Machine; act on none.
const SAMPLE_MAX_AGE: Duration = Duration::from_secs(60);
/// How long a hibernation may take to release its worker before the next
/// decision proceeds anyway on a fresh sample.
const RELEASE_TIMEOUT: Duration = Duration::from_secs(60);
/// No start below this, and half of it more for each worker that starts.
const WAKE_HEADROOM: u64 = 1 << 30;
const DRAINING: &str = "Machine is draining";
const MEMORY_UNKNOWN: &str = "waiting for a fresh memory observation";
const MEMORY: &str = "waiting for memory; idle sessions can release resources";

/// The sessions of every account that hold a place on this Machine.
pub(crate) type Holders = dyn Fn() -> Vec<String> + Send + Sync;
pub(crate) type Starting = dyn Fn(&[String]) -> usize + Send + Sync;

pub(crate) struct Capacity {
    holders: Box<Holders>,
    /// How many of these have a worker that is still starting.
    starting: Box<Starting>,
    state: Mutex<State>,
    /// One choice at a time on a Machine, whichever account makes it.
    pub(super) choice: Mutex<()>,
}

#[derive(Default)]
struct State {
    /// The number of places and draining. `None` until the Machine reported.
    places: Option<(usize, bool)>,
    /// Memory headroom and when it was read.
    memory: Option<(u64, Instant)>,
    /// The memory a new worker may count on. `None` until the Machine reported.
    room: Option<(u64, Instant)>,
    /// The accounts of which a start waits for a place on this Machine.
    waiting: std::collections::BTreeSet<String>,
    /// The starts that wait, of every account. The longest waiter goes first.
    line: BTreeMap<String, Waiter>,
    /// The Ends in progress and since when they are seen.
    ends: BTreeMap<String, Instant>,
    reclaim: Reclaim,
}

struct Waiter {
    scope: String,
    since: Instant,
    /// When it last lacked nothing but a place here. Only then it holds back
    /// others. Each account asks for itself, so one that stopped asking must
    /// not hold them forever.
    ready: Option<Instant>,
}

impl State {
    /// How many starts go before this one.
    fn ahead(&self, session: &str) -> usize {
        let since = self.line.get(session).map(|w| w.since);
        self.line
            .iter()
            .filter(|(s, w)| {
                *s != session
                    && w.ready.is_some_and(|at| at.elapsed() < RELEASE_TIMEOUT)
                    && since.is_none_or(|mine| w.since < mine)
            })
            .count()
    }
}

#[derive(Default)]
struct Reclaim {
    reclaiming: bool,
    pending: Option<Pending>,
}

struct Pending {
    session: String,
    at: Instant,
    /// The report the decision was taken on.
    observed: Instant,
    /// The newest report when the worker was seen released; the memory it
    /// freed shows only in a report taken after that.
    released_at_report: Option<Instant>,
}

impl Pending {
    /// Whether the hibernation is reflected in the report of `observed`.
    fn settled(&mut self, released: bool, observed: Instant) -> bool {
        if !released {
            return self.at.elapsed() >= RELEASE_TIMEOUT && observed > self.observed;
        }
        match self.released_at_report {
            None => {
                self.released_at_report = Some(observed);
                false
            }
            Some(report) => observed > report,
        }
    }
}

/// Why a start waits, and who holds the places.
pub(super) struct Full {
    pub reason: String,
    pub holders: Vec<String>,
}

impl Capacity {
    pub(crate) fn new(
        holders: impl Fn() -> Vec<String> + Send + Sync + 'static,
        starting: impl Fn(&[String]) -> usize + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            holders: Box::new(holders),
            starting: Box::new(starting),
            state: Default::default(),
            choice: Mutex::new(()),
        })
    }
    pub(crate) fn report(&self, max_sessions: u32, draining: bool) {
        self.state.lock().unwrap().places = Some((max_sessions as usize, draining));
    }
    pub(crate) fn memory(&self, headroom: Option<u64>, available: u64) {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap();
        state.memory = headroom.map(|bytes| (bytes, now));
        state.room = Some((headroom.unwrap_or(available).min(available), now));
    }

    /// A Machine that never reported its memory keeps its places only. Once it
    /// did, an old report cannot admit a burst.
    fn memory_wait(&self, holders: &[String]) -> Option<&'static str> {
        let (room, observed) = self.state.lock().unwrap().room?;
        if observed.elapsed() > SAMPLE_MAX_AGE {
            return Some(MEMORY_UNKNOWN);
        }
        // Starting workers still have allocations ahead of them.
        let starting = (self.starting)(holders) as u64;
        (room < WAKE_HEADROOM.saturating_add(starting.saturating_mul(512 << 20))).then_some(MEMORY)
    }

    /// A session that has a place on the Machine needs no other one.
    pub(super) fn full(&self, session: &str) -> Option<Full> {
        let (max, draining) = self.state.lock().unwrap().places?;
        let holders = (self.holders)();
        if holders.iter().any(|s| s == session) {
            return None;
        }
        if draining {
            return Some(Full {
                reason: DRAINING.into(),
                holders: vec![],
            });
        }
        let ahead = self.state.lock().unwrap().ahead(session);
        if holders.len() + ahead >= max {
            return Some(Full {
                reason: super::wait::occupied(&holders),
                holders,
            });
        }
        self.memory_wait(&holders).map(|reason| Full {
            reason: reason.into(),
            holders: vec![],
        })
    }

    /// This start waits; `ready` when it lacks nothing but a place here. Its
    /// turn counts from its first wait, whatever it waited for.
    pub(super) fn waits(&self, scope: &str, session: &str, ready: bool) {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap();
        let waiter = state.line.entry(session.into()).or_insert(Waiter {
            scope: scope.into(),
            since: now,
            ready: None,
        });
        waiter.ready = ready.then_some(now);
    }
    /// It cannot start now, whatever the Machine takes. It keeps its turn.
    pub(super) fn held(&self, session: &str) {
        if let Some(waiter) = self.state.lock().unwrap().line.get_mut(session) {
            waiter.ready = None;
        }
    }
    pub(super) fn starts(&self, session: &str) {
        self.state.lock().unwrap().line.remove(session);
    }
    pub(super) fn keep(&self, scope: &str, pending: &[String]) {
        let mut state = self.state.lock().unwrap();
        state
            .line
            .retain(|s, w| w.scope != scope || pending.contains(s));
    }

    /// Whether a place is about to become free: one of `ending` ends for less
    /// than the time a release may take. `holders` are those that were asked.
    pub(super) fn ending(&self, holders: &[String], ending: &[String]) -> bool {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap();
        state
            .ends
            .retain(|s, _| !holders.contains(s) || ending.contains(s));
        ending.iter().fold(false, |any, s| {
            let since = *state.ends.entry(s.clone()).or_insert(now);
            any | (now.duration_since(since) < RELEASE_TIMEOUT)
        })
    }

    pub(crate) fn free(&self, session: &str) -> bool {
        self.full(session).is_none()
    }
    /// Of whom one would have to end before this session can start here.
    /// `waits` is the answer of its account. Draining, no end would help.
    pub(crate) fn instead(&self, session: &str, waits: Vec<String>) -> Vec<String> {
        match self.full(session) {
            Some(f) if waits.is_empty() || f.holders.is_empty() => f.holders,
            _ => waits,
        }
    }

    /// Whether a start of any account waits for a place here. `own` says it
    /// for the account that asks.
    pub(super) fn pressed(&self, scope: &str, own: bool) -> Vec<String> {
        let places = {
            let mut state = self.state.lock().unwrap();
            if own {
                state.waiting.insert(scope.into());
            } else {
                state.waiting.remove(scope);
            }
            state.places.filter(|_| !state.waiting.is_empty())
        };
        let Some((max, false)) = places else {
            return vec![];
        };
        let holders = (self.holders)();
        if holders.len() >= max {
            holders
        } else {
            vec![]
        }
    }

    /// Whether one session should now release its memory. One at a time: each
    /// decision uses a report that already reflects the previous one.
    pub(super) fn short(&self, everyday: &Handle) -> bool {
        let holders = (self.holders)();
        let mut state = self.state.lock().unwrap();
        if !everyday.get(&keys::SESSIONS_MEMORY_RECLAIM) {
            state.reclaim = Reclaim::default();
            return false;
        }
        let Some((headroom, observed)) = state.memory else {
            return false;
        };
        if observed.elapsed() > SAMPLE_MAX_AGE {
            return false;
        }
        let reclaim = &mut state.reclaim;
        if let Some(pending) = reclaim.pending.as_mut() {
            let released = !holders.contains(&pending.session);
            if !pending.settled(released, observed) {
                return false;
            }
            reclaim.pending = None;
        }
        // Hysteresis: start below `below`, keep going until `until`.
        let below = everyday.get(&keys::SESSIONS_MEMORY_RECLAIM_BELOW);
        let until = everyday
            .get(&keys::SESSIONS_MEMORY_RECLAIM_UNTIL)
            .max(below);
        reclaim.reclaiming = headroom < if reclaim.reclaiming { until } else { below };
        reclaim.reclaiming
    }
    pub(super) fn releasing(&self, session: &str) {
        let mut state = self.state.lock().unwrap();
        let Some((_, observed)) = state.memory else {
            return;
        };
        state.reclaim.pending = Some(Pending {
            session: session.into(),
            at: Instant::now(),
            observed,
            released_at_report: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capacity(names: &[&str]) -> Arc<Capacity> {
        let names: Vec<String> = names.iter().map(|s| (*s).into()).collect();
        Capacity::new(move || names.clone(), |_| 1)
    }

    #[test]
    fn a_full_or_draining_machine_holds_only_new_places() {
        let c = capacity(&["n-a", "n-b"]);
        assert!(c.full("n-c").is_none(), "the Machine has not reported");
        c.report(3, false);
        assert!(c.full("n-c").is_none());
        for places in [2, 1] {
            c.report(places, false);
            assert_eq!(c.full("n-c").unwrap().holders, ["n-a", "n-b"]);
            assert!(c.full("n-a").is_none());
        }
        c.report(9, true);
        let full = c.full("n-c").unwrap();
        assert_eq!((full.reason.as_str(), full.holders.len()), (DRAINING, 0));
        assert!(c.full("n-a").is_none());
    }

    #[test]
    fn nothing_starts_without_memory() {
        let c = capacity(&["n-a"]);
        c.report(3, false);
        // One worker starts, so a new one needs 1.5 GiB.
        let reason = |c: &Capacity| c.full("n-b").map(|full| full.reason);
        assert_eq!(reason(&c), None, "the Machine has not reported");
        for (headroom, available, waits) in [
            (Some(3 << 29), u64::MAX, None),
            (Some((3 << 29) - 1), u64::MAX, Some(MEMORY)),
            (Some(u64::MAX), 1, Some(MEMORY)),
            (None, 1, Some(MEMORY)),
            (None, 3 << 29, None),
        ] {
            c.memory(headroom, available);
            assert_eq!(reason(&c).as_deref(), waits);
        }
        c.memory(Some(1), 1);
        assert!(c.full("n-a").is_none(), "it has its place");
        assert!(c.full("n-b").unwrap().holders.is_empty());
        let old = Instant::now().checked_sub(SAMPLE_MAX_AGE * 2).unwrap();
        c.state.lock().unwrap().room = Some((u64::MAX, old));
        assert_eq!(reason(&c).as_deref(), Some(MEMORY_UNKNOWN));
    }

    #[test]
    fn a_waiting_start_presses_every_account_until_it_stops_waiting() {
        let c = capacity(&["n-a"]);
        c.report(1, false);
        assert!(c.pressed("one", false).is_empty());
        assert_eq!(c.pressed("one", true), ["n-a"]);
        assert_eq!(c.pressed("two", false), ["n-a"]);
        for (places, draining) in [(2, false), (1, true)] {
            c.report(places, draining);
            assert!(c.pressed("two", false).is_empty());
        }
        c.report(1, false);
        assert!(c.pressed("one", false).is_empty());
    }

    #[test]
    fn the_longest_waiter_of_all_accounts_goes_first() {
        let c = capacity(&["n-a"]);
        c.report(1, false);
        c.waits("one", "n-1", true);
        c.waits("two", "n-2", true);
        c.report(2, false);
        // The place is for the first, whoever asks first.
        assert!(c.full("n-2").is_some() && c.full("n-3").is_some());
        assert!(c.full("n-1").is_none());
        // Held, it keeps its turn but holds nobody back.
        c.held("n-1");
        assert!(c.full("n-2").is_none());
        c.waits("one", "n-1", true);
        assert!(c.full("n-2").is_some());
        // An account that stopped asking holds nobody back either.
        let past = Instant::now().checked_sub(RELEASE_TIMEOUT);
        c.state.lock().unwrap().line.get_mut("n-1").unwrap().ready = past;
        assert!(c.full("n-2").is_none());
        c.waits("one", "n-1", true);
        c.starts("n-1");
        assert!(c.full("n-2").is_none() && c.full("n-3").is_some());
        c.keep("one", &[]);
        assert!(c.full("n-3").is_some());
        c.keep("two", &[]);
        assert!(c.full("n-3").is_none());
    }

    #[test]
    fn an_end_without_an_end_stops_nobody() {
        let c = capacity(&["n-a", "n-b"]);
        let (all, a) = (["n-a".to_owned(), "n-b".into()], ["n-a".to_owned()]);
        assert!(!c.ending(&all, &[]));
        assert!(c.ending(&all, &a) && c.ending(&all, &a));
        let past = Instant::now().checked_sub(RELEASE_TIMEOUT).unwrap();
        c.state.lock().unwrap().ends.insert("n-a".into(), past);
        assert!(!c.ending(&all, &a) && c.ending(&all, &all));
        // Refused and asked again, it has its time again.
        assert!(!c.ending(&all, &[]) && c.ending(&all, &a));
    }

    #[test]
    fn memory_is_released_one_session_at_a_time_until_there_is_enough() -> anyhow::Result<()> {
        let c = capacity(&["n-a"]);
        let file = |text: &str| {
            let report = matrix_config::check_text(
                matrix_config::Scope::Service,
                &format!("schema = 1\n[sessions]\nmemory_reclaim = {text}\n"),
                None,
            );
            Handle::new(report.config.unwrap())
        };
        let (off, on) = (file("false"), file("true"));
        c.memory(Some(1 << 20), u64::MAX);
        assert!(!c.short(&off) && c.short(&on));
        c.releasing("n-a");
        // Neither the worker nor a new report has come.
        assert!(!c.short(&on));
        let mut pending = c.state.lock().unwrap().reclaim.pending.take().unwrap();
        let later = pending.observed + Duration::from_secs(20);
        assert!(!pending.settled(false, later));
        assert!(!pending.settled(true, later));
        assert!(!pending.settled(true, later));
        assert!(pending.settled(true, later + Duration::from_secs(20)));
        // Between the two bounds only what has begun goes on.
        c.memory(Some(3 << 29), u64::MAX);
        assert!(c.short(&on));
        c.memory(Some(2 << 30), u64::MAX);
        assert!(!c.short(&on));
        c.memory(Some(3 << 29), u64::MAX);
        assert!(!c.short(&on));
        c.memory(None, u64::MAX);
        assert!(!c.short(&on));
        Ok(())
    }
}
