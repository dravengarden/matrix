//! What must hold for every order of commands to one session.

use std::collections::HashSet;

use matrix_session_rules::queue::{Drain, Gate};
use matrix_session_rules::session::{
    Command, Context, Delivery, Effect, Event, Facts, Identity, Input, Kind, New, Origin, Refusal,
    Session, Stage, State, Text,
};
use matrix_session_rules::{Now, Outcome, Rules, Status, stop};
use proptest::prelude::*;

type Decided = Result<Outcome<State, Event, Effect>, Refusal>;

fn open() -> Facts {
    Facts {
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
        },
        Command::WorkerIdle { epoch: 1 },
        Command::TurnEnded { turn: None },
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

    let parked = decide(&state, Command::NoTrace { epoch: 1 }).unwrap();
    assert_eq!(sends(&parked), 0);
    let draft = &parked.state.drafts[0];
    assert_eq!((draft.id.as_str(), draft.kind), ("a", Kind::Recovery));
}

#[test]
fn a_prompt_that_may_have_left_needs_a_new_message_id() {
    let state = after([
        submit("a"),
        Command::Unconfirmed { epoch: 1 },
        Command::NoTrace { epoch: 1 },
    ]);
    let send = |cmid: Option<&str>| Command::SendDraft {
        id: "a".into(),
        cmid: cmid.map(str::to_owned),
        front: false,
        by: Origin::Owner,
    };
    assert_eq!(decide(&state, send(None)), Err(Refusal::IdInUse));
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
        open: false,
        ..open()
    };
    let state = State::new(Identity::default(), Status::Running);
    let command = submit("a");
    let held = Session::decide(&state, Input { facts, command }, Now::from_unix_ms(0)).unwrap();
    assert_eq!((sends(&held), held.state.queue.len()), (0, 1));
    let drain = Command::Drain {
        by: Drain::Retry,
        revive: false,
    };
    assert_eq!(sends(&decide(&held.state, drain).unwrap()), 1);
}

#[test]
fn nothing_leaves_while_the_history_cannot_be_read() {
    let facts = Facts {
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
        unread: true,
        ..open()
    };
    let asked = Session::decide(&held.state, Input { facts, command }, now).unwrap();
    assert_eq!((sends(&asked), asked.state.queue.len()), (0, 1));
    let drain = Command::Drain {
        by: Drain::Automatic,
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
        |state, _| state.trashed = true,
        |state, _| state.delivery_hold = Some("interrupt".to_owned()),
        |state, _| state.clearing = true,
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
        for command in [send, Command::Drain { by, revive }] {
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
    match what % 24 {
        0..=4 => submit(&id),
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
        16 => Command::Delivered { epoch },
        17 => Command::Returned { epoch },
        18 | 19 => Command::Unconfirmed { epoch },
        20 => Command::NoTrace { epoch },
        21 => Command::TurnEnded { turn: None },
        22 => Command::StatusChanged {
            to: [Status::Busy, Status::Running, Status::Crashed][pick % 3],
            reason: stop::Reason::Other,
        },
        _ => Command::Drain {
            by: Drain::Requested,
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
            let proof = matches!(command, Command::Returned { .. });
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
                        prop_assert!(!state.unconfirmed());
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
