//! One prompt at a time, and one release per turn.

use std::collections::VecDeque;

use matrix_session_rules::flight::{
    Command, Event, Flight, Owner, REMEMBERED, Refusal, State, forget, owner, remember,
};
use matrix_session_rules::{Now, Rules, Status, snapshot};
use proptest::prelude::*;

const NOW: Now = Now::from_unix_ms(0);

fn apply(state: &mut State, command: Command) -> Result<Vec<Event>, Refusal> {
    let outcome = Flight::decide(state, command, NOW)?;
    *state = outcome.state;
    Ok(outcome.events)
}

fn status(from: Status, to: Status) -> Command {
    Command::StatusChanged { from, to }
}

/// A prompt left and the worker started its turn.
fn running(turn: Option<&str>) -> State {
    let mut state = State::default();
    apply(&mut state, Command::Dispatch).unwrap();
    apply(&mut state, Command::HandedOver { epoch: 1 }).unwrap();
    apply(&mut state, status(Status::Running, Status::Busy)).unwrap();
    if let Some(turn) = turn {
        apply(&mut state, Command::TurnStarted { turn: turn.into() }).unwrap();
    }
    state
}

#[test]
fn the_second_report_of_an_end_does_not_free_the_next_prompt() {
    let mut state = running(Some("t1"));
    let end = Command::TurnEnded {
        turn: Some("t1".into()),
    };
    assert_eq!(
        apply(&mut state, end.clone()).unwrap(),
        [Event::CopyExpired, Event::Freed]
    );
    apply(&mut state, Command::Dispatch).unwrap();
    apply(&mut state, Command::HandedOver { epoch: 2 }).unwrap();
    assert!(
        apply(&mut state, status(Status::Busy, Status::Running))
            .unwrap()
            .is_empty()
    );
    assert!(apply(&mut state, end).unwrap().is_empty());
    assert_eq!(state.running(), Some(2));
}

#[test]
fn a_prompt_on_its_way_survives_every_report_about_the_worker() {
    let mut state = State::default();
    apply(&mut state, Command::Dispatch).unwrap();
    for report in [
        status(Status::Busy, Status::Running),
        status(Status::Busy, Status::Crashed),
        status(Status::Starting, Status::Running),
        Command::StoppedAfterFailure,
        Command::TurnEnded { turn: None },
    ] {
        let events = apply(&mut state, report).unwrap();
        assert!(!events.contains(&Event::Freed));
        assert_eq!((state.taken, state.pending), (true, Some(1)));
    }
    let idle = Command::WorkerIdle {
        status: Status::Running,
        epoch: 1,
    };
    assert_eq!(apply(&mut state, idle), Err(Refusal::NotCurrent));
}

#[test]
fn an_end_or_return_of_something_older_is_refused() {
    let mut state = running(Some("t2"));
    let before = state.clone();
    for late in [
        Command::TurnEnded {
            turn: Some("t1".into()),
        },
        Command::Return {
            owner: Owner::Epoch(0),
        },
        Command::Return {
            owner: Owner::Message(None),
        },
        Command::HandedOver { epoch: 1 },
        Command::WorkerIdle {
            status: Status::Running,
            epoch: 0,
        },
        Command::WorkerIdle {
            status: Status::Busy,
            epoch: 1,
        },
    ] {
        assert_eq!(apply(&mut state, late), Err(Refusal::NotCurrent));
        assert_eq!(state, before);
    }
}

#[test]
fn a_worker_that_stops_frees_the_slot() {
    for to in [Status::Exited, Status::Crashed, Status::Interrupted] {
        let mut state = running(Some("t"));
        let events = apply(&mut state, status(Status::Busy, to)).unwrap();
        assert_eq!(events, [Event::Freed]);
        assert!(state.free());
        assert_eq!(state.turn, None);
    }
}

#[test]
fn a_prompt_the_worker_kept_blocks_the_next_one() {
    let mut state = State::default();
    apply(&mut state, Command::WorkerHoldsPrompt).unwrap();
    assert_eq!(state.running(), Some(1));
    let held = state.clone();
    apply(&mut state, Command::WorkerHoldsPrompt).unwrap();
    assert_eq!(state, held, "reported again, it is the same prompt");
    let idle = Command::WorkerIdle {
        status: Status::Running,
        epoch: 1,
    };
    assert_eq!(apply(&mut state, idle).unwrap(), [Event::Freed]);
}

