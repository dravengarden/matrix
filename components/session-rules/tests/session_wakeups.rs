//! The wakeup that the agent asked for. That it behaves like that of the Hub is
//! what `session_actor_tests` compares; here is what that comparison leaves out.

use matrix_session_rules::request::NOT_STORED;
use matrix_session_rules::schedule::MAX_UNATTENDED;
use matrix_session_rules::session::{
    Asked, Command, Context, Effect, Event, Facts, Identity, Input, Item, Kind, New, Origin,
    Refusal, Release, Session, State, Text,
};
use matrix_session_rules::{Now, Outcome, Rules, Status, trash};

const AT: i64 = 2_000;

type Decided = Result<Outcome<State, Event, Effect>, Refusal>;

fn decide_in(state: &State, context: Context, known: &[&str], command: Command) -> Decided {
    let facts = Facts {
        prompts_held: false,
        open: true,
        context,
        unread: false,
        known: known.iter().map(ToString::to_string).collect(),
    };
    Session::decide(state, Input { facts, command }, Now::from_unix_ms(AT))
}

fn decide(state: &State, command: Command) -> Outcome<State, Event, Effect> {
    decide_in(state, Context::Open, &[], command).unwrap()
}

fn arm(id: &str, at_ms: i64) -> Command {
    let id = id.to_owned();
    let asked = None;
    Command::ArmWakeup { id, at_ms, asked }
}

fn asked(id: &str, epoch: &str, seq: u64) -> Command {
    Command::ArmWakeup {
        id: id.to_owned(),
        at_ms: AT,
        asked: Some(Asked {
            epoch: epoch.to_owned(),
            seq,
        }),
    }
}

fn due(id: &str, at_ms: i64) -> Command {
    Command::WakeupDue {
        id: id.to_owned(),
        at_ms,
        cmid: format!("wake-{at_ms}"),
    }
}

fn session(identity: Identity) -> State {
    decide(&State::new(identity, Status::Running), arm("w", AT)).state
}

fn drops(out: &Outcome<State, Event, Effect>) -> bool {
    out.effects == [Effect::Drop { id: "w".into() }]
}

#[test]
fn the_latest_wakeup_replaces_the_one_before_and_its_text() {
    let first = session(Identity::default());
    let next = decide(&first, arm("x", AT + 1));
    let id = "x".to_owned();
    let effects = [
        Effect::Drop { id: "w".into() },
        Effect::Put { id },
        Effect::WakeUp { at_ms: AT + 1 },
    ];
    assert_eq!(next.effects, effects);
    // The wake of the older one comes all the same.
    let stale = decide(&next.state, due("w", AT));
    assert_eq!((stale.state, stale.effects.len()), (next.state, 0));
}

#[test]
fn a_wakeup_sends_its_text_once_under_its_own_message_id() {
    let held = session(Identity::default());
    let fired = decide(&held, due("w", AT));
    assert!(matches!(&fired.effects[..], [Effect::Send { id, cmid, .. }]
            if id == "w" && cmid.as_deref() == Some("wake-2000")));
    let item = &fired.state.sent.as_ref().unwrap().item;
    assert_eq!(item.kind, Kind::Timer);
    assert_eq!(
        (fired.state.wakeup.as_ref(), fired.state.unattended),
        (None, 1)
    );
    let again = decide(&fired.state, due("w", AT));
    assert_eq!((again.state, again.effects.len()), (fired.state, 0));

    // The prompt left before a crash, and the wakeup is still on record.
    let known = decide_in(&held, Context::Open, &["wake-2000"], due("w", AT)).unwrap();
    assert!(drops(&known));
    let cmid = "wake-2000".to_owned();
    assert_eq!(known.events, [Event::Duplicate { cmid }]);
}

#[test]
fn a_loop_that_no_person_sees_ends() {
    let mut held = session(Identity::default());
    held.unattended = MAX_UNATTENDED;
    let over = decide(&held, due("w", AT));
    assert!(drops(&over));
    assert_eq!(over.state.wakeup, None);
    let seen = decide(&held, Command::HumanTurn).state;
    assert_eq!(decide(&seen, due("w", AT)).state.unattended, 1);
}

#[test]
fn a_conversation_that_another_controller_owns_is_not_woken() {
    for (managed, automated) in [(true, false), (false, true)] {
        let identity = Identity {
            managed,
            automated,
            ..Identity::default()
        };
        assert!(drops(&decide(&session(identity), due("w", AT))));
    }
}

