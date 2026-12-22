use matrix_session_rules::fork::*;
use matrix_session_rules::{Now, Rules, settled, snapshot};
use proptest::prelude::*;

fn apply(state: &mut State, command: Command) -> bool {
    let outcome = settled(Fork::decide(state, command, Now::from_unix_ms(0)));
    *state = outcome.state;
    !outcome.events.is_empty()
}

#[test]
fn a_fork_launches_once_and_then_resumes_its_own_thread() {
    let mut state = State::Staging;
    assert!(state.holds_launch() && !state.forks_on_launch(false));
    assert!(!apply(&mut state, Command::ThreadCreated));
    assert!(apply(&mut state, Command::Activate));
    assert!(state.forks_on_launch(false) && !state.forks_on_launch(true));
    assert!(apply(&mut state, Command::ThreadCreated));
    assert_eq!(state, State::Forked);
    assert!(!state.forks_on_launch(false));
}

#[test]
fn stored_states_keep_their_names() {
    for (state, name) in [
        (State::Staging, "\"staging\""),
        (State::Pending, "\"pending\""),
        (State::Forked, "\"forked\""),
        (State::Discarded, "\"discarded\""),
        (State::Refused, "\"refused\""),
    ] {
        assert_eq!(serde_json::to_string(&state).unwrap(), name);
    }
}

proptest! {
    /// After a Clear or a refusal, a native thread that shows up late
    /// never turns the session back into a fork, and neither does the setup
    /// that was still finishing.
    #[test]
    fn a_discarded_or_refused_fork_never_settles(
        refused in any::<bool>(),
        commands in proptest::collection::vec(
            prop_oneof![
                Just(Command::Activate), Just(Command::ThreadCreated),
                Just(Command::Discard), Just(Command::Refuse),
            ],
            0..12,
        ),
    ) {
        let mut state = State::Pending;
        apply(&mut state, if refused { Command::Refuse } else { Command::Discard });
        for command in commands {
            apply(&mut state, command);
            let settled_as = state.clone();
            prop_assert!(matches!(state, State::Discarded | State::Refused));
            prop_assert!(!apply(&mut state, command), "a repeat changes nothing");
            prop_assert_eq!(&state, &settled_as);
            let stored = snapshot::encode::<Fork>(&state).unwrap();
            prop_assert_eq!(&snapshot::decode::<Fork>(&stored).unwrap(), &state);
        }
    }
}