#[test]
fn only_a_different_turn_is_a_replacement() {
    let mut state = running(Some("t1"));
    let start = |turn: &str| Command::TurnStarted { turn: turn.into() };
    assert!(apply(&mut state, start("t1")).unwrap().is_empty());
    assert_eq!(
        apply(&mut state, start("t2")).unwrap(),
        [Event::TurnReplaced]
    );
    let observed = Command::TurnObserved { turn: None };
    assert_eq!(apply(&mut state, observed).unwrap(), [Event::TurnReplaced]);
}

#[test]
fn a_returned_prompt_is_forgotten_only_for_its_own_dispatch() {
    let mut recent = VecDeque::new();
    remember(&mut recent, "a", 1);
    remember(&mut recent, "a", 2);
    assert_eq!(recent.len(), 1, "the first record stays");
    assert_eq!(owner(&recent, Some("a"), None, 1), Owner::Message(Some(1)));
    assert_eq!(owner(&recent, Some("a"), None, 2), Owner::Message(None));
    assert_eq!(owner(&recent, None, None, 1), Owner::Message(None));
    assert_eq!(owner(&recent, None, Some(7), 1), Owner::Epoch(7));
    assert!(forget(&mut recent, "a", Some(2)));
    assert!(!forget(&mut recent, "a", Some(1)));
    assert!(recent.is_empty());
}

fn any_status() -> impl Strategy<Value = Status> {
    prop_oneof![
        Just(Status::Starting),
        Just(Status::Running),
        Just(Status::Busy),
        Just(Status::Exited),
        Just(Status::Crashed),
        Just(Status::Interrupted),
    ]
}

fn turn() -> impl Strategy<Value = Option<String>> {
    prop_oneof![
        Just(None),
        Just(Some("t1".to_owned())),
        Just(Some("t2".to_owned()))
    ]
}

/// Anything a worker, a dispatcher or a clock can report, in any order.
fn report() -> impl Strategy<Value = Command> {
    prop_oneof![
        (0..6_u64).prop_map(|epoch| Command::HandedOver { epoch }),
        (0..6_u64).prop_map(|epoch| Command::Return {
            owner: Owner::Epoch(epoch)
        }),
        Just(Command::WorkerHoldsPrompt),
        turn().prop_filter_map("a start names its turn", |turn| {
            turn.map(|turn| Command::TurnStarted { turn })
        }),
        turn().prop_map(|turn| Command::TurnObserved { turn }),
        turn().prop_map(|turn| Command::TurnEnded { turn }),
        (any_status(), any_status()).prop_map(|(from, to)| Command::StatusChanged { from, to }),
        Just(Command::StoppedAfterFailure),
        (any_status(), 0..6_u64).prop_map(|(status, epoch)| Command::WorkerIdle { status, epoch }),
    ]
}

#[test]
fn a_prompt_on_its_way_survives_a_discarded_context() {
    let mut state = State::default();
    apply(&mut state, Command::Dispatch).unwrap();
    let sent = state.clone();
    apply(&mut state, Command::ContextDiscarded).unwrap();
    assert_eq!(state, sent);
    apply(&mut state, Command::HandedOver { epoch: 1 }).unwrap();
    apply(&mut state, Command::ContextDiscarded).unwrap();
    assert!(state.free());
}

proptest! {
    /// Whatever is reported: only a dispatch or a worker takes the slot, only
    /// the matching return frees a prompt that is on its way, and epochs never
    /// go back.
    #[test]
    fn reports_never_take_or_lose_a_prompt(reports in proptest::collection::vec(report(), 0..60)) {
        let mut state = State::default();
        for report in reports {
            if state.free() {
                apply(&mut state, Command::Dispatch).unwrap();
            }
            let before = state.clone();
            let events = apply(&mut state, report.clone()).unwrap_or_default();
            prop_assert!(state.epoch >= before.epoch);
            let by_worker = report == Command::WorkerHoldsPrompt;
            prop_assert!(before.taken || !state.taken || by_worker);
            if before.taken && !state.taken {
                prop_assert!(events.contains(&Event::Freed));
                let returned = matches!(report, Command::Return { .. });
                prop_assert!(before.pending.is_none() || returned);
            }
            prop_assert!(state.pending.is_none_or(|epoch| epoch == state.epoch));
            let text = snapshot::encode::<Flight>(&state).unwrap();
            prop_assert_eq!(snapshot::decode::<Flight>(&text).unwrap(), state.clone());
        }
    }

    #[test]
    fn the_window_keeps_the_newest_dispatches(count in 0..200_usize) {
        let mut recent = VecDeque::new();
        for n in 0..count {
            remember(&mut recent, &n.to_string(), n as u64);
        }
        prop_assert_eq!(recent.len(), count.min(REMEMBERED));
        prop_assert!(count == 0 || recent.back().unwrap().cmid == (count - 1).to_string());
    }
}
