use matrix_session_rules::background::*;
use matrix_session_rules::{Now, Rules, Status, settled, snapshot};
use proptest::prelude::*;

fn apply(state: &mut State, command: Command) {
    *state = settled(Background::decide(state, command, Now::from_unix_ms(0))).state;
}

fn worker(status: Status, level: Option<u32>, pins: Option<u32>) -> Command {
    Command::Snapshot {
        connected: true,
        status,
        level,
        reports_pins: true,
        pins,
    }
}

fn rows(all: u32, of_worker: u32, passive: u32) -> Command {
    let rows = Rows {
        all,
        of_worker,
        passive,
    };
    let changed = true;
    Command::Rows { rows, changed }
}

#[test]
fn work_listed_in_the_ledger_is_counted_once() {
    let mut state = State::default();
    apply(&mut state, worker(Status::Running, Some(3), Some(0)));
    apply(&mut state, rows(4, 2, 1));
    assert_eq!((state.count(), state.passive()), (5, 1));
    assert_eq!(state.watermark, 1);
}

#[test]
fn the_passive_count_is_bounded_by_the_total() {
    let mut state = State::default();
    apply(&mut state, rows(1, 0, 2));
    assert_eq!(state.passive(), 1);
    apply(&mut state, rows(0, 0, 2));
    assert_eq!(state.passive(), 0);
}

#[test]
fn a_live_worker_is_pinned_until_it_says_otherwise() {
    let mut state = State::default();
    apply(&mut state, worker(Status::Running, None, None));
    assert!(state.pinned());
    let (count, pins) = (2, Some(0));
    apply(&mut state, Command::Level { count, pins });
    assert!(!state.pinned());
    // Its successor has said nothing yet.
    let to = Status::Starting;
    apply(&mut state, Command::StatusChanged { to });
    assert_eq!((state.count(), state.pinned()), (0, true));
}

#[test]
fn a_worker_that_does_not_report_pins_is_pinned_by_any_work() {
    let mut state = State::default();
    for (count, pinned) in [(2, true), (0, false)] {
        apply(&mut state, Command::Live { live: true });
        apply(&mut state, Command::Level { count, pins: None });
        assert_eq!(state.pinned(), pinned);
    }
}

#[test]
fn a_crash_keeps_the_work_and_an_exit_does_not() {
    let mut state = State::default();
    apply(&mut state, worker(Status::Busy, Some(2), Some(1)));
    let to = Status::Crashed;
    apply(&mut state, Command::StatusChanged { to });
    assert_eq!((state.count(), state.pinned()), (2, false));
    apply(&mut state, Command::Live { live: true });
    assert!(state.pinned());
    let to = Status::Exited;
    apply(&mut state, Command::StatusChanged { to });
    assert_eq!((state.count(), state.pins()), (0, Some(0)));
}

proptest! {
    /// A stopped worker pins nothing, whatever was reported before.
    #[test]
    fn a_stopped_worker_never_pins(
        level in proptest::option::of(any::<u32>()),
        pins in proptest::option::of(any::<u32>()),
        all in any::<u32>(),
        of_worker in any::<u32>(),
        passive in any::<u32>(),
    ) {
        let mut state = State::default();
        apply(&mut state, worker(Status::Busy, level, pins));
        apply(&mut state, rows(all, of_worker, passive));
        prop_assert!(state.passive() <= state.count() && state.count() >= all);
        let stored = snapshot::encode::<Background>(&state).unwrap();
        prop_assert_eq!(snapshot::decode::<Background>(&stored).unwrap(), state);
        for to in [Status::Exited, Status::Crashed, Status::Interrupted] {
            let mut stopped = state;
            apply(&mut stopped, Command::StatusChanged { to });
            prop_assert!(!stopped.pinned());
        }
    }
}
