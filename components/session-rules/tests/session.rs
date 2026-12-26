//! What must hold for every order of commands to one session.

use std::collections::HashSet;

use matrix_session_rules::queue::{Drain, Gate};
use matrix_session_rules::request::TARGET_REASON;
use matrix_session_rules::session::{
    Command, Context, Delivery, Effect, Event, Facts, Identity, Input, Kind, New, Origin, Refusal,
    Release, Session, Stage, State, Text,
};
use matrix_session_rules::{Now, Outcome, Rules, Status, stop};
use proptest::prelude::*;

type Decided = Result<Outcome<State, Event, Effect>, Refusal>;

fn open() -> Facts {
    Facts {
        prompts_held: false,
        open: true,
        context: Context::Open,
        unread: false,
        known: Vec::new(),
    }
}

fn decide(state: &State, command: Command) -> Decided {
    let facts = open();
    Session::decide(state, Input { facts, command }, Now::from_unix_ms(1_000))
}

fn new(id: &str) -> New {
    New {
        id: id.to_owned(),
        cmid: Some(format!("c-{id}")),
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

fn first(id: &str, now: bool) -> Command {
    Command::SubmitFirst {
        new: new(id),
        origin: Some(Origin::Owner),
        by: Origin::Owner,
        now,
    }
}

/// The agent shows the item that is on its way.
fn shown(id: &str) -> Command {
    Command::Shown {
        cmid: id.to_owned(),
        origin: None,
    }
}

fn after(commands: impl IntoIterator<Item = Command>) -> State {
    let mut state = State::new(Identity::default(), Status::Running);
    for command in commands {
        state = decide(&state, command).unwrap().state;
    }
    state
}

fn sends(outcome: &Outcome<State, Event, Effect>) -> usize {
    let send = |effect: &&Effect| matches!(effect, Effect::Send { .. });
    outcome.effects.iter().filter(send).count()
}

#[test]
fn an_unconfirmed_prompt_holds_the_queue_until_there_is_evidence() {
    let state = after([submit("a"), submit("b"), Command::Unconfirmed { epoch: 1 }]);
    let quiet = [
        Command::Drain {
            by: Drain::Retry,
            row: None,
            revive: true,
        },
        Command::SendNow {
            id: "b".into(),
            by: Origin::Owner,
            command: None,
        },
        Command::StatusChanged {
            to: Status::Crashed,
            reason: stop::Reason::Other,
            by_restart: false,
        },
        Command::WorkerIdle { epoch: 1 },
        Command::TurnEnded {
            turn: None,
            normal: false,
        },
        Command::Pause { on: false },
    ];
    let mut state = state;
    for command in quiet {
        if let Ok(outcome) = decide(&state, command) {
            assert_eq!(sends(&outcome), 0);
            state = outcome.state;
        }
    }
    assert!(state.unconfirmed());
    // The same prompt again is a repeat.
    let again = decide(&state, submit("a")).unwrap();
    assert_eq!(again.events, [Event::Duplicate { cmid: "c-a".into() }]);

    let parked = decide(
        &state,
        Command::NoTrace {
            epoch: 1,
            own: vec!["c-a".into()],
            absent: vec!["c-a".into()],
        },
    )
    .unwrap();
    assert_eq!(sends(&parked), 0);
    let draft = &parked.state.drafts[0];
    assert_eq!((draft.id.as_str(), draft.kind), ("a", Kind::Recovery));
}

#[test]
fn a_repeated_timer_keeps_the_place_of_a_waiting_draft() {
    let draft = |id: &str| Command::ScheduleDraft {
        id: None,
        new: new(id),
        at_ms: 0,
        delivery: Delivery::Queue,
        by: Origin::Owner,
    };
    let steer = |id: &str| Command::Steer {
        id: Some(id.into()),
        operation: format!("steer-{id}"),
    };
    let due = |id: &str| Command::DraftDue {
        id: id.into(),
        at_ms: Some(0),
    };
    let state = after([
        draft("a"),
        draft("b"),
        steer("a"),
        steer("b"),
        due("a"),
        due("b"),
        due("a"),
    ]);
    assert_eq!(state.deferred, ["a", "b"]);
    // Each leaves once, when it is no longer in use.
    let ended = |id: &str| Command::Steered {
        operation: format!("steer-{id}"),
        delivered: false,
    };
    let one = decide(&state, ended("a")).unwrap();
    assert_eq!(
        (sends(&one), one.state.deferred.as_slice()),
        (1, &["b".to_owned()][..])
    );
    let both = decide(&one.state, ended("b")).unwrap();
    assert_eq!((sends(&both), both.state.queue.len()), (0, 1));
    assert!(both.state.deferred.is_empty() && both.state.drafts.is_empty());
}

#[test]
fn a_prompt_that_may_have_left_needs_a_new_message_id() {
    let state = after([
        submit("a"),
        Command::Unconfirmed { epoch: 1 },
        Command::NoTrace {
            epoch: 1,
            own: vec!["c-a".into()],
            absent: vec!["c-a".into()],
        },
    ]);
    let send = |cmid: Option<&str>| Command::SendDraft {
        id: "a".into(),
        cmid: cmid.map(str::to_owned),
        front: false,
        by: Origin::Owner,
    };
    assert_eq!(decide(&state, send(None)), Err(Refusal::IdInUse));
    assert_eq!(decide(&state, send(Some("c-a"))), Err(Refusal::IdInUse));
    let all = decide(&state, Command::SendAllDrafts { by: Origin::Owner });
    assert_eq!(sends(&all.unwrap()), 0);
    let schedule = Command::ScheduleDraft {
        id: Some("a".into()),
        new: New {
            text: Text::Empty,
            ..new("x")
        },
        at_ms: 0,
        delivery: Delivery::Queue,
        by: Origin::Owner,
    };
    assert_eq!(decide(&state, schedule), Err(Refusal::Missing));
    let sent = decide(&state, send(Some("c-new"))).unwrap();
    assert_eq!(sends(&sent), 1);
}

#[test]
fn a_prompt_that_is_shown_takes_back_only_a_draft_that_nobody_changed() {
    let parked = after([
        submit("a"),
        Command::Unconfirmed { epoch: 1 },
        Command::NoTrace {
            epoch: 1,
            own: vec!["c-a".into()],
            absent: vec!["c-a".into()],
        },
    ]);
    let shown = |cmid: &str, origin: Origin| Command::Shown {
        cmid: cmid.into(),
        origin: Some(origin),
    };
    let left = |state: &State, command| decide(state, command).unwrap().state.drafts.len();
    assert!(parked.untouched[0].sought);
    assert_eq!(left(&parked, shown("c-a", Origin::Owner)), 0);
    assert_eq!(left(&parked, shown("c-b", Origin::Owner)), 1);
    assert_eq!(left(&parked, shown("c-a", Origin::Automation)), 1);
    // The Hub does not remember every prompt.
    let unknown = |cmid: &str| Command::Shown {
        cmid: cmid.into(),
        origin: None,
    };
    assert_eq!(left(&parked, unknown("c-a")), 0);
    // It did not leave under its own message ID.
    let renamed = after([
        submit("a"),
        Command::Unconfirmed { epoch: 1 },
        Command::NoTrace {
            epoch: 1,
            absent: vec!["c-a".into(), "attempt".into()],
            own: vec!["attempt".into()],
        },
    ]);
    assert_eq!(left(&renamed, unknown("c-a")), 1);
    assert_eq!(left(&renamed, unknown("attempt")), 0);
    for command in [
        Command::EditDraft {
            id: "a".into(),
            text: Text::Given,
            by: Origin::Owner,
        },
        Command::Edit {
            id: Some("a".into()),
            token: None,
        },
    ] {
        let held = decide(&parked, command).unwrap().state;
        assert_eq!(left(&held, shown("c-a", Origin::Owner)), 1);
    }
}

/// Its own message ID belonged to another prompt, so it left under another one.
#[test]
fn a_draft_goes_when_its_prompt_is_shown_under_the_id_that_it_left_as() {
    let new = |cmid: Option<&str>| New {
        id: "attempt".into(),
        cmid: cmid.map(Into::into),
        kind: Kind::Prompt,
        text: Text::Given,
    };
    let came_back = |cmid| Command::CameBack {
        epoch: 9,
        new: new(cmid),
        origin: None,
        by: None,
        parked: true,
        stored: None,
    };
    let absent = vec!["c-a".into(), "attempt".into()];
    let no_trace = [
        submit("a"),
        Command::Unconfirmed { epoch: 1 },
        Command::NoTrace {
            epoch: 1,
            own: absent.clone(),
            absent,
        },
    ];
    for parked in [
        after(no_trace),
        after([came_back(None)]),
        after([came_back(Some("c-b"))]),
    ] {
        assert_eq!(parked.drafts.len(), 1);
        let shown = |cmid: &str| {
            let (cmid, origin) = (cmid.into(), None);
            let next = decide(&parked, Command::Shown { cmid, origin }).unwrap();
            (next.state.drafts.len(), next.state.untouched.len())
        };
        assert_eq!(shown("attempt"), (0, 0));
        assert_eq!(shown("another"), (1, 1));
    }
}

const STOP: Command = Command::AskStop {
    by: Origin::Automation,
};
const RETRY: Command = Command::Drain {
    by: Drain::Retry,
    row: None,
    revive: true,
};

/// A row that is being steered may already be with the agent, so nothing else
/// takes it. An owner's withdrawal is one turn: the row is gone after it.
#[test]
fn a_row_that_is_steered_or_withdrawn_does_not_leave() {
    let end = |delivered| Command::Steered {
        operation: "op".into(),
        delivered,
    };
    let queued = [
        Command::Pause { on: true },
        submit("a"),
        submit("b"),
        Command::Steer {
            id: Some("a".into()),
            operation: "op".into(),
        },
        Command::Pause { on: false },
    ];
    let state = after(queued);
    assert_eq!(state.queue.len(), 2);
    let by = Origin::Owner;
    for refused in [
        Command::SendNow {
            id: "a".into(),
            by: by.clone(),
            command: None,
        },
        Command::QueuedToDraft {
            id: "a".into(),
            by: by.clone(),
        },
        Command::EditQueued {
            id: "a".into(),
            text: Text::Given,
            by,
        },
    ] {
        assert_eq!(decide(&state, refused), Err(Refusal::Steered));
    }
    // An operation that has "a" does not let go of it for another row.
    let steer = |id: &str| Command::Steer {
        id: Some(id.into()),
        operation: "op".into(),
    };
    assert_eq!(decide(&state, steer("b")), Err(Refusal::IdInUse));
    assert_eq!(decide(&state, steer("a")).unwrap().state, state);
    let asked = decide(&state, RETRY).unwrap();
    assert_eq!((sends(&asked), asked.state.queue.len()), (0, 2));
    let sent = |outcome: &Outcome<State, Event, Effect>| {
        outcome.effects.iter().find_map(|effect| match effect {
            Effect::Send { id, .. } => Some(id.clone()),
            _ => None,
        })
    };
    // The agent has "a", so "b" is next. Or it certainly has not.
    let arrived = decide(&state, end(true)).unwrap();
    assert_eq!(sent(&arrived).as_deref(), Some("b"));
    let came_back = decide(&state, end(false)).unwrap();
    assert_eq!(sent(&came_back).as_deref(), Some("a"));
    assert_eq!(
        decide(&came_back.state, end(true)),
        Err(Refusal::NotCurrent)
    );

    let withdrawn = after([
        Command::Pause { on: true },
        submit("a"),
        Command::CancelQueued { cmid: "c-a".into() },
        Command::Pause { on: false },
    ]);
    assert_eq!(sends(&decide(&withdrawn, RETRY).unwrap()), 0);
}

/// Taking a prompt back while the agent may be getting it promises nothing,
/// but a prompt that turns out unsent does not leave later.
#[test]
fn a_cancelled_prompt_that_was_not_delivered_does_not_leave_again() {
    let cmid = || "c-a".to_owned();
    let cancel = || Command::CancelQueued { cmid: cmid() };
    let sent_b = |outcome: &Outcome<State, Event, Effect>| {
        let b = |effect: &Effect| matches!(effect, Effect::Send { id, .. } if id == "b");
        sends(outcome) == 1 && outcome.effects.iter().any(b)
    };
    let steered = after([
        Command::Pause { on: true },
        submit("a"),
        submit("b"),
        Command::Steer {
            id: Some("a".into()),
            operation: "op".into(),
        },
        Command::Pause { on: false },
    ]);
    let on_its_way = after([submit("a"), submit("b")]);
    let unsent = [
        Command::Steered {
            operation: "op".into(),
            delivered: false,
        },
        Command::Returned {
            epoch: 1,
            keeps_request: true,
            passes: true,
            reason: None,
        },
    ];
    for (state, unsent) in [&steered, &on_its_way].into_iter().zip(unsent) {
        let noted = decide(state, cancel()).unwrap();
        assert_eq!(noted.events, [Event::CancelNoted { cmid: cmid() }]);
        assert_eq!(noted.effects, []);
        let dropped = decide(&noted.state, unsent).unwrap();
        // "b" is the owner's, and leaves with the same decision.
        let told = [Event::Cancelled { cmid: cmid() }, Event::OwnerTurn];
        assert_eq!(dropped.events, told);
        assert!(sent_b(&dropped), "{:?}", dropped.effects);
        assert!(dropped.state.queue.is_empty());
    }

    // It stays unconfirmed, and the sender hears that it may have arrived.
    let noted = decide(&on_its_way, cancel()).unwrap().state;
    let uncertain = decide(&noted, Command::Unconfirmed { epoch: 1 }).unwrap();
    assert_eq!(uncertain.events, [Event::CancelUncertain { cmid: cmid() }]);
    assert!(uncertain.state.unconfirmed());
    assert_eq!(decide(&uncertain.state, cancel()), Err(Refusal::TooLate));

    let delivered = decide(
        &noted,
        Command::Delivered {
            epoch: 1,
            from_seq: None,
        },
    )
    .unwrap();
    assert_eq!(delivered.events, []);
    assert_eq!(decide(&delivered.state, cancel()), Err(Refusal::Missing));
}

/// The Hub keeps the editor open, which holds the queue for a row that is gone.
#[test]
fn cancelling_the_edited_row_closes_only_its_own_editor() {
    let edited = |row: &str, device: Option<&str>| {
        after([
            Command::Pause { on: true },
            submit("a"),
            submit("b"),
            submit("c"),
            Command::Edit {
                id: Some(row.into()),
                token: device.map(str::to_owned),
            },
            Command::Pause { on: false },
        ])
    };
    let cancel = || Command::CancelQueued { cmid: "c-a".into() };
    for device in [None, Some("phone")] {
        let own = edited("a", device);
        assert_eq!(sends(&decide(&own, RETRY).unwrap()), 0);
        let cancelled = decide(&own, cancel()).unwrap();
        assert_eq!(cancelled.state.editing, None);
        assert_eq!(sends(&cancelled), 1);

        // Another row is open, here or on another device: it still holds.
        let other = edited("c", device);
        let cancelled = decide(&other, cancel()).unwrap();
        assert_eq!(cancelled.state.editing, other.editing);
        assert!(cancelled.state.editing.is_some());
        assert_eq!(sends(&cancelled), 0);
        assert_eq!(sends(&decide(&cancelled.state, RETRY).unwrap()), 0);
    }
}

#[test]
fn a_prompt_that_waits_for_its_machine_leaves_by_a_retry_only() {
    let mut state = after([Command::Pause { on: true }, submit("a")]);
    state.requests.awaits_target = true;
    let automatic = Command::Drain {
        by: Drain::Automatic,
        row: None,
        revive: true,
    };
    let quiet = [
        Command::Pause { on: false },
        automatic,
        Command::StatusChanged {
            to: Status::Running,
            reason: stop::Reason::Other,
            by_restart: false,
        },
        Command::ReleaseDelivery {
            operation: "op".into(),
            by_person: false,
        },
    ];
    for command in quiet {
        let outcome = decide(&state, command.clone()).unwrap();
        assert_eq!(sends(&outcome), 0, "{command:?}");
        state = outcome.state;
    }
    assert_eq!(sends(&decide(&state, RETRY).unwrap()), 1);
}

#[test]
fn a_prompt_with_nothing_to_say_is_gone_and_the_next_one_can_leave() {
    let state = after([
        submit("a"),
        submit("b"),
        Command::Dropped {
            epoch: 1,
            retired: false,
        },
    ]);
    assert!(state.sent.is_none());
    assert_eq!(state.queue.len(), 1);
    assert_eq!(
        decide(
            &state,
            Command::Dropped {
                epoch: 1,
                retired: false
            }
        ),
        Err(Refusal::NotCurrent)
    );
    assert_eq!(sends(&decide(&state, RETRY).unwrap()), 1);
}

#[test]
fn an_edited_timer_stays_a_timer() {
    let peer = Origin::Peer {
        from_session: "peer".into(),
    };
    let edit = |id: &str, by: &Origin| Command::EditQueued {
        id: id.into(),
        text: Text::Given,
        by: by.clone(),
    };
    let timer = Command::Submit {
        new: New {
            kind: Kind::Timer,
            ..new("a")
        },
        origin: Some(Origin::Automation),
        by: Origin::Automation,
        front: false,
        managed: false,
    };
    let state = after([Command::Pause { on: true }, timer, submit("b")]);
    for by in [&peer, &Origin::Owner] {
        let edited = decide(&state, edit("a", by)).unwrap().state;
        let item = &edited.queue[0];
        assert_eq!(
            (item.cmid.as_deref(), item.kind),
            (Some("c-a"), Kind::Timer)
        );
        assert_eq!(item.origin.as_ref(), Some(by));
    }
    let edited = decide(&state, edit("b", &peer)).unwrap().state;
    assert_eq!(edited.queue[1].cmid, None);
}

#[test]
fn nothing_leaves_while_the_controller_sees_no_way() {
    let facts = Facts {
        prompts_held: false,
        open: false,
        ..open()
    };
    let state = State::new(Identity::default(), Status::Running);
    let command = submit("a");
    let held = Session::decide(&state, Input { facts, command }, Now::from_unix_ms(0)).unwrap();
    assert_eq!((sends(&held), held.state.queue.len()), (0, 1));
    let drain = Command::Drain {
        by: Drain::Retry,
        row: None,
        revive: false,
    };
    assert_eq!(sends(&decide(&held.state, drain).unwrap()), 1);
}

#[test]
fn nothing_leaves_while_the_history_cannot_be_read() {
    let facts = Facts {
        prompts_held: false,
        unread: true,
        ..open()
    };
    let state = State::new(Identity::default(), Status::Running);
    let now = Now::from_unix_ms(0);
    let command = submit("a");
    let held = Session::decide(&state, Input { facts, command }, now).unwrap();
    assert_eq!((sends(&held), held.state.queue.len()), (0, 1));
    // Not even a person's "send now" passes it.
    let command = Command::SendNow {
        id: held.state.queue[0].id.clone(),
        by: Origin::Owner,
        command: None,
    };
    let facts = Facts {
        prompts_held: false,
        unread: true,
        ..open()
    };
    let asked = Session::decide(&held.state, Input { facts, command }, now).unwrap();
    assert_eq!((sends(&asked), asked.state.queue.len()), (0, 1));
    let drain = Command::Drain {
        by: Drain::Automatic,
        row: None,
        revive: false,
    };
    assert_eq!(sends(&decide(&asked.state, drain).unwrap()), 1);
}

/// `pick` chooses among the items there are, `n` makes new names.
/// A new field of the gate does not compile here until somebody decides how the
/// actor learns of it.
#[test]
fn every_hold_of_the_gate_keeps_the_prompt_even_from_its_owner() {
    let gate = State::new(Identity::default(), Status::Running).gate(false);
    let Gate {
        status: _,
        free: _,
        trashed: _,
        delivery_hold: _,
        clearing: _,
        moving: _,
        fork_staging: _,
        unread: _,
    } = gate;
    let holds: [fn(&mut State, &mut Facts); 8] = [
        |state, _| state.status = Status::Starting,
        |state, _| state.trash.moving = true,
        |state, _| state.delivery_hold = Some("interrupt".to_owned()),
        |state, _| state.clear = Some("clear".to_owned()),
        |state, _| state.moving = true,
        |state, _| state.fork_staging = true,
        |_, facts| facts.unread = true,
        |_, facts| facts.context = Context::Held { except: None },
    ];
    let closed = Facts {
        open: false,
        ..open()
    };
    let now = Now::from_unix_ms(0);
    let state = State::new(Identity::default(), Status::Running);
    let command = submit("a");
    let facts = closed;
    let queued = Session::decide(&state, Input { facts, command }, now).unwrap();
    let id = queued.state.queue[0].id.clone();
    for (n, hold) in holds.into_iter().enumerate() {
        let (mut state, mut facts) = (queued.state.clone(), open());
        hold(&mut state, &mut facts);
        let (by, revive) = (Drain::Automatic, true);
        let send = Command::SendNow {
            id: id.clone(),
            by: Origin::Owner,
            command: None,
        };
        for command in [
            send,
            Command::Drain {
                by,
                row: None,
                revive,
            },
        ] {
            let facts = facts.clone();
            if let Ok(out) = Session::decide(&state, Input { facts, command }, now) {
                assert_eq!((sends(&out), out.state.queue.len()), (0, 1), "hold {n}");
            }
        }
    }
    let send = Command::SendNow {
        id,
        by: Origin::Owner,
        command: None,
    };
    assert_eq!(sends(&decide(&queued.state, send).unwrap()), 1);
}

fn command(state: &State, n: usize, what: u8, pick: usize) -> Command {
    let queue: Vec<_> = state.queue.iter().map(|item| item.id.clone()).collect();
    let drafts: Vec<_> = state.drafts.iter().map(|item| item.id.clone()).collect();
    let any = |ids: &[String]| {
        ids.get(pick % ids.len().max(1))
            .cloned()
            .unwrap_or_default()
    };
    let epoch = state.flight.epoch;
    let by = Origin::Owner;
    let id = format!("n{n}");
    match what % 34 {
        0..=4 => submit(&id),
        32 => first(&id, pick % 2 == 0),
        33 => Command::WrapUp {
            id: any(if pick % 2 == 0 { &queue } else { &drafts }),
            cmid: (pick % 3 > 0).then(|| format!("w-{id}")),
            by,
            token: None,
        },
        5 => Command::EditQueued {
            id: any(&queue),
            text: Text::Given,
            by,
        },
        6 => Command::RemoveQueued { id: any(&queue) },
        7 => Command::SendNow {
            id: any(&queue),
            by,
            command: Some(id),
        },
        8 => Command::QueuedToDraft {
            id: any(&queue),
            by,
        },
        9 => Command::AddDraft { new: new(&id), by },
        10 => Command::ScheduleDraft {
            id: Some(any(&drafts)),
            new: new(&id),
            at_ms: 0,
            delivery: Delivery::Front,
            by,
        },
        11 => Command::DraftDue {
            id: any(&drafts),
            at_ms: None,
        },
        12 => Command::SendDraft {
            id: any(&drafts),
            cmid: Some(format!("d-{id}")),
            front: pick % 2 == 0,
            by,
        },
        13 => Command::SendAllDrafts { by },
        14 => Command::ClearQueue,
        15 => Command::Edit {
            id: (pick % 2 == 0).then(|| any(&queue)),
            token: None,
        },
        16 => Command::Delivered {
            epoch,
            from_seq: None,
        },
        17 => Command::Returned {
            epoch,
            keeps_request: pick % 2 == 0,
            passes: pick % 3 > 0,
            reason: (pick % 5 == 0).then(|| TARGET_REASON.to_owned()),
        },
        18 | 19 => Command::Unconfirmed { epoch },
        20 => Command::NoTrace {
            epoch,
            own: (state.sent.iter())
                .filter_map(|sent| sent.item.cmid.clone())
                .collect(),
            absent: (state.sent.iter())
                .filter_map(|sent| sent.item.cmid.clone())
                .collect(),
        },
        21 if pick >= 6 => Command::Dropped {
            epoch,
            retired: pick == 6,
        },
        21 => Command::TurnEnded {
            turn: None,
            normal: false,
        },
        22 => Command::StatusChanged {
            to: [
                Status::Busy,
                Status::Running,
                Status::Crashed,
                Status::Interrupted,
            ][pick % 4],
            reason: stop::Reason::Other,
            by_restart: pick >= 4,
        },
        23 => {
            let sent = state.sent.as_ref();
            shown(sent.map_or("c-none", |sent| &sent.item.id))
        }
        24 => Command::AskStop { by },
        25 => Command::StopOver,
        26 => Command::LiftHold,
        27 => Command::Over {
            epoch: (pick > 0).then_some(epoch),
        },
        28 => Command::Supervise {
            new: new(&id),
            by: Origin::controller("superagent"),
            pair: true,
        },
        29 => Command::Reserve {
            operation: "o".into(),
            changing: false,
            orchestrated: false,
            system: false,
            background: false,
        },
        30 | 31 => Command::Release {
            operation: "o".into(),
            to: match pick {
                0 | 1 => Release::GiveUp,
                2..=4 => Release::Trash {
                    at_ms: 5,
                    with: None,
                },
                _ => Release::Restore,
            },
        },
        _ => Command::Drain {
            by: Drain::Requested,
            row: None,
            revive: true,
        },
    }
}

proptest! {
    #[test]
    fn no_order_of_commands_loses_a_text_or_sends_an_uncertain_prompt(
        steps in prop::collection::vec((any::<u8>(), 0_usize..8), 1..120),
    ) {
        let mut state = State::new(Identity::default(), Status::Running);
        let mut texts = HashSet::new();
        let mut epochs = HashSet::new();
        let mut uncertain = HashSet::new();
        for (n, (what, pick)) in steps.into_iter().enumerate() {
            let command = command(&state, n, what, pick);
            let proof = matches!(command, Command::Returned { .. } | Command::Dropped { .. });
            let evidence = proof || matches!(command, Command::NoTrace { .. } | Command::Shown { .. });
            let Ok(outcome) = decide(&state, command) else { continue };
            if proof && let Some(sent) = &state.sent {
                // The worker proved that it never reached the agent.
                uncertain.remove(&sent.item.cmid.clone().unwrap_or_default());
            }
            prop_assert!(sends(&outcome) <= 1);
            for effect in &outcome.effects {
                match effect {
                    Effect::Put { id } => {
                        texts.insert(id.clone());
                    }
                    Effect::Drop { id } => prop_assert!(texts.remove(id)),
                    Effect::Send { epoch, cmid, .. } => {
                        prop_assert!(evidence || !state.unconfirmed() && !state.unshown());
                        prop_assert!(epochs.insert(*epoch));
                        prop_assert!(!uncertain.contains(&cmid.clone().unwrap_or_default()));
                    }
                    _ => {}
                }
            }
            state = outcome.state;
            if let Some(sent) = state.sent.as_ref().filter(|sent| sent.stage == Stage::Unconfirmed) {
                uncertain.extend(sent.item.cmid.clone());
            }
            // Every text has exactly one item, and every item its text.
            let sent = state.sent.iter().map(|sent| &sent.item);
            let items = state.queue.iter().chain(&state.drafts).chain(sent);
            let ids: Vec<_> = items.map(|item| item.id.clone()).collect();
            prop_assert_eq!(ids.len(), texts.len());
            prop_assert_eq!(&ids.into_iter().collect::<HashSet<_>>(), &texts);
        }
    }
}

/// Such a prompt goes past what waits and through a pause, but never past a
/// prompt on its way, and never twice.
#[test]
fn a_prompt_for_the_front_leaves_first_and_only_when_nothing_is_on_its_way() {
    let paused = after([Command::Pause { on: true }, submit("a")]);
    let sent = decide(&paused, first("b", true)).unwrap();
    assert_eq!(sends(&sent), 1);
    let waits = |state: &State| -> Vec<_> {
        let ids = state.queue.iter().map(|item| item.id.clone());
        ids.collect()
    };
    assert_eq!(waits(&sent.state), ["a"]);
    // The first is still leaving.
    let held = decide(&sent.state, first("c", true)).unwrap();
    assert_eq!(
        (sends(&held), waits(&held.state)),
        (0, vec!["c".into(), "a".into()])
    );
    // The same message ID again.
    let New { cmid, .. } = new("c");
    let mut again = new("d");
    again.cmid.clone_from(&cmid);
    let command = Command::SubmitFirst {
        new: again,
        origin: Some(Origin::Owner),
        by: Origin::Owner,
        now: true,
    };
    let repeated = decide(&held.state, command).unwrap();
    let cmid = cmid.unwrap();
    assert_eq!(repeated.events, [Event::Duplicate { cmid }]);
    assert_eq!(repeated.state, held.state);
}

/// It respects what "Send now" passes: a pause, an open editor and the author.
#[test]
fn a_wrap_up_puts_only_a_free_message_of_the_owner_first() {
    use matrix_session_rules::session::WrapUpRefusal::{Editing, NotOwner, Paused};
    let wrap_up = |id: &str, by: Origin, token: Option<&str>| Command::WrapUp {
        id: id.to_owned(),
        cmid: None,
        by,
        token: token.map(str::to_owned),
    };
    let own = |id: &str| wrap_up(id, Origin::Owner, None);
    let waits = after([submit("a"), submit("b"), submit("c")]);
    let ids = |state: &State| -> Vec<_> {
        let ids = state.queue.iter().map(|item| item.id.clone());
        ids.collect()
    };
    let wrapped = decide(&waits, own("c")).unwrap();
    assert_eq!(
        (sends(&wrapped), ids(&wrapped.state)),
        (0, vec!["c".into(), "b".into()])
    );
    assert_eq!(decide(&waits, own("gone")), Err(Refusal::Missing));

    let refused = |state: &State, command| decide(state, command).unwrap_err();
    let other = wrap_up("c", Origin::Automation, None);
    assert_eq!(refused(&waits, other), Refusal::WrapUp(NotOwner));
    let on = decide(&waits, Command::Pause { on: true }).unwrap().state;
    assert_eq!(refused(&on, own("c")), Refusal::WrapUp(Paused));

    let edit = Command::Edit {
        id: Some("c".to_owned()),
        token: Some("tab".to_owned()),
    };
    let open = decide(&waits, edit).unwrap().state;
    for (id, token) in [("c", None), ("c", Some("other")), ("b", Some("tab"))] {
        let command = wrap_up(id, Origin::Owner, token);
        assert_eq!(refused(&open, command), Refusal::WrapUp(Editing), "{id}");
    }
    let own = decide(&open, wrap_up("c", Origin::Owner, Some("tab"))).unwrap();
    assert_eq!(own.state.editing, None);
    assert_eq!(ids(&own.state), ["c", "b"]);
}

/// Who opened the editor closes only its own.
#[test]
fn an_editor_hears_its_number() {
    let state = after([Command::Pause { on: true }, submit("a")]);
    let edit = Command::Edit {
        id: Some("a".to_owned()),
        token: None,
    };
    let open = decide(&state, edit).unwrap();
    let epoch = open.state.editing_epoch;
    assert_eq!(open.events, [Event::Editing { epoch }]);
}

/// The Hub tries a prompt again only while a wait explains why it came back.
#[test]
fn a_lasting_refusal_is_not_retried_but_a_person_can_send() {
    let back = |keeps_request, passes| {
        let returned = Command::Returned {
            epoch: 1,
            keeps_request,
            passes,
            reason: None,
        };
        after([submit("a"), returned])
    };
    assert_eq!(sends(&decide(&back(false, true), RETRY).unwrap()), 1);
    for keeps_request in [false, true] {
        let refused = back(keeps_request, false);
        assert_eq!(refused.queue[0].request, None);
        assert_eq!(sends(&decide(&refused, RETRY).unwrap()), 0);
        let send = Command::SendNow {
            id: "a".into(),
            by: Origin::Owner,
            command: None,
        };
        assert_eq!(sends(&decide(&refused, send).unwrap()), 1);
    }
    // Nobody said which kind it was.
    let unknown = r#"{"type": "returned", "epoch": 1, "keeps_request": true}"#;
    let refused = after([submit("a"), serde_json::from_str(unknown).unwrap()]);
    assert_eq!(sends(&decide(&refused, RETRY).unwrap()), 0);
}

/// An automatic prompt that came back to an interrupted session.
/// As in the Hub: nobody sends it again without being asked.
#[test]
fn a_returned_prompt_that_is_another_one_now_is_not_retried() {
    let returned = |keeps_request: bool| {
        let returned = Command::Returned {
            epoch: 1,
            keeps_request,
            passes: true,
            reason: Some("waiting for memory".into()),
        };
        after([submit("a"), submit("b"), returned])
    };
    let state = returned(false);
    assert!(state.returned_head().is_some());
    // Somebody else wrote its text again.
    let edit = Command::EditQueued {
        id: "a".into(),
        text: Text::Given,
        by: Origin::Automation,
    };
    let edited = decide(&state, edit).unwrap().state;
    assert!(edited.returned_head().is_none());
    // Its request ended when another row went before it.
    let state = returned(true);
    assert!(state.queue[0].request.is_some() && state.returned_head().is_some());
    let order = |order: [&str; 2]| Command::ReorderQueue {
        order: order.map(str::to_owned).to_vec(),
    };
    let behind = decide(&state, order(["b", "a"])).unwrap().state;
    let again = decide(&behind, order(["a", "b"])).unwrap().state;
    assert_eq!(again.queue[0].id, "a");
    assert!(again.returned_head().is_none());
}

fn came_back(by_restart: bool, more: impl IntoIterator<Item = Command>) -> State {
    let wakeup = Command::Submit {
        new: new("w"),
        origin: Some(Origin::Automation),
        by: Origin::controller("wakeup"),
        front: false,
        managed: false,
    };
    let status = |to| Command::StatusChanged {
        to,
        reason: stop::Reason::Other,
        by_restart,
    };
    let returned = Command::Returned {
        epoch: 1,
        keeps_request: false,
        passes: true,
        reason: None,
    };
    let mut commands = vec![wakeup, status(Status::Busy)];
    commands.extend(more);
    commands.extend([status(Status::Interrupted), returned]);
    after(commands)
}

#[test]
fn a_session_that_was_stopped_waits_for_a_person() {
    let retries = |state: &State| sends(&decide(state, RETRY).unwrap());
    let with = |state: &State, command| decide(state, command).unwrap().state;
    // Nothing but a restart ended the turn.
    let restarted = came_back(true, []);
    assert!(restarted.cut_off());
    assert_eq!(retries(&restarted), 1);
    // It was stopped, or nobody knows why it ended.
    let stopped = came_back(true, [STOP]);
    for state in [&stopped, &came_back(false, [])] {
        assert!(state.waits_for_a_person());
        assert_eq!(retries(state), 0);
        let send = Command::SendNow {
            id: "w".into(),
            by: Origin::Owner,
            command: None,
        };
        let sent = decide(state, send).unwrap();
        assert_eq!(sends(&sent), 1);
        assert!(!sent.state.stop_asked);
    }
    // A stop after the restart counts as well, until a person lets it go on.
    let later = with(&restarted, STOP);
    assert_eq!(retries(&later), 0);
    assert_eq!(retries(&with(&later, Command::StopOver)), 1);
    assert_eq!(retries(&with(&stopped, Command::StopOver)), 1);
}

#[test]
fn a_stop_is_over_when_its_turn_ends_or_the_session_starts_anew() {
    let status = |to| Command::StatusChanged {
        to,
        reason: stop::Reason::Other,
        by_restart: false,
    };
    let busy = [submit("a"), status(Status::Busy), STOP];
    let asked = after(busy.clone());
    assert!(asked.stop_asked);
    for over in [
        Command::TurnEnded {
            turn: None,
            normal: false,
        },
        status(Status::Starting),
        submit("b"),
    ] {
        assert!(!decide(&asked, over).unwrap().state.stop_asked);
    }
    let paused = decide(&asked, Command::Pause { on: true }).unwrap();
    assert!(paused.state.stop_asked);
    // Nothing runs, so there is nothing to remember.
    assert!(!after([STOP]).stop_asked);
}

/// The late answer to a stop ends the turn, not the stop: the prompt that came
/// back stays, also where it could go on with the execution Machine.
#[test]
fn a_stop_that_is_answered_after_the_interruption_waits_for_a_person() {
    for awaits_target in [false, true] {
        let mut state = came_back(true, [STOP]);
        state.requests.awaits_target = awaits_target;
        let stopped = Command::StatusChanged {
            to: Status::Interrupted,
            reason: stop::Reason::Other,
            by_restart: false,
        };
        let end = |normal| Command::TurnEnded { turn: None, normal };
        for command in [stopped, end(false)] {
            state = decide(&state, command).unwrap().state;
        }
        assert!(state.waits_for_a_person(), "{awaits_target}");
        assert_eq!(sends(&decide(&state, RETRY).unwrap()), 0);
        // The turn finished before the stop reached it.
        assert!(!decide(&state, end(true)).unwrap().state.stop_asked);
    }
}

/// A turn that finishes before a stop reaches it lets the queue go on, whether
/// or not a restart came between.
#[test]
fn a_normal_end_after_a_stop_lets_the_queue_go_on_as_without_a_restart() {
    let status = |to| Command::StatusChanged {
        to,
        reason: stop::Reason::Other,
        by_restart: true,
    };
    let automatic = Command::Submit {
        new: new("w"),
        origin: Some(Origin::Automation),
        by: Origin::controller("wakeup"),
        front: false,
        managed: false,
    };
    let works = [
        submit("a"),
        Command::Delivered {
            epoch: 1,
            from_seq: None,
        },
        shown("a"),
        status(Status::Busy),
        automatic,
        STOP,
    ];
    let end = Command::TurnEnded {
        turn: None,
        normal: true,
    };
    let undisturbed = vec![end.clone()];
    let in_time = vec![status(Status::Running), end.clone()];
    let late = vec![status(Status::Interrupted), status(Status::Running), end];
    for (way, rest) in [undisturbed, in_time, late].into_iter().enumerate() {
        let mut state = after(works.clone());
        let mut sent = 0;
        // The worker is idle after every end.
        for command in rest.into_iter().chain([status(Status::Running)]) {
            let outcome = decide(&state, command).unwrap();
            sent += sends(&outcome);
            state = outcome.state;
        }
        assert_eq!(sent, 1, "{way}: {state:?}");
        assert!(!state.stop_asked);
    }
}

/// H11: until one prompt arrived, only a retry sends the head, whichever it is.
#[test]
fn the_wait_for_the_machine_lasts_until_an_arrival() {
    let automatic = |id: &str| Command::Submit {
        new: new(id),
        origin: Some(Origin::Automation),
        by: Origin::controller("wakeup"),
        front: false,
        managed: false,
    };
    let returned = |epoch, passes, reason: &str| Command::Returned {
        epoch,
        keeps_request: false,
        passes,
        reason: Some(reason.into()),
    };
    let with = |state: &State, command| decide(state, command).unwrap();
    let waits = after([automatic("a"), returned(1, true, TARGET_REASON)]);
    assert!(waits.requests.awaits_target);
    for quiet in [automatic("b"), Command::Pause { on: false }] {
        assert_eq!(sends(&with(&waits, quiet)), 0);
    }
    // Another reason meanwhile does not end it.
    let again = with(&waits, RETRY);
    assert_eq!(sends(&again), 1);
    let other = with(&again.state, returned(2, true, "waiting for memory")).state;
    assert!(other.requests.awaits_target);
    // The next prompt waits as well when the first is taken out.
    let next = with(
        &with(&other, automatic("b")).state,
        Command::RemoveQueued { id: "a".into() },
    );
    assert_eq!(sends(&next), 0);
    assert_eq!(sends(&with(&next.state, RETRY)), 1);
    // It ends with an arrival, a lasting refusal or an empty queue.
    let ends = [
        Command::Delivered {
            epoch: 3,
            from_seq: None,
        },
        returned(3, false, "no"),
    ];
    let third = with(&other, RETRY).state;
    for end in ends {
        assert!(!with(&third, end).state.requests.awaits_target);
    }
    assert!(
        !with(&other, Command::ClearQueue)
            .state
            .requests
            .awaits_target
    );
    // A cancelled prompt that is refused for good leaves the next one there.
    let two = with(&third, automatic("c")).state;
    let cancelled = with(&two, Command::CancelQueued { cmid: "c-a".into() }).state;
    let refused = with(&cancelled, returned(3, false, "no"));
    assert_eq!((sends(&refused), refused.state.queue.len()), (0, 1));
    assert!(!refused.state.requests.awaits_target);
}

/// A wakeup started the failed session once and it failed again, so a due
/// draft waits.
#[test]
fn a_normal_turn_a_stop_or_a_retry_of_a_person_lifts_the_hold() {
    let status = |to| Command::StatusChanged {
        to,
        reason: stop::Reason::Other,
        by_restart: false,
    };
    let identity = Identity {
        counts_restarts: true,
        ..Identity::default()
    };
    let mut state = State::new(identity, Status::Crashed);
    state.stop.failed = true;
    let held = [
        Command::Submit {
            new: New {
                kind: Kind::Timer,
                ..new("w")
            },
            origin: Some(Origin::Automation),
            by: Origin::controller("wakeup"),
            front: false,
            managed: false,
        },
        status(Status::Starting),
        status(Status::Crashed),
        Command::ScheduleDraft {
            id: None,
            new: new("d"),
            at_ms: 5,
            delivery: Delivery::Queue,
            by: Origin::Owner,
        },
        Command::DraftDue {
            id: "d".into(),
            at_ms: Some(5),
        },
    ];
    for command in held {
        state = decide(&state, command).unwrap().state;
    }
    assert!(state.restart.as_ref().unwrap().held);
    let another = Command::Submit {
        new: New {
            kind: Kind::Timer,
            ..new("x")
        },
        origin: Some(Origin::Automation),
        by: Origin::controller("wakeup"),
        front: false,
        managed: false,
    };
    let waits = decide(&state, another).unwrap();
    assert_eq!((sends(&waits), waits.state.queue.len()), (0, 1));
    assert!(waits.state.holds_unasked_head());
    let lifted = decide(&waits.state, Command::LiftHold).unwrap().state;
    assert!(!lifted.holds_unasked_head() && !state.holds_unasked_head());
    let again = Effect::Wake {
        id: "d".into(),
        at_ms: 5,
    };
    let ended = |normal| Command::TurnEnded {
        turn: Some("another".into()),
        normal,
    };
    let person = Command::AskStop { by: Origin::Owner };
    for lifts in [ended(true), person, Command::LiftHold] {
        let out = decide(&state, lifts.clone()).unwrap();
        assert_eq!(out.state.restart, None, "{lifts:?}");
        assert!(out.effects.contains(&again), "{lifts:?}");
        assert_eq!(sends(&out), 0, "{lifts:?}");
    }
    for keeps in [ended(false), STOP, Command::StopOver] {
        let after = decide(&state, keeps.clone()).map_or(state.clone(), |out| out.state);
        assert!(after.restart.is_some(), "{keeps:?}");
    }
}

/// A timer that came due stays one when it goes back to the drafts, also when a
/// program sends that draft.
#[test]
fn a_program_that_sends_a_draft_of_a_timer_does_not_pass_the_hold() {
    let identity = Identity {
        counts_restarts: true,
        ..Identity::default()
    };
    let mut state = State::new(identity, Status::Crashed);
    state.stop.failed = true;
    state.paused = true;
    let due = |id: &str| Command::Submit {
        new: New {
            kind: Kind::Timer,
            ..new(id)
        },
        origin: Some(Origin::Owner),
        by: Origin::controller("draft"),
        front: false,
        managed: false,
    };
    let back = |id: &str| Command::QueuedToDraft {
        id: id.into(),
        by: Origin::Owner,
    };
    let send = |id: &str, cmid: Option<&str>, by| Command::SendDraft {
        id: id.into(),
        cmid: cmid.map(str::to_owned),
        front: false,
        by,
    };
    let status = |to| Command::StatusChanged {
        to,
        reason: stop::Reason::Other,
        by_restart: false,
    };
    for command in [due("a"), back("a"), due("b"), back("b")] {
        state = decide(&state, command).unwrap().state;
    }
    let all = Command::SendAllDrafts {
        by: Origin::Automation,
    };
    // In the queue a new ID would hide what it is, so it leaves now or stays.
    for cmid in [None, Some("new")] {
        let waits = decide(&state, send("a", cmid, Origin::Automation));
        assert_eq!(waits, Err(Refusal::StartsFail));
    }
    assert_eq!(decide(&state, all.clone()).unwrap().state, state);
    state = decide(&state, Command::Pause { on: false }).unwrap().state;

    for cmid in [None, Some("new")] {
        let first = decide(&state, send("a", cmid, Origin::Automation)).unwrap();
        assert_eq!(sends(&first), 1);
        assert_eq!(first.state.restart.as_ref().unwrap().cmid, "c-a");
        let mut state = first.state;
        for to in [Status::Starting, Status::Crashed] {
            state = decide(&state, status(to)).unwrap().state;
        }
        for cmid in [None, Some("other")] {
            let second = decide(&state, send("b", cmid, Origin::Automation));
            assert_eq!(second, Err(Refusal::StartsFail));
            let person = decide(&state, send("b", cmid, Origin::Owner)).unwrap();
            assert_eq!(person.state.restart, None);
        }
        assert_eq!(decide(&state, all.clone()).unwrap().state, state);
        state.drafts[0].kind = Kind::Recovery;
        let parked = decide(&state, send("b", Some("other"), Origin::Automation));
        assert_eq!(parked, Err(Refusal::StartsFail));
    }
}

/// To send a queued timer or notice now is the one start as well, or refused.
#[test]
fn a_program_that_sends_a_queued_automatic_prompt_now_does_not_pass_the_hold() {
    let identity = Identity {
        counts_restarts: true,
        ..Identity::default()
    };
    let mut state = State::new(identity, Status::Crashed);
    state.stop.failed = true;
    state.paused = true;
    for (id, kind) in [("a", Kind::Timer), ("b", Kind::Notice)] {
        let queue = Command::Submit {
            new: New { kind, ..new(id) },
            origin: Some(Origin::Owner),
            by: Origin::controller("draft"),
            front: false,
            managed: false,
        };
        state = decide(&state, queue).unwrap().state;
    }
    let send = |id: &str, by| Command::SendNow {
        id: id.into(),
        by,
        command: Some("ask".into()),
    };
    let again = Command::Drain {
        by: Drain::RepeatedRequest,
        row: None,
        revive: true,
    };
    // It leaves at once or stays.
    let shut = Input {
        facts: Facts {
            open: false,
            ..open()
        },
        command: send("b", Origin::Automation),
    };
    let shut = Session::decide(&state, shut, Now::from_unix_ms(1_000));
    assert_eq!(shut, Err(Refusal::StartsFail));

    let first = decide(&state, send("b", Origin::Automation)).unwrap();
    assert_eq!(sends(&first), 1);
    assert_eq!(first.state.restart.as_ref().unwrap().cmid, "c-b");
    let state = decide(
        &first.state,
        Command::Delivered {
            epoch: 1,
            from_seq: None,
        },
    );
    let mut state = decide(&state.unwrap().state, shown("b")).unwrap().state;
    for to in [Status::Starting, Status::Crashed] {
        let status = Command::StatusChanged {
            to,
            reason: stop::Reason::Other,
            by_restart: false,
        };
        state = decide(&state, status).unwrap().state;
    }
    let second = decide(&state, send("a", Origin::Automation));
    assert_eq!(second, Err(Refusal::StartsFail));
    let person = decide(&state, send("a", Origin::Owner)).unwrap();
    assert_eq!((sends(&person), person.state.restart), (1, None));
    // One that waited for its Machine is still the one of whoever asked.
    state.queue[0].request = Some(matrix_session_rules::request::Request { command: None });
    for (by, leaves) in [(Origin::Automation, 0), (Origin::Owner, 1)] {
        state.queue[0].by = Some(by);
        assert_eq!(state.holds_unasked_head(), leaves == 0);
        assert_eq!(sends(&decide(&state, again.clone()).unwrap()), leaves);
    }
}

/// A program's retry of a timer comes as a timer, and is a start as well.
#[test]
fn a_program_that_retries_an_automatic_prompt_does_not_pass_the_hold() {
    let identity = Identity {
        counts_restarts: true,
        ..Identity::default()
    };
    let mut state = State::new(identity, Status::Crashed);
    state.stop.failed = true;
    let retry = |id: &str, kind, by| Command::SubmitFirst {
        new: New { kind, ..new(id) },
        origin: Some(Origin::Owner),
        by,
        now: true,
    };
    let first = decide(&state, retry("a", Kind::Timer, Origin::Automation)).unwrap();
    assert_eq!(sends(&first), 1);
    assert_eq!(first.state.restart.as_ref().unwrap().cmid, "c-a");
    let mut state = decide(
        &first.state,
        Command::Delivered {
            epoch: 1,
            from_seq: None,
        },
    );
    state = decide(&state.unwrap().state, shown("a"));
    for to in [Status::Starting, Status::Crashed] {
        let status = Command::StatusChanged {
            to,
            reason: stop::Reason::Other,
            by_restart: false,
        };
        state = decide(&state.unwrap().state, status);
    }
    let state = state.unwrap().state;
    let second = decide(&state, retry("b", Kind::Timer, Origin::Automation));
    assert_eq!(second, Err(Refusal::StartsFail));
    for (kind, by) in [
        (Kind::Timer, Origin::Owner),
        (Kind::Prompt, Origin::Automation),
    ] {
        assert_eq!(sends(&decide(&state, retry("b", kind, by)).unwrap()), 1);
    }
}

/// They wait for the session that took over, whoever asks for the queue.
#[test]
fn notices_of_a_session_that_was_taken_over_stay() {
    let decide_in = |state: &State, context: Context, command: Command| {
        let facts = Facts { context, ..open() };
        Session::decide(state, Input { facts, command }, Now::from_unix_ms(1_000))
    };
    let queued = |kind: Kind| {
        let commands = [
            Command::Pause { on: true },
            Command::Submit {
                new: New { kind, ..new("a") },
                origin: Some(Origin::controller("managed_call")),
                by: Origin::controller("managed_call"),
                front: false,
                managed: false,
            },
        ];
        let mut state = after(commands);
        state.paused = false;
        state
    };
    let drains = [Drain::Automatic, Drain::Requested, Drain::Retry].map(|by| Command::Drain {
        by,
        row: None,
        revive: true,
    });
    for drain in drains {
        let sent = |kind: Kind, context: Context| {
            let out = decide_in(&queued(kind), context, drain.clone()).unwrap();
            (sends(&out), out.state.queue.len())
        };
        assert_eq!(sent(Kind::Notice, Context::TakenOver), (0, 1), "{drain:?}");
        assert_eq!(sent(Kind::Notice, Context::Open), (1, 0), "{drain:?}");
        assert_eq!(sent(Kind::Prompt, Context::TakenOver), (1, 0), "{drain:?}");
    }
}

/// Its turn seemed over, but the prompt never reached the agent.
#[test]
fn a_prompt_that_comes_back_after_its_turn_sends_nothing_by_itself() {
    let back = |kind: Kind, parked: bool| Command::CameBack {
        epoch: 1,
        new: New { kind, ..new("a") },
        origin: Some(Origin::Owner),
        by: Some(Origin::Owner),
        parked,
        stored: None,
    };
    let sent = after([submit("a")]);
    let refused = decide(&sent, back(Kind::Prompt, false)).unwrap_err();
    assert_eq!(refused, Refusal::NotCurrent, "it is still on its way");

    let over = after([
        submit("a"),
        Command::Delivered {
            epoch: 1,
            from_seq: None,
        },
        shown("a"),
        Command::Over { epoch: Some(1) },
    ]);
    assert_eq!((over.sent.is_none(), over.queue.len()), (true, 0));
    let queued = decide(&over, back(Kind::Prompt, false)).unwrap();
    assert_eq!((sends(&queued), queued.state.queue.len()), (0, 1));
    // Once more is a repeat.
    let again = decide(&queued.state, back(Kind::Prompt, false)).unwrap();
    assert_eq!(again.events, [Event::Duplicate { cmid: "c-a".into() }]);
    assert_eq!(again.state.queue.len(), 1);

    let parked = decide(&over, back(Kind::Timer, true)).unwrap();
    assert_eq!((sends(&parked), parked.state.queue.len()), (0, 0));
    assert_eq!(parked.state.drafts[0].kind, Kind::Recovery);

    let supervised = decide(&over, back(Kind::Supervised, false)).unwrap();
    let state = &supervised.state;
    assert_eq!((state.queue.len(), state.drafts.len()), (0, 0));
}

/// The Machine accepted it, and the agent never showed it.
#[test]
fn a_delivered_prompt_without_a_trace_becomes_a_draft() {
    let no_trace = || Command::NoTrace {
        epoch: 1,
        own: vec!["c-a".into()],
        absent: vec!["c-a".into()],
    };
    let sent = after([submit("a"), submit("b")]);
    let refused = decide(&sent, no_trace()).unwrap_err();
    assert_eq!(refused, Refusal::NotUnconfirmed);
    let delivered = decide(
        &sent,
        Command::Delivered {
            epoch: 1,
            from_seq: None,
        },
    )
    .unwrap();
    let parked = decide(&delivered.state, no_trace()).unwrap();
    let draft = &parked.state.drafts[0];
    assert_eq!((draft.id.as_str(), draft.kind), ("a", Kind::Recovery));
}

/// Nobody knows any more whether it arrived.
#[test]
fn a_prompt_that_the_hub_sent_before_becomes_a_draft_once() {
    let take = |id: &str, kind: Kind| Command::Inherited {
        new: New { kind, ..new(id) },
        origin: Some(Origin::Owner),
        sought: false,
    };
    let state = after([submit("a"), submit("b")]);
    let out = decide(&state, take("hub/1", Kind::Timer)).unwrap();
    assert_eq!((sends(&out), out.state.queue.len()), (0, 1));
    assert_eq!(out.state.sent, state.sent, "the open prompt stays");
    let draft = &out.state.drafts[0];
    assert_eq!((draft.id.as_str(), draft.kind), ("hub/1", Kind::Recovery));
    // It may have come back after its echo.
    assert!(!out.state.untouched[0].sought);
    let again = decide(&out.state, take("hub/1", Kind::Timer)).unwrap();
    assert_eq!((again.state, again.effects.len()), (out.state, 0));
    let without_id = |id: &str| Command::Inherited {
        new: New {
            cmid: None,
            ..new(id)
        },
        origin: None,
        sought: false,
    };
    let twice = after([without_id("hub/2"), without_id("hub/2")]);
    assert_eq!(twice.drafts.len(), 1);
    let supervised = decide(&state, take("hub/3", Kind::Supervised)).unwrap();
    assert!(supervised.state.drafts.is_empty());
}

/// A session that failed, with a due draft of a timer whose one start is used.
fn one_start_is_used(status: Command) -> State {
    let identity = Identity {
        counts_restarts: true,
        timer_prefix: "__sched__".into(),
        ..Identity::default()
    };
    let mut state = State::new(identity, Status::Running);
    let crashed = Command::StatusChanged {
        to: Status::Crashed,
        reason: stop::Reason::Other,
        by_restart: false,
    };
    let scheduled = Command::ScheduleDraft {
        id: None,
        new: new("timer"),
        at_ms: 500,
        delivery: Delivery::Queue,
        by: Origin::Owner,
    };
    let due = Command::DraftDue {
        id: "timer".into(),
        at_ms: Some(500),
    };
    for command in [scheduled, crashed, status, due] {
        state = decide(&state, command).unwrap().state;
    }
    assert!(state.restart.is_some() && state.sent.is_some());
    state
}

fn failed() -> Command {
    Command::Pause { on: false }
}

/// All of the owner's drafts go ahead of the automatic prompt, not only the first.
#[test]
fn drafts_that_are_sent_together_stay_together_before_an_automatic_prompt() {
    let mut state = one_start_is_used(failed());
    let draft = |id: &str| Command::AddDraft {
        new: new(id),
        by: Origin::Owner,
    };
    let returned = Command::Returned {
        epoch: 1,
        keeps_request: false,
        passes: false,
        reason: None,
    };
    let pause = Command::Pause { on: true };
    let all = Command::SendAllDrafts { by: Origin::Owner };
    for command in [draft("a"), draft("b"), returned, pause, all] {
        state = decide(&state, command).unwrap().state;
    }
    let queue: Vec<_> = state.queue.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(queue, ["a", "b", "timer"]);
    assert_eq!(state.restart, None);
}

/// From then on a person decides, as if more than a restart had interrupted it.
#[test]
fn a_session_whose_automatic_prompts_wait_was_not_only_cut_off() {
    let state = one_start_is_used(Command::StatusChanged {
        to: Status::Interrupted,
        reason: stop::Reason::Other,
        by_restart: true,
    });
    assert!(state.cut_off());
    let arm = Command::ArmWakeup {
        id: "wakeup".into(),
        at_ms: 900,
        asked: None,
    };
    let due = Command::WakeupDue {
        id: "wakeup".into(),
        at_ms: 900,
        cmid: "__wake__s-900".into(),
    };
    let state = decide(&state, arm).unwrap().state;
    let waits = decide(&state, due).unwrap();
    assert!(waits.events.contains(&Event::AutomaticPromptsWait));
    assert!(!waits.state.cut_off());
}
