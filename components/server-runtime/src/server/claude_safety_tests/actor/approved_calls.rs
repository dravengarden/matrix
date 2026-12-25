//! Calls that a person approved while the parent or the account could not go on. They
//! start one by one, at the pace of every other start of the account.
use super::*;
use crate::{
    core::SessionMark,
    server::{
        managed_calls::{
            leased::may_start,
            made_up_launches::{approved_in, asks_in, launches},
        },
        session_actor::commands::Commands,
    },
};

/// What the runner does before it asks the Machine for a workspace.
async fn asks_for_a_workspace(hub: &HubController, parent: &str, call: &str) {
    let store = hub.store();
    let queued = store.managed_call(parent, call).await.unwrap().unwrap();
    let may = may_start(hub.state(), &store, &queued).await;
    assert!(may.unwrap(), "{call}");
    hub.add_session(&queued.child_session_id).await;
}

/// What the runner does once the workspace is there: it starts the worker itself, and
/// then the prompt goes to the Hub. No Machine prepares a workspace here. That step only
/// ends sooner or later, so it can delay these two and let many calls reach them
/// together. It cannot let them pass the gate of the account, which is asked after it,
/// right before the Machine gets the start. The test lets calls arrive on either side of
/// the end of the hold, and together, which is the worst that the step can do.
fn has_its_workspace(hub: &HubController, call: &str) {
    let child = format!("child-{call}");
    let supervisor = &hub.state().supervisor;
    let started = supervisor.start_registered_session_requiring_resume(&child, None);
    started.unwrap();
    hub.hub().submit_managed_prompt(&child, call, call.into());
}

#[tokio::test]
async fn approved_calls_start_one_by_one_after_a_hold() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let hub = HubController::start(directory.path(), &machine).await;
    let host = home_of(directory.path(), Some(hub.hub())).await;
    let commands = Commands::new(Arc::clone(&host), "owner/session".into(), hub.hub());
    let source = &hub.state().session_maintenance.commands;
    assert!(source.install(Arc::new(commands)));
    for parent in ["of-actor", "of-hub"] {
        hub.add_session(parent).await;
    }
    begin(&host, "of-actor").await;
    let store = hub.store();
    store.fence_session_for_test("of-actor").await.unwrap();
    let moved = "UPDATE settings SET value='{\"state\":\"moved\",\"generation\":1}' \
                 WHERE substr(key, 1, 15)='session_ledger:'";
    store.execute_for_test(moved).await.unwrap();
    hub.hub().mark_session("of-actor", SessionMark::Moved);

    hold_account(hub.state(), "of-hub").await;
    for n in 0..3 {
        for parent in ["of-actor", "of-hub"] {
            let id = asks_in(hub.state(), parent, &format!("{parent}-{n}")).await;
            approved_in(hub.state(), parent, &id).await;
        }
    }
    // Nobody has the actor's session yet, so its launches wait.
    hub.hub().mark_session("of-actor", SessionMark::Moving);
    let mut calls = launches(hub.state()).await;
    assert_eq!(calls.len(), 3, "{calls:?}");
    assert!(calls.iter().all(|call| call.starts_with("call-of-hub")));
    hub.hub().mark_session("of-actor", SessionMark::Moved);
    calls.extend(launches(hub.state()).await);
    assert_eq!(calls.len(), 6, "{calls:?}");
    assert!(launches(hub.state()).await.is_empty());
    for call in &calls {
        let parent = if call.starts_with("call-of-hub") {
            "of-hub"
        } else {
            "of-actor"
        };
        asks_for_a_workspace(&hub, parent, call).await;
    }
    // Calls of both parents, on either side.
    let (early, late): (Vec<_>, Vec<_>) = calls.iter().partition(|call| !call.ends_with("-2"));
    early.iter().for_each(|call| has_its_workspace(&hub, call));
    assert!(machine.settled().await.is_empty(), "sent past the hold");
    assert!(machine.asked_to_start().is_empty(), "started past the hold");

    let gap = Duration::from_millis(1_500);
    hub.pace_starts(gap);
    hub.release_account().await;
    late.iter().for_each(|call| has_its_workspace(&hub, call));
    assert!(machine.wait_for(6).await, "{}", hub.explain().await);
    let started = machine.asked_to_start();
    assert_eq!(started.len(), 6);
    for pair in started.windows(2) {
        let apart = pair[1].1 - pair[0].1;
        assert!(apart >= gap - Duration::from_millis(200), "{started:?}");
    }
    let delivered = machine.settled().await;
    let mut texts: Vec<_> = delivered.into_iter().map(|one| one.text).collect();
    texts.sort();
    calls.sort();
    assert_eq!(texts, calls, "each once");
}
