//! What one Machine takes, over all accounts that have it: the number of worker
//! places and whether it is draining, as it reports them, and its memory. A
//! start that does not fit waits; opening a session is never refused.
//!
//! The rules and times are those of the old Service: `resource_block` in
//! `session_maintenance.rs`, `session_reclaim.rs` and `memory_reclaim.rs`.
use matrix_config::{Handle, schema as keys};
use std::{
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
const DRAINING: &str = "Machine is draining";

/// The sessions of every account that hold a place on this Machine.
pub(crate) type Holders = dyn Fn() -> Vec<String> + Send + Sync;

pub(crate) struct Capacity {
    holders: Box<Holders>,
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
    /// The accounts of which a start waits for a place on this Machine.
    waiting: std::collections::BTreeSet<String>,
    reclaim: Reclaim,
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
    pub(crate) fn new(holders: impl Fn() -> Vec<String> + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            holders: Box::new(holders),
            state: Default::default(),
            choice: Mutex::new(()),
        })
    }
    pub(crate) fn report(&self, max_sessions: u32, draining: bool) {
        self.state.lock().unwrap().places = Some((max_sessions as usize, draining));
    }
    pub(crate) fn memory(&self, headroom: Option<u64>) {
        self.state.lock().unwrap().memory = headroom.map(|bytes| (bytes, Instant::now()));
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
        (holders.len() >= max).then(|| Full {
            reason: super::wait::occupied(&holders),
            holders,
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
        Capacity::new(move || names.clone())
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
        c.memory(Some(1 << 20));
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
        c.memory(Some(3 << 29));
        assert!(c.short(&on));
        c.memory(Some(2 << 30));
        assert!(!c.short(&on));
        c.memory(Some(3 << 29));
        assert!(!c.short(&on));
        c.memory(None);
        assert!(!c.short(&on));
        Ok(())
    }
}
