//! While automatic prompts are held, only a person's prompt leaves.

use matrix_session_rules::queue::Drain;
use matrix_session_rules::session::{
    Command, Context, Effect, Event, Facts, Identity, Input, Kind, New, Origin, Refusal, Session,
    State, Steered, Text,
};
use matrix_session_rules::{Now, Outcome, Rules, Status, stop};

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

/// The agent shows the item that is on its way.
fn shown(id: &str) -> Command {
    Command::Shown {
        cmid: id.to_owned(),
        origin: None,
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
    drain_by(Drain::Automatic, row)
}

fn drain_by(by: Drain, row: &str) -> Command {
    Command::Drain {
        by,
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
    // While it runs, the next ones wait in the order of their coming.
    let out = decide(&out.state, true, submit("q", Origin::Owner));
    let out = decide(&out.state, true, submit("r", Origin::Owner));
    assert_eq!(
        (sent(&out), queue(&out.state)),
        (None, vec!["a", "b", "q", "r"])
    );
    let from_seq = None;
    let state = decide(&out.state, true, Command::Delivered { epoch: 1, from_seq }).state;
    let state = decide(&state, true, shown("p")).state;
    let out = decide(&state, true, Command::Over { epoch: Some(1) });
    assert_eq!(
        (sent(&out), queue(&out.state)),
        (Some("q"), vec!["a", "b", "r"])
    );
}

/// A hold comes while a person's prompt waits behind an automatic one. The order is that
/// of the owner, and only the prompt that leaves goes out of it.
#[test]
fn a_hold_changes_no_order_and_no_request() {
    let waits = [("a", Origin::Automation), ("p", Origin::Owner)];
    let mut state = idle();
    state = decide(&state, false, Command::Pause { on: true }).state;
    for (id, by) in waits {
        state = decide(&state, false, submit(id, by)).state;
    }
    // Nothing leaves while it is paused.
    for command in [
        drain("a"),
        drain("p"),
        Command::AskStop { by: Origin::Owner },
    ] {
        let out = decide(&state, true, command);
        assert_eq!((sent(&out), queue(&out.state)), (None, vec!["a", "p"]));
    }
    // The owner asked for the first one, and that still counts after the release.
    let now = Command::SendNow {
        id: "a".to_owned(),
        by: Origin::Owner,
        command: Some("asked".to_owned()),
    };
    let mut busy = decide(&idle(), false, submit("runs", Origin::Owner)).state;
    for (id, by) in [("p", Origin::Owner), ("a", Origin::Automation)] {
        busy = decide(&busy, false, submit(id, by)).state;
    }
    let order = Command::ReorderQueue {
        order: vec!["a".to_owned(), "p".to_owned()],
    };
    let mut asked = decide(&busy, true, order).state;
    assert_eq!(queue(&asked), ["a", "p"]);
    asked = decide(&asked, true, now).state;
    let request = asked.queue[0].request.clone();
    let from_seq = None;
    asked = decide(&asked, true, Command::Delivered { epoch: 1, from_seq }).state;
    asked = decide(&asked, true, shown("runs")).state;
    let out = decide(&asked, true, Command::Over { epoch: Some(1) });
    assert_eq!((sent(&out), queue(&out.state)), (Some("p"), vec!["a"]));
    assert_eq!(out.state.queue[0].request, request);
}

/// Persons do not pass each other. One that is being steered, or edited, or is in the
/// Trash with its session, stays where it is.
#[test]
fn a_person_that_cannot_leave_is_not_brought_forward() {
    let mut state = decide(&idle(), false, submit("runs", Origin::Owner)).state;
    let waits = [
        ("a", Origin::Automation),
        ("p", Origin::Owner),
        ("q", Origin::Owner),
    ];
    for (id, by) in waits {
        state = decide(&state, false, submit(id, by)).state;
    }
    let from_seq = None;
    state = decide(&state, false, Command::Delivered { epoch: 1, from_seq }).state;
    state = decide(&state, false, shown("runs")).state;
    let mut steered = state.clone();
    steered.steered = vec![Steered {
        id: "p".to_owned(),
        operation: "steer".to_owned(),
        cancelled: false,
        shown: false,
    }];
    let over = Command::Over { epoch: Some(1) };
    let out = decide(&steered, true, over.clone());
    assert_eq!((sent(&out), queue(&out.state)), (None, vec!["a", "p", "q"]));
    assert_eq!(sent(&decide(&state, true, over)), Some("p"));
}

/// It is refused before anything moves.
#[test]
fn a_program_sends_nothing_now_while_automatic_prompts_are_held() {
    let mut state = decide(&idle(), false, submit("runs", Origin::Owner)).state;
    for (id, by) in [("a", Origin::Automation), ("b", Origin::Automation)] {
        state = decide(&state, false, submit(id, by)).state;
    }
    let now = Command::SendNow {
        id: "b".to_owned(),
        by: Origin::Automation,
        command: Some("asked".to_owned()),
    };
    let refused = tried(&state, true, now.clone()).unwrap_err();
    assert_eq!(refused, Refusal::PromptsHeld);
    assert_eq!(queue(&decide(&state, false, now).state), ["b", "a"]);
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
    state = decide(&state, false, shown("runs")).state;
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

/// Prompts of persons pass a refused notice, and one of them comes back itself. The
/// notice is still one that maintenance tries only now and then.
#[test]
fn a_refused_notice_stays_refused_until_it_leaves() {
    let notice = Command::Submit {
        new: new("n", Kind::Notice),
        origin: Some(Origin::controller("notices")),
        by: Origin::controller("notices"),
        front: false,
        managed: false,
    };
    let came_back = |state: &State, held, passes| {
        let epoch = state.sent.as_ref().unwrap().epoch;
        let back = Command::Returned {
            epoch,
            keeps_request: false,
            passes,
            reason: None,
        };
        decide(state, held, back).state
    };
    let refused = |state: &State| {
        let head = state.returned_head();
        head.is_some_and(|back| back.id == "n" && !back.passes)
    };
    let mut state = came_back(&decide(&idle(), false, notice).state, true, false);
    assert!(refused(&state));
    state = decide(&state, true, submit("p", Origin::Owner)).state;
    assert!(refused(&state));
    state = came_back(&state, true, true);
    assert_eq!(queue(&state), ["p", "n"]);
    assert_eq!(state.returned_head().unwrap().id, "p");
    state = decide(&state, true, drain("p")).state;
    assert!(refused(&state));
    // Also after a restart.
    let stored = serde_json::to_string(&state).unwrap();
    state = serde_json::from_str(&stored).unwrap();
    let epoch = state.sent.as_ref().unwrap().epoch;
    let from_seq = None;
    state = decide(&state, true, Command::Delivered { epoch, from_seq }).state;
    state = decide(&state, true, shown("p")).state;
    state = decide(&state, true, Command::Over { epoch: Some(epoch) }).state;
    assert!(refused(&state) && state.sent.is_none());

    let removed = Command::RemoveQueued { id: "n".to_owned() };
    assert!(decide(&state, true, removed).state.still_refused.is_empty());
    let left = decide(&state, false, drain_by(Drain::SlowRetry, "n"));
    assert_eq!(sent(&left), Some("n"));
    assert!(left.state.still_refused.is_empty() && left.state.came_back.is_none());
}

/// A person's prompt passed the refused notice, and the hold ends before that turn does.
/// Neither the end of the turn nor another change is a try of the notice.
#[test]
fn the_end_of_a_turn_is_no_try_of_a_refused_notice() {
    for claude in [false, true] {
        let mut state = idle();
        state.identity.counts_restarts = claude;
        let by = Origin::controller("notices");
        state = decide(
            &state,
            false,
            Command::Submit {
                new: new("n", Kind::Notice),
                origin: Some(by.clone()),
                by,
                front: false,
                managed: false,
            },
        )
        .state;
        let epoch = state.sent.as_ref().unwrap().epoch;
        let back = Command::Returned {
            epoch,
            keeps_request: false,
            passes: false,
            reason: None,
        };
        state = decide(&state, false, back).state;
        state = decide(&state, true, submit("p", Origin::Owner)).state;
        let epoch = state.sent.as_ref().unwrap().epoch;
        let from_seq = None;
        state = decide(&state, false, Command::Delivered { epoch, from_seq }).state;
        state = decide(&state, false, shown("p")).state;
        let out = decide(&state, false, Command::Over { epoch: Some(epoch) });
        if claude {
            // Nothing else tries it there.
            assert_eq!(sent(&out), Some("n"));
            continue;
        }
        assert_eq!((sent(&out), queue(&out.state)), (None, vec!["n"]));
        let mut state = out.state;
        for on in [true, false] {
            let out = decide(&state, false, Command::Pause { on });
            assert_eq!(sent(&out), None);
            state = out.state;
        }
        let status = |to| Command::StatusChanged {
            to,
            reason: stop::Reason::Other,
            by_restart: false,
        };
        for to in [Status::Busy, Status::Running] {
            let out = decide(&state, false, status(to));
            assert_eq!(sent(&out), None);
            state = out.state;
        }
        // Another worker may take it.
        let gone = decide(&state, false, status(Status::Crashed)).state;
        assert_eq!(
            sent(&decide(&gone, false, status(Status::Running))),
            Some("n")
        );
        // What maintenance does after its hour, and what a person may do at any time.
        let slow = drain_by(Drain::SlowRetry, "n");
        assert_eq!(sent(&decide(&state, false, slow)), Some("n"));
        let now = Command::SendNow {
            id: "n".to_owned(),
            by: Origin::Owner,
            command: None,
        };
        assert_eq!(sent(&decide(&state, false, now)), Some("n"));
    }
}

/// A prompt that was never found is a draft, held or not. Neither that nor its late
/// appearance sends what waits, and the release does not send the draft.
#[test]
fn a_prompt_without_a_trace_moves_nothing_that_waits() {
    for by in [Origin::Owner, Origin::Automation] {
        for held in [true, false] {
            let left = decide(&idle(), false, submit("p", by.clone()));
            assert_eq!(sent(&left), Some("p"));
            let mut state = decide(&left.state, held, submit("a", Origin::Automation)).state;
            state = decide(&state, held, Command::Unconfirmed { epoch: 1 }).state;
            let ids = vec!["c-p".to_owned()];
            let parked = Command::NoTrace {
                epoch: 1,
                absent: ids.clone(),
                own: ids,
            };
            let out = decide(&state, true, parked);
            assert_eq!((sent(&out), queue(&out.state)), (None, vec!["a"]));
            assert_eq!(out.state.drafts.len(), 1);
            assert_eq!(sent(&decide(&out.state, true, drain("a"))), None);

            let shown = Command::Shown {
                cmid: "c-p".to_owned(),
                origin: Some(by.clone()),
            };
            let late = decide(&out.state, true, shown);
            assert_eq!((sent(&late), queue(&late.state)), (None, vec!["a"]));
            assert!(late.state.drafts.is_empty());

            let released = decide(&out.state, false, drain("a"));
            assert_eq!(sent(&released), Some("a"));
            assert_eq!(released.state.drafts.len(), 1);
        }
    }
}