#[test]
fn a_wakeup_of_an_agent_that_wakes_itself_ends_without_a_prompt() {
    let retire = |id: &str| Command::RetireWakeup {
        id: id.to_owned(),
        at_ms: AT,
    };
    let held = session(Identity::default());
    let out = decide(&held, retire("w"));
    assert!(drops(&out));
    assert_eq!(out.events, [Event::WakeupRetired]);
    assert_eq!((out.state.wakeup, out.state.unattended), (None, 0));
    assert!(out.state.queue.is_empty() && out.state.drafts.is_empty());
    // It is another one, or the other session's to settle.
    let other = decide(&held, retire("x"));
    let taken = decide_in(&held, Context::TakenOver, &[], retire("w")).unwrap();
    for out in [other, taken] {
        assert_eq!((&out.state, out.events.len()), (&held, 0));
    }
}

#[test]
fn a_session_that_was_taken_over_keeps_the_wakeup_for_the_other_one() {
    let held = session(Identity::default());
    let out = decide_in(&held, Context::TakenOver, &[], due("w", AT)).unwrap();
    assert_eq!((out.state, out.effects.len()), (held, 0));
}

#[test]
fn a_session_in_the_trash_is_not_woken_and_a_missed_wakeup_becomes_a_draft() {
    let reserve = |operation: &str| Command::Reserve {
        operation: operation.to_owned(),
        changing: false,
        orchestrated: false,
        system: false,
        background: false,
    };
    let release = |operation: &str, to| Command::Release {
        operation: operation.to_owned(),
        to,
    };
    let trashed = Release::Trash {
        at_ms: 1,
        with: None,
    };
    let held = session(Identity::default());
    let reserved = decide(&held, reserve("a")).state;
    let gone = decide(&reserved, release("a", trashed)).state;
    let refused = decide_in(&gone, Context::Open, &[], arm("x", AT));
    assert_eq!(refused, Err(Refusal::Trashed));
    let woken = decide(&gone, due("w", AT));
    assert_eq!((woken.state, woken.effects.len()), (gone.clone(), 0));

    let back = decide(&gone, reserve("b")).state;
    let back = decide(&back, release("b", Release::Restore));
    assert_eq!(back.events, [Event::TimersMissed]);
    assert_eq!((back.state.wakeup, back.effects.len()), (None, 0));
    let draft = &back.state.drafts[0];
    assert_eq!((draft.id.as_str(), draft.kind), ("w", Kind::Prompt));
    assert_eq!((draft.cmid.as_ref(), draft.schedule.as_ref()), (None, None));
}

/// The Hub keeps the mark, and the state of the actor may be older than a restore.
#[test]
fn what_came_due_in_the_trash_waits_for_a_person_also_after_an_unseen_restore() {
    let there = trash::State {
        trashed: Some(trash::Trashed {
            at_ms: 1,
            with: None,
        }),
        ..trash::State::default()
    };
    let mut held = session(Identity::default());
    held.in_trash(trash::State::default());
    assert!(!held.restored);
    held.in_trash(there);
    assert!(!held.restored);
    held.in_trash(trash::State::default());
    held.in_trash(trash::State::default());
    assert!(held.restored);
    let kept = decide(&held, Command::KeepMissed);
    assert_eq!(kept.events, [Event::TimersMissed]);
    assert!(kept.effects.is_empty() && !kept.state.restored);
    assert_eq!(
        (kept.state.wakeup.as_ref(), kept.state.drafts.len()),
        (None, 1)
    );
    let again = decide(&kept.state, Command::KeepMissed);
    assert_eq!((again.state, again.events.len()), (kept.state, 0));
    // One that is still ahead stays.
    let ahead = decide(&held, arm("x", AT + 60_000)).state;
    let kept = decide(&ahead, Command::KeepMissed);
    assert!(kept.state.wakeup.is_some() && kept.state.drafts.is_empty());
}

/// The mark came after the decision, and before the prompt left.
#[test]
fn a_prompt_of_a_timer_that_comes_back_in_the_trash_becomes_a_draft() {
    let returned = Command::Returned {
        epoch: 1,
        keeps_request: false,
        passes: false,
        reason: None,
    };
    let mut fired = decide(&session(Identity::default()), due("w", AT)).state;
    fired.trash.trashed = Some(trash::Trashed {
        at_ms: 1,
        with: None,
    });
    let back = decide(&fired, returned);
    assert!(back.effects.is_empty() && back.state.queue.is_empty());
    assert!(back.events.contains(&Event::TimersMissed));
    let draft = &back.state.drafts[0];
    assert_eq!((draft.id.as_str(), draft.kind), ("w", Kind::Prompt));
}

