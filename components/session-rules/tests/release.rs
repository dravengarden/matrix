use std::time::Duration;

use matrix_session_rules::release::*;
use matrix_session_rules::{Now, Rules, Status, settled, snapshot};
use proptest::prelude::*;

const HOLDER: Holder = Holder {
    status: Status::Exited,
    in_flight: false,
    managed: false,
    unchanged: true,
    portable: true,
};

#[test]
fn only_a_session_without_a_worker_is_repinned() {
    assert_eq!(admit_repin(HOLDER, None), Ok(()));
    let crashed = Holder {
        status: Status::Crashed,
        ..HOLDER
    };
    assert_eq!(admit_repin(crashed, None), Err(Refusal::NotDormant));
    assert_eq!(admit_repin(crashed, Some(true)), Ok(()));
    assert_eq!(admit_repin(crashed, Some(false)), Err(Refusal::NotDormant));
    assert_eq!(admit_repin(HOLDER, Some(false)), Err(Refusal::NotDormant));
    let with = |change: fn(&mut Holder)| {
        let mut holder = HOLDER;
        change(&mut holder);
        admit_repin(holder, None)
    };
    assert_eq!(with(|h| h.in_flight = true), Err(Refusal::NotDormant));
    assert_eq!(with(|h| h.managed = true), Err(Refusal::Managed));
    assert_eq!(
        with(|h| h.unchanged = false),
        Err(Refusal::ChangedBeforeRepin)
    );
    assert_eq!(
        with(|h| h.portable = false),
        Err(Refusal::RepinNeedsNativeSession)
    );
}

#[test]
fn a_reload_waits_for_the_turn_and_an_automatic_one_for_background_work() {
    let running = Holder {
        status: Status::Running,
        ..HOLDER
    };
    assert_eq!(admit_reload(running, true, true), Ok(()));
    assert_eq!(
        admit_reload(running, true, false),
        Err(Refusal::BackgroundWork)
    );
    assert_eq!(admit_reload(running, false, false), Ok(()));
    assert_eq!(admit_reload(HOLDER, true, false), Ok(()), "nothing runs");
    for status in [Status::Busy, Status::Starting] {
        let holder = Holder { status, ..HOLDER };
        assert_eq!(admit_reload(holder, false, true), Err(Refusal::TurnRunning));
    }
}

#[test]
fn a_named_account_changes_release_only_with_a_carry() {
    assert_eq!(admit_change(true, true, false), Err(Refusal::NamedAccount));
    assert_eq!(admit_change(true, true, true), Ok(()));
    assert_eq!(admit_change(true, false, false), Ok(()));
    assert_eq!(admit_change(false, true, false), Ok(()));
}

#[test]
fn a_failed_update_holds_its_release_for_the_window() {
    let at = Now::from_unix_ms;
    let window = Duration::from_millis(10);
    assert!(holds_updates(at(100), window, at(109)));
    assert!(!holds_updates(at(100), window, at(110)));
    assert!(
        holds_updates(at(100), window, at(50)),
        "the clock stepped back"
    );
}

fn status() -> impl Strategy<Value = Status> {
    prop_oneof![
        Just(Status::Starting),
        Just(Status::Running),
        Just(Status::Busy),
        Just(Status::Exited),
        Just(Status::Crashed),
        Just(Status::Interrupted),
    ]
}

fn command() -> impl Strategy<Value = Command> {
    prop_oneof![
        (0..3u64, 0..3u64, any::<bool>()).prop_map(|(failure, login, idle)| Command::Begin {
            recovery: (failure, login),
            idle,
        }),
        (status(), status()).prop_map(|(was, status)| Command::StatusChanged { was, status }),
    ]
}

proptest! {
    /// A failure that a login already cured is not tried with it again, and
    /// only a worker that became ready settles an attempt.
    #[test]
    fn a_recovery_happens_once_per_failure_and_login(
        history in proptest::collection::vec(command(), 0..24),
    ) {
        let mut state = State::default();
        for command in history {
            let before = state;
            let outcome = settled(AuthRecovery::decide(&state, command, Now::from_unix_ms(0)));
            state = outcome.state;
            if let Some(Event::Recovered { recovery }) = outcome.events.first() {
                prop_assert_eq!(before.attempt, Some(*recovery));
                prop_assert_eq!(state, State { attempt: None, settled: Some(*recovery) });
                let again = Command::Begin { recovery: *recovery, idle: true };
                let refused = settled(AuthRecovery::decide(&state, again, Now::from_unix_ms(0)));
                prop_assert!(refused.events.is_empty());
                prop_assert_eq!(refused.state, state);
            } else {
                prop_assert_eq!(state.settled, before.settled);
            }
            let stored = snapshot::encode::<AuthRecovery>(&state).unwrap();
            prop_assert_eq!(snapshot::decode::<AuthRecovery>(&stored).unwrap(), state);
        }
    }
}
