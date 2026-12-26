//! What waits in a session goes to the one that takes over, once.
#![allow(clippy::unwrap_used)]

use matrix_session_rules::session::{
    Back, Command, Consumed, Context, Delivery, Effect, Event, Facts, Identity, Input, Item, Kind,
    Load, Message, New, Origin, Refusal, Session, State, Text,
};
use matrix_session_rules::transfer::{self, Answer, Reason};
use matrix_session_rules::{Now, Outcome, Rules, Status, stop, trash};
use proptest::prelude::*;

const NOW: i64 = 1_000;
const CHANGE: &str = "change/op/new";
const FIRST: &str = "context-op";

type Decided = Result<Outcome<State, Event, Effect>, Refusal>;

fn decide(state: &State, command: Command) -> Decided {
    let facts = Facts {
        open: true,
        context: Context::Open,
        unread: false,
        known: Vec::new(),
        prompts_held: false,
    };
    Session::decide(state, Input { facts, command }, Now::from_unix_ms(NOW))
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

fn add(id: &str) -> Command {
    let by = Origin::Owner;
    Command::AddDraft { new: new(id), by }
}

fn schedule(id: &str, at_ms: i64) -> Command {
    Command::ScheduleDraft {
        id: None,
        new: new(id),
        at_ms,
        delivery: Delivery::Queue,
        by: Origin::Owner,
    }
}

fn session() -> State {
    State::new(Identity::default(), Status::Running)
}

fn step(state: &mut State, command: Command) -> Vec<Effect> {
    let out = decide(state, command).unwrap();
    *state = out.state;
    out.effects
}

fn hold(change: &str) -> Command {
    let change = change.to_owned();
    Command::HandOver { change, back: None }
}

fn over(change: &str, moved: bool) -> Command {
    let change = change.to_owned();
    Command::HandedOver { change, moved }
}

fn message() -> Message {
    let cmid = Some(FIRST.to_owned());
    Message {
        new: New {
            cmid,
            ..new("first")
        },
        origin: Some(Origin::Owner),
        by: Origin::Owner,
    }
}

fn take(change: &str, load: Load, known: transfer::State) -> Command {
    let (change, load) = (change.to_owned(), Box::new(load));
    Command::TakeOver {
        change,
        load,
        known,
    }
}

fn ids(items: &[Item]) -> Vec<&str> {
    items.iter().map(|item| item.id.as_str()).collect()
}

fn answered(effects: &[Effect]) -> transfer::Record {
    let records = effects.iter().filter_map(|effect| match effect {
        Effect::Remember { record, .. } => Some(record.clone()),
        _ => None,
    });
    let [record] = records.collect::<Vec<_>>().try_into().unwrap();
    record
}

fn sends(effects: &[Effect]) -> usize {
    let send = |effect: &&Effect| matches!(effect, Effect::Send { .. });
    effects.iter().filter(send).count()
}

/// Two prompts and two drafts wait behind a turn that has ended by now.
fn waiting(paused: bool) -> State {
    let mut state = session();
    step(&mut state, Command::Pause { on: true });
    for command in [submit("q1"), submit("q2"), add("d1"), schedule("d2", 9_000)] {
        step(&mut state, command);
    }
    state.paused = paused;
    state
}

#[test]
fn everything_goes_over_once_and_the_message_leaves_first() {
    for paused in [false, true] {
        let before = waiting(paused);
        let mut source = before.clone();
        assert_eq!(sends(&step(&mut source, hold(CHANGE))), 0);
        assert_eq!(source.change(), Some(CHANGE));
        // The same again changes nothing.
        let again = decide(&source, hold(CHANGE)).unwrap();
        assert_eq!((&again.state, again.effects.len()), (&source, 0));

        let mut load = source.load(CHANGE, &Origin::Owner, false, None);
        let (queue, drafts) = if paused {
            (vec![], vec!["d1", "d2", "q1", "q2"])
        } else {
            (vec!["q1", "q2"], vec!["d1", "d2"])
        };
        assert_eq!(
            (ids(&load.queue), ids(&load.drafts)),
            (queue.clone(), drafts.clone())
        );
        load.message = Some(message());
        let mut destination = session();
        let effects = step(&mut destination, take(CHANGE, load.clone(), None));
        let record = answered(&effects);
        assert_eq!(record.answer, Answer::Moved);
        assert_eq!(sends(&effects), 1);
        let sent = destination.sent.as_ref().unwrap();
        assert_eq!(sent.item.cmid.as_deref(), Some(FIRST));
        assert_eq!(ids(&destination.queue), queue);
        assert_eq!(ids(&destination.drafts), drafts);
        let wakes = |effect: &&Effect| matches!(effect, Effect::Wake { at_ms: 9_000, .. });
        assert_eq!(effects.iter().filter(wakes).count(), 1);
        // A repeat has the answer and does nothing.
        let again = decide(&destination, take(CHANGE, load, Some(record))).unwrap();
        assert_eq!((&again.state, again.effects.len()), (&destination, 0));

        let mut given = source.clone();
        let effects = step(&mut given, over(CHANGE, true));
        assert_eq!((given.queue.len(), given.drafts.len()), (0, 0));
        let dropped = |effect: &&Effect| matches!(effect, Effect::Drop { .. });
        assert_eq!(effects.iter().filter(dropped).count(), 4);
        assert!(given.change().is_none() && given.steered.is_empty());
        assert_eq!(given.trash, trash::State::default());

        // Or nobody took it: everything is as before, and goes on.
        let effects = step(&mut source, over(CHANGE, false));
        assert_eq!(sends(&effects), usize::from(!paused));
        if paused {
            assert_eq!(source, before);
        }
    }
}

#[test]
fn a_held_session_changes_nothing_and_sends_nothing() {
    let mut state = waiting(false);
    step(&mut state, hold(CHANGE));
    let by = || Origin::Owner;
    let id = |id: &str| id.to_owned();
    let commands = [
        submit("x"),
        add("x"),
        hold("change/other/new"),
        Command::EditQueued {
            id: id("q1"),
            text: Text::Given,
            by: by(),
        },
        Command::EditDraft {
            id: id("d1"),
            text: Text::Given,
            by: by(),
        },
        Command::RemoveQueued { id: id("q1") },
        Command::RemoveDraft { id: id("d1") },
        Command::CancelQueued { cmid: id("c-q1") },
        Command::ClearQueue,
        Command::ClearDrafts,
        Command::ReorderQueue {
            order: vec![id("q2")],
        },
        Command::ReorderDrafts {
            order: vec![id("d2")],
        },
        Command::QueuedToDraft {
            id: id("q1"),
            by: by(),
        },
        Command::SendNow {
            id: id("q1"),
            by: by(),
            command: None,
        },
        Command::SendDraft {
            id: id("d1"),
            cmid: None,
            front: true,
            by: by(),
        },
        Command::SendAllDrafts { by: by() },
        Command::ScheduleDraft {
            id: Some(id("d1")),
            new: new("d1"),
            at_ms: 5_000,
            delivery: Delivery::Queue,
            by: by(),
        },
        Command::UnscheduleDraft { id: id("d2") },
        Command::Clear {
            operation: id("clear"),
        },
        Command::HoldDelivery {
            operation: id("stop"),
        },
        Command::Steer {
            id: Some(id("q1")),
            operation: id("steer"),
        },
        Command::OfferDraft {
            id: id("d1"),
            transfer: id("t"),
            to: id("s"),
        },
    ];
    for command in commands {
        if let Ok(out) = decide(&state, command.clone()) {
            assert_eq!(out.state, state, "{command:?}");
            assert!(out.effects.is_empty(), "{command:?}");
        }
    }
    for command in [
        Command::DraftDue {
            id: id("d2"),
            at_ms: None,
        },
        Command::Pause { on: true },
        Command::Pause { on: false },
        Command::Drain {
            by: matrix_session_rules::queue::Drain::Requested,
            row: None,
            revive: true,
        },
        Command::StatusChanged {
            to: Status::Running,
            reason: stop::Reason::Other,
            by_restart: false,
        },
        over("change/other/new", true),
    ] {
        if let Ok(out) = decide(&state, command.clone()) {
            assert_eq!(sends(&out.effects), 0, "{command:?}");
            state = out.state;
        }
        let all = (ids(&state.queue), ids(&state.drafts));
        assert_eq!(all, (vec!["q1", "q2"], vec!["d1", "d2"]), "{command:?}");
    }
    assert_eq!(state.change(), Some(CHANGE));
}

#[test]
fn a_session_that_does_something_is_not_held() {
    let refused = |state: &State| decide(state, hold(CHANGE)).unwrap_err();
    let mut busy = session();
    step(&mut busy, submit("p"));
    assert_eq!(refused(&busy), Refusal::NotIdle);
    let mut starting = session();
    starting.status = Status::Starting;
    assert_eq!(refused(&starting), Refusal::NotIdle);
    let mut state = waiting(true);
    let operation = "op".to_owned();
    step(&mut state, Command::Clear { operation });
    assert_eq!(refused(&state), Refusal::Stays(trash::Refusal::Changing));
    let mut state = waiting(true);
    let operation = "op".to_owned();
    step(&mut state, Command::HoldDelivery { operation });
    assert_eq!(refused(&state), Refusal::Steered);
    let mut state = waiting(true);
    let (id, transfer, to) = ("d1".to_owned(), "t".to_owned(), "s".to_owned());
    step(&mut state, Command::OfferDraft { id, transfer, to });
    assert_eq!(refused(&state), Refusal::Held);
    let mut state = session();
    state.identity.managed = true;
    assert_eq!(refused(&state), Refusal::Controlled);
    let other = hold("something else");
    assert!(decide(&session(), other).is_err());
}

/// The answer to an unknown change is given for ever.
#[test]
fn a_change_that_was_given_up_is_not_taken_later() {
    let ask = Command::Transfer {
        transfer: CHANGE.to_owned(),
        ask: matrix_session_rules::session::Ask::Answer,
        known: None,
    };
    let mut state = session();
    let record = answered(&step(&mut state, ask));
    let reason = Reason::NeverTold;
    assert_eq!(record.answer, Answer::Refused { reason });
    let message = Some(message());
    let load = Load {
        message,
        ..Load::default()
    };
    let out = decide(&state, take(CHANGE, load, Some(record))).unwrap();
    assert_eq!((&out.state, out.effects.len()), (&state, 0));
}

#[test]
fn the_text_of_the_message_is_not_there_twice() {
    let mut state = waiting(false);
    step(&mut state, hold(CHANGE));
    for same_text in [true, false] {
        let consumed = Some(Consumed {
            id: "q1",
            same_text,
        });
        let load = state.load(CHANGE, &Origin::Owner, false, consumed);
        let mut drafts = vec!["d1", "d2"];
        // Somebody has changed it since, so it is another text.
        drafts.extend((!same_text).then_some("q1"));
        assert_eq!((ids(&load.queue), ids(&load.drafts)), (vec!["q2"], drafts));
    }
}

#[test]
fn a_program_that_moves_a_draft_becomes_its_author() {
    let mut state = waiting(true);
    step(&mut state, hold(CHANGE));
    let load = state.load(CHANGE, &Origin::Automation, false, None);
    for draft in &load.drafts {
        assert_eq!(draft.origin, Some(Origin::Automation));
        assert_eq!(draft.cmid, None);
    }
}

fn back(carried: &[&str]) -> Command {
    let carried = carried.iter().map(|&id| id.to_owned()).collect();
    let message = FIRST.to_owned();
    let back = Some(Back { message, carried });
    let change = "change/op/back/old".to_owned();
    Command::HandOver { change, back }
}

#[test]
fn a_change_is_taken_back_only_while_nothing_else_happened() {
    let mut destination = session();
    // Its worker still starts, so the message waits.
    destination.status = Status::Starting;
    let mut source = waiting(false);
    step(&mut source, hold(CHANGE));
    let mut load = source.load(CHANGE, &Origin::Owner, false, None);
    load.message = Some(message());
    let effects = step(&mut destination, take(CHANGE, load, None));
    assert_eq!(sends(&effects), 0);
    assert_eq!(ids(&destination.queue), ["first", "q1", "q2"]);
    assert_eq!(
        decide(&destination, back(&["q1"])).unwrap_err(),
        Refusal::NotCurrent
    );
    let mut more = destination.clone();
    step(&mut more, submit("later"));
    let all = back(&["q1", "q2"]);
    assert_eq!(decide(&more, all.clone()).unwrap_err(), Refusal::NotCurrent);
    let mut sent = destination.clone();
    let effects = step(
        &mut sent,
        Command::StatusChanged {
            to: Status::Running,
            reason: stop::Reason::Other,
            by_restart: false,
        },
    );
    assert_eq!(sends(&effects), 1);
    assert_eq!(decide(&sent, all.clone()).unwrap_err(), Refusal::NotIdle);

    step(&mut destination, all);
    let consumed = Some(Consumed {
        id: "first",
        same_text: true,
    });
    // A pause of the new session does not make drafts of them.
    destination.paused = true;
    let load = destination.load("change/op/back/old", &Origin::Owner, true, consumed);
    assert_eq!(ids(&load.queue), ["q1", "q2"]);
    step(&mut source, over(CHANGE, true));
    let effects = step(&mut source, take("change/op/back/old", load, None));
    assert_eq!(sends(&effects), 1, "it goes on where it was");
    step(&mut destination, over("change/op/back/old", true));
    assert!(destination.queue.is_empty() && destination.drafts.is_empty());
}

/// The names of messages are the clients', so two can be the same.
#[test]
fn an_item_with_the_name_of_the_message_goes_over_too() {
    for queued in [false, true] {
        let mut source = waiting(false);
        let new = New {
            cmid: Some(FIRST.to_owned()),
            ..new("same")
        };
        source.paused = true;
        let (by, origin) = (Origin::Owner, Some(Origin::Owner));
        let command = match queued {
            false => Command::AddDraft { new, by },
            true => Command::Submit {
                new,
                origin,
                by,
                front: false,
                managed: false,
            },
        };
        step(&mut source, command);
        source.paused = false;
        step(&mut source, hold(CHANGE));
        let mut load = source.load(CHANGE, &Origin::Owner, false, None);
        load.message = Some(message());
        let mut destination = session();
        destination.status = Status::Starting;
        let effects = step(&mut destination, take(CHANGE, load, None));
        assert_eq!(answered(&effects).answer, Answer::Moved);
        let mut all = destination.queue.iter().chain(&destination.drafts);
        let same = all.find(|item| item.id == "same").expect("it is not lost");
        assert_eq!(same.cmid, None, "the message has the name");
        assert_eq!(destination.queue[0].cmid.as_deref(), Some(FIRST));
        let sent = destination.queue.len() + destination.drafts.len();
        assert_eq!(sent, 6);
    }
}

/// Two items cannot have one ID. Then nothing moves, and the source keeps all.
#[test]
fn a_change_with_an_id_that_is_there_already_is_refused() {
    let mut source = waiting(false);
    step(&mut source, hold(CHANGE));
    let load = source.load(CHANGE, &Origin::Owner, false, None);
    let mut destination = session();
    step(&mut destination, add("d1"));
    let refused = decide(&destination, take(CHANGE, load, None));
    assert_eq!(refused.unwrap_err(), Refusal::IdInUse);
}

/// The new session may be in the Trash by then, as in the Hub. Nothing leaves there.
#[test]
fn a_change_is_taken_back_from_the_trash() {
    let mut destination = session();
    destination.status = Status::Starting;
    let load = Load {
        message: Some(message()),
        ..Load::default()
    };
    step(&mut destination, take(CHANGE, load, None));
    destination.status = Status::Running;
    destination.trash.trashed = Some(trash::Trashed {
        at_ms: 1,
        with: None,
    });
    for moved in [false, true] {
        let mut state = destination.clone();
        let mut effects = step(&mut state, back(&[]));
        assert!(state.change().is_some() && state.trash.trashed.is_some());
        effects.extend(step(&mut state, over("change/op/back/old", moved)));
        assert_eq!(sends(&effects), 0);
        assert_eq!(state.queue.len(), usize::from(!moved));
        assert_eq!(state.trash, destination.trash, "it stays there");
    }
    let mut leaving = destination.clone();
    leaving.trash.closing = true;
    let closing = Refusal::Stays(trash::Refusal::Closing);
    assert_eq!(decide(&leaving, back(&[])).unwrap_err(), closing);
    // A new agent does not begin from the Trash.
    assert_eq!(
        decide(&destination, hold(CHANGE)).unwrap_err(),
        Refusal::Trashed
    );
}

proptest! {
    /// Whatever fails in between, each item is in one place at the end.
    #[test]
    fn no_item_is_lost_or_there_twice(
        steps in prop::collection::vec((0..3u8, any::<bool>()), 0..8),
        paused: bool,
        taken: bool,
        repeats in 1..4usize,
    ) {
        let mut source = session();
        step(&mut source, Command::Pause { on: true });
        for (at, (kind, _)) in steps.iter().enumerate() {
            let id = format!("i{at}");
            let command = match kind {
                0 => submit(&id),
                1 => add(&id),
                _ => schedule(&id, 500 + 200 * i64::try_from(at).unwrap()),
            };
            step(&mut source, command);
        }
        source.paused = paused;
        let mut before = ids(&source.queue).into_iter().chain(ids(&source.drafts))
            .map(str::to_owned).collect::<Vec<_>>();
        before.sort();
        step(&mut source, hold(CHANGE));
        let load = source.load(CHANGE, &Origin::Owner, false, None);
        let mut destination = session();
        // It is paused, so that nothing leaves and all can be counted.
        destination.paused = true;
        let mut known = None;
        for _ in 0..repeats {
            if taken {
                let effects = step(&mut destination, take(CHANGE, load.clone(), known.clone()));
                known = known.or_else(|| Some(answered(&effects)));
            }
        }
        source.paused = true;
        for _ in 0..repeats {
            step(&mut source, over(CHANGE, taken));
        }
        let mut after = Vec::new();
        for state in [&source, &destination] {
            after.extend(ids(&state.queue).into_iter().map(str::to_owned));
            after.extend(ids(&state.drafts).into_iter().map(str::to_owned));
        }
        after.sort();
        prop_assert_eq!(before, after);
        prop_assert!(source.steered.is_empty() && source.reserved_by.is_none());
    }
}
