use matrix_session_rules::clear::*;
use matrix_session_rules::{Now, Rules, snapshot};
use proptest::prelude::*;

fn apply(state: &mut State, command: Command) -> Result<(), Refusal> {
    *state = Clear::decide(state, command, Now::from_unix_ms(0))?.state;
    Ok(())
}

fn begin(unavailable: bool, captures: usize) -> Command {
    let standing = Standing {
        unavailable,
        captures,
    };
    Command::Begin { standing }
}

#[test]
fn a_write_notices_every_clear_that_began_after_it() {
    let mut state = State::default();
    let before = state.epoch().unwrap();
    apply(&mut state, begin(false, 0)).unwrap();
    assert_eq!(state.epoch(), None);
    // Also when the Clear fails.
    apply(&mut state, Command::End).unwrap();
    assert_ne!(state.epoch(), Some(before));
}

#[test]
fn unavailability_is_reported_before_a_capture() {
    let mut state = State::default();
    assert_eq!(apply(&mut state, begin(true, 1)), Err(Refusal::Unavailable));
    assert_eq!(apply(&mut state, begin(false, 1)), Err(Refusal::Captured));
    assert_eq!(state, State::default());
}

#[test]
fn a_session_with_many_agents_keeps_more_discarded_contexts() {
    assert_eq!([0, 1, 4, 5, 9].map(natives_kept), [8, 8, 8, 10, 18]);
}

proptest! {
    /// Clears never overlap, and each one that begins is counted once.
    #[test]
    fn one_clear_at_a_time(steps in proptest::collection::vec(any::<(bool, bool, bool)>(), 0..40)) {
        let mut state = State::default();
        for (begins, unavailable, captured) in steps {
            let before = state;
            let answer = if begins {
                apply(&mut state, begin(unavailable, usize::from(captured)))
            } else {
                apply(&mut state, Command::End)
            };
            if begins {
                prop_assert_eq!(answer.is_ok(), !(before.clearing || unavailable || captured));
            }
            let begun = u64::from(begins && answer.is_ok());
            prop_assert_eq!(state.begun, before.begun + begun);
            prop_assert_eq!(state.clearing, begun == 1 || (begins && before.clearing));
            let stored = snapshot::encode::<Clear>(&state).unwrap();
            prop_assert_eq!(snapshot::decode::<Clear>(&stored).unwrap(), state);
        }
    }

    /// The newest ids stay, in order, each once.
    #[test]
    fn the_newest_discarded_ids_stay(ids in proptest::collection::vec(0..30u8, 0..60)) {
        let mut kept = Vec::new();
        for id in &ids {
            let known = kept.contains(&id.to_string());
            let before = kept.clone();
            discard(&mut kept, Some(id.to_string()), WORKERS_KEPT);
            prop_assert!(kept.len() <= WORKERS_KEPT);
            if known {
                prop_assert_eq!(&kept, &before);
            } else {
                prop_assert_eq!(kept.last(), Some(&id.to_string()));
            }
        }
        let before = kept.clone();
        discard(&mut kept, None, WORKERS_KEPT);
        prop_assert_eq!(kept, before);
    }
}
