//! What the Controller tells a session about its worker, and what the library
//! and the superagent ask of it.

use matrix_session_rules::queue::Drain;
use matrix_session_rules::request::Request;
use matrix_session_rules::session::{
    Command, Context, Effect, Event, Facts, Identity, Input, Kind, New, Origin, Refusal, Release,
    Session, Stage, State, Text,
};
use matrix_session_rules::{Now, Outcome, Rules, Status, stop, trash};

type Decided = Result<Outcome<State, Event, Effect>, Refusal>;

const NOW: i64 = 1_000;
const DRAIN: Command = Command::Drain {
    by: Drain::Automatic,
    row: None,
    revive: false,
};

fn open() -> Facts {
    Facts {
        prompts_held: false,
        open: true,
        context: Context::Open,
        unread: false,
        known: Vec::new(),
    }
}

fn decide_at(state: &State, command: Command, now: i64) -> Decided {
    let facts = open();
    Session::decide(state, Input { facts, command }, Now::from_unix_ms(now))
}

fn decide(state: &State, command: Command) -> Decided {
    decide_at(state, command, NOW)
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

fn status(to: Status) -> Command {
    Command::StatusChanged {
        to,
        reason: stop::Reason::Other,
        by_restart: false,
    }
}

fn after(commands: impl IntoIterator<Item = Command>) -> State {
    let mut state = State::new(Identity::default(), Status::Running);
    for command in commands {
        state = decide(&state, command).unwrap().state;
    }
    state
}

fn sent(outcome: &Outcome<State, Event, Effect>) -> Vec<&str> {
    let ids = outcome.effects.iter().filter_map(|effect| match effect {
        Effect::Send { id, .. } => Some(id.as_str()),
        _ => None,
    });
    ids.collect()
}

fn reserve(operation: &str) -> Command {
    Command::Reserve {
        operation: operation.into(),
        changing: false,
        orchestrated: false,
        system: false,
        background: false,
    }
}

fn release(operation: &str, to: Release) -> Command {
    let operation = operation.into();
    Command::Release { operation, to }
}

/// The agent shows the item that is on its way.
fn shown(id: &str) -> Command {
    Command::Shown {
        cmid: id.to_owned(),
        origin: None,
    }
}

const fn trashed() -> Release {
    Release::Trash {
        at_ms: 5,
        with: None,
    }
}

/// H8 of the spec's conditions: the worker is faster than the Machine's word
/// that it has the prompt.
#[test]
fn a_turn_that_ends_before_its_acceptance_is_heard_frees_the_session() {
    let turn = || Some("t".to_owned());
    let ends: [&[Command]; 2] = [
        &[
            Command::TurnStarted { turn: "t".into() },
            Command::TurnEnded {
                turn: turn(),
                normal: true,
            },
        ],
        &[status(Status::Busy), status(Status::Crashed)],
    ];
    for end in ends {
        let mut state = after([submit("a"), submit("b")]);
        for command in end.iter().cloned() {
            let out = decide(&state, command).unwrap();
            assert_eq!(sent(&out), [""; 0]);
            state = out.state;
        }
        state = decide(&state, Command::Over { epoch: Some(1) })
            .unwrap()
            .state;
        // It may still turn out that the prompt never arrived.
        assert_eq!(state.sent.as_ref().unwrap().stage, Stage::Leaving);
        let running = state.status == Status::Running;
        let heard = decide(
            &state,
            Command::Delivered {
                epoch: 1,
                from_seq: None,
            },
        )
        .unwrap();
        assert!(heard.state.flight.free() && heard.state.unshown());
        assert_eq!(sent(&decide(&heard.state, DRAIN).unwrap()), [""; 0]);
        let next = decide(&heard.state, shown("a")).unwrap();
        assert_eq!(sent(&next), if running { vec!["b"] } else { vec![] });

        let back = Command::Returned {
            epoch: 1,
            keeps_request: false,
            passes: true,
            reason: None,
        };
        let back = decide(&state, back).unwrap().state;
        assert_eq!(back.queue.len(), 2);
        assert!(back.flight.free());
    }
}

#[test]
fn the_end_of_a_turn_does_not_confirm_an_uncertain_prompt() {
    let state = after([
        submit("a"),
        submit("b"),
        Command::Unconfirmed { epoch: 1 },
        Command::Over { epoch: Some(1) },
    ]);
    assert!(state.unconfirmed());
    assert_eq!(sent(&decide(&state, DRAIN).unwrap()), [""; 0]);
    // The evidence that it did arrive came late, and after its turn.
    let heard = decide(
        &state,
        Command::Delivered {
            epoch: 1,
            from_seq: None,
        },
    )
    .unwrap();
    let next = decide(&heard.state, shown("a")).unwrap();
    assert_eq!(sent(&next), ["b"]);
    // An end that belongs to an earlier prompt says nothing about this one.
    let late = Command::Over { epoch: Some(1) };
    assert_eq!(decide(&next.state, late), Err(Refusal::NotCurrent));
}

#[test]
fn a_prompt_that_the_worker_already_has_holds_the_queue() {
    let holds = after([Command::WorkerHoldsPrompt, submit("a")]);
    assert_eq!(holds.queue.len(), 1);
    let over = decide(&holds, Command::Over { epoch: None }).unwrap();
    assert_eq!(sent(&over), ["a"]);
    // It says nothing about a prompt of the session itself.
    let own = Command::Over { epoch: None };
    assert_eq!(decide(&over.state, own), Err(Refusal::NotCurrent));
}

/// Neither a request, which passes a pause, nor a prompt that was on its way when
/// the ledger was copied.
#[test]
fn a_session_that_a_person_left_to_its_actor_sends_nothing_before_they_resume() {
    let asked = Command::SendNow {
        id: "b".into(),
        by: Origin::Owner,
        command: Some("send b".into()),
    };
    let pause = Command::Pause { on: true };
    let old = after([pause, submit("b"), submit("c"), asked]);
    assert_eq!(old.sent.as_ref().unwrap().stage, Stage::Leaving);
    // What was asked for waits, because the prompt came back.
    let back = Command::Returned {
        epoch: old.sent.as_ref().unwrap().epoch,
        keeps_request: true,
        passes: true,
        reason: None,
    };
    let waits = decide(&old, back).unwrap().state;
    assert!(waits.sent.is_none() && waits.queue[0].request.is_some());
    for (before, stage) in [(&old, Some(Stage::Unconfirmed)), (&waits, None)] {
        let held = decide(before, Command::AfterHold).unwrap();
        assert_eq!(sent(&held), [""; 0]);
        let ended = Effect::CommandEnded {
            command: "send b".into(),
        };
        // The one on its way ended its request when it left.
        assert_eq!(held.effects.contains(&ended), stage.is_none());
        let held = held.state;
        assert_eq!(held.sent.as_ref().map(|sent| sent.stage), stage);
        assert!(held.paused && held.queue.iter().all(|item| item.request.is_none()));
        assert_eq!(decide(&held, Command::AfterHold).unwrap().state, held);
        for by in [Drain::Automatic, Drain::Retry, Drain::RepeatedRequest] {
            let drain = Command::Drain {
                by,
                row: None,
                revive: true,
            };
            assert_eq!(sent(&decide(&held, drain).unwrap()), [""; 0], "{by:?}");
        }
        let program = decide(&held, Command::Pause { on: false });
        assert_eq!(program, Err(Refusal::NeedsPerson));
        let resumed = decide(&held, Command::PersonResumes).unwrap();
        assert!(!resumed.state.is_paused());
        // The other one waits until its own prompt has an end.
        assert_eq!(sent(&resumed).len(), usize::from(stage.is_none()));
    }
}

/// Whatever asks: a request is only one of a person.
#[test]
fn only_a_person_sends_past_the_pause_of_a_settled_session() {
    let held = after([Command::AfterHold]);
    let mut held = decide(&held, submit("b")).unwrap().state;
    assert_eq!((held.queue.len(), held.sent.is_none()), (1, true));
    let programs = [
        Origin::Automation,
        Origin::Peer {
            from_session: "other".into(),
        },
        Origin::controller("schedule"),
        Origin::controller("superagent"),
    ];
    let first = |id: &str, by: &Origin| Command::SubmitFirst {
        new: new(id),
        origin: Some(by.clone()),
        by: by.clone(),
        now: true,
    };
    let send_now = |by: &Origin| Command::SendNow {
        id: "b".into(),
        by: by.clone(),
        command: None,
    };
    for by in &programs {
        let needs_person = Err(Refusal::NeedsPerson);
        assert_eq!(decide(&held, send_now(by)), needs_person, "{by:?}");
        assert_eq!(decide(&held, first("c", by)), needs_person, "{by:?}");
        let hold = Command::HoldDelivery {
            operation: "c-d".into(),
        };
        let interrupts = decide(&held, hold).unwrap().state;
        let replace = Command::ReplaceTurn {
            new: new("d"),
            by: by.clone(),
        };
        assert_eq!(decide(&interrupts, replace), needs_person, "{by:?}");
        let supervise = Command::Supervise {
            new: New {
                kind: Kind::Supervised,
                ..new("s")
            },
            by: by.clone(),
            pair: true,
        };
        assert_eq!(decide(&held, supervise), Err(Refusal::NotIdle), "{by:?}");
        let mut queued = submit("e");
        if let Command::Submit {
            by: sender, front, ..
        } = &mut queued
        {
            (*sender, *front) = (by.clone(), true);
        }
        assert_eq!(sent(&decide(&held, queued).unwrap()), [""; 0], "{by:?}");
        // A request that somebody left on the row is one of that sender.
        let mut asked = held.clone();
        asked.queue[0].by = Some(by.clone());
        asked.queue[0].request = Some(Request { command: None });
        let repeat = Command::Drain {
            by: Drain::RepeatedRequest,
            row: None,
            revive: true,
        };
        assert_eq!(sent(&decide(&asked, repeat).unwrap()), [""; 0], "{by:?}");
    }
    assert_eq!(
        sent(&decide(&held, send_now(&Origin::Owner)).unwrap()),
        ["b"]
    );
    assert_eq!(
        sent(&decide(&held, first("c", &Origin::Owner)).unwrap()),
        ["c"]
    );

    // An ordinary pause stays as it was.
    held.pause_reason = None;
    for by in &programs {
        assert_eq!(sent(&decide(&held, send_now(by)).unwrap()), ["b"], "{by:?}");
    }
    let resumed = decide(&held, Command::Pause { on: false }).unwrap();
    assert_eq!(sent(&resumed), ["b"]);
}

/// A later release may have more reasons, and an older one has none.
#[test]
fn an_unknown_reason_of_a_pause_waits_for_a_person_as_well() {
    let held = after([Command::AfterHold]);
    let mut stored = serde_json::to_value(&held).unwrap();
    assert_eq!(stored["pause_reason"], "may_have_been_sent");
    for unknown in [
        serde_json::json!("a later reason"),
        serde_json::json!({"new": [1, null]}),
        serde_json::json!(false),
    ] {
        stored["pause_reason"] = unknown.clone();
        let read: State = serde_json::from_value(stored.clone()).unwrap();
        assert!(read.is_paused());
        assert_eq!(serde_json::to_value(&read).unwrap(), stored, "it stays");
        for by in [Origin::Automation, Origin::controller("schedule")] {
            let first = Command::SubmitFirst {
                new: new("c"),
                origin: Some(by.clone()),
                by: by.clone(),
                now: true,
            };
            let refused = decide(&read, first).unwrap_err();
            assert_eq!(refused, Refusal::NeedsPerson, "{unknown}, {by:?}");
        }
        let refused = decide(&read, Command::Pause { on: false }).unwrap_err();
        assert_eq!(refused, Refusal::NeedsPerson, "{unknown}");
        let again = decide(&read, Command::AfterHold).unwrap().state;
        assert_eq!(again.pause_reason, read.pause_reason, "it stays");
        let resumed = decide(&read, Command::PersonResumes).unwrap().state;
        assert!(!resumed.is_paused() && resumed.pause_reason.is_none());
    }
    stored["pause_reason"] = "may_have_been_sent".into();
    assert_eq!(
        serde_json::from_value::<State>(stored.clone()).unwrap(),
        held
    );
    stored["paused"] = false.into();
    let read: State = serde_json::from_value(stored.clone()).unwrap();
    assert!(read.is_paused() && read.queue_facts().paused);
    stored["paused"] = true.into();
    stored.as_object_mut().unwrap().remove("pause_reason");
    let read: State = serde_json::from_value(stored).unwrap();
    assert!(read.paused && read.pause_reason.is_none());
    let before = after([Command::Pause { on: true }]);
    let before = serde_json::to_value(before).unwrap();
    assert!(
        before.get("pause_reason").is_none(),
        "nothing new is written"
    );
}

/// H3 and H17.
#[test]
fn a_session_reserved_for_the_trash_sends_nothing() {
    let paused = after([Command::Pause { on: true }, submit("a")]);
    let idle = Command::Release {
        operation: "none".into(),
        to: Release::GiveUp,
    };
    assert_eq!(decide(&paused, idle).unwrap().state, paused);
    let reserved = decide(&paused, reserve("o")).unwrap().state;
    let in_trash = decide(&reserved, release("o", trashed())).unwrap().state;
    let closing = decide(&paused, Command::Close { on: true }).unwrap().state;
    for held in [&reserved, &in_trash, &closing] {
        let resumed = decide(held, Command::Pause { on: false }).unwrap();
        assert_eq!(sent(&resumed), [""; 0]);
        for refused in [
            submit("b"),
            Command::SendNow {
                id: "a".into(),
                by: Origin::Owner,
                command: None,
            },
        ] {
            assert_eq!(decide(&resumed.state, refused), Err(Refusal::Trashed));
        }
        // What the Controller itself sends waits.
        let notice = Command::Submit {
            new: New {
                kind: Kind::Notice,
                ..new("n")
            },
            origin: Some(Origin::Automation),
            by: Origin::controller("managed_call"),
            front: false,
            managed: false,
        };
        let queued = decide(&resumed.state, notice).unwrap();
        assert_eq!((sent(&queued).len(), queued.state.queue.len()), (0, 2));
    }

    // The same operation hears the same. Another one waits for its end.
    assert_eq!(decide(&reserved, reserve("o")).unwrap().state, reserved);
    let busy = Refusal::Stays(trash::Refusal::Changing);
    assert_eq!(decide(&reserved, reserve("p")), Err(busy));
    let late = decide(&reserved, release("p", trashed())).unwrap();
    assert_eq!(late.state, reserved);

    for back in [decide(&reserved, release("o", Release::GiveUp)).unwrap(), {
        let again = decide(&in_trash, reserve("r")).unwrap().state;
        decide(&again, release("r", Release::Restore)).unwrap()
    }] {
        assert_eq!(sent(&back), [""; 0], "moving sends nothing by itself");
        let resumed = decide(&back.state, Command::Pause { on: false }).unwrap();
        assert_eq!(sent(&resumed), ["a"]);
    }
}

#[test]
fn a_session_that_works_cannot_be_reserved() {
    let working = Refusal::Stays(trash::Refusal::Working);
    let leaving = after([submit("a")]);
    let unconfirmed = after([submit("a"), Command::Unconfirmed { epoch: 1 }]);
    for state in [leaving, unconfirmed, after([status(Status::Busy)])] {
        assert_eq!(decide(&state, reserve("o")), Err(working));
    }
}

/// H18.
#[test]
fn a_timer_missed_in_the_trash_sends_nothing() {
    let schedule = |id: &str, at_ms| Command::ScheduleDraft {
        id: None,
        new: new(id),
        at_ms,
        delivery: matrix_session_rules::session::Delivery::Queue,
        by: Origin::Owner,
    };
    let due = |id: &str| Command::DraftDue {
        id: id.into(),
        at_ms: None,
    };
    let reserved = after([schedule("a", 2_000), schedule("b", 9_000), reserve("o")]);
    assert_eq!(decide_at(&reserved, due("a"), 2_000), Err(Refusal::Trashed));

    // The move was given up: what came due meanwhile is due now.
    let given_up = decide_at(&reserved, release("o", Release::GiveUp), 3_000).unwrap();
    let wake = Effect::Wake {
        id: "a".into(),
        at_ms: 2_000,
    };
    assert_eq!(given_up.effects, [wake]);

    let in_trash = decide(&reserved, release("o", trashed())).unwrap().state;
    let again = decide(&in_trash, reserve("r")).unwrap().state;
    let back = decide_at(&again, release("r", Release::Restore), 3_000).unwrap();
    assert_eq!(back.events, [Event::TimersMissed]);
    assert_eq!(back.effects, []);
    let ahead = |id: &str| {
        let draft = back.state.drafts.iter().find(|draft| draft.id == id);
        draft.unwrap().schedule.is_some()
    };
    assert_eq!((ahead("a"), ahead("b")), (false, true));
    let late = decide_at(&back.state, due("a"), 3_000).unwrap();
    assert_eq!((sent(&late).len(), late.state.drafts.len()), (0, 2));
}

/// H20.
#[test]
fn a_supervised_prompt_is_refused_unless_both_sessions_are_idle() {
    let supervise = |pair| Command::Supervise {
        new: new("s"),
        by: Origin::controller("superagent"),
        pair,
    };
    let idle = after([]);
    let leaves = decide(&idle, supervise(true)).unwrap();
    assert_eq!(sent(&leaves), ["s"]);
    assert_eq!(decide(&idle, supervise(false)), Err(Refusal::NotIdle));
    let quiet = |more: &[Command]| {
        let mut state = idle.clone();
        for command in more {
            state = decide(&state, command.clone()).unwrap().state;
        }
        state
    };
    for (busy, refusal) in [
        (quiet(&[Command::Pause { on: true }]), Refusal::NotIdle),
        (quiet(&[status(Status::Exited)]), Refusal::NotIdle),
        (quiet(&[status(Status::Crashed)]), Refusal::NotIdle),
        (quiet(&[submit("a")]), Refusal::NotIdle),
        (quiet(&[reserve("o")]), Refusal::Trashed),
        (quiet(&[Command::Close { on: true }]), Refusal::Trashed),
        (leaves.state.clone(), Refusal::IdInUse),
    ] {
        assert_eq!(decide(&busy, supervise(true)), Err(refusal));
    }
    let waits = after([status(Status::Exited), submit("a"), status(Status::Running)]);
    assert_eq!(decide(&waits, supervise(true)), Err(Refusal::NotIdle));
    for facts in [
        Facts {
            prompts_held: false,
            open: false,
            ..open()
        },
        Facts {
            prompts_held: false,
            unread: true,
            ..open()
        },
        Facts {
            prompts_held: false,
            context: Context::Held { except: None },
            ..open()
        },
    ] {
        let command = supervise(true);
        let decided = Session::decide(&idle, Input { facts, command }, Now::from_unix_ms(NOW));
        assert_eq!(decided, Err(Refusal::NotIdle));
    }

    // It comes back into no queue, and nobody finds it as a draft.
    let gone = [
        decide(
            &leaves.state,
            Command::Returned {
                epoch: 1,
                keeps_request: true,
                passes: true,
                reason: None,
            },
        ),
        decide(
            &decide(&leaves.state, Command::Unconfirmed { epoch: 1 })
                .unwrap()
                .state,
            Command::NoTrace {
                epoch: 1,
                own: vec!["c-s".into()],
                absent: vec!["c-s".into()],
            },
        ),
    ];
    for gone in gone {
        let gone = gone.unwrap();
        assert_eq!(gone.effects, [Effect::Drop { id: "s".into() }]);
        let state = gone.state;
        assert!(state.queue.is_empty() && state.drafts.is_empty() && state.flight.free());
    }
}

/// The Hub keeps an earlier failure on record while new credentials load.
#[test]
fn a_reload_of_credentials_forgets_neither_a_failure_nor_a_stop() {
    let failed = after([status(Status::Busy), status(Status::Crashed)]);
    let reloading = decide(&failed, Command::Reloading).unwrap().state;
    assert_eq!(reloading.status, Status::Starting);
    assert_eq!(reloading.stop, failed.stop);
    assert!(reloading.stop.failed);
}
