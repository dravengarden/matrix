//! How long each step of Controller startup took, from the start of the
//! process to the open listener, as one log line. Startup is one sequence, so
//! a step only names itself when it ends: `startup_phases::done("migrations")`.
//! Without [`begin`] (tests, other commands) and after [`finish`] nothing is
//! recorded.
use parking_lot::Mutex;
use std::time::{Duration, Instant};

static TIMELINE: Mutex<Option<Timeline>> = Mutex::new(None);

struct Timeline {
    last: Instant,
    phases: Vec<(&'static str, Duration)>,
}

impl Timeline {
    /// `before` is the time the process had already run at `now`.
    fn new(now: Instant, before: Duration) -> Self {
        Self {
            last: now,
            phases: vec![("process", before)],
        }
    }

    fn done(&mut self, name: &'static str, now: Instant) {
        self.phases
            .push((name, now.saturating_duration_since(self.last)));
        self.last = now;
    }

    fn total(&self) -> Duration {
        self.phases.iter().map(|(_, took)| *took).sum()
    }
}

/// Start the clock, as the first thing the Controller process does.
pub fn begin() {
    let before = running_for().unwrap_or_default();
    *TIMELINE.lock() = Some(Timeline::new(Instant::now(), before));
}

/// The step `name` ended now. It began where the step before it ended.
pub fn done(name: &'static str) {
    if let Some(timeline) = TIMELINE.lock().as_mut() {
        timeline.done(name, Instant::now());
    }
}

/// `last` ended and the listener is open: log all steps, stop recording.
pub fn finish(last: &'static str) {
    done(last);
    let Some(timeline) = TIMELINE.lock().take() else {
        return;
    };
    let phases: Vec<_> = timeline
        .phases
        .iter()
        .map(|(name, took)| (*name, took.as_millis()))
        .collect();
    tracing::info!(total_ms = timeline.total().as_millis(), phases_ms = ?phases, "startup phases");
}

/// How long this process has run, to 10 ms. `None` where /proc is missing.
fn running_for() -> Option<Duration> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    let uptime = std::fs::read_to_string("/proc/uptime").ok()?;
    since_start(&stat, &uptime)
}

fn since_start(stat: &str, uptime: &str) -> Option<Duration> {
    // The command name may contain spaces, so count from its closing bracket.
    // The start time is field 22, in ticks since boot. Linux fixes the tick
    // that it shows to user space at 100 for each second.
    let ticks: f64 = stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()?;
    let uptime: f64 = uptime.split_whitespace().next()?.parse().ok()?;
    Duration::try_from_secs_f64(uptime - ticks / 100.0).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_phase_begins_where_the_last_one_ended() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut timeline = Timeline::new(at(0), Duration::from_millis(40));
        timeline.done("database", at(25));
        timeline.done("migrations", at(25));
        timeline.done("routes", at(100));
        assert_eq!(
            timeline
                .phases
                .iter()
                .map(|(name, took)| (*name, took.as_millis()))
                .collect::<Vec<_>>(),
            [
                ("process", 40),
                ("database", 25),
                ("migrations", 0),
                ("routes", 75)
            ]
        );
        assert_eq!(timeline.total(), Duration::from_millis(140));
    }

    #[test]
    fn the_time_before_main_comes_from_the_process_start() {
        let stat = "7 (a) b) S 1 7 7 0 -1 4194560 1 0 0 0 1 2 0 0 20 0 9 0 123450 5 6";
        let took = since_start(stat, "1235.25 99.0\n").unwrap();
        assert_eq!(took.as_millis(), 750);
        assert_eq!(since_start(stat, "1.0 1.0"), None);
        assert_eq!(since_start("7 (short) S 1", "1235.25 1"), None);
    }

    #[test]
    fn nothing_is_recorded_without_a_begin() {
        done("ignored");
        assert!(TIMELINE.lock().is_none());
    }
}
