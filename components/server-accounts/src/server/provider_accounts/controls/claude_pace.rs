//! The sessions of a Claude account start one after another whenever many of
//! them may want to at once: after a hold was released, and after an outage.
//! Until then every session kept its work, and all of it would otherwise go
//! out at the same moment.
//!
//! After a release, which sessions those are follows from the account's
//! control record alone: every session that existed when the hold ended, until
//! its first start after it. Nothing is remembered about why a session waits,
//! so neither a rewritten wait nor another shortage lets one skip its turn.
//!
//! An outage ends when the Controller starts, when a Machine connects, or when
//! a session that was cut off from its Machine is not any more. The account
//! then recovers: every session that existed has its first start in turn. It
//! has recovered once nobody waited for a while, and from then on nothing is
//! delayed. A new process does not know when the last one sent something, so
//! it counts its own start as the last.
//!
//! The runs of automations are always spaced, not only then: see [`Runs`].
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use tokio::time::Instant;

use crate::{account_protection::clock_key, core::SessionMeta};

/// Between the first starts of two sessions.
pub(super) const GAP: Duration = Duration::from_secs(15);

/// How long after its release an account is spaced. Enough for thousands of
/// sessions; it only keeps an old release from delaying work forever.
const WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

/// An account has recovered when nobody waited for this long. Long enough for
/// a Machine to report its workers and for overdue timers to fire.
const RECOVERED: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(super) struct Pace(parking_lot::Mutex<State>);

#[derive(Default)]
struct State {
    /// When this process started to serve.
    started: Option<(i64, Instant)>,
    /// When `crash_brake` lets go of the sessions that it holds, all at once.
    brake: Option<Instant>,
    accounts: HashMap<String, Account>,
    #[cfg(any(test, feature = "test-support"))]
    gap: Option<Duration>,
}

/// One account. Both reasons to space it share the clock of its last start.
#[derive(Default)]
struct Account {
    last: Option<Instant>,
    /// When a session last had to wait for its turn.
    refused: Option<Instant>,
    release: Option<(i64, Round)>,
    recovery: Option<Recovery>,
}

/// The sessions that existed at `at_ms`, less those that started since.
struct Round {
    at_ms: i64,
    started: HashSet<String>,
}

struct Recovery {
    round: Round,
    /// When somebody last waited.
    wanted: Instant,
}

impl Round {
    fn new(at_ms: i64) -> Self {
        Self {
            at_ms,
            started: HashSet::new(),
        }
    }

    fn awaits(&self, meta: &SessionMeta, now_ms: i64) -> bool {
        now_ms.saturating_sub(self.at_ms) < WINDOW_MS
            && meta.created_at_ms.is_none_or(|at| at <= self.at_ms)
            && !self.started.contains(&meta.id)
    }
}

impl Recovery {
    fn new(at_ms: i64, wanted: Instant) -> Self {
        let round = Round::new(at_ms);
        Self { round, wanted }
    }

    fn open(&self) -> bool {
        self.wanted.elapsed() < RECOVERED
    }
}

fn key(meta: &SessionMeta) -> String {
    clock_key(&meta.provider, &meta.provider_account_id)
}

impl State {
    fn gap(&self) -> Duration {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(gap) = self.gap {
            return gap;
        }
        GAP
    }

    /// The process begins to serve again when the brake is released: each
    /// session has its first start in turn, whatever happened before.
    fn release_brake(&mut self) {
        let now = Instant::now();
        let (Some((at_ms, began)), Some(end)) =
            (self.started, self.brake.take_if(|end| *end <= now))
        else {
            return;
        };
        // Also the sessions that were made during the brake.
        let held = end.saturating_duration_since(began).as_millis();
        let at_ms = at_ms.saturating_add(i64::try_from(held).unwrap_or(i64::MAX));
        self.started = Some((at_ms, end));
        for account in self.accounts.values_mut() {
            let cut_off = account.recovery.as_ref().map(|it| it.round.at_ms);
            account.last = account.last.max(Some(end));
            account.recovery = Some(Recovery::new(at_ms.max(cut_off.unwrap_or(at_ms)), end));
        }
    }

