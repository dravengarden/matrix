//! Messages for the running turn: what joins it, and what ends it.

use matrix_session_rules::queue::Drain;
use matrix_session_rules::session::{
    Command, Context, Effect, Event, Facts, Identity, Input, Kind, New, Origin, Refusal, Session,
    State, Text,
};
use matrix_session_rules::{Now, Outcome, Rules, Status, stop};

type Decided = Result<Outcome<State, Event, Effect>, Refusal>;

fn with(state: &State, command: Command, known: &[&str]) -> Decided {
    let facts = Facts {
        prompts_held: false,
        open: true,
        context: Context::Open,
        unread: false,
        known: known.iter().map(|&cmid| cmid.to_owned()).collect(),
    };
    Session::decide(state, Input { facts, command }, Now::from_unix_ms(1_000))
}

fn decide(state: &State, command: Command) -> Decided {
    with(state, command, &[])
}

fn new(id: &str) -> New {
    New {
        id: format!("i-{id}"),
        cmid: Some(id.to_owned()),
        kind: Kind::Prompt,
        text: Text::Given,
    }
}

fn submit(id: &str) -> Command {
    Command::Submit {
        new: new(id),
        origin: Some(Origin::Owner),
        by: Origin::Owner,
        front: false,
        managed: false,
    }
}

fn hold(operation: &str) -> Command {
    Command::HoldDelivery {
        operation: operation.into(),
    }
}

fn release(operation: &str) -> Command {
    Command::ReleaseDelivery {
        operation: operation.into(),
    }
}

fn replace(id: &str) -> Command {
    Command::ReplaceTurn {
        new: new(id),
        by: Origin::Owner,
    }
}

fn steer(id: Option<&str>, operation: &str) -> Command {
    Command::Steer {
        id: id.map(str::to_owned),
        operation: operation.into(),
    }
}

fn status(to: Status) -> Command {
    Command::StatusChanged {
        to,
        reason: stop::Reason::Other,
        by_restart: false,
    }
}

const RETRY: Command = Command::Drain {
    by: Drain::Retry,
    row: None,
    revive: true,
};

fn after(status: Status, commands: impl IntoIterator<Item = Command>) -> State {
    let mut state = State::new(Identity::default(), status);
    for command in commands {
        state = decide(&state, command).unwrap().state;
    }
    state
}

fn sent(decided: &Decided) -> Option<&str> {
    let mut sends = (decided.as_ref().unwrap().effects.iter()).filter_map(|effect| match effect {
        Effect::Send { id, .. } => Some(id.as_str()),
        _ => None,
    });
    let first = sends.next();
    assert!(sends.next().is_none());
    first
}

#[test]
fn only_the_operation_that_holds_the_queue_ends_the_hold() {
    let held = after(Status::Busy, [submit("a"), hold("stop"), hold("stop")]);
    assert_eq!(decide(&held, hold("other")), Err(Refusal::Steered));
    assert_eq!(decide(&held, release("other")), Err(Refusal::NotCurrent));
    assert_eq!(decide(&held, replace("other")), Err(Refusal::NotCurrent));
    let idle = decide(&held, status(Status::Running)).unwrap().state;
    assert_eq!(sent(&decide(&idle, RETRY)), None);
    assert_eq!(sent(&decide(&idle, release("stop"))), Some("i-a"));
    let next = decide(&idle, replace("stop"));
    assert_eq!(sent(&next), Some("i-stop"));
    assert_eq!(next.unwrap().state.delivery_hold, None);
    // Without a hold, a message ends no turn.
    let free = after(Status::Running, []);
    assert_eq!(decide(&free, replace("stop")), Err(Refusal::NotCurrent));
}

#[test]
fn the_message_that_ended_the_turn_leaves_once_when_the_end_is_heard() {
    let paused = Command::Pause { on: true };
    let held = after(Status::Busy, [paused, submit("a"), hold("stop")]);
    assert_eq!(decide(&held, replace("stop")), Err(Refusal::NotIdle));
    let idle = decide(&held, status(Status::Running)).unwrap().state;
    let left = decide(&idle, replace("stop"));
    assert_eq!(sent(&left), Some("i-stop"));
    // The pause holds what comes after it.
    let left = left.unwrap().state;
    assert!(left.paused && left.queue.len() == 1);
    assert!(left.sent.is_some_and(|sent| sent.requested));

    // Without a way to the worker it is first, and still asked for.
    let facts = Facts {
        prompts_held: false,
        open: false,
        context: Context::Open,
        unread: false,
        known: Vec::new(),
    };
    let command = replace("stop");
    let waits = Session::decide(&idle, Input { facts, command }, Now::from_unix_ms(1_000));
    assert_eq!(sent(&waits), None);
    let head = &waits.unwrap().state.queue[0];
    assert!(head.id == "i-stop" && head.request.is_some());
}

#[test]
fn a_message_that_was_taken_before_does_not_leave_again() {
    let idle = after(Status::Running, [hold("stop")]);
    let again = with(&idle, replace("stop"), &["stop"]).unwrap();
    assert_eq!(
        again.events,
        [Event::Duplicate {
            cmid: "stop".into()
        }]
    );
    assert_eq!((again.effects, again.state.delivery_hold), (vec![], None));
}

#[test]
fn a_message_id_names_one_message() {
    let state = after(Status::Busy, [submit("a"), submit("b")]);
    for command in [hold("a"), steer(None, "a"), steer(Some("i-a"), "b")] {
        assert_eq!(decide(&state, command), Err(Refusal::IdInUse));
    }
    for command in [
        hold("used"),
        steer(None, "used"),
        steer(Some("i-a"), "used"),
    ] {
        assert_eq!(with(&state, command, &["used"]), Err(Refusal::IdInUse));
    }
    // A row may join the turn under its own ID.
    assert!(with(&state, steer(Some("i-a"), "a"), &["a"]).is_ok());
    let free = with(&state, steer(None, "c"), &[]).unwrap();
    assert_eq!((free.state, free.effects), (state, vec![]));
}

#[test]
fn a_conversation_that_somebody_controls_is_not_interrupted() {
    for (managed, automated) in [(true, false), (false, true)] {
        let identity = Identity {
            managed,
            automated,
            ..Identity::default()
        };
        let state = State::new(identity, Status::Busy);
        assert_eq!(decide(&state, hold("stop")), Err(Refusal::Controlled));
    }
}
