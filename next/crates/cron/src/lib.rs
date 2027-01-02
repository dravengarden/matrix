//! When a plan with a cron expression runs: five fields in a named time zone.
//! The rules are those of the old Matrix. Nothing here reads a file or a clock.
use std::fmt;

use jiff::civil::DateTime;
use jiff::tz::{Disambiguation, TimeZone};
use jiff::{Timestamp, ToSpan as _};

pub mod bundle;
pub mod plan;
pub mod wait;

/// `automations.min_interval` of the old Matrix.
const SHORTEST_MS: i64 = 5 * 60_000;
/// A start up to a minute late is on time, also when missed slots are skipped.
const GRACE_MS: u64 = 60_000;

/// Why an expression is refused, with the code of the old Matrix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    Invalid,
    Unreachable,
    TooOften,
}

impl Refusal {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Invalid => "invalid_cron",
            Self::Unreachable => "unreachable_cron_schedule",
            Self::TooOften => "below_min_interval",
        }
    }

    /// The same for a reader.
    #[must_use]
    pub const fn said(self) -> &'static str {
        match self {
            Self::Invalid => {
                "Give expr as five cron fields (minute, hour, day, month, weekday) and timezone as an IANA name such as Asia/Shanghai."
            }
            Self::Unreachable => "This expression names a date that never comes.",
            Self::TooOften => "Two runs would be less than five minutes apart.",
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for Refusal {}

type Result<T> = std::result::Result<T, Refusal>;

/// Accepts what a plan may say. It looks at some years of slots, which takes
/// milliseconds: never inside a write.
pub fn check(expr: &str, zone: &str) -> Result<()> {
    match Cron::parse(expr, zone)?.shortest_ms() {
        None => Err(Refusal::Unreachable),
        Some(gap) if gap < SHORTEST_MS => Err(Refusal::TooOften),
        Some(_) => Ok(()),
    }
}

/// What to do at a due time.
#[derive(Debug, PartialEq, Eq)]
pub struct Step {
    /// The first slot after now.
    pub next: u64,
    /// The newest slot that is not too late. All older ones are used up.
    pub run: Option<u64>,
}

/// Parsed 5-field cron expression (`minute hour dom month dow`) + IANA timezone.
#[derive(Debug, Clone)]
pub struct Cron {
    minutes: [bool; 60],
    hours: [bool; 24],
    doms: [bool; 32],
    dom_wildcard: bool,
    months: [bool; 13],
    dows: [bool; 7],
    dow_wildcard: bool,
    tz: TimeZone,
}

impl Cron {
    pub fn parse(expr: &str, tz_name: &str) -> Result<Self> {
        let tz = TimeZone::get(tz_name).map_err(|_| Refusal::Invalid)?;
        let parts: Vec<&str> = expr.split_whitespace().collect();
        if parts.len() != 5 {
            return Err(Refusal::Invalid);
        }
        let (minutes, _) = parse_field::<60>(parts[0], 0, 59, false)?;
        let (hours, _) = parse_field::<24>(parts[1], 0, 23, false)?;
        let (doms, dom_wildcard) = parse_field::<32>(parts[2], 1, 31, false)?;
        let (months, _) = parse_field::<13>(parts[3], 1, 12, false)?;
        let (dows, dow_wildcard) = parse_field::<7>(parts[4], 0, 7, true)?;
        Ok(Self {
            minutes,
            hours,
            doms,
            dom_wildcard,
            months,
            dows,
            dow_wildcard,
            tz,
        })
    }

    /// How many slots a day has on which it runs.
    #[must_use]
    pub fn a_day(&self) -> u64 {
        let set = |table: &[bool]| table.iter().filter(|on| **on).count() as u64;
        set(&self.minutes) * set(&self.hours)
    }

    /// The first slot after `after`.
    #[must_use]
    pub fn next(&self, after: u64) -> Option<u64> {
        let next = self.next_slot_after(i64::try_from(after).ok()?)?;
        u64::try_from(next).ok()
    }

    /// Uses up every slot until now and keeps at most the newest. However long
    /// the service was away, this is a search in at most some twenty looks.
    #[must_use]
    pub fn step(&self, due: u64, window: u64, now: u64) -> Option<Step> {
        if due > now {
            return None;
        }
        let next = self.next(now)?;
        let (mut low, mut high) = (due.max(now.saturating_sub(window.max(GRACE_MS))), now);
        low = low.checked_sub(1)?;
        let reaches = |at| self.next(at).filter(|slot| *slot <= now);
        // Slots stand a minute apart or more, so the last minute has one.
        while high - low > 60_000 {
            let middle = low + (high - low) / 2;
            if reaches(middle).is_some() {
                low = middle;
            } else {
                high = middle;
            }
        }
        let run = reaches(low);
        Some(Step { next, run })
    }

    /// Compute the next nominal UTC slot strictly after `after_ms`.
    ///
    /// DST rules :
    /// - Spring-forward gap: nonexistent local wall times resolve via
    ///   `Disambiguation::Later` to the first valid post-gap instant and
    ///   coalesce with any real post-gap slot sharing that UTC instant.
    /// - Fall-back fold: repeated local wall times fire once on the first
    ///   (pre-transition) UTC occurrence via `Disambiguation::Earlier`.
    fn next_slot_after(&self, after_ms: i64) -> Option<i64> {
        let start_ts = Timestamp::from_millisecond(after_ms).ok()?;
        let start_zoned = start_ts.to_zoned(self.tz.clone());
        // Search from 2 hours before start_zoned's civil clock to handle fall-back
        // folds cleanly, then filter strictly to UTC instants > after_ms.
        let mut cur = start_zoned
            .datetime()
            .checked_sub(2.hours())
            .ok()?
            .with()
            .second(0)
            .subsec_nanosecond(0)
            .build()
            .ok()?;

        let limit_year = cur.year().saturating_add(8);
        let mut best_ms: Option<i64> = None;

        while cur.year() <= limit_year {
            let month = usize::try_from(cur.month()).unwrap_or(0);
            if !self.months[month] {
                let next_month = next_month_start(cur)?;
                cur = next_month;
                continue;
            }
            if !self.day_matches(cur) {
                cur = next_day_start(cur)?;
                continue;
            }
            let hour = usize::try_from(cur.hour()).unwrap_or(0);
            if !self.hours[hour] {
                cur = next_hour_start(cur)?;
                continue;
            }
            if self.minutes[usize::try_from(cur.minute()).unwrap_or(0)] {
                let resolved_ms = self.resolve_civil_ms(cur);
                if let Some(ms) = resolved_ms
                    && ms > after_ms
                {
                    best_ms = Some(best_ms.map_or(ms, |prev| prev.min(ms)));
                    // Once our civil cursor is > 3 hours past best_ms, no later
                    // civil minute can map to an earlier UTC instant.
                    if let Some(best) = best_ms
                        && ms.saturating_sub(best) > 3 * 3_600_000
                    {
                        return best_ms;
                    }
                }
            }
            cur = cur.checked_add(1.minute()).ok()?;
        }
        best_ms
    }

    fn day_matches(&self, dt: DateTime) -> bool {
        let day = usize::try_from(dt.day()).unwrap_or(0);
        let dow = usize::try_from(dt.weekday().to_sunday_zero_offset()).unwrap_or(0);
        if self.dom_wildcard && self.dow_wildcard {
            true
        } else if self.dom_wildcard {
            self.dows[dow]
        } else if self.dow_wildcard {
            self.doms[day]
        } else {
            self.doms[day] || self.dows[dow]
        }
    }

    fn resolve_civil_ms(&self, dt: DateTime) -> Option<i64> {
        let amb = self.tz.to_ambiguous_zoned(dt);
        let zoned = match amb.offset() {
            jiff::tz::AmbiguousOffset::Gap { after, .. } => {
                // Spring-forward gap: snap to the exact transition instant
                // (first valid post-gap UTC instant), coalescing all skipped
                // slots and any colliding post-gap slot.
                let approx = amb.disambiguate(Disambiguation::Later).ok()?;
                let trans = self.tz.preceding(approx.timestamp()).next();
                if let Some(t) = trans
                    && t.offset() == after
                {
                    t.timestamp().to_zoned(self.tz.clone())
                } else {
                    approx
                }
            }
            jiff::tz::AmbiguousOffset::Fold { .. } => {
                amb.disambiguate(Disambiguation::Earlier).ok()?
            }
            jiff::tz::AmbiguousOffset::Unambiguous { .. } => amb.compatible().ok()?,
        };
        Some(zoned.timestamp().as_millisecond())
    }

    /// Estimate the shortest interval between consecutive firings across both
    /// civil cadence and DST timezone transitions over a 4-year cycle (including
    /// a leap year), returning `None` when the expression has no reachable slot.
    fn shortest_ms(&self) -> Option<i64> {
        // 2026-01-01T00:00:00Z .. 2030-01-01T00:00:00Z (covers leap year 2028 + DST)
        let start_ms = 1_767_225_600_000_i64;
        let end_ms = 1_893_456_000_000_i64;
        let first = self.next_slot_after(start_ms)?;

        let mut min_gap: Option<i64> = None;
        let mut sample_from = |origin_ms: i64, count: usize| {
            let mut cursor = origin_ms;
            let mut prev: Option<i64> = None;
            for _ in 0..count {
                let Some(next) = self.next_slot_after(cursor) else {
                    break;
                };
                if let Some(p) = prev {
                    let gap = next.saturating_sub(p);
                    if gap > 0 {
                        min_gap = Some(min_gap.map_or(gap, |g| g.min(gap)));
                    }
                }
                prev = Some(next);
                cursor = next;
            }
        };

        // 1. Sample sequential slots from start_ms (covers high-frequency civil cadence).
        sample_from(start_ms, 256);

        // 2. Sample a 48h window across every DST transition in the 4-year cycle
        //    so spring-forward compressions (e.g. 01:00 and 03:00 -> 1h apart)
        //    are always observed even when January cadence is wider.
        if let Ok(mut ts) = Timestamp::from_millisecond(start_ms) {
            let mut transitions_checked = 0usize;
            while transitions_checked < 16 {
                let Some(trans) = self.tz.following(ts).next() else {
                    break;
                };
                let t_ms = trans.timestamp().as_millisecond();
                if t_ms > end_ms {
                    break;
                }
                transitions_checked += 1;
                sample_from(t_ms.saturating_sub(48 * 3_600_000), 16);
                ts = trans.timestamp();
            }
        }

        // 3. For ultra-sparse schedules (e.g., once per leap day or once/year),
        //    ensure we at least have a finite positive gap between the first two slots.
        if min_gap.is_none() {
            if let Some(second) = self.next_slot_after(first) {
                let gap = second.saturating_sub(first);
                if gap > 0 {
                    min_gap = Some(gap);
                }
            } else {
                // Reachable exactly once across the 8-year horizon.
                min_gap = Some(365 * 86_400_000_i64);
            }
        }
        min_gap
    }
}

fn next_month_start(dt: DateTime) -> Option<DateTime> {
    let (year, month) = if dt.month() == 12 {
        (dt.year().checked_add(1)?, 1)
    } else {
        (dt.year(), dt.month() + 1)
    };
    DateTime::new(year, month, 1, 0, 0, 0, 0).ok()
}

fn next_day_start(dt: DateTime) -> Option<DateTime> {
    dt.date().tomorrow().ok()?.at(0, 0, 0, 0).into()
}

fn next_hour_start(dt: DateTime) -> Option<DateTime> {
    dt.checked_add(1.hour())
        .ok()?
        .with()
        .minute(0)
        .second(0)
        .subsec_nanosecond(0)
        .build()
        .ok()
}

fn parse_field<const N: usize>(
    raw: &str,
    min: usize,
    max: usize,
    wrap_seven_to_zero: bool,
) -> Result<([bool; N], bool)> {
    let mut table = [false; N];
    let wildcard = raw == "*";
    for item in raw.split(',') {
        if item.is_empty() {
            return Err(Refusal::Invalid);
        }
        let (range_part, step) = match item.split_once('/') {
            Some((lhs, rhs)) => {
                let s: usize = rhs.parse().map_err(|_| Refusal::Invalid)?;
                if s == 0 {
                    return Err(Refusal::Invalid);
                }
                (lhs, s)
            }
            None => (item, 1),
        };
        let (start, end) = if range_part == "*" {
            (min, if wrap_seven_to_zero { 6 } else { max })
        } else if let Some((a, b)) = range_part.split_once('-') {
            let start: usize = a.parse().map_err(|_| Refusal::Invalid)?;
            let end: usize = b.parse().map_err(|_| Refusal::Invalid)?;
            if start < min || end > max || start > end {
                return Err(Refusal::Invalid);
            }
            (start, end)
        } else {
            let v: usize = range_part.parse().map_err(|_| Refusal::Invalid)?;
            if v < min || v > max {
                return Err(Refusal::Invalid);
            }
            (v, v)
        };
        let mut cur = start;
        while cur <= end {
            let idx = if wrap_seven_to_zero && cur == 7 {
                0
            } else {
                cur
            };
            if idx < N {
                table[idx] = true;
            }
            cur += step;
        }
    }
    if !table.iter().any(|&v| v) {
        return Err(Refusal::Invalid);
    }
    Ok((table, wildcard))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> u64 {
        let time: Timestamp = text.parse().unwrap();
        u64::try_from(time.as_millisecond()).unwrap()
    }

    #[test]
    fn a_change_of_the_clock_neither_loses_nor_repeats_a_slot() {
        // 02:30 does not exist on this day: the first instant after the gap.
        let spring = Cron::parse("30 2 * * *", "America/New_York").unwrap();
        let next = spring.next(at("2026-03-08T06:00:00Z"));
        assert_eq!(next, Some(at("2026-03-08T07:00:00Z")));
        // 01:30 comes twice on this day and runs at the first.
        let autumn = Cron::parse("30 1 * * *", "America/New_York").unwrap();
        let first = autumn.next(at("2026-11-01T05:00:00Z")).unwrap();
        assert_eq!(first, at("2026-11-01T05:30:00Z"));
        assert_eq!(autumn.next(first), Some(at("2026-11-02T06:30:00Z")));
    }

    #[test]
    fn a_plan_is_refused_by_its_shortest_gap() {
        assert_eq!(check("0 9 * * 1", "Asia/Shanghai"), Ok(()));
        assert_eq!(check("*/5 * * * *", "UTC"), Ok(()));
        assert_eq!(check("0 9 29 2 *", "UTC"), Ok(()));
        assert_eq!(check("0,3 9 * * *", "UTC"), Err(Refusal::TooOften));
        assert_eq!(check("0 9 30 2 *", "UTC"), Err(Refusal::Unreachable));
        for (expr, zone) in [
            ("0 9 * *", "UTC"),
            ("60 9 * * *", "UTC"),
            ("*/0 9 * * *", "UTC"),
            ("0 9 * * *", "Nowhere/Town"),
        ] {
            assert_eq!(check(expr, zone), Err(Refusal::Invalid), "{expr} {zone}");
        }
        let night = Cron::parse("0 1,3 * * *", "America/New_York").unwrap();
        assert_eq!(night.shortest_ms(), Some(3_600_000));
        assert_eq!(night.a_day(), 2);
    }

    #[test]
    fn only_the_newest_missed_slot_runs_and_only_inside_its_window() {
        let daily = Cron::parse("0 9 * * *", "UTC").unwrap();
        let due = at("2026-06-01T09:00:00Z");
        let hour = 3_600_000;
        assert_eq!(daily.step(due, 0, due - 1), None);
        let next = at("2026-06-11T09:00:00Z");
        let newest = at("2026-06-10T09:00:00Z");
        for (window, late, run) in [
            (0, 60_000, Some(newest)),
            (0, 60_001, None),
            (2 * hour, 2 * hour, Some(newest)),
            (2 * hour, 2 * hour + 1, None),
            (168 * hour, 0, Some(newest)),
        ] {
            let now = newest + late;
            assert_eq!(daily.step(due, window, now), Some(Step { next, run }));
        }
        // Slots every five minutes over a week away.
        let often = Cron::parse("*/5 * * * *", "UTC").unwrap();
        let now = newest + 299_999;
        let run = Some(newest);
        assert_eq!(
            often.step(due, 168 * hour, now),
            Some(Step {
                next: newest + 300_000,
                run
            })
        );
    }
}
