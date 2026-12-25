//! While automatic prompts are held, only a person's prompt leaves.

use matrix_session_rules::queue::Drain;
use matrix_session_rules::session::{
    Command, Context, Effect, Event, Facts, Identity, Input, Kind, New, Origin, Refusal, Session,
    State, Text,
};
use matrix_session_rules::{Now, Outcome, Rules, Status};

fn decide(state: &State, held: bool, command: Command) -> Outcome<State, Event, Effect> {
    tried(state, held, command).unwrap()
}

fn tried(
    state: &State,
    prompts_held: bool,
    command: Command,
) -> Result<Outcome<State, Event, Effect>, Refusal> {
    let facts = Facts {
        open: true,
        unread: false,
        context: Context::Open,
        known: Vec::new(),
        prompts_held,
    };
    Session::decide(state, Input { facts, command }, Now::from_unix_ms(1_000))
}

fn new(id: &str, kind: Kind) -> New {
    New {
        id: id.to_owned(),
        cmid: Some(format!("c-{id}")),
        kind,
        text: Text::Given,
    }
}

fn submit(id: &str, by: Origin) -> Command {
    Command::Submit {
        new: new(id, Kind::Prompt),
        origin: Some(by.clone()),
        by,
        front: false,
        managed: false,
    }
}

fn sent(outcome: &Outcome<State, Event, Effect>) -> Option<&str> {
    outcome.effects.iter().find_map(|effect| match effect {
        Effect::Send { id, .. } => Some(id.as_str()),
        _ => None,
    })
}

fn queue(state: &State) -> Vec<&str> {
    state.queue.iter().map(|item| item.id.as_str()).collect()
}

fn idle() -> State {
    State::new(Identity::default(), Status::Running)
}

fn drain(row: &str) -> Command {
    Command::Drain {
        by: Drain::Automatic,
        row: Some(row.to_owned()),
        revive: false,
    }
}

#[test]
fn an_automatic_prompt_waits_and_leaves_after_the_release() {
    let programs = [
        Origin::Automation,
        Origin::controller("notices"),
        Origin::Peer {
            from_session: "other".to_owned(),
        },
    ];
    for by in programs {
        let out = decide(&idle(), true, submit("a", by));
        assert_eq!((sent(&out), queue(&out.state)), (None, vec!["a"]));
        let again = decide(&out.state, true, drain("a"));
        assert_eq!(sent(&again), None);
        let released = decide(&again.state, false, drain("a"));
        assert_eq!(sent(&released), Some("a"));
    }
}

#[test]
fn a_prompt_of_a_person_passes_those_that_wait() {
    let mut state = idle();
    for id in ["a", "b"] {
        state = decide(&state, true, submit(id, Origin::Automation)).state;
    }
    let out = decide(&state, true, submit("p", Origin::Owner));
    assert_eq!((sent(&out), queue(&out.state)), (Some("p"), vec!["a", "b"]));
    // While it runs, the next one takes its place before them, and in order.
    let out = decide(&out.state, true, submit("q", Origin::Owner));
    let out = decide(&out.state, true, submit("r", Origin::Owner));
    assert_eq!(
        (sent(&out), queue(&out.state)),
        (None, vec!["q", "r", "a", "b"])
    );
}

#[test]
fn a_prompt_of_a_person_that_waited_behind_them_leaves_at_the_end_of_the_turn() {
    let mut state = decide(&idle(), false, submit("runs", Origin::Owner)).state;
    let waiting = [("a", Origin::Automation), ("p", Origin::Owner)];
    for (id, by) in waiting {
        state = decide(&state, false, submit(id, by)).state;
    }
    state = decide(
        &state,
        false,
        Command::Delivered {
            epoch: 1,
            from_seq: None,
        },
    )
    .state;
    let over = Command::Over { epoch: Some(1) };
    assert_eq!(sent(&decide(&state, false, over.clone())), Some("a"));
    let out = decide(&state, true, over);
    assert_eq!((sent(&out), queue(&out.state)), (Some("p"), vec!["a"]));
}

#[test]
fn a_person_who_sends_the_text_of_a_program_does_not_open_the_hold() {
    let state = decide(&idle(), true, submit("a", Origin::Automation)).state;
    let now = Command::SendNow {
        id: "a".to_owned(),
        by: Origin::Owner,
        command: None,
    };
    let out = decide(&state, true, now.clone());
    assert_eq!((sent(&out), queue(&out.state)), (None, vec!["a"]));
    assert_eq!(sent(&decide(&state, false, now)), Some("a"));
    let supervise = Command::Supervise {
        new: new("s", Kind::Supervised),
        by: Origin::controller("superagent"),
        pair: true,
    };
    assert_eq!(
        tried(&idle(), true, supervise.clone()).unwrap_err(),
        Refusal::NotIdle
    );
    assert_eq!(sent(&decide(&idle(), false, supervise)), Some("s"));
}
