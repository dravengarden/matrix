//! The session of a run stays where it is until the run has ended.
use super::tests::{ledger, prepared, rig, settle};
use super::*;
use crate::agent_model::Status;
use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
use crate::server::{AppState, ProductPrincipal, session_reclaim, session_trash};
use crate::store::automations::fixtures::NOW;
use crate::store::automations::{BindRunLaunchInput, RunState};

const BUSY: &str = "1 automation run";

/// A run that has `session`.
async fn started(state: &AppState, slug: &str, session: &str) -> (String, bool) {
    let ledger = ledger(state);
    let run = prepared(ledger, slug).await;
    assert!(ledger.start_automation_run(&run, NOW + 20).await.unwrap());
    let epoch = ledger.get_automation_run(&run).await.unwrap().unwrap();
    let bind = BindRunLaunchInput {
        run_id: &run,
        expected_pause_epoch: epoch.pause_epoch,
        session_id: session,
        turn_id: "turn",
        worker_epoch: "epoch",
        command_id: "command",
        provider_generation_digest: "generation",
        target_executor_digest: "",
        workspace_incarnation_id: "",
        base_state_version: 0,
        now_ms: NOW + 21,
    };
    let bound = ledger.bind_automation_run_launch(&bind).await.unwrap();
    (run, bound)
}

async fn trash(fixture: &Fixture, session: &str) -> Result<(), String> {
    let owner = ProductPrincipal {
        user_id: OWNER_ID.into(),
        username: "owner".into(),
        role: crate::admin::AdminRole::Owner,
    };
    session_trash::trash(&fixture.state, &owner, &[], &[session.into()]).await
}

/// What each reader of `session_work` makes of the session: the move of a
/// replaced session, the start and the purge of deleted sessions.
async fn held(state: &AppState, session: &str) -> [bool; 3] {
    let store = state.store.as_ref().unwrap();
    let rows = store.session_work(session).await.unwrap();
    let pins = store.load_restore_recovery_pins().await.unwrap();
    let mark = |at: &str| format!("UPDATE sessions SET deleted_at_ms={at} WHERE id='{session}'");
    // As a deletion long ago. Only the row counts here, so put it back.
    store.execute_for_test(&mark("1")).await.unwrap();
    let kept = store.purge_deleted(3).await.unwrap() == 0;
    if kept {
        store.execute_for_test(&mark("NULL")).await.unwrap();
    }
    [
        session_trash::blocking_work(&rows).as_deref() == Some(BUSY),
        pins.contains(session),
        kept,
    ]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_keeps_its_session_until_it_has_ended() {
    let (fixture, home) = rig().await;
    let state = &fixture.state;
    let ledger = ledger(state);
    for (at, phase) in [RunState::Running, RunState::Stopping, RunState::Settling]
        .into_iter()
        .enumerate()
    {
        let session = format!("asess-{at}");
        fixture.add(&session, "codex", false).await;
        // Its turn is over, or its worker has not reported yet.
        state.hub.set_status(&session, Status::Exited, None);
        let (run, bound) = started(state, &format!("run-{at}"), &session).await;
        assert!(bound);
        let moved = match phase {
            RunState::Stopping => {
                ledger
                    .request_stop_automation_run(&run, "owner", NOW + 30)
                    .await
            }
            RunState::Settling => {
                let from = [RunState::Running];
                ledger
                    .mark_automation_run_settling(&run, &from, NOW + 30)
                    .await
            }
            _ => Ok(true),
        };
        assert!(moved.unwrap());
        let now = ledger.get_automation_run(&run).await.unwrap().unwrap();
        assert_eq!(now.state, phase);

        let refused = trash(&fixture, &session).await;
        assert!(refused.is_err_and(|why| why.contains(BUSY)), "{phase:?}");
        assert_eq!(held(state, &session).await, [true; 3], "{phase:?}");

        let ended = settle(&run, RunState::Completed);
        assert!(
            ledger
                .settle_automation_run_terminal(&ended)
                .await
                .unwrap()
                .settled
        );
        trash(&fixture, &session).await.unwrap();
        assert_eq!(held(state, &session).await, [false; 3], "{phase:?}");
    }
    home.close().await;
}

/// Hibernation asks the Hub and the worker, not `session_work`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_of_a_run_is_not_hibernated() {
    let (fixture, home) = rig().await;
    let state = &fixture.state;
    let session = "asess-busy";
    fixture.add(session, "codex", false).await;
    assert!(started(state, "busy", session).await.1);
    let worker = crate::server::peer_notices::tests::worker(session, "busy");
    let workers = vec![worker.clone()];
    let runtime = crate::remote_runtime::RemoteRuntime::for_test(state.hub.clone(), workers);
    runtime.connect_for_test();
    state.runtime_router.install("hawk".into(), runtime.clone());
    state.hub.set_status(session, Status::Busy, None);
    assert!(state.supervisor.has_live_worker(session));

    let refused = state.supervisor.hibernate_session(session);
    assert!(refused.is_err_and(|why| why.contains("current turn")));
    let candidates = session_reclaim::candidates(state, "hawk");
    assert!(candidates.iter().any(|candidate| candidate.id == session));
    assert_eq!(session_reclaim::choose(&candidates, Duration::ZERO), None);
    let refused = trash(&fixture, session).await;
    assert!(refused.is_err_and(|why| why.contains("is working")));
    assert!(runtime.pending_for_test().is_empty());
    home.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_corrects_the_leases_of_runs() {
    let (fixture, home) = rig().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    for id in ["asess-live", "asess-ended"] {
        fixture.add(id, "codex", false).await;
    }
    let (live, _) = started(state, "live", "asess-live").await;
    let (ended, _) = started(state, "ended", "asess-ended").await;
    let settled = settle(&ended, RunState::Failed);
    ledger(state)
        .settle_automation_run_terminal(&settled)
        .await
        .unwrap();

    // An older copy of the main Store came back, or a crash hit in between.
    store
        .end_work_lease("asess-live", "automation_run", &live)
        .await
        .unwrap();
    let left = store
        .take_work_lease("asess-ended", "automation_run", &ended)
        .await;
    assert!(left.unwrap());
    Ledger::open(home.service(), store.clone()).await.unwrap();
    assert!(store.session_work_blocks_trash("asess-live").await.unwrap());
    assert!(
        !store
            .session_work_blocks_trash("asess-ended")
            .await
            .unwrap()
    );
    home.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_does_not_start_in_a_trashed_session() {
    let (fixture, home) = rig().await;
    let state = &fixture.state;
    fixture.add("asess-gone", "codex", false).await;
    state.hub.set_status("asess-gone", Status::Exited, None);
    trash(&fixture, "asess-gone").await.unwrap();
    let (run, bound) = started(state, "gone", "asess-gone").await;
    assert!(!bound);
    let run = ledger(state)
        .get_automation_run(&run)
        .await
        .unwrap()
        .unwrap();
    assert!(run.state == RunState::SessionStarting && run.session_id.is_none());
    let store = state.store.as_ref().unwrap();
    assert!(store.session_work("asess-gone").await.unwrap().is_empty());
    home.close().await;
}
