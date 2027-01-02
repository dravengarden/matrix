use super::*;
use account_authority::{Reason, Refusal};
use clock::Instant;
use std::time::Duration;

// Discount only observed start admission waits, up to three one-minute gaps including recovery.
// Samples are one dispatcher sweep apart. Bound each interval so a long
// silence, suspension or slow checkout cannot turn into extra time to send.
// The connection-local runtime is discarded on disconnect and restart.
#[derive(Default)]
pub(in crate::join) struct StartWait {
    since: Option<Instant>,
    total: Duration,
    pacing: bool,
}
impl StartWait {
    fn elapsed(&self, now: Instant) -> Duration {
        let tail = self
            .since
            .map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
        // Only pacing earns time beyond the first minute. A place wait alone still
        // expires after one minute of credit. Keep earned time on admission.
        let cap = Duration::from_secs(if self.pacing { 180 } else { 60 });
        (self.total + tail.min(Duration::from_secs(2))).min(cap.max(self.total))
    }

    fn observe(&mut self, now: Instant, waiting: bool) {
        self.total = self.elapsed(now);
        self.since = waiting.then_some(now);
    }
}

impl Joined {
    pub(in crate::join) fn observe_automation_wait(&self, s: &str, refusal: Option<&Refusal>) {
        if !self.offers.automations
            || !s.starts_with("n-auto-")
            || !self.automation_session(s).unwrap_or(false)
        {
            return;
        }
        let waiting =
            refusal.is_some_and(|r| matches!(r.why, Reason::Pace | Reason::SessionsAtOnce));
        let mut rt = self.runtime.lock().unwrap();
        if waiting || rt.automation_wait.contains_key(s) {
            let delay = rt.automation_wait.entry(s.into()).or_default();
            delay.observe(Instant::now(), waiting);
            delay.pacing = refusal.is_some_and(|r| matches!(r.why, Reason::Pace));
        }
    }

    pub(super) fn automation_wait_ms(&self, s: &str) -> u64 {
        self.runtime
            .lock()
            .unwrap()
            .automation_wait
            .get(s)
            .map_or(0, |delay| delay.elapsed(Instant::now()).as_millis() as u64)
    }
}

#[test]
fn start_delay_stops_at_admission_and_never_covers_long_silence() {
    let start = Instant::now();
    let at = |n| start + Duration::from_secs(n);
    let mut wait = StartWait::default();
    wait.observe(start, true);
    assert_eq!(wait.elapsed(at(120)).as_secs(), 2);
    wait.observe(at(1), false);
    assert_eq!(wait.elapsed(at(99)).as_secs(), 1);
    for n in 100..180 {
        wait.observe(at(n), true);
    }
    assert_eq!(wait.elapsed(at(180)).as_secs(), 60);
}

#[test]
fn third_start_can_wait_for_recovery_and_two_pacing_intervals() {
    let start = Instant::now();
    let mut delay = StartWait::default();
    for n in 0..=185 {
        delay.observe(start + Duration::from_secs(n), n < 185);
        delay.pacing = n < 185;
    }
    assert_eq!(
        delay.elapsed(start + Duration::from_secs(240)),
        Duration::from_secs(180)
    );
}
