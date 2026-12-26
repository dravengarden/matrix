//! The same pause for a session with its actor, whose worker sleeps or is idle.
//! Nothing but the pause holds what Matrix sends by itself.
use super::notices::{NOTICE, tell};
use super::*;
use crate::{
    matrix_session_rules::session::{Delivery, Refusal},
    server::session_actor::Refused,
    superagent::{DispatchContext, PROMPT_PREFIX},
};

const ASLEEP: &str = "asleep";
const RUNS: &str = "runs";

/// Both sessions, as `held-session --keep actor` leaves them.
async fn settled(directory: &Path, machine: &Machine) -> Actors {
    let actors = Actors::start(directory, machine).await;
    for session in [ASLEEP, RUNS] {
        actors.add_session(session).await;
        let hold = decide(Rule::AfterHold, None);
        give(&actors.host, session, "hold", &hold).await;
    }
    let hub = actors.hub.hub();
    hub.set_status(RUNS, crate::core::Status::Running, None);
    let runs = Rule::StatusChanged {
        to: Status::Running,
        reason: stop::Reason::Other,
        by_restart: false,
    };
    give(&actors.host, RUNS, "runs", &decide(runs, None)).await;
    actors
}

fn soon() -> i64 {
    chrono::Utc::now().timestamp_millis() + 200
}

/// Each got one prompt of this kind. It waits, and leaves once when a person
/// resumes.
async fn waits_for_a_person(actors: &Actors, machine: &Machine, kind: &str) {
    maintain(actors);
    for session in [ASLEEP, RUNS] {
        for _ in 0..500 {
            if !state(&actors.host, session).queue.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        give(&actors.host, session, "goes on", &drain()).await;
        let resume = decide(Rule::Pause { on: false }, None);
        let refused = try_give(&actors.host, session, "resume", &resume).await;
        let refused = refused.unwrap_err();
        let refused = refused.downcast_ref::<Refused>();
        assert_eq!(refused, Some(&Refused(Refusal::NeedsPerson)));
    }
    // Some rounds of maintenance.
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(machine.settled().await.is_empty(), "{kind}");
    assert_eq!(machine.launches(), 0);
    for (n, session) in [ASLEEP, RUNS].into_iter().enumerate() {
        let held = state(&actors.host, session);
        assert_eq!(held.queue.len(), 1, "{session}: {held:?}");
        assert!(held.is_paused() && held.sent.is_none(), "{held:?}");
        let id = held.queue[0].cmid.clone().unwrap();
        assert!(id.starts_with(kind), "{id}");
        let resumes = decide(Rule::PersonResumes, None);
        give(&actors.host, session, "person", &resumes).await;
        give(&actors.host, session, "goes on now", &drain()).await;
        assert!(
            machine.wait_for(n + 1).await,
            "{}",
            actors.hub.explain().await
        );
        actors.stage(session, Some(Stage::Delivered)).await;
        let sent = machine.settled().await;
        assert_eq!((sent.len(), sent[n].id.as_str()), (n + 1, id.as_str()));
    }
}

#[tokio::test]
async fn a_wakeup_of_a_settled_actor_waits_for_a_person() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = settled(directory.path(), &machine).await;
    for session in [ASLEEP, RUNS] {
        let (id, at_ms) = ("w-1".to_owned(), soon());
        let asked = None;
        let arm = decide(Rule::ArmWakeup { id, at_ms, asked }, Some("wakeup"));
        give(&actors.host, session, "arm", &arm).await;
    }
    waits_for_a_person(&actors, &machine, "__wake__").await;
    actors.end(End::Release).await;
}

#[tokio::test]
async fn a_scheduled_draft_of_a_settled_actor_waits_for_a_person() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = settled(directory.path(), &machine).await;
    for session in [ASLEEP, RUNS] {
        let schedule = Rule::ScheduleDraft {
            id: None,
            new: New {
                id: "later".into(),
                cmid: Some("later".into()),
                kind: Kind::Prompt,
                text: Given::Given,
            },
            at_ms: soon(),
            delivery: Delivery::Front,
            by: Origin::Owner,
        };
        let schedule = decide(schedule, Some("later"));
        give(&actors.host, session, "schedule", &schedule).await;
    }
    // The prefix of these sessions is empty.
    waits_for_a_person(&actors, &machine, "later").await;
    actors.end(End::Release).await;
}

#[tokio::test]
async fn a_notice_to_a_settled_actor_waits_for_a_person() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = settled(directory.path(), &machine).await;
    for session in [ASLEEP, RUNS] {
        give(&actors.host, session, "tell", &tell(NOTICE)).await;
    }
    waits_for_a_person(&actors, &machine, NOTICE).await;
    actors.end(End::Release).await;
}

#[tokio::test]
async fn the_superagent_does_not_reach_a_settled_actor() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let actors = settled(directory.path(), &machine).await;
    let supervise = |id: &str| Command::Supervise {
        cmid: format!("{PROMPT_PREFIX}{id}"),
        text: Text {
            text: "look".into(),
            content: Vec::new(),
        },
        open: true,
        unread: false,
        context: Context::Open,
        pair: true,
        supervision: DispatchContext {
            owner: "owner".into(),
            coordinator: RUNS.into(),
            worker: RUNS.into(),
            revision: 1,
            evidence: "e".into(),
            follow_up: false,
        },
    };
    let refused = try_give(&actors.host, RUNS, "supervise", &supervise("1")).await;
    let refused = refused.unwrap_err();
    let refused = refused.downcast_ref::<Refused>();
    assert_eq!(refused, Some(&Refused(Refusal::NotIdle)));
    let held = state(&actors.host, RUNS);
    assert!(held.queue.is_empty() && held.sent.is_none(), "{held:?}");
    let resumes = decide(Rule::PersonResumes, None);
    give(&actors.host, RUNS, "person", &resumes).await;
    // Nothing but the pause was in the way. The superagent is not set up here, so
    // its own last check ends this one.
    give(&actors.host, RUNS, "again", &supervise("2")).await;
    actors.stage(RUNS, None).await;
    assert!(machine.settled().await.is_empty());
    actors.end(End::Release).await;
}
