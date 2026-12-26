//! The pace of the slow retry, with a clock that the test turns.
use super::{actor_queues::*, slow_retries::*};
use std::time::{Duration, Instant};

const NOTICE: &str = "call-notice:n";

fn refused(row: &str) -> Option<ActorHead> {
    Some(ActorHead {
        row: row.into(),
        cmid: Some(row.into()),
        requested: false,
        came_back: false,
        refused: true,
        slow: false,
        by_wake: true,
        after_wait: true,
        by_itself: true,
        awaits_target: false,
        reason: None,
        cut_off: false,
        stop_asked: false,
        failed_again: false,
    })
}

/// Whether the head of `s` takes part in a round at `now`; it is offered if `leaves`.
fn round(slow: &SlowRetries, head: Option<ActorHead>, now: Instant, leaves: bool) -> bool {
    let mut heads = Heads::from([("s".to_owned(), head)]);
    slow.begin_round(&mut heads, now, |_| true);
    let head = heads.remove("s").flatten().unwrap();
    if leaves && head.slow {
        slow.offered(&head.drain("s", false), now);
    }
    head.slow
}

/// A round every two seconds, as maintenance does it, for four days.
#[test]
fn a_refused_notice_gets_one_try_an_hour_and_ten_in_all() {
    let (slow, begun) = (SlowRetries::default(), Instant::now());
    let mut tries = Vec::new();
    for second in (0..4 * 24 * 3600).step_by(2) {
        let now = begun + Duration::from_secs(second);
        if round(&slow, refused(NOTICE), now, true) {
            tries.push(second);
        }
    }
    assert_eq!(tries, (1..=10).map(|n| n * 3600).collect::<Vec<_>>());
}

#[test]
fn a_try_that_a_gate_holds_is_not_used_up() {
    let (slow, begun) = (SlowRetries::default(), Instant::now());
    assert!(!round(&slow, refused(NOTICE), begun, false));
    for hour in 1..50 {
        assert!(round(&slow, refused(NOTICE), begun + EVERY * hour, false));
    }
    let now = begun + EVERY * 50;
    assert!(round(&slow, refused(NOTICE), now, true));
    assert!(!round(&slow, refused(NOTICE), now, true), "at once");
}

/// While it is on its way, or behind another prompt, its count stays.
#[test]
fn the_count_outlasts_an_offer_and_another_head() {
    let (slow, begun) = (SlowRetries::default(), Instant::now());
    round(&slow, refused(NOTICE), begun, true);
    let mut tries = 0;
    for hour in 1..=100 {
        let now = begun + EVERY * hour;
        tries += u32::from(round(&slow, refused(NOTICE), now, true));
        slow.begin_round(&mut Heads::from([("s".to_owned(), None)]), now, |_| true);
        let mut other = refused("a").unwrap();
        other.refused = false;
        round(&slow, Some(other), now, true);
    }
    assert_eq!(tries, TRIES);
}

#[test]
fn only_a_notice_that_nobody_asked_for_is_tried_again() {
    let begun = Instant::now();
    let mut requested = refused(NOTICE).unwrap();
    requested.requested = true;
    for head in [refused("a"), refused("wakeup:1"), Some(requested)] {
        let slow = SlowRetries::default();
        assert!(!round(&slow, head.clone(), begun, true));
        assert!(
            !round(&slow, head.clone(), begun + EVERY * 9, true),
            "{head:?}"
        );
    }
    // Another notice begins with a whole wait of its own.
    let slow = SlowRetries::default();
    round(&slow, refused(NOTICE), begun, true);
    let later = begun + EVERY * 2;
    assert!(!round(&slow, refused("call-notice:m"), later, true));
}

/// Any prompt that the store did not record, but for one that a person asked for: that
/// one has its own retry.
#[test]
fn a_prompt_that_was_not_recorded_is_tried_again() {
    let (slow, begun) = (SlowRetries::default(), Instant::now());
    let mut typed = refused("a").unwrap();
    typed.reason = Some(crate::core::wait_reason::NOT_STORED.into());
    assert!(!round(&slow, Some(typed.clone()), begun, true));
    assert!(round(&slow, Some(typed), begun + EVERY, true));
}