    fn account(&mut self, account: &str) -> &mut Account {
        self.release_brake();
        let started = self.started;
        self.accounts
            .entry(account.to_owned())
            .or_insert_with(|| Account {
                last: started.map(|(_, at)| at),
                refused: None,
                release: None,
                recovery: started.map(|(at_ms, at)| Recovery::new(at_ms, at)),
            })
    }
}

impl Pace {
    /// This process starts to serve: every account recovers, and does so again
    /// when the `brake` ends.
    pub(super) fn begin(&self, now_ms: i64, brake: Option<Instant>) {
        let mut state = self.0.lock();
        state.started = Some((now_ms, Instant::now()));
        state.brake = brake;
    }

    /// The Machine of `account` connected: it recovers, from the beginning.
    pub(super) fn recover(&self, account: &str, now_ms: i64) {
        let recovery = Recovery::new(now_ms, Instant::now());
        self.0.lock().account(account).recovery = Some(recovery);
    }

    /// The session of `meta` has work and is cut off from its Machine. It
    /// takes a turn again when that ends, also if it already had one.
    pub(super) fn cut_off(&self, meta: &SessionMeta, now_ms: i64) {
        let mut state = self.0.lock();
        let account = state.account(&key(meta));
        let now = Instant::now();
        let recovery = account
            .recovery
            .take_if(|recovery| recovery.open())
            .map_or_else(
                || Recovery::new(now_ms, now),
                |mut recovery| {
                    recovery.round.at_ms = now_ms;
                    recovery.round.started.remove(&meta.id);
                    recovery.wanted = now;
                    recovery
                },
            );
        account.recovery = Some(recovery);
    }

    /// Work of the session of `meta` still waits, for whatever reason: a
    /// recovery that is not over goes on.
    pub(super) fn wanted(&self, meta: &SessionMeta) {
        let mut state = self.0.lock();
        let account = state.account(&key(meta));
        if let Some(recovery) = account.recovery.as_mut().filter(|it| it.open()) {
            recovery.wanted = Instant::now();
        }
    }

    /// Other time than [`GAP`] between two starts.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn set_gap(&self, gap: Duration) {
        self.0.lock().gap = Some(gap);
    }

    /// How long the session of `meta` still waits for its turn, if at all.
    /// `release` is the account's last one (`claude_hold::release`); a state
    /// entered since does not end the spacing. `take` starts the session.
    pub(super) fn wait(
        &self,
        meta: &SessionMeta,
        release: Option<(i64, i64)>,
        now_ms: i64,
        take: bool,
    ) -> Option<Duration> {
        let mut state = self.0.lock();
        let gap = state.gap();
        let account = state.account(&key(meta));
        if let Some((revision, at_ms)) = release
            && account
                .release
                .as_ref()
                .is_none_or(|(known, _)| *known != revision)
        {
            account.release = Some((revision, Round::new(at_ms)));
        }
        let mut recovery = account.recovery.as_mut().filter(|it| it.open());
        let released = account.release.as_ref();
        if !released.is_some_and(|(_, round)| round.awaits(meta, now_ms))
            && !recovery
                .as_ref()
                .is_some_and(|recovery| recovery.round.awaits(meta, now_ms))
        {
            return None;
        }
        let since = account.last.map(|at| at.elapsed());
        if let Some(rest) = since.and_then(|since| gap.checked_sub(since))
            && !rest.is_zero()
        {
            account.refused = Some(Instant::now());
            if let Some(recovery) = &mut recovery {
                recovery.wanted = Instant::now();
            }
            return Some(rest);
        }
        if take {
            account.last = Some(Instant::now());
            if let Some((_, round)) = &mut account.release {
                round.started.insert(meta.id.clone());
            }
            if let Some(recovery) = recovery {
                recovery.round.started.insert(meta.id.clone());
            }
        }
        None
    }

    /// How long a run of an automation still waits for the sessions of
    /// `account`: a gap after the last start, and while one of them waits for
    /// its turn. Those ask again within a gap, so one that did not has gone.
    pub(super) fn before_run(&self, account: &str) -> Option<Duration> {
        let mut state = self.0.lock();
        let gap = state.gap();
        let account = state.account(account);
        rest(account.last, gap).max(rest(account.refused, gap * 2))
    }

    pub(super) fn gap(&self) -> Duration {
        self.0.lock().gap()
    }
}

