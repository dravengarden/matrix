use matrix_session_rules::trash::*;
use matrix_session_rules::{Now, Rules, Status, snapshot};
use proptest::prelude::*;

const IDLE: Standing = Standing {
    status: Status::Running,
    changing: false,
    orchestrated: false,
    system: false,
    in_flight: false,
    background: false,
};

fn apply(state: &mut State, command: Command) -> Result<Vec<Event>, Refusal> {
    let outcome = Trash::decide(state, command, Now::from_unix_ms(0))?;
    *state = outcome.state;
    Ok(outcome.events)
}

fn trashed(at_ms: i64) -> State {
    let trashed = Some(Trashed { at_ms, with: None });
    State {
        trashed,
        ..State::default()
    }
}

#[test]
fn work_in_progress_keeps_a_session_out() {
    let working = Err(Refusal::Working);
    let system = Err(Refusal::System);
    let crashed = Status::Crashed;
    for (standing, answer) in [
        (IDLE, Ok(vec![])),
        (
            Standing {
                changing: true,
                in_flight: true,
                ..IDLE
            },
            Err(Refusal::Changing),
        ),
        (
            Standing {
                orchestrated: true,
                system: true,
                ..IDLE
            },
            Err(Refusal::Orchestrated),
        ),
        (
            Standing {
                system: true,
                in_flight: true,
                ..IDLE
            },
            system,
        ),
        (
            Standing {
                system: true,
                status: crashed,
                ..IDLE
            },
            Ok(vec![]),
        ),
        (
            Standing {
                in_flight: true,
                background: true,
                ..IDLE
            },
            working.clone(),
        ),
        (
            Standing {
                status: Status::Busy,
                ..IDLE
            },
            working,
        ),
        (
            Standing {
                background: true,
                ..IDLE
            },
            Err(Refusal::Background),
        ),
    ] {
        let mut state = State::default();
        let reserved = apply(&mut state, Command::Reserve { standing });
        assert_eq!(reserved, answer, "{standing:?}");
        assert_eq!(state.refuses_work(), answer.is_ok());
    }
}

#[test]
fn a_move_given_up_lets_work_resume() {
    let mut state = State::default();
    apply(&mut state, Command::Reserve { standing: IDLE }).unwrap();
    let events = apply(&mut state, Command::GiveUp);
    assert_eq!(events, Ok(vec![Event::WorkResumed]));
    assert_eq!(state, State::default());
}

#[test]
fn a_claimed_deletion_and_a_restore_exclude_each_other() {
    let mut state = trashed(5);
    let stale = Command::ClaimDeletion { seen: Some(4) };
    assert_eq!(apply(&mut state, stale), Err(Refusal::NotTrashed));
    let claim = Command::ClaimDeletion { seen: Some(5) };
    apply(&mut state, claim.clone()).unwrap();
    assert_eq!(apply(&mut state, Command::Restore), Err(Refusal::Closing));
    assert_eq!(apply(&mut state, claim), Err(Refusal::Closing));
    let mut state = trashed(5);
    apply(&mut state, Command::Restore).unwrap();
    let claim = Command::ClaimDeletion { seen: None };
    assert_eq!(apply(&mut state, claim), Err(Refusal::NotTrashed));
}

#[test]
fn a_member_that_went_on_its_own_left_the_batch() {
    let root = Row {
        id: "root",
        owner: Some("me"),
        trashed_at_ms: Some(5),
        with: None,
    };
    let member = Row {
        id: "child",
        with: Some("root"),
        ..root
    };
    assert!(member.went_with(&root) && !root.went_with(&root));
    let trashed_at_ms = Some(6);
    for other in [
        Row {
            trashed_at_ms,
            ..member
        },
        Row {
            trashed_at_ms: None,
            ..member
        },
        Row {
            with: None,
            ..member
        },
        Row {
            owner: None,
            ..member
        },
    ] {
        assert!(!other.went_with(&root), "{other:?}");
    }
    // Two live sessions are no batch.
    let trashed_at_ms = None;
    let root = Row {
        trashed_at_ms,
        ..root
    };
    let member = Row {
        trashed_at_ms,
        ..member
    };
    assert!(!member.went_with(&root));
}

fn command() -> impl Strategy<Value = Command> {
    prop_oneof![
        (any::<bool>(), any::<bool>()).prop_map(|(in_flight, changing)| Command::Reserve {
            standing: Standing {
                in_flight,
                changing,
                ..IDLE
            }
        }),
        (0..3i64).prop_map(|at_ms| Command::Commit { at_ms, with: None }),
        Just(Command::GiveUp),
        Just(Command::Restore),
        proptest::option::of(0..3i64).prop_map(|seen| Command::ClaimDeletion { seen }),
    ]
}

proptest! {
    /// Only a session in the Trash is ever claimed for deletion, a claim is
    /// final, and nothing but a restore takes a session out.
    #[test]
    fn only_trash_is_deleted(steps in proptest::collection::vec(command(), 0..60)) {
        let mut state = State::default();
        for step in steps {
            // The caller commits only what it reserved.
            if matches!(step, Command::Commit { .. }) && !state.moving {
                continue;
            }
            let before = state.clone();
            let answer = apply(&mut state, step.clone());
            if answer.is_err() {
                prop_assert_eq!(&state, &before);
            }
            prop_assert!(state.closing || !before.closing);
            if state.closing && !before.closing {
                prop_assert!(before.trashed.is_some() && !before.moving);
            }
            if before.trashed.is_some() && state.trashed.is_none() {
                prop_assert_eq!(step, Command::Restore);
                prop_assert!(!before.closing);
            }
            let stored = snapshot::encode::<Trash>(&state).unwrap();
            prop_assert_eq!(snapshot::decode::<Trash>(&stored).unwrap(), state.clone());
        }
    }
}
