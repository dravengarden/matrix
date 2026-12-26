//! Everything that changes a queue of the Hub, called for the session of an
//! actor: nothing may change, and nothing may leave.
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::Path;

use super::*;
use crate::prompt_origin::{DeliveryOrigin, RequestCaller};

const S: &str = "s";
const OTHER: &str = "other";
const BY: &RequestCaller = &RequestCaller::Person;

/// Calls the function it names, or reaches it through one that clients use. `turn` is the moment from which the session is
/// an actor's; what the call needs from the Hub comes before it.
struct Case {
    name: &'static str,
    act: fn(&Hub, turn: &dyn Fn()) -> String,
}

fn show(value: impl std::fmt::Debug) -> String {
    format!("{value:?}")
}

fn text() -> (String, Vec<serde_json::Value>) {
    ("new".to_owned(), Vec::new())
}

fn cmid() -> Option<String> {
    Some("new-c".to_owned())
}

fn order(ids: [&str; 2]) -> Vec<String> {
    ids.map(str::to_owned).to_vec()
}

fn steer(hub: &Hub) -> Result<(), &'static str> {
    let (kind, id) = (SteerSourceKind::Queued, "q2".to_owned());
    hub.reserve_steer_source(S, "op", &SteerSource { kind, id }, "q2", &[])
}

/// A case whose whole call comes after the turn.
macro_rules! case {
    ($name:literal, $act:expr) => {
        Case {
            name: $name,
            act: |hub, turn| {
                turn();
                let act: fn(&Hub) -> _ = $act;
                show(act(hub))
            },
        }
    };
}

#[rustfmt::skip]
const CASES: &[Case] = &[
    case!("pause_or_resume", |hub| hub.set_paused(S, true)),
    case!("publish_delivery_hold", |hub| hub.publish_delivery_hold(S, Some("op".into()))),
    Case { name: "dispatch_interrupt_once", act: |hub, turn| {
        hub.publish_delivery_hold(S, Some("op".into()));
        turn();
        show(hub.dispatch_interrupt_once(S, "op", text().0, vec![], BY))
    } },
    case!("drain_head_inner", |hub| hub.drain_now(S, BY)),
    case!("remove_queued", |hub| hub.remove_queued(S, "q1")),
    case!("remove_queued_by_cmid", |hub| hub.remove_queued_by_cmid(S, "q1-c")),
    case!("edit_queued", |hub| hub.edit_queued(S, "q1", text().0, vec![], BY)),
    case!("clear_queue", |hub| hub.clear_queue(S)),
    case!("promote_queued", |hub| hub.promote_queued(S, "q2", BY)),
    case!("queued_to_draft", |hub| hub.queued_to_draft(S, "q1", BY)),
    case!("reserve_steer_source", |hub| steer(hub)),
    Case { name: "commit_steer_reservation", act: |hub, turn| {
        steer(hub).unwrap();
        turn();
        hub.commit_steer_reservation(S, "op");
        String::new()
    } },
    Case { name: "release_steer_reservation", act: |hub, turn| {
        steer(hub).unwrap();
        turn();
        hub.release_steer_reservation(S, "op");
        String::new()
    } },
    case!("set_queue_editing_with_token", |hub| hub.set_queue_editing(S, Some("q1".into()))),
    Case { name: "release_queue_editing_if_epoch", act: |hub, turn| {
        let epoch = hub.set_queue_editing(S, Some("q1".into()));
        turn();
        show(hub.release_queue_editing_if_epoch(S, "q1", epoch))
    } },
    case!("reorder_queue_by", |hub| hub.reorder_queue(S, &order(["q2", "q1"]))),
    case!("reorder_drafts", |hub| hub.reorder_drafts(S, &order(["d2", "d1"]))),
    case!("with_restored_draft", |hub| hub.hold_restored_draft(S, "d2-c")),
    case!("reserve_draft_for_transfer", |hub| hub.reserve_draft_for_transfer(S, "d2").map(|row| row.is_some())),
    case!("stage_atomic_draft_removal", |hub| hub.stage_atomic_draft_removal(S, "d2").map(|staged| staged.0)),
    case!("stage_atomic_draft_restore", |hub| {
        let staged = hub.stage_atomic_draft_restore(S, text().0, vec![], "new-c".into(), None, false);
        staged.map(|staged| staged.1)
    }),
    Case { name: "snapshot_for_staged_transfer", act: |hub, turn| {
        let staged = hub.stage_atomic_draft_removal(S, "d2").unwrap();
        turn();
        show(hub.snapshot_for_staged_transfer(&staged.2))
    } },
    case!("add_draft_with_origin", |hub| hub.add_draft(S, text().0, vec![], cmid(), BY)),
    case!("schedule_draft", |hub| {
        hub.schedule_draft(S, None, cmid(), text().0, vec![], i64::MAX, Delivery::Back, BY)
    }),
    case!("unschedule_draft", |hub| hub.unschedule_draft(S, "d1")),
    case!("fire_scheduled_draft_at", |hub| hub.fire_scheduled_draft_at(S, "d1", None)),
    case!("edit_draft", |hub| hub.edit_draft(S, "d2", text().0, vec![], BY)),
    case!("remove_draft_if_unchanged", |hub| hub.remove_draft_if_unchanged(S, "d2", "d2", &[])),
    case!("remove_draft", |hub| hub.remove_draft(S, "d2")),
    case!("move_draft", |hub| futures::FutureExt::now_or_never(hub.move_draft(S, "d2", OTHER, BY)).unwrap()),
    case!("clear_drafts", |hub| hub.clear_drafts(S)),
    case!("reserve_recovery_draft_activation", |hub| {
        hub.reserve_recovery_draft_activation(S, "recovery-r", "new-c").map(drop)
    }),
    case!("activate_draft_with_front", |hub| hub.activate_draft(S, "d2", cmid(), BY)),
    case!("activate_all_drafts", |hub| hub.activate_all_drafts(S, BY)),
    case!("hold_queued", |hub| hub.hold_queued(S, "q2", BY, Some("op"), "full")),
    case!("retry_turn", |hub| hub.retry_turn(S, BY, None)),
    case!("force_submit_with_provenance", |hub| {
        hub.force_submit_admission(S, text().0, vec![], cmid(), true, BY)
    }),
    case!("submit_inner", |hub| hub.submit(S, text().0, vec![], cmid(), BY)),
    Case { name: "wake_queued_call_notice", act: |hub, turn| {
        hub.set_status(S, Status::Exited, None);
        turn();
        show(hub.wake_queued_call_notice(S, "q1-c"))
    } },
    case!("queue_durable_peer_notice", |hub| {
        hub.queue_durable_peer_notice(S, None, "new-c", "new").is_some()
    }),
    case!("withdraw_queued_by_cmid", |hub| hub.withdraw_queued_by_cmid(S, "q1-c")),
    case!("validate_recovery_draft_for_wrap_up", |hub| {
        hub.validate_recovery_draft_for_wrap_up(S, "recovery-r", None)
    }),
    case!("wrap_up_queued_row", |hub| hub.wrap_up_queued_row(S, "q2", BY, None)),
    case!("activate_draft_wrap_up", |hub| hub.activate_draft_wrap_up(S, "d2", cmid(), BY, None)),
    case!("front_submit_with_outcome", |hub| {
        hub.front_submit_with_outcome(S, text().0, vec![], cmid(), BY)
    }),
];

