use std::time::Duration;

use super::*;
use crate::prompt_origin::RequestCaller;
use crate::{model::TriggerSessionMeta, session_folders::FolderActor};

const S: &str = "s";
const CMID: &str = "c";

fn session(status: Status) -> (Hub, mpsc::Receiver<DispatchReq>) {
    let hub = Hub::new();
    let (tx, rx) = mpsc::channel(8);
    hub.set_dispatch_tx(tx);
    hub.create_local_session(
        S.to_owned(),
        "codex".to_owned(),
        "/tmp".to_owned(),
        "t".to_owned(),
        SessionOrigin::Web,
        false,
    );
    hub.set_status(S, status, None);
    hub.set_session_trigger(
        S,
        Some(TriggerSessionMeta {
            kind: "alert".to_owned(),
            source: "monitor".to_owned(),
            correlation_key: None,
            outcome: "done".to_owned(),
            settled_at_ms: Some(1),
            auto_trash_at_ms: Some(2),
        }),
    );
    (hub, rx)
}

fn submit(hub: &Hub) {
    let cmid = Some(CMID.to_owned());
    hub.submit(S, "text".into(), Vec::new(), cmid, &RequestCaller::Person);
}

/// What each reader makes of the session.
fn readers(hub: &Hub) -> Vec<(&'static str, String)> {
    let show = |value: &dyn std::fmt::Debug| format!("{value:?}");
    let info = hub.session_info(S).unwrap();
    let row = hub.session_row(S).unwrap();
    let list = hub.session_list().remove(0);
    let idle = Duration::ZERO;
    let policy = hub.rollover_policy_epoch();
    let hibernates = hub.admit_idle_hibernation(S, idle, None, policy, None);
    let sweeps = hub.admit_dispatch_rollover_hibernation(S, idle, 0, policy, None);
    let owner = FolderActor::local();
    let trash = hub.reserve_trash_items(&owner, &[], &[S.to_owned()], 3);
    let mut seen = vec![
        ("prompts", show(&info.queue_count)),
        ("drafts", show(&info.drafts_count)),
        ("paused", show(&(info.meta.paused, row.paused, list.paused))),
        (
            "schedule",
            show(&(row.next_schedule_ms, list.next_schedule_ms)),
        ),
        ("schedules", show(&hub.pending_scheduled_drafts(S))),
        ("in flight", show(&hub.session_has_in_flight_prompt(S))),
        ("pending", show(&hub.session_has_pending_prompt_or_queue(S))),
        ("call", show(&hub.managed_turn(S, 0).unwrap().prompted)),
        ("expired", show(&hub.expired_trigger_sessions(9))),
        ("hibernates", show(&hibernates)),
        ("before a prompt", show(&sweeps)),
        ("trash", show(&trash.map(drop))),
        ("queued", show(&hub.has_queued_cmid(S, CMID))),
        ("no trace", show(&hub.has_no_trace_of(S, CMID))),
        ("progress", show(&hub.prompt_progress(S, CMID))),
        ("arrived", show(&hub.is_delivery_proven_in_hub(S, CMID))),
        ("parked", show(&hub.is_cmid_parked_or_fenced(S, CMID))),
        ("hint", show(&hub.wrap_up_hint_blocked(S))),
    ];
    let edit = hub.begin_context_edit(S, true).map(drop);
    seen.push(("context edit", show(&edit)));
    seen
}

/// Each reader sees of an actor's session what it sees of one whose queue the
/// Hub has in the same state.
#[test]
fn nobody_takes_the_session_of_an_actor_for_idle() {
    type Do = fn(&Hub);
    let view = ActorView::default;
    let queue = || vec![Some(CMID.to_owned())];
    let cases: [(&str, Do, ActorView); 6] = [
        ("idle", |_| {}, view()),
        (
            "paused",
            |hub| hub.set_paused(S, true),
            ActorView {
                paused: true,
                ..view()
            },
        ),
        (
            "a prompt waits",
            |hub| {
                hub.set_paused(S, true);
                submit(hub);
            },
            ActorView {
                queue: queue(),
                paused: true,
                ..view()
            },
        ),
        (
            "a prompt leaves",
            submit,
            ActorView {
                leaving: true,
                sent: Some(CMID.to_owned()),
                ..view()
            },
        ),
        (
            "a draft",
            |hub| {
                let cmid = Some(CMID.to_owned());
                hub.add_draft(S, "text".into(), Vec::new(), cmid, &RequestCaller::Person);
            },
            ActorView {
                drafts: queue(),
                ..view()
            },
        ),
        (
            "a timer",
            |hub| {
                let (text, cmid) = ("text".to_owned(), Some(CMID.to_owned()));
                let (at, by) = (i64::MAX, &RequestCaller::Person);
                hub.schedule_draft(S, None, cmid, text, Vec::new(), at, Delivery::Back, by);
            },
            ActorView {
                drafts: queue(),
                schedules: vec![i64::MAX],
                scheduled: vec![CMID.to_owned()],
                ..view()
            },
        ),
    ];
    for status in [Status::Running, Status::Exited] {
        for (case, act, view) in &cases {
            let ((own, _own), (actor, _actor)) = (session(status), session(status));
            act(&own);
            actor.show_actor(S, Some(view.clone()));
            assert_eq!(readers(&actor), readers(&own), "{status:?}: {case}");
            // Not even an idle one: the last commit would write what the actor has.
            let refused = actor.reserve_agent_advance(S, "op").unwrap_err();
            assert_eq!(refused, ACTOR_REFUSAL);
            assert!(!actor.agent_advance_reserved(S));
        }
    }
}

