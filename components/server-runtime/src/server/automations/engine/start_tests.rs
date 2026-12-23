use std::time::{Duration, Instant};

use super::super::super::ledger::tests::{ledger, prepared, rig};
use super::super::launch::discard_and_fail;
use super::*;
use crate::automations::spec::AutomationSpecV1;
use crate::core::AutomationDispatchToken;
use crate::machine_protocol::execution::{Action, Response};
use crate::machine_protocol::{MACHINE_PROTOCOL_VERSION, MachineCommand, MachineEvent};
use crate::server::automations::ServicePolicy;
use crate::server::provider_accounts::controls::set_start_gap;
use crate::store::automations::BindRunLaunchInput;

const GAP: Duration = Duration::from_millis(400);
const ACCOUNT: &str = "33333333-3333-4333-8333-333333333333";

/// A prepared run, as if its automation ran on a Claude account.
async fn claude_run(
    ledger: &Ledger,
    slug: &str,
) -> (AutomationRunRecord, AutomationRevisionRecord) {
    let run = prepared(ledger, slug).await;
    let run = ledger.get_automation_run(&run).await.unwrap().unwrap();
    let revision = ledger.get_automation_revision(&run.revision_id).await;
    let mut revision = revision.unwrap().unwrap();
    revision.provider_id = "claude-code".into();
    revision.provider_account_id = Some(ACCOUNT.into());
    (run, revision)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn runs_of_an_account_take_turns_and_a_stopped_one_takes_none() {
    let (fixture, _home) = rig().await;
    let (state, ledger) = (&fixture.state, ledger(&fixture.state));
    set_start_gap(&state.accounts, GAP);
    let (first, on) = claude_run(ledger, "first").await;
    let (second, _) = claude_run(ledger, "second").await;
    let (third, mut elsewhere) = claude_run(ledger, "third").await;

    let turn = wait_for_turn(state, ledger, &first, &on).await.unwrap();
    assert!(turn.is_some());
    // Other Providers take none.
    elsewhere.provider_id = "codex".into();
    let other = wait_for_turn(state, ledger, &third, &elsewhere).await;
    assert!(other.unwrap().is_none());

    // The next one waits until the first has sent its prompt.
    let waiting = tokio::spawn({
        let (state, ledger, run, on) = (state.clone(), ledger.clone(), second, on.clone());
        async move {
            let turn = wait_for_turn(&state, &ledger, &run, &on).await;
            (turn.is_some_and(|turn| turn.is_some()), Instant::now())
        }
    });
    tokio::time::sleep(GAP * 2).await;
    assert!(!waiting.is_finished());
    let sent = Instant::now();
    drop(turn);
    let (taken, at) = waiting.await.unwrap();
    assert!(taken);
    assert!(at - sent >= GAP, "{:?}", at - sent);

    // One that is stopped while it waits gives up at once.
    set_start_gap(&state.accounts, Duration::from_secs(600));
    let waiting = tokio::spawn({
        let (state, ledger, run) = (state.clone(), ledger.clone(), third.clone());
        async move { wait_for_turn(&state, &ledger, &run, &on).await.is_none() }
    });
    tokio::time::sleep(GAP).await;
    assert!(!waiting.is_finished());
    let stopped = ledger.request_stop_automation_run(&third.id, "user", third.created_at_ms);
    assert!(stopped.await.unwrap());
    state.automations.notify_stop();
    let gave_up = tokio::time::timeout(Duration::from_secs(20), waiting).await;
    assert!(gave_up.expect("still waiting").unwrap());
}

/// A run whose session `asess_1` is bound, as before its prompt is sent.
async fn bound_run(ledger: &Ledger, slug: &str) -> AutomationRunRecord {
    let run = prepared(ledger, slug).await;
    assert!(ledger.start_automation_run(&run, now_ms()).await.unwrap());
    let bind = BindRunLaunchInput {
        run_id: &run,
        expected_pause_epoch: 0,
        session_id: "asess_1",
        turn_id: "aturn_1",
        worker_epoch: "awkr_1",
        command_id: "auto:1",
        provider_generation_digest: "sha256:generation",
        target_executor_digest: "sha256:executor",
        workspace_incarnation_id: "winc_1",
        base_state_version: 0,
        now_ms: now_ms(),
    };
    let bound = ledger.bind_automation_run_launch(&bind).await;
    assert!(bound.unwrap());
    let run = ledger.get_automation_run(&run).await.unwrap().unwrap();
    assert_eq!(run.state, RunState::Running);
    run
}

async fn fail(state: &AppState, ledger: &Ledger, run: &AutomationRunRecord) {
    let revision = ledger.get_automation_revision(&run.revision_id).await;
    let revision = revision.unwrap().unwrap();
    let spec: AutomationSpecV1 = serde_json::from_str(&revision.canonical_config_json).unwrap();
    let policy = ServicePolicy::from_state(state);
    discard_and_fail(
        state, ledger, &revision, &spec, run, 0, policy, "refused", "why",
    )
    .await;
    let run = ledger.get_automation_run(&run.id).await.unwrap().unwrap();
    assert_eq!(run.state, RunState::Failed);
    assert_eq!(run.error_code.as_deref(), Some("refused"));
}

/// Nobody reported a worker for the failed run, but its launch may have been
/// written: the Machine is asked to end it, and again until it did.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_run_leaves_no_worker_that_starts_later() {
    let (fixture, _home) = rig().await;
    let (state, ledger) = (&fixture.state, ledger(&fixture.state));

    // The Machine cannot be reached.
    let run = bound_run(ledger, "away").await;
    fail(state, ledger, &run).await;
    let open = ledger
        .list_pending_automation_fences(None, 9)
        .await
        .unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].run_id, run.id);

    // The Machine confirms.
    let run = bound_run(ledger, "here").await;
    let (sender, mut commands) = tokio::sync::mpsc::unbounded_channel();
    let machine = run.execution_machine_id.clone();
    let connection = state.machine_control.install(
        machine,
        "epoch".into(),
        false,
        MACHINE_PROTOCOL_VERSION,
        sender,
    );
    let answers = tokio::spawn({
        let state = state.clone();
        async move {
            let mut stopped = Vec::new();
            while let Some(command) = commands.recv().await {
                let MachineCommand::Execution {
                    request_id,
                    request,
                } = command
                else {
                    continue;
                };
                let response = if let Action::StopAutomationRun { session_id, .. } = request.action
                {
                    stopped.push(session_id);
                    Response::AutomationStopped {
                        quiesced: true,
                        worker_exited: true,
                    }
                } else {
                    // The checkpoint, which comes after the stop.
                    assert_eq!(stopped.len(), 1);
                    Response::Refused {
                        reason: crate::machine_protocol::execution::Refusal::InvalidRequest,
                    }
                };
                let answer = MachineEvent::ExecutionResponse {
                    request_id,
                    response: Box::new(response),
                };
                state.machine_control.record_remote(&connection, answer);
            }
            stopped
        }
    });
    fail(state, ledger, &run).await;
    let open = ledger
        .list_pending_automation_fences(None, 9)
        .await
        .unwrap();
    assert!(open.iter().all(|fence| fence.run_id != run.id));
    // The scheduler is not running here: only the failure asked.
    state.machine_control.disconnect(&run.execution_machine_id);
    let asked = tokio::time::timeout(Duration::from_secs(20), answers).await;
    assert_eq!(asked.unwrap().unwrap(), [Some("asess_1".to_owned())]);
}