/// What is left of `time` since `at`.
fn rest(at: Option<Instant>, time: Duration) -> Option<Duration> {
    let rest = time.checked_sub(at?.elapsed())?;
    (!rest.is_zero()).then_some(rest)
}

/// The runs of automations, by account. Each waits for the sessions of its
/// account and starts a gap after the run before it. No session waits for a
/// run: only another run asks here.
#[derive(Default)]
pub(super) struct Runs(parking_lot::Mutex<HashMap<String, Run>>);

#[derive(Default)]
struct Run {
    /// One has its turn and has not sent its prompt yet.
    starting: bool,
    last: Option<Instant>,
}

impl Runs {
    /// Take the turn of a run, or say when to ask again. `sessions` is what
    /// [`Pace::before_run`] says.
    pub(super) fn take(
        &self,
        account: &str,
        gap: Duration,
        sessions: Option<Duration>,
    ) -> Option<Duration> {
        let mut runs = self.0.lock();
        let run = runs.entry(account.to_owned()).or_default();
        let wait = if run.starting {
            Some(ASK_AGAIN)
        } else {
            rest(run.last, gap)
        };
        let wait = wait.max(sessions);
        run.starting |= wait.is_none();
        wait
    }

    /// The prompt was handed over, or will not be.
    pub(super) fn end(&self, account: &str) {
        let mut runs = self.0.lock();
        let run = runs.entry(account.to_owned()).or_default();
        run.starting = false;
        run.last = Some(Instant::now());
    }
}

