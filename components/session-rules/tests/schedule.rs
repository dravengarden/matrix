//! Overdue timers leave apart, and a stale one never fires.

use matrix_session_rules::Now;
use matrix_session_rules::schedule::*;
use proptest::prelude::*;

const fn at(ms: i64) -> Now {
    Now::from_unix_ms(ms)
}

#[test]
fn a_wakeup_is_bounded_like_the_tool_that_asks_for_it() {
    assert_eq!(wakeup_at(-5, at(0)), 60_000);
    assert_eq!(wakeup_at(90, at(1)), 90_001);
    assert_eq!(wakeup_at(i64::MAX, at(0)), 3_600_000);
}

#[test]
fn the_latest_generation_wins_in_any_order() {
    assert!(replaces(None, 1));
    assert!(replaces(Some(1), 1));
    assert!(replaces(Some(1), 2));
    assert!(!replaces(Some(2), 1));
}

#[test]
fn a_timer_is_missed_from_its_own_time_on() {
    assert!(!missed(100, at(99)));
    assert!(missed(100, at(100)));
}

#[test]
fn unattended_wakeups_end_at_the_limit() {
    assert_eq!(unattended(0), Some(1));
    assert_eq!(unattended(MAX_UNATTENDED - 1), Some(MAX_UNATTENDED));
    assert_eq!(unattended(MAX_UNATTENDED), None);
    assert_eq!(unattended(u32::MAX), None);
}

#[test]
fn a_timer_that_comes_due_in_time_waits_for_nothing() {
    let timer = Timer::armed(10, at(0));
    assert_eq!(timer.due(at(10), true, Some(10), OVERDUE_GAP_MS), Due::Fire);
}

#[test]
fn an_overdue_timer_waits_for_its_machine_and_then_its_turn() {
    let timer = Timer::armed(10, at(10));
    assert!(timer.overdue);
    let wait = |until_ms| Due::Wait { until_ms };
    assert_eq!(timer.due(at(20), true, None, 100), wait(1_020));
    assert_eq!(timer.due(at(20), false, Some(20), 100), wait(120));
    assert_eq!(timer.due(at(120), false, Some(20), 100), Due::Fire);
    assert_eq!(timer.due(at(20), false, None, 100), Due::Fire);
}

#[test]
fn a_draft_fires_only_for_the_schedule_it_has() {
    let draft = |fire_at_ms, in_use| Draft { fire_at_ms, in_use };
    let now = at(10);
    assert_eq!(draft(Some(10), false).due(Some(10), now), DraftDue::Send);
    assert_eq!(draft(Some(9), false).due(Some(10), now), DraftDue::Stale);
    assert_eq!(draft(Some(11), false).due(None, now), DraftDue::Stale);
    assert_eq!(draft(None, true).due(None, now), DraftDue::Stale);
    assert_eq!(draft(Some(10), true).due(None, now), DraftDue::Defer);
    assert_eq!(draft(None, true).released(now), DraftDue::Defer);
    assert_eq!(draft(Some(10), false).released(now), DraftDue::Send);
    assert_eq!(draft(None, false).released(now), DraftDue::Stale);
}

proptest! {
    /// After an outage all timers of an account fire, each once, with the gap
    /// between any two, whatever order they were armed in.
    #[test]
    fn overdue_timers_of_one_account_leave_apart(
        times in proptest::collection::vec(0..1_000_i64, 1..20), gap in 1..500_i64,
    ) {
        let start = 1_000;
        let mut waiting: Vec<_> = times.iter().map(|&time| Timer::armed(time, at(start))).collect();
        let mut fired: Vec<i64> = Vec::new();
        let mut now = start;
        while !waiting.is_empty() {
            waiting.sort_by_key(|timer| timer.fire_at_ms);
            waiting.retain_mut(|timer| {
                if timer.not_before_ms > now {
                    return true;
                }
                match timer.due(at(now), false, fired.last().copied(), gap) {
                    Due::Fire => {
                        fired.push(now);
                        false
                    }
                    Due::Wait { until_ms } => {
                        timer.not_before_ms = until_ms;
                        true
                    }
                }
            });
            if let Some(next) = waiting.iter().map(|timer| timer.not_before_ms).min() {
                prop_assert!(next > now, "a waiting timer never spins");
                now = next;
            }
        }
        prop_assert_eq!(fired.len(), times.len());
        prop_assert!(fired.windows(2).all(|pair| pair[1] - pair[0] >= gap));
    }
}
