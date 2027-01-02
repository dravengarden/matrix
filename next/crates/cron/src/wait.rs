//! How long a run waited for its turn to start.
use clock::Instant;
use std::time::Duration;

/// Discount only observed start admission waits, up to three one-minute gaps including recovery.
/// Samples are one dispatcher sweep apart. Bound each interval so a long
/// silence, suspension or slow checkout cannot turn into extra time to send.
/// The connection-local runtime is discarded on disconnect and restart.
#[derive(Debug, Default)]
pub struct StartWait {
    since: Option<Instant>,
    total: Duration,
    pub pacing: bool,
}
impl StartWait {
    #[must_use]
    pub fn elapsed(&self, now: Instant) -> Duration {
        let tail = self
            .since
            .map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
        // Only pacing earns time beyond the first minute. A place wait alone still
        // expires after one minute of credit. Keep earned time on admission.
        let cap = Duration::from_secs(if self.pacing { 180 } else { 60 });
        (self.total + tail.min(Duration::from_secs(2))).min(cap.max(self.total))
    }

    pub fn observe(&mut self, now: Instant, waiting: bool) {
        self.total = self.elapsed(now);
        self.since = waiting.then_some(now);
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