/// While another run sends its prompt.
const ASK_AGAIN: Duration = Duration::from_secs(1);

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, account: &str) -> SessionMeta {
        let mut meta = crate::store::fixtures::session(id);
        meta.provider = "claude-code".into();
        meta.provider_account_id = account.parse().unwrap();
        meta.created_at_ms = Some(1);
        meta
    }

    #[tokio::test(start_paused = true)]
    async fn a_released_account_starts_one_session_per_gap() {
        let (a, b) = (session("a", ACCOUNT), session("b", ACCOUNT));
        let other = session("c", "44444444-4444-4444-8444-444444444444");
        let released = Some((3, 100));
        let pace = Pace::default();
        assert_eq!(pace.wait(&a, None, 200, true), None, "never released");
        // Asking takes no turn.
        assert_eq!(pace.wait(&b, released, 200, false), None);
        assert_eq!(pace.wait(&a, released, 200, true), None);
        assert_eq!(pace.wait(&b, released, 200, true), Some(GAP));
        assert_eq!(pace.wait(&a, released, 200, true), None, "it has started");
        assert_eq!(pace.wait(&other, released, 200, true), None);
        let mut new = session("new", ACCOUNT);
        new.created_at_ms = Some(150);
        assert_eq!(pace.wait(&new, released, 200, true), None);

        // Whatever the account's record says meanwhile.
        assert_eq!(pace.wait(&b, None, 200, true), Some(GAP));
        tokio::time::advance(GAP).await;
        assert_eq!(pace.wait(&b, None, 200, true), None);

        // The next release starts over, still behind the last start.
        let again = Some((5, 300));
        assert_eq!(pace.wait(&a, again, 400, true), Some(GAP));
        assert_eq!(pace.wait(&a, again, 300 + WINDOW_MS, true), None);
    }

    const ACCOUNT: &str = "33333333-3333-4333-8333-333333333333";

    #[tokio::test(start_paused = true)]
    async fn what_a_brake_held_back_starts_in_turn_when_it_ends() {
        let (a, b) = (session("a", ACCOUNT), session("b", ACCOUNT));
        let pace = Pace::default();
        let brake = Duration::from_secs(600);
        pace.begin(100, Some(Instant::now() + brake));
        tokio::time::advance(GAP).await;
        // A prompt that a person sent to its running worker.
        assert_eq!(pace.wait(&a, None, 200, true), None);
        tokio::time::advance(brake - GAP).await;
        assert_eq!(pace.wait(&a, None, 200, true), Some(GAP));
        assert_eq!(pace.wait(&b, None, 200, true), Some(GAP));
        tokio::time::advance(GAP).await;
        assert_eq!(pace.wait(&b, None, 200, true), None);
        assert_eq!(pace.wait(&a, None, 200, true), Some(GAP));
        tokio::time::advance(GAP).await;
        assert_eq!(pace.wait(&a, None, 200, true), None);
        tokio::time::advance(RECOVERED).await;
        for id in ["c", "d"] {
            let typed = session(id, ACCOUNT);
            assert_eq!(pace.wait(&typed, None, 300, true), None, "{id} was delayed");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_process_starts_one_session_per_gap_and_then_delays_nothing() {
        let (a, b) = (session("a", ACCOUNT), session("b", ACCOUNT));
        let pace = Pace::default();
        pace.begin(100, None);
        // The process before may have sent something just now.
        assert_eq!(pace.wait(&a, None, 100, true), Some(GAP));
        tokio::time::advance(GAP).await;
        assert_eq!(pace.wait(&a, None, 200, true), None);
        assert_eq!(pace.wait(&b, None, 200, true), Some(GAP));
        assert_eq!(pace.wait(&a, None, 200, true), None, "its next prompt");
        let mut new = session("new", ACCOUNT);
        new.created_at_ms = Some(150);
        assert_eq!(pace.wait(&new, None, 200, true), None);
        tokio::time::advance(GAP).await;
        assert_eq!(pace.wait(&b, None, 200, true), None);

        tokio::time::advance(RECOVERED).await;
        for id in ["c", "d", "e"] {
            let typed = session(id, ACCOUNT);
            assert_eq!(pace.wait(&typed, None, 300, true), None, "{id} was delayed");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_recovery_lasts_as_long_as_somebody_waits() {
        let sessions: Vec<_> = (0..20)
            .map(|n| session(&format!("s{n}"), ACCOUNT))
            .collect();
        let pace = Pace::default();
        pace.recover(ACCOUNT, 100);
        let mut starts = Vec::new();
        let begin = Instant::now();
        while starts.len() < sessions.len() {
            for (n, meta) in sessions.iter().enumerate() {
                if !starts.iter().any(|(started, _)| *started == n)
                    && pace.wait(meta, None, 200, true).is_none()
                {
                    starts.push((n, begin.elapsed()));
                }
            }
            tokio::time::advance(Duration::from_secs(1)).await;
        }
        assert!(starts.windows(2).all(|two| two[1].1 - two[0].1 >= GAP));

        // One that waits for something else keeps it open as well.
        pace.recover(ACCOUNT, 300);
        for _ in 0..10 {
            tokio::time::advance(RECOVERED / 2).await;
            pace.wanted(&sessions[0]);
        }
        assert_eq!(pace.wait(&sessions[0], None, 400, true), None);
        assert_eq!(pace.wait(&sessions[1], None, 400, true), Some(GAP));
    }

    #[tokio::test(start_paused = true)]
    async fn sessions_cut_off_from_their_machine_come_back_in_turn() {
        let (a, mut b) = (session("a", ACCOUNT), session("b", ACCOUNT));
        // Created while the Machine was away.
        b.created_at_ms = Some(150);
        let pace = Pace::default();
        for now in [160, 170] {
            pace.cut_off(&a, now);
            pace.cut_off(&b, now);
        }
        assert_eq!(pace.wait(&a, None, 200, true), None);
        assert_eq!(pace.wait(&b, None, 200, true), Some(GAP));
        // Cut off again before anything was sent: its turn is not spent.
        pace.cut_off(&a, 210);
        assert_eq!(pace.wait(&a, None, 220, true), Some(GAP));
        // Another account has its own clock.
        let other = session("c", "44444444-4444-4444-8444-444444444444");
        pace.cut_off(&other, 210);
        assert_eq!(pace.wait(&other, None, 220, true), None);
    }

    #[tokio::test(start_paused = true)]
    async fn runs_start_one_per_gap_at_any_time() {
        let (pace, runs) = (Pace::default(), Runs::default());
        let take = || runs.take(ACCOUNT, GAP, pace.before_run(ACCOUNT));
        // No release and no outage.
        assert_eq!(take(), None);
        // The next one waits until the prompt is sent, however long that takes.
        tokio::time::advance(GAP * 3).await;
        assert_eq!(take(), Some(ASK_AGAIN));
        runs.end(ACCOUNT);
        assert_eq!(take(), Some(GAP));
        tokio::time::advance(GAP).await;
        assert_eq!(take(), None);
        let other = "44444444-4444-4444-8444-444444444444";
        assert_eq!(runs.take(other, GAP, pace.before_run(other)), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_waits_for_the_sessions_and_never_the_other_way_round() {
        let (a, b, c) = (
            session("a", ACCOUNT),
            session("b", ACCOUNT),
            session("c", ACCOUNT),
        );
        let released = Some((3, 100));
        let (pace, runs) = (Pace::default(), Runs::default());
        let take = || runs.take(ACCOUNT, GAP, pace.before_run(ACCOUNT));
        assert_eq!(take(), None);
        runs.end(ACCOUNT);
        // Right after a run.
        assert_eq!(pace.wait(&a, released, 200, true), None);
        assert_eq!(pace.wait(&b, released, 200, true), Some(GAP));
        tokio::time::advance(GAP).await;
        // Its time has come, but b was there first.
        assert_eq!(take(), Some(GAP));
        assert_eq!(pace.wait(&b, released, 200, true), None);
        assert_eq!(pace.wait(&c, released, 200, false), Some(GAP));
        assert_eq!(take(), Some(GAP * 2));
        // c went away.
        tokio::time::advance(GAP * 2).await;
        assert_eq!(take(), None);
        // The run that starts now does not delay it when it comes back.
        assert_eq!(pace.wait(&c, released, 200, true), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_waits_after_the_controller_started() {
        let (pace, runs) = (Pace::default(), Runs::default());
        pace.begin(100, None);
        let take = || runs.take(ACCOUNT, GAP, pace.before_run(ACCOUNT));
        assert_eq!(take(), Some(GAP));
        tokio::time::advance(GAP).await;
        assert_eq!(take(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn an_outage_does_not_end_the_spacing_of_a_release() {
        let (a, b) = (session("a", ACCOUNT), session("b", ACCOUNT));
        let released = Some((3, 100));
        let pace = Pace::default();
        assert_eq!(pace.wait(&a, released, 200, true), None);
        pace.recover(ACCOUNT, 210);
        // One clock: the start before the outage counts.
        assert_eq!(pace.wait(&b, released, 220, true), Some(GAP));
        tokio::time::advance(RECOVERED * 2).await;
        assert_eq!(pace.wait(&b, released, 230, true), None);
        let c = session("c", ACCOUNT);
        assert_eq!(pace.wait(&c, released, 230, true), Some(GAP));
    }
}