fn row(id: &str, schedule: Option<DraftSchedule>) -> QueuedMessage {
    QueuedMessage {
        id: id.to_owned(),
        text: id.to_owned(),
        content: Vec::new(),
        cmid: Some(format!("{id}-c")),
        schedule,
        origin: Some(DeliveryOrigin::Owner),
        initiator: None,
        explicit: None,
    }
}

/// Everything of the Hub's own that a prompt could wait in or leave from.
fn own_rows(hub: &Hub, session: &str) -> String {
    let sessions = hub.inner.sessions.lock();
    let s = sessions.get(session).unwrap();
    let mut held: Vec<_> = s.reserved_recovery_cmids.iter().collect();
    held.sort();
    show((
        (&s.queue, &s.drafts, s.meta.paused, &s.delivery_hold),
        (&s.editing, &s.editing_token, s.editing_epoch),
        (&s.deferred_scheduled_drafts, &s.steer_reservations, held),
        (s.in_flight, s.in_flight_epoch, &s.meta.resource_wait),
        s.activating_recovery_drafts.contains("d2")
            || s.activating_recovery_drafts.contains("recovery-r"),
    ))
}

struct Outcome {
    before: String,
    after: String,
    answer: String,
    sent: usize,
}

/// The rows stand in the Hub in both cases, as if somebody had left them there:
/// a call that does not refuse then has something to change.
fn run(case: &Case, actor: bool) -> Outcome {
    // A notice is queued only with its write to the Store.
    let (sink, _writes) = StoreSink::channel(16, Arc::default());
    // The synchronous control for a draft move completes in memory.
    let hub = Hub::with_store((case.name != "move_draft").then_some(sink));
    let (tx, mut rx) = mpsc::channel(8);
    hub.set_dispatch_tx(tx);
    for session in [S, OTHER] {
        hub.create_local_session(
            session.to_owned(),
            "antigravity".to_owned(),
            "/tmp".to_owned(),
            "t".to_owned(),
            SessionOrigin::Web,
            false,
        );
        hub.set_status(session, Status::Running, None);
    }
    {
        let due = DraftSchedule {
            fire_at_ms: 1,
            scheduled_by: None,
            delivery: Delivery::Back,
        };
        let mut sessions = hub.inner.sessions.lock();
        let s = sessions.get_mut(S).unwrap();
        s.queue = vec![row("q1", None), row("q2", None)];
        s.drafts = vec![row("d1", Some(due)), row("d2", None)];
        s.drafts.push(row("recovery-r", None));
    }
    let rows = |hub: &Hub| [S, OTHER].map(|session| own_rows(hub, session)).join("\n");
    let before = RefCell::new(None);
    let turn = || {
        if actor {
            hub.show_actor(S, Some(ActorView::default()));
        }
        before.replace(Some(rows(&hub)));
    };
    let answer = (case.act)(&hub, &turn);
    let after = rows(&hub);
    let before = before.take().expect("the case takes its turn");
    let mut sent = 0;
    while rx.try_recv().is_ok() {
        sent += 1;
    }
    Outcome {
        before,
        after,
        answer,
        sent,
    }
}

