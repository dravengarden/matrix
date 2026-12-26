//! The wakeups that agents ask for, in the Hub.
use super::hub::HubController;
use super::machine::Machine;
use super::moved_session::PROVIDER;
use super::{Controller, End};
use crate::core::{Event, Hub, WORKERS_BACK_MS};
use std::time::Duration;

/// How often the timeline says that a wakeup was not sent.
pub(super) fn told(hub: &Hub, session: &str) -> usize {
    let (log, _) = hub.snapshot(session).unwrap();
    let said = log.iter().filter(|entry| {
        matches!(&entry.event, Event::Update { update }
            if update["title"] == "Scheduled wakeup not sent")
    });
    said.count()
}

/// An earlier release stored wakeups of Claude too. They end without a prompt,
/// and where no worker runs that would wake, the session says so, once.
#[tokio::test]
async fn a_wakeup_that_an_earlier_release_stored_is_retired() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    for session in ["works", "gone"] {
        controller.add_session(session).await;
    }
    controller.add_session_of(PROVIDER, "other").await;
    controller.submit("works", "a", "work").await;
    assert!(machine.wait_for(1).await);
    machine.finish("works");
    machine.settled().await;
    for session in ["works", "gone", "other"] {
        controller.store_overdue_wakeup(session, "go on").await;
    }
    controller.end(End::Crash).await;

    let after = Duration::from_millis(u64::try_from(WORKERS_BACK_MS).unwrap() + 5_000);
    for _ in 0..2 {
        let controller = HubController::start(directory.path(), &machine).await;
        controller.start_without_gap();
        tokio::time::sleep(after).await;
        let sent: Vec<_> = (machine.settled().await.into_iter())
            .map(|sent| sent.session)
            .collect();
        assert_eq!(sent, ["works", "other"], "{}", controller.explain().await);
        let hub = controller.hub();
        for session in ["works", "gone"] {
            assert!(hub.ensure_resident(session, "test").await.unwrap());
            assert!(!hub.has_wakeup(session), "{session}");
        }
        assert_eq!((told(&hub, "works"), told(&hub, "gone")), (0, 1));
        let left = controller.store().load_wakeups().await.unwrap();
        assert!(left.is_empty(), "{left:?}");
        assert_eq!(machine.launches(), 2, "it wakes no worker either");
        drop(hub);
        controller.end(End::Crash).await;
    }
}

/// The Claude CLI wakes itself, so Matrix sends nothing for it, also not when
/// the worker repeats the request to the next Controller.
#[tokio::test]
async fn only_an_agent_that_does_not_wake_itself_gets_a_wakeup() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    controller.add_session("claude").await;
    controller.add_session_of(PROVIDER, "other").await;
    controller.submit("claude", "a", "work").await;
    controller.submit("other", "b", "work").await;
    assert!(machine.wait_for(2).await);
    machine.settled().await;
    machine.lose_acks(true);
    machine.ask_wakeup("claude", "go on");
    machine.ask_wakeup("other", "go on");
    machine.settled().await;
    let armed = async |controller: &HubController| {
        let rows = controller.store().load_wakeups().await.unwrap();
        let sessions: Vec<_> = rows.into_iter().map(|(session, _, _)| session).collect();
        (sessions, controller.hub().has_wakeup("claude"))
    };
    assert_eq!(armed(&controller).await, (vec!["other".to_owned()], false));

    machine.finish_all();
    machine.settled().await;
    controller.end(End::Crash).await;
    machine.lose_acks(false);
    let controller = HubController::start(directory.path(), &machine).await;
    controller.start_without_gap();
    let sent = machine.settled().await;
    assert_eq!(armed(&controller).await, (vec!["other".to_owned()], false));
    assert_eq!(sent.len(), 2, "{}", controller.explain().await);
}

#[tokio::test]
async fn a_full_scheduler_keeps_the_wakeup_without_prompting_claude() {
    use crate::agent_model::Status;
    use crate::core::SessionOrigin;
    use crate::scheduler::{ScheduleCmd, run_scheduler};
    use tokio::sync::mpsc;

    let hub = Hub::new();
    let (dispatch, mut sent) = mpsc::channel(8);
    hub.set_dispatch_tx(dispatch);
    for (id, provider) in [("claude", "claude-code"), ("other", PROVIDER)] {
        hub.create_local_session(
            id.into(),
            provider.into(),
            "/tmp".into(),
            id.into(),
            SessionOrigin::Web,
            false,
        );
        hub.set_status(id, Status::Running, None);
    }
    let (tx, rx) = mpsc::channel(1);
    tx.try_send(ScheduleCmd::HumanTurn {
        session_id: "other".into(),
    })
    .unwrap();
    hub.set_scheduler_tx(tx);
    let due = chrono::Utc::now().timestamp_millis() + 200;
    hub.schedule_wakeup_at("claude", 1, "retire".into());
    hub.rearm_wakeup("other", due, "wake".into());
    hub.rearm_wakeup("other", due, "wake".into());
    let scheduler = tokio::spawn(run_scheduler(hub.clone(), rx));
    let first = tokio::time::timeout(Duration::from_secs(5), sent.recv())
        .await
        .expect("the stored wakeup fires when space returns")
        .unwrap();
    assert_eq!(first.session_id, "other");
    assert!(chrono::Utc::now().timestamp_millis() >= due);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(sent.is_empty());
    assert_eq!(hub.session_info("other").unwrap().queue_count, 0);
    assert_eq!(hub.session_info("claude").unwrap().queue_count, 0);
    assert!(!hub.has_wakeup("other"));
    assert!(!hub.has_wakeup("claude"));
    scheduler.abort();
}