/// The run is read before its prompt is handed over, and again if that was
/// refused: a stopped run is left to the scheduler and not settled as failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_is_seen_before_and_after_the_handover() {
    const SESSION: &str = "asess_1";
    let (fixture, _home) = rig().await;
    let (state, ledger) = (&fixture.state, ledger(&fixture.state));
    let register = || {
        let token = AutomationDispatchToken {
            run_id: "run".into(),
            turn_id: "turn".into(),
            command_id: "command".into(),
            content_digest: "digest".into(),
        };
        state.hub.register_automation_dispatch_token(SESSION, token);
    };
    let consume = || {
        let hub = &state.hub;
        hub.consume_automation_dispatch_token(SESSION, "command", "digest")
    };
    let stop = async |run: &str| {
        let stopped = ledger.request_stop_automation_run(run, "user", now_ms());
        assert!(stopped.await.unwrap());
    };

    let run = bound_run(ledger, "sent").await;
    register();
    let sent = hand_over(state, ledger, &run.id, SESSION, async {
        assert!(consume());
        Ok(())
    });
    assert_eq!(sent.await, Handover::Sent);

    register();
    let refused = async { Err("no".to_owned()) };
    let refused = hand_over(state, ledger, &run.id, SESSION, refused);
    assert_eq!(refused.await, Handover::Refused("no".into()));
    assert!(!consume(), "the token is left");

    // Stopped between the first read and the handover, which it refuses.
    register();
    let stopped = hand_over(state, ledger, &run.id, SESSION, async {
        stop(&run.id).await;
        Err("no token".to_owned())
    });
    assert_eq!(stopped.await, Handover::Stopped);
    assert!(!consume());

    // Stopped before the first read, or not to be read at all.
    let before = bound_run(ledger, "before").await;
    stop(&before.id).await;
    for run in [before.id.as_str(), "unknown"] {
        register();
        let stopped = hand_over(state, ledger, run, SESSION, async {
            panic!("a stopped run was sent")
        });
        assert_eq!(stopped.await, Handover::Stopped);
        assert!(!consume());
    }
    for run in [&run, &before] {
        let run = ledger.get_automation_run(&run.id).await.unwrap().unwrap();
        assert_eq!(run.state, RunState::Stopping);
    }
}