#[tokio::test]
async fn no_command_of_the_hub_touches_the_rows_of_an_actors_session() {
    let mut wrong = Vec::new();
    for case in CASES {
        let actor = run(case, true);
        if actor.before != actor.after || actor.sent > 0 {
            wrong.push(format!("{} works past the actor", case.name));
        }
        // The same call does something in a session of the Hub, or this would
        // show nothing.
        let own = run(case, false);
        if own.before == own.after && own.sent == 0 && own.answer == actor.answer {
            wrong.push(format!("{} does nothing here: {}", case.name, own.answer));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[derive(Clone, Default)]
struct Lines(std::sync::Arc<parking_lot::Mutex<Vec<u8>>>);

impl std::io::Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A status changes many times in a turn, and the log is for what somebody asked.
#[tokio::test]
async fn only_a_change_that_was_asked_for_or_a_row_left_behind_is_logged() {
    let hub = Hub::new();
    let (tx, mut rx) = mpsc::channel(8);
    hub.set_dispatch_tx(tx);
    hub.create_local_session(
        S.to_owned(),
        "codex".to_owned(),
        "/tmp".to_owned(),
        "t".to_owned(),
        SessionOrigin::Web,
        false,
    );
    hub.show_actor(S, Some(ActorView::default()));
    let logged = |act: &dyn Fn()| {
        let lines = Lines::default();
        let writer = lines.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, act);
        let log = String::from_utf8(lines.0.lock().clone()).unwrap();
        log.matches("refused a change of the Hub's queue").count()
    };
    let turn = || {
        for status in [
            Status::Starting,
            Status::Running,
            Status::Busy,
            Status::Running,
        ] {
            hub.set_status(S, status, None);
        }
    };
    assert_eq!(logged(&turn), 0);
    assert_eq!(logged(&|| hub.drain_now(S, BY)), 1);
    assert_eq!(logged(&|| hub.clear_queue(S)), 1);
    (hub.inner.sessions.lock().get_mut(S).unwrap().queue).push(row("q1", None));
    assert!(logged(&turn) > 0);
    assert!(rx.try_recv().is_err());
}

/// A function that refuses an actor's session has a case above.
#[test]
fn every_function_that_refuses_is_called_here() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![root.join("src/core.rs")];
    let mut folders = vec![root.join("src/core")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if !path.ends_with("hub_actor_rows_tests.rs") {
                files.push(path);
            }
        }
    }
    let mut refuse = BTreeSet::new();
    for file in files {
        let mut current = String::new();
        for line in std::fs::read_to_string(&file).unwrap().lines() {
            if let Some((_, rest)) = line.split_once("fn ") {
                let end = rest.find(['(', '<']).unwrap_or(rest.len());
                rest[..end].clone_into(&mut current);
            } else if line.contains("self.refuses_actor(") {
                refuse.insert(current.clone());
            }
        }
    }
    let called: BTreeSet<_> = (CASES.iter()).map(|case| case.name.to_owned()).collect();
    assert_eq!(refuse, called);
}
