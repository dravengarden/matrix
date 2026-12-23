use matrix_session_rules::advance::*;
use matrix_session_rules::{Now, Rules, Status, snapshot};
use proptest::prelude::*;

const DORMANT: Standing = Standing {
    status: Status::Exited,
    prompt: false,
    unreadable_binding: false,
    leaving: false,
    in_use: false,
};

fn apply(state: &mut State, command: Command) -> Result<(), Refusal> {
    *state = Advance::decide(state, command, Now::from_unix_ms(0))?.state;
    Ok(())
}

fn reserve(operation: &str, standing: Standing) -> Command {
    Command::Reserve {
        operation: operation.to_owned(),
        standing,
    }
}

#[test]
fn only_a_session_at_rest_moves() {
    for standing in [
        Standing {
            status: Status::Crashed,
            ..DORMANT
        },
        Standing {
            prompt: true,
            ..DORMANT
        },
        Standing {
            unreadable_binding: true,
            ..DORMANT
        },
        Standing {
            leaving: true,
            ..DORMANT
        },
        Standing {
            in_use: true,
            ..DORMANT
        },
    ] {
        let mut state = State::default();
        let refused = apply(&mut state, reserve("a", standing));
        assert_eq!(refused, Err(Refusal::NotDormant));
        // Storage already decided about a restored one.
        let operation = "a".to_owned();
        apply(&mut state, Command::Restore { operation }).unwrap();
    }
}

fn command() -> impl Strategy<Value = Command> {
    let operation = || proptest::sample::select(vec!["a".to_owned(), "b".to_owned()]);
    prop_oneof![
        operation().prop_map(|operation| reserve(&operation, DORMANT)),
        operation().prop_map(|operation| Command::Restore { operation }),
        operation().prop_map(|operation| Command::Release { operation }),
        Just(Command::StartMaintenance),
        Just(Command::EndMaintenance),
    ]
}

proptest! {
    /// Never two owners, and only an owner's own release frees the session.
    #[test]
    fn a_session_has_one_owner(steps in proptest::collection::vec(command(), 0..60)) {
        let mut state = State::default();
        for step in steps {
            let before = state.clone();
            let _answer = apply(&mut state, step.clone());
            prop_assert!(!(state.maintenance && state.operation.is_some()));
            if let Some(held) = &before.operation
                && state.operation.as_ref() != Some(held)
            {
                prop_assert_eq!(step, Command::Release { operation: held.clone() });
                prop_assert_eq!(&state.operation, &None);
            }
            let stored = snapshot::encode::<Advance>(&state).unwrap();
            prop_assert_eq!(snapshot::decode::<Advance>(&stored).unwrap(), state.clone());
        }
    }
}
