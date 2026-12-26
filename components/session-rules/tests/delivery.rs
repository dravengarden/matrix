//! Messages for the running turn: what joins it, and what ends it.

use matrix_session_rules::queue::Drain;
use matrix_session_rules::session::{
    Command, Context, Delivery, Effect, Event, Facts, Identity, Input, Kind, New, Origin, Refusal,
    Schedule, Session, State, Text, Unresolved,
};
use matrix_session_rules::{Now, Outcome, Rules, Status, stop, trash};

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
        by_person: true,
    }
}

/// The running send gives its hold back by itself.
fn given_back(operation: &str) -> Command {
    Command::ReleaseDelivery {
        operation: operation.into(),
        by_person: false,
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

/// The queue `a`, `b` and a scheduled draft, all behind a message made of `row`
/// that nobody can say the end of. The import pauses such a session.
fn unresolved(row: &str) -> State {
    let mut state = after(Status::Running, [Command::Pause { on: true }]);
    state = decide(&state, submit("a")).unwrap().state;
    state = decide(&state, submit("b")).unwrap().state;
    let mut draft = state.queue[0].clone();
    draft.id = "i-d".into();
    draft.cmid = Some("d".into());
    draft.schedule = Some(Schedule {
        at_ms: 500,
        delivery: Delivery::Queue,
        by: Some(Origin::Owner),
    });
    state.drafts.push(draft);
    state.deferred.push("i-d".into());
    state = decide(&state, steer(Some(row), "consumed-by:stop"))
        .unwrap()
        .state;
    state = decide(&state, hold("stop")).unwrap().state;
    state.unresolved = Some(Unresolved {
        row: Some(row.to_owned()),
    });
    state
}

#[test]
fn a_message_that_may_have_arrived_never_leaves_again() {
    let held = unresolved("i-a");
    // With and without its ID among those that were used.
    for known in [&[][..], &["stop"]] {
        let left = with(&held, replace("stop"), known);
        assert_eq!(left, Err(Refusal::NotCurrent));
    }
    // Nothing but the release ends the hold, and nobody takes it over.
    assert_eq!(decide(&held, hold("stop")), Err(Refusal::Steered));
    assert_eq!(decide(&held, hold("other")), Err(Refusal::Steered));
    assert_eq!(decide(&held, release("other")), Err(Refusal::NotCurrent));
    // Nobody works on it: its row is not offered again, and a cancel is too late.
    let again = steer(Some("i-a"), "consumed-by:stop");
    assert_eq!(decide(&held, again), Err(Refusal::Steered));
    let cancel = Command::CancelQueued { cmid: "a".into() };
    assert_eq!(decide(&held, cancel), Err(Refusal::TooLate));
    for delivered in [true, false] {
        let operation = "consumed-by:stop".to_owned();
        let command = Command::Steered {
            operation,
            delivered,
        };
        assert_eq!(decide(&held, command), Err(Refusal::NotCurrent));
    }
    let mut state = held.clone();
    let others = [
        status(Status::Exited),
        status(Status::Running),
        RETRY,
        Command::Pause { on: false },
        RETRY,
    ];
    for command in others {
        let next = decide(&state, command);
        assert_eq!(sent(&next), None);
        state = next.unwrap().state;
        assert_eq!(state.delivery_hold, held.delivery_hold);
        assert_eq!(state.unresolved, held.unresolved);
        assert_eq!(state.steered, held.steered);
    }
}

/// An older release drops the mark. The ID of the message was used, so it stops it.
#[test]
fn without_the_mark_the_used_id_stops_the_message() {
    let mut old = unresolved("i-a");
    old.unresolved = None;
    let again = with(&old, replace("stop"), &["stop"]).unwrap();
    assert_eq!(again.effects, vec![]);
    assert!(again.state.paused);
}

#[test]
fn a_release_sends_nothing_and_a_resume_only_the_rest() {
    for (row, rest) in [("i-a", vec!["i-b"]), ("i-d", vec!["i-a", "i-b"])] {
        let free = decide(&unresolved(row), release("stop"));
        assert_eq!(sent(&free), None);
        let mut state = free.unwrap().state;
        assert_eq!((&state.delivery_hold, &state.unresolved), (&None, &None));
        assert!(state.steered.is_empty() && state.paused);
        let parked = state.drafts.iter().find(|draft| draft.id == row).unwrap();
        assert_eq!(parked.kind, Kind::Recovery);
        assert_eq!((&parked.schedule, &parked.request), (&None, &None));
        assert!(!state.deferred.iter().any(|id| id == row));
        // A repeat of the release changes nothing.
        assert_eq!(decide(&state, release("stop")).unwrap().state, state);

        let mut left = Vec::new();
        let mut command = Command::Pause { on: false };
        loop {
            let next = decide(&state, command);
            let Some(id) = sent(&next).map(str::to_owned) else {
                break;
            };
            let epoch = next.as_ref().unwrap().state.sent.as_ref().unwrap().epoch;
            state = next.unwrap().state;
            left.push(id);
            state = decide(&state, Command::Dropped { epoch }).unwrap().state;
            command = RETRY;
        }
        assert_eq!(left, rest);
        assert!(state.drafts.iter().any(|draft| draft.id == row));
    }
}

#[test]
fn a_state_keeps_its_mark_and_an_older_one_has_none() {
    let state = unresolved("i-a");
    let mut json = serde_json::to_value(&state).unwrap();
    assert_eq!(
        serde_json::from_value::<State>(json.clone()).unwrap(),
        state
    );
    json.as_object_mut().unwrap().remove("unresolved");
    let old: State = serde_json::from_value(json).unwrap();
    assert_eq!(old.unresolved, None);
}

/// A resume is accepted under the hold, so the release after it sends the rest.
#[test]
fn a_release_after_a_resume_sends_the_rest_and_never_the_row() {
    for (row, first) in [("i-a", "i-b"), ("i-d", "i-a")] {
        let resumed = decide(&unresolved(row), Command::Pause { on: false });
        assert_eq!(sent(&resumed), None);
        let free = decide(&resumed.unwrap().state, release("stop"));
        assert_eq!(sent(&free), Some(first));
        let state = free.unwrap().state;
        let parked = state.drafts.iter().find(|draft| draft.id == row).unwrap();
        assert_eq!(parked.kind, Kind::Recovery);
    }
}

/// After a restore nothing leaves with the release, whatever a person did meanwhile.
#[test]
fn a_release_after_a_restore_sends_nothing_also_after_a_resume_and_a_request() {
    for name in ["restore:1", "stop"] {
        let mut state = after(Status::Running, [hold(name), submit("a"), submit("b")]);
        let asked = Command::SendNow {
            id: "i-b".into(),
            by: Origin::Owner,
            command: Some("now".into()),
        };
        for command in [
            asked,
            Command::Pause { on: true },
            Command::Pause { on: false },
        ] {
            let next = decide(&state, command);
            assert_eq!(sent(&next), None);
            state = next.map_or(state, |next| next.state);
        }
        let free = decide(&state, release(name));
        let restored = name != "stop";
        assert_eq!(sent(&free).is_none(), restored, "{name}");
        if !restored {
            continue;
        }
        let state = free.unwrap().state;
        assert_eq!(
            (state.delivery_hold.as_deref(), state.queue.len()),
            (None, 2)
        );
        assert!(state.is_paused() && state.queue.iter().all(|item| item.request.is_none()));
        assert_eq!(sent(&decide(&state, RETRY)), None);
        assert!(sent(&decide(&state, Command::PersonResumes)).is_some());
    }
}

#[test]
fn a_program_does_not_end_the_hold_of_an_unresolved_message() {
    let held = unresolved("i-a");
    let mut trashed = held.clone();
    trashed.trash.trashed = Some(trash::Trashed {
        at_ms: 900,
        with: None,
    });
    for state in [&held, &trashed] {
        assert!(decide(state, hold("stop")).is_err());
        assert_eq!(decide(state, given_back("stop")), Err(Refusal::NotCurrent));
    }
    // A command that was stored without the word is a program's.
    let mut old = serde_json::to_value(release("stop")).unwrap();
    let fields = old.as_object_mut().unwrap();
    if fields.remove("by_person").is_none() {
        let inner = fields.values_mut().find_map(|value| value.as_object_mut());
        inner.unwrap().remove("by_person").unwrap();
    }
    let old: Command = serde_json::from_value(old).unwrap();
    assert_eq!(old, given_back("stop"));
    // Any other hold goes back as before.
    let mut known = held;
    known.unresolved = None;
    assert_eq!(
        decide(&known, given_back("stop"))
            .unwrap()
            .state
            .delivery_hold,
        None
    );
}

#[test]
fn a_cancel_from_before_is_answered_when_the_row_becomes_a_draft() {
    let mut held = unresolved("i-a");
    held.steered[0].cancelled = true;
    let free = decide(&held, release("stop")).unwrap();
    let uncertain = Event::CancelUncertain { cmid: "a".into() };
    assert!(free.events.contains(&uncertain));
    assert!(free.state.drafts.iter().any(|draft| draft.id == "i-a"));
}

/// Only the person who releases the hold decides what becomes of that message, so
/// it goes to no other session before. Then it goes as a draft.
#[test]
fn an_unresolved_message_goes_to_no_other_session() {
    let change = || Command::HandOver {
        change: "change/op/new".to_owned(),
        back: None,
    };
    let held = unresolved("i-a");
    assert_eq!(decide(&held, change()).unwrap_err(), Refusal::Steered);
    let mut free = decide(&held, release("stop")).unwrap().state;
    free.status = Status::Running;
    let load =
        decide(&free, change())
            .unwrap()
            .state
            .load("change/op/new", &Origin::Owner, false, None);
    assert!(load.queue.iter().all(|item| item.id != "i-a"));
    let draft = load.drafts.iter().find(|item| item.id == "i-a");
    assert_eq!(draft.unwrap().kind, Kind::Recovery);
}
