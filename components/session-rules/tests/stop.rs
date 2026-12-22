//! A failure is not forgotten by a clean stop.

use matrix_session_rules::stop::{Event, Reason, Refusal, State, StatusChanged, Stop};
use matrix_session_rules::{Now, Rules, Status};
use proptest::prelude::*;

const STATUSES: [Status; 6] = [
    Status::Starting,
    Status::Running,
    Status::Busy,
    Status::Exited,
    Status::Crashed,
    Status::Interrupted,
];
const REASONS: [Reason; 3] = [Reason::Hibernated, Reason::CleanRecycle, Reason::Other];

fn change(
    state: &mut State,
    from: Status,
    to: Status,
    reason: Reason,
) -> Result<Vec<Event>, Refusal> {
    let command = StatusChanged { from, to, reason };
    let outcome = Stop::decide(state, command, Now::from_unix_ms(0))?;
    *state = outcome.state;
    Ok(outcome.events)
}

#[test]
fn a_clean_stop_may_be_revived_and_only_that_one() {
    for reason in REASONS {
        for to in STATUSES {
            let mut state = State::default();
            change(&mut state, Status::Running, to, reason).unwrap();
            assert_eq!(
                state.may_revive(),
                to == Status::Exited && reason != Reason::Other,
                "{to:?} {reason:?}"
            );
        }
    }
}

#[test]
fn a_recycle_after_a_failure_is_refused_until_a_new_turn() {
    let mut state = State::default();
    let recycled = Reason::CleanRecycle;
    let failed = change(&mut state, Status::Busy, Status::Crashed, Reason::Other);
    assert_eq!(failed.unwrap(), [Event::Failed(true)]);
    let refused = change(&mut state, Status::Crashed, Status::Exited, recycled);
    assert_eq!(refused, Err(Refusal::FailureStays));
    // The failure stays on record through a restart of the worker's status.
    change(&mut state, Status::Crashed, Status::Running, Reason::Other).unwrap();
    let refused = change(&mut state, Status::Running, Status::Exited, recycled);
    assert_eq!(refused, Err(Refusal::FailureStays));
    let started = change(&mut state, Status::Running, Status::Busy, Reason::Other);
    assert_eq!(started.unwrap(), [Event::Failed(false)]);
    change(&mut state, Status::Running, Status::Exited, recycled).unwrap();
    assert!(state.may_revive());
}

#[test]
fn a_restart_reads_the_last_stop_from_what_was_stored() {
    let stopped = |reason| Some((Status::Exited, reason));
    let recycled = State::restored(Status::Exited, false, false, stopped(Reason::CleanRecycle));
    assert!(recycled.recycled && !recycled.hibernated);
    let failed = State::restored(Status::Exited, false, true, stopped(Reason::CleanRecycle));
    assert!(failed.failed && !failed.may_revive());
    assert!(State::restored(Status::Crashed, true, false, None).failed);
    assert!(!State::restored(Status::Crashed, true, false, None).may_revive());
    assert!(State::restored(Status::Exited, true, false, None).hibernated);
    assert!(State::restored(Status::Exited, false, false, stopped(Reason::Hibernated)).hibernated);
    assert!(!State::restored(Status::Exited, false, false, stopped(Reason::Other)).may_revive());
}

proptest! {
    #[test]
    fn a_recorded_failure_is_never_recycled(
        steps in proptest::collection::vec((0..6_usize, 0..3_usize), 0..40)
    ) {
        let (mut state, mut from) = (State::default(), Status::Starting);
        for (to, reason) in steps {
            let to = STATUSES[to];
            if change(&mut state, from, to, REASONS[reason]).is_ok() {
                from = to;
            }
            prop_assert!(!(state.failed && state.recycled));
            prop_assert!(from != Status::Crashed || state.failed);
        }
    }
}