/// The author changes, and the message ID does not.
#[test]
fn an_edited_wakeup_keeps_its_message_id() {
    let paused = decide(&session(Identity::default()), Command::Pause { on: true }).state;
    let queued = decide(&paused, due("w", AT)).state;
    let edit = Command::EditQueued {
        id: "w".into(),
        text: Text::Given,
        by: Origin::Owner,
    };
    let edited = decide(&queued, edit).state;
    let row = &edited.queue[0];
    assert_eq!(
        (row.cmid.as_deref(), row.kind),
        (Some("wake-2000"), Kind::Timer)
    );
    assert_eq!(row.origin, Some(Origin::Owner));
}

/// Of the lasting refusals only this one says why the prompt stays. It sends nothing.
#[test]
fn a_prompt_that_was_not_recorded_keeps_its_reason() {
    let fired = decide(&session(Identity::default()), due("w", AT)).state;
    for (reason, kept) in [(NOT_STORED, Some(NOT_STORED)), ("no such model", None)] {
        let returned = Command::Returned {
            epoch: 1,
            keeps_request: true,
            passes: false,
            reason: Some(reason.into()),
        };
        let back = decide(&fired, returned);
        let head = back.state.returned_head().unwrap();
        assert_eq!((head.passes, head.reason.as_deref()), (false, kept));
        assert!(back.effects.is_empty());
    }
}

/// A worker repeats a request that nobody acknowledged, also after the wakeup
/// that it asked for has been sent.
#[test]
fn a_repeated_request_arms_no_second_wakeup() {
    let new = State::new(Identity::default(), Status::Running);
    let armed = decide(&new, asked("w", "one", 7)).state;
    let again = decide(&armed, asked("x", "one", 7));
    assert_eq!((again.state, again.effects.len()), (armed.clone(), 0));

    let sent = decide(&armed, due("w", AT)).state;
    assert_eq!(sent.wakeup, None);
    let again = decide(&sent, asked("x", "one", 7));
    assert_eq!((again.state, again.effects.len()), (sent.clone(), 0));

    // A later request of this worker counts, and so does one of the next worker.
    for next in [asked("x", "one", 8), asked("x", "two", 1)] {
        let wakeup = decide(&sent, next).state.wakeup.unwrap();
        assert_eq!(wakeup.id, "x");
    }
}

fn submit(id: &str, kind: Kind, by: Origin) -> Command {
    Command::Submit {
        new: New {
            id: id.into(),
            cmid: Some(id.into()),
            kind,
            text: Text::Given,
        },
        origin: Some(by.clone()),
        by,
        front: false,
        managed: false,
    }
}

/// A prompt of every kind waits, and the session goes to the Trash.
fn trashed_with_a_queue() -> State {
    let mut held = State::new(Identity::default(), Status::Running);
    held.paused = true;
    let peer = Origin::Peer {
        from_session: "other".into(),
    };
    for (id, kind, by) in [
        ("peer", Kind::Prompt, peer),
        ("typed", Kind::Prompt, Origin::Owner),
        ("timer", Kind::Timer, Origin::Owner),
    ] {
        held = decide(&held, submit(id, kind, by)).state;
    }
    held = decide(&held, arm("w", AT)).state;
    held = decide(&held, due("w", AT)).state;
    assert_eq!((held.queue.len(), held.drafts.len()), (4, 0));
    held.in_trash(trash::State {
        trashed: Some(trash::Trashed {
            at_ms: 1,
            with: None,
        }),
        ..trash::State::default()
    });
    let told = decide(&held, Command::KeepMissed);
    assert_eq!(told.state.queue.len(), 4, "the Trash itself moves nothing");
    told.state
}

/// They came due, or arrived, before the Trash. After the restore only the prompt of a
/// person may leave, whatever the actor hears first.
#[test]
fn a_restore_leaves_no_automatic_prompt_in_the_queue() {
    let ids = |items: &[Item]| items.iter().map(|item| item.id.clone()).collect::<Vec<_>>();
    let resume = Command::Pause { on: false };
    for first in [Command::KeepMissed, resume.clone()] {
        let mut back = trashed_with_a_queue();
        back.in_trash(trash::State::default());
        assert!(back.restored);
        let out = decide(&back, first);
        assert!(out.events.contains(&Event::AutomaticKept));
        assert!(!out.state.restored);
        assert_eq!(ids(&out.state.drafts), ["peer", "timer", "w"]);
        let next = decide(&out.state, resume.clone()).state;
        let left = next.sent.map(|sent| sent.item.id);
        assert_eq!(left.as_deref(), Some("typed"));
        assert!(next.queue.is_empty());
    }
}
