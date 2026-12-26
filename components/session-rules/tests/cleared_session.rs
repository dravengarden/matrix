//! A Clear, as one operation of a session.
#![allow(clippy::unwrap_used)]

use matrix_session_rules::session::{
    Command, Context, Effect, Event, Facts, Identity, Input, Kind, New, Origin, Refusal, Session,
    State, Text,
};
use matrix_session_rules::{Now, Outcome, Rules, Status, clear};

type Decided = Result<Outcome<State, Event, Effect>, Refusal>;

fn decide(state: &State, command: Command) -> Decided {
    let facts = Facts {
        prompts_held: false,
        open: true,
        context: Context::Open,
        unread: false,
        known: Vec::new(),
    };
    Session::decide(state, Input { facts, command }, Now::from_unix_ms(1_000))
}

fn begin(operation: &str) -> Command {
    let operation = operation.to_owned();
    Command::Clear { operation }
}

fn over(operation: &str) -> Command {
    let operation = operation.to_owned();
    Command::ClearOver { operation }
}

fn submit(id: &str) -> Command {
    Command::Submit {
        new: New {
            id: id.into(),
            cmid: Some(id.into()),
            kind: Kind::Prompt,
            text: Text::Given,
        },
        origin: Some(Origin::Owner),
        by: Origin::Owner,
        front: false,
        managed: false,
    }
}

fn sends(out: &Outcome<State, Event, Effect>) -> bool {
    let send = |effect: &Effect| matches!(effect, Effect::Send { .. });
    out.effects.iter().any(send)
}

#[test]
fn only_the_end_of_this_clear_lets_the_queue_go_on() {
    let state = State::new(Identity::default(), Status::Running);
    let state = decide(&state, begin("one")).unwrap().state;
    let refused = decide(&state, begin("two")).unwrap_err();
    assert_eq!(refused, Refusal::Clear(clear::Refusal::Unavailable));
    let out = decide(&state, submit("a")).unwrap();
    assert!(!sends(&out));
    let late = decide(&out.state, over("before")).unwrap();
    assert_eq!(late.state, out.state);
    let done = decide(&late.state, over("one")).unwrap();
    assert!(sends(&done) && done.state.clear.is_none());
    let again = decide(&done.state, over("one")).unwrap();
    assert_eq!(again.state, done.state);
}

#[test]
fn a_session_that_is_captured_or_in_the_trash_is_not_cleared() {
    let state = State::new(Identity::default(), Status::Running);
    let captured = State {
        fork_staging: true,
        ..state.clone()
    };
    let why = decide(&captured, begin("one")).unwrap_err();
    assert_eq!(why, Refusal::Clear(clear::Refusal::Captured));
    let mut trashed = state;
    trashed.trash.moving = true;
    assert_eq!(decide(&trashed, begin("one")), Err(Refusal::Trashed));
}