#[test]
fn a_session_whose_actor_nobody_has_read_is_busy_and_paused() {
    let (hub, _rx) = session(Status::Exited);
    assert_eq!(hub.expired_trigger_sessions(9), [S]);
    hub.show_actor(S, None);
    let info = hub.session_info(S).unwrap();
    assert_eq!((info.queue_count, info.meta.paused), (1, true));
    assert!(hub.session_has_in_flight_prompt(S) && hub.session_has_pending_prompt_or_queue(S));
    assert!(hub.expired_trigger_sessions(9).is_empty());
    assert!(!hub.has_no_trace_of(S, CMID));
    assert!(!hub.is_delivery_proven_in_hub(S, CMID), "nobody knows");
    assert!(hub.begin_context_edit(S, true).is_err());
    assert!(hub.reserve_agent_advance(S, "op").is_err());
    // What was read does not replace what the actor showed since.
    let read = |queue| ActorView {
        queue: vec![None; queue],
        ..ActorView::default()
    };
    hub.show_read_actor(S, read(2));
    assert_eq!(hub.session_info(S).unwrap().queue_count, 2);
    hub.show_read_actor(S, read(3));
    assert_eq!(hub.session_info(S).unwrap().queue_count, 2);
}

/// An empty list would say that the prompts are gone.
#[test]
fn the_rows_of_an_actor_are_not_shown_as_an_empty_queue() {
    let (hub, _rx) = session(Status::Running);
    assert!(hub.queue_and_drafts(S, |_| true).is_some() && hub.queue_resync(S).is_some());
    hub.show_actor(S, Some(ActorView::default()));
    let mut live = hub.subscribe();
    hub.publish_pending_snapshot(S, &[]);
    assert!(live.try_recv().is_err());
    assert!(hub.queue_and_drafts(S, |_| true).is_none() && hub.queue_resync(S).is_none());
}

/// The Hub and an actor with the Hub's facts decide the same about the head of
/// a session that was taken over.
#[test]
fn a_session_that_was_taken_over_keeps_its_notices_as_in_the_hub() {
    use crate::matrix_session_rules::{
        Now, Rules as _, Status as RuleStatus,
        queue::{Decision, Drain},
        session::{
            Effect, Facts, Identity, Input, Kind, New, Origin, Session as Actor, State, Text,
        },
    };
    let decides = |cmid: &str, kind: Kind, by: Drain, taken_over: bool| {
        let (hub, _rx) = session(Status::Running);
        {
            let mut sessions = hub.inner.sessions.lock();
            let s = sessions.get_mut(S).unwrap();
            s.handoff_fences.superseded_by = taken_over.then(|| "next".to_owned());
            s.queue.push(QueuedMessage {
                id: "row".to_owned(),
                text: "text".to_owned(),
                content: Vec::new(),
                cmid: Some(cmid.to_owned()),
                schedule: None,
                origin: None,
                initiator: None,
                explicit: None,
            });
        }
        let manual = by == Drain::Requested;
        let hubs = hub.drain_decision_for(S, true, manual) == Some(Decision::Dispatch);
        let ActorFacts { context, .. } = hub.actor_facts(S);
        let decide = |state: &State, open: bool, command: Command| {
            let facts = Facts {
                prompts_held: false,
                open,
                unread: false,
                context: context.clone(),
                known: Vec::new(),
            };
            Actor::decide(state, Input { facts, command }, Now::from_unix_ms(1)).unwrap()
        };
        let by_controller = Origin::controller("managed_call");
        let submit = Command::Submit {
            new: New {
                id: "row".to_owned(),
                cmid: Some(cmid.to_owned()),
                kind,
                text: Text::Given,
            },
            origin: Some(by_controller.clone()),
            by: by_controller,
            front: false,
            managed: false,
        };
        let state = State::new(Identity::default(), RuleStatus::Running);
        let queued = decide(&state, false, submit).state;
        let drain = Command::Drain {
            by,
            row: None,
            revive: true,
        };
        let out = decide(&queued, true, drain);
        let send = |effect: &Effect| matches!(effect, Effect::Send { .. });
        assert_eq!(out.effects.iter().any(send), hubs, "{cmid} {by:?}");
        hubs
    };
    for by in [Drain::Automatic, Drain::Requested] {
        assert!(!decides("call-notice:x", Kind::Notice, by, true));
        assert!(decides("call-notice:x", Kind::Notice, by, false));
        assert!(decides("c", Kind::Prompt, by, true));
    }
}
