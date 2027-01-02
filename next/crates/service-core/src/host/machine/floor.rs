use super::super::config::FloorPolicy;
use clock::Instant;
use machine_floor::{Connection, REFRESH, Refusal, Vendor};
use std::time::Duration;

pub(super) const SOON: Duration = Duration::from_millis(250);

pub(super) struct Floor {
    line: Result<Connection, Refusal>,
    anthropic: bool,
    schedule: Schedule,
}
struct Schedule {
    due: Instant,
    proved: bool,
}

impl Floor {
    pub(super) fn open(policy: Option<&FloorPolicy>, key: &str, id: &str) -> Self {
        Self {
            anthropic: policy.is_some_and(|p| p.anthropic),
            line: policy
                .ok_or(Refusal::Policy)
                .and_then(|p| Connection::open(&p.path, &p.digest, key, id)),
            schedule: Schedule {
                due: Instant::now(),
                proved: false,
            },
        }
    }
    pub(super) fn check(&self, vendor: Vendor) -> Result<(), Refusal> {
        if vendor == Vendor::Anthropic && !self.anthropic {
            return Err(Refusal::Authorization);
        }
        self.line
            .as_ref()
            .map_err(|e| *e)?
            .check(vendor, Instant::now())
    }
    pub(super) fn consume(&mut self, text: &str, unix_ms: i64) -> bool {
        if let Ok(line) = &mut self.line {
            let now = Instant::now();
            if line.consume(text, now, unix_ms) {
                self.schedule.reply(
                    now,
                    line.check(Vendor::Google, now).is_ok()
                        || (self.anthropic && line.check(Vendor::Anthropic, now).is_ok()),
                    text == machine_link::FLOOR_PREFIX,
                );
                return true;
            }
        }
        false
    }
    pub(super) fn retry(&mut self) {
        self.schedule.retry(Instant::now())
    }
    pub(super) fn refresh(&mut self) -> Option<(Option<Vec<u8>>, Duration)> {
        let line = self.line.as_mut().ok()?;
        let now = Instant::now();
        let issue = self.schedule.tick(now);
        Some((
            if issue { line.ping(now).ok() } else { None },
            self.schedule.due - now,
        ))
    }
}

impl Drop for Floor {
    fn drop(&mut self) {
        if let Ok(line) = &mut self.line {
            line.retire()
        }
    }
}

impl Schedule {
    fn tick(&mut self, now: Instant) -> bool {
        if now < self.due {
            return false;
        }
        self.due = now + REFRESH;
        true
    }
    fn retry(&mut self, now: Instant) {
        self.due = self.due.min(now + SOON)
    }
    fn reply(&mut self, now: Instant, granted: bool, empty: bool) {
        self.proved |= granted;
        if self.proved && empty {
            self.retry(now)
        }
    }
}

#[test]
fn floor_ping_on_connect_and_after_a_proven_withdrawal() {
    let t = Instant::now();
    let mut schedule = Schedule {
        due: t,
        proved: false,
    };
    assert!(schedule.tick(t));
    schedule.reply(t, false, true);
    assert!(!schedule.tick(t + Duration::from_secs(29)));
    let next = t + Duration::from_secs(30);
    assert!(schedule.tick(next));
    schedule.reply(next, true, false);
    schedule.reply(next, false, false);
    assert_eq!(schedule.due, next + REFRESH);
    schedule.reply(next, false, true);
    assert!(!schedule.tick(next + Duration::from_millis(249)));
    assert!(schedule.tick(next + Duration::from_millis(250)));
    assert!(!schedule.tick(next + Duration::from_secs(30)));
}

#[test]
fn anthropic_needs_placement_as_well_as_a_valid_observation() {
    let mut floor = Floor::open(None, "fixture", "line");
    assert_eq!(floor.check(Vendor::Anthropic), Err(Refusal::Authorization));
    assert_eq!(floor.check(Vendor::Google), Err(Refusal::Policy));
    floor.anthropic = true;
    assert_eq!(floor.check(Vendor::Anthropic), Err(Refusal::Policy));
}
