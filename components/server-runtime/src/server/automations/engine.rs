//! O(1) Automations scheduler loop, continuous Machine-reconciled stopping &
//! crash recovery, durable admitted-work claiming, CAS schedule advancement,
//! and atomic settlement (`docs/automations.md` §5).

pub(super) mod launch;
#[cfg(test)]
pub(crate) use launch::{ProviderBlock, admit_account};
mod observe;
pub mod quota;

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use super::super::AppState;
use super::{ServicePolicy, now_ms};
use crate::automations::parse_duration_ms;
use crate::automations::schedule::{MisfireDecision, compute_next_slot, evaluate_misfire};
use crate::automations::spec::{AutomationSpecV1, IntervalAnchor, TriggerKind};
use crate::core::Status;
use crate::machine_protocol::AUTOMATION_EXECUTION_PROTOCOL_VERSION;
use crate::machine_protocol::execution::{
    Action as ExecAction, Request as ExecRequest, Response as ExecResponse,
};
use crate::store::Store;
use crate::store::automations::{
    AdmitRunOutcome, AdvanceScheduleNeutralInput, AutomationRunRecord, ClaimScheduledSlotInput,
    RunState, SettleRunInput, StateDisposition, TriggerSource,
};
use launch::{CheckpointError, ObserverGuard, commit_machine_checkpoint, execute_claimed_run};
use observe::{
    finalize_observed_turn, notify_category_for, observe_bound_run, persisted_turn_end,
    resolve_turn_outcome,
};

pub use quota::{
    QuotaGate, billing_provider_for, bounded_defer_backoff_ms, canonical_billing_provider,
    evaluate_quota_from_observation, evaluate_quota_gate,
};

const MAX_SLEEP_MS: i64 = 30_000;
pub(super) const NOTIFY_EXPIRY_MS: i64 = 24 * 60 * 60 * 1_000;
const RECONNECT_RECOVERY_GRACE_MS: i64 = 60_000;

/// Spawn the long-running Automations scheduler task.
pub fn spawn(state: &Arc<AppState>) -> tokio::task::JoinHandle<()> {
    let state = Arc::clone(state);
    let shutdown = state.shutdown.clone();
    tokio::spawn(run_loop(state, shutdown))
}

async fn run_loop(state: Arc<AppState>, mut shutdown: watch::Receiver<bool>) {
    let Some(store) = state.store.clone() else {
        return;
    };
    let _signal_digest_lane = tokio::spawn(super::super::signal_digest::run(Arc::clone(&state)));
    let startup_ms = now_ms();
    loop {
        if *shutdown.borrow() {
            return;
        }
        let now = now_ms();
        let policy = ServicePolicy::from_state(&state);
        // Always reconcile fences, stopping runs, and crashed/orphaned active runs
        // even if scheduling is disabled so slots and checkpoints stay consistent.
        if let Err(error) = deliver_pending_fences(&state, &store, now).await {
            tracing::warn!(%error, "delivering pending automation stop fences");
        }
        if let Err(error) = reconcile_stopping_runs(&state, &store, policy, now).await {
            tracing::warn!(%error, "reconciling stopping automation runs");
        }
        if let Err(error) =
            reconcile_orphaned_active_runs(&state, &store, policy, startup_ms, now).await
        {
            tracing::warn!(%error, "reconciling orphaned active automation runs");
        }
        if policy.enabled {
            if let Err(error) = process_due_automations(&state, &store, policy, now).await {
                tracing::warn!(%error, "processing due automations");
            }
            if let Err(error) = process_due_deferred_runs(&state, &store, policy, now).await {
                tracing::warn!(%error, "processing due deferred automation runs");
            }
            if let Err(error) = dispatch_admitted_runs(&state, &store, policy, now).await {
                tracing::warn!(%error, "dispatching admitted automation runs");
            }
        }
        let sleep_dur = next_sleep_duration(&state, &store, policy.enabled, now, now_ms()).await;
        tokio::select! {
            _ = tokio::time::sleep(sleep_dur) => {}
            _ = state.automations.wake.notified() => {}
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    return;
                }
            }
        }
    }
}

async fn next_sleep_duration(
    state: &AppState,
    store: &Store,
    dispatch_enabled: bool,
    tick_start_ms: i64,
    now: i64,
) -> Duration {
    let store_wake = store
        .earliest_automation_wake_ms(dispatch_enabled)
        .await
        .ok()
        .flatten();
    let local_retry = state.automations.earliest_retry_ms(tick_start_ms);
    let earliest = match (store_wake, local_retry) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    match earliest {
        Some(wake_ms) => {
            let delta = wake_ms.saturating_sub(now).clamp(250, MAX_SLEEP_MS);
            Duration::from_millis(u64::try_from(delta).unwrap_or(1_000))
        }
        None => Duration::from_millis(u64::try_from(MAX_SLEEP_MS).unwrap_or(30_000)),
    }
}

/// Deliver unconfirmed stop fences whose runs are already terminal or missing,
/// confirming them ONLY after the execution Machine acknowledges quiescence.
async fn deliver_pending_fences(
    state: &Arc<AppState>,
    store: &Store,
    now: i64,
) -> anyhow::Result<()> {
    let fences = store.list_pending_automation_fences(None, 32).await?;
    for fence in fences {
        let key = format!("fence:{}", fence.run_id);
        if state.automations.is_backed_off(&key, now) {
            continue;
        }
        let run = store.get_automation_run(&fence.run_id).await?;
        if let Some(ref run) = run
            && run.state == RunState::Stopping
        {
            // Owned by `reconcile_stopping_runs` so stop, checkpoint, confirm,
            // and terminal settlement stay strictly ordered.
            continue;
        }
        let Some(run) = run else {
            continue;
        };
        if run.session_id.is_none() && run.worker_epoch.is_none() {
            let _ = store.confirm_automation_fence(&fence.run_id, now).await;
            state.automations.clear_backoff(&key);
            continue;
        }
        let machine_ready = state
            .machine_control
            .machine_supports(&fence.machine_id, AUTOMATION_EXECUTION_PROTOCOL_VERSION);
        if !machine_ready {
            if is_machine_revoked_or_missing(store, &fence.machine_id).await {
                let _ = store.confirm_automation_fence(&fence.run_id, now).await;
                state.automations.clear_backoff(&key);
                state.automations.wake();
                continue;
            }
            state
                .automations
                .record_backoff(&key, &fence.machine_id, now);
            continue;
        }
        if let Some(sid) = run.session_id.as_deref() {
            let _ = state.supervisor.stop_automation_worker(sid);
        }
        let quiesced = send_machine_stop(state, &run).await;
        if quiesced {
            let _ = store.confirm_automation_fence(&fence.run_id, now).await;
            state.automations.clear_backoff(&key);
            state.automations.wake();
        } else {
            state
                .automations
                .record_backoff(&key, &fence.machine_id, now);
        }
    }
    Ok(())
}

async fn send_machine_stop(state: &AppState, run: &AutomationRunRecord) -> bool {
    let resp = state
        .machine_control
        .execution_request(
            &run.execution_machine_id,
            ExecRequest {
                service_id: state.service_id.clone(),
                machine_id: run.execution_machine_id.clone(),
                action: ExecAction::StopAutomationRun {
                    automation_id: run.automation_id.clone(),
                    run_id: run.id.clone(),
                    session_id: run.session_id.clone(),
                },
            },
        )
        .await;
    matches!(
        resp,
        Ok(ExecResponse::AutomationStopped {
            quiesced: true,
            worker_exited: true,
        })
    )
}

/// Returns `true` only when `list_machines` succeeds and `machine_id` is absent
/// or permanently revoked. Fails closed (`false`) on transient store errors or
/// for the local Controller Machine.
pub(super) async fn is_machine_revoked_or_missing(store: &Store, machine_id: &str) -> bool {
    if machine_id == "local" {
        return false;
    }
    match store.list_machines().await {
        Ok(machines) => !machines.iter().any(|m| m.id == machine_id && !m.revoked),
        Err(_) => false,
    }
}

async fn settle_revoked_machine_run(
    state: &AppState,
    store: &Store,
    run: &AutomationRunRecord,
    spec: Option<&AutomationSpecV1>,
    policy: ServicePolicy,
    detail: &str,
    now: i64,
) {
    let _ = store.confirm_automation_fence(&run.id, now).await;
    state.automations.clear_backoff(&run.id);
    let _ = settle_failed(
        state,
        store,
        run,
        spec,
        policy.max_consecutive_failures,
        "machine_revoked",
        detail,
        StateDisposition::Discarded,
        None,
        now,
    )
    .await;
}

/// F11: Reconcile `Stopping` runs against the execution Machine and Hub before
/// releasing primary slots and promoting queued follow-ups. Never confirms a
/// stop fence or releases a started run while its execution Machine is offline
/// (unless the Machine has been permanently revoked or removed).
async fn reconcile_stopping_runs(
    state: &Arc<AppState>,
    store: &Store,
    policy: ServicePolicy,
    now: i64,
) -> anyhow::Result<()> {
    let stopping = store.list_stopping_automation_runs(32).await?;
    for run in stopping {
        if run.state != RunState::Stopping {
            continue;
        }
        if let Some(session_id) = run.session_id.as_deref()
            && state.hub.session_info(session_id).is_some()
        {
            let _ = state.supervisor.cancel_automation_turn(session_id);
            let _ = state.supervisor.stop_automation_worker(session_id);
        }
        // Never touch checkpoints or settle while an active observer holds `ObserverGuard`.
        if state.automations.has_observer(&run.id) {
            state.automations.stop_wake.notify_waiters();
            continue;
        }
        if state.automations.is_backed_off(&run.id, now) {
            continue;
        }
        let spec = load_run_spec(store, &run.revision_id).await;
        let never_started = run.session_id.is_none() && run.worker_epoch.is_none();
        let machine_ready = state.machine_control.machine_supports(
            &run.execution_machine_id,
            AUTOMATION_EXECUTION_PROTOCOL_VERSION,
        );

        if never_started && !machine_ready {
            // No worker or session was ever bound on the Machine.
            let _ = store.confirm_automation_fence(&run.id, now).await;
            state.automations.clear_backoff(&run.id);
            settle_stopped_run(
                state,
                store,
                &run,
                spec.as_ref(),
                policy.max_consecutive_failures,
                StateDisposition::NeverStaged,
                None,
                now,
            )
            .await;
            continue;
        }
        if !machine_ready {
            if is_machine_revoked_or_missing(store, &run.execution_machine_id).await {
                let _ = store.confirm_automation_fence(&run.id, now).await;
                state.automations.clear_backoff(&run.id);
                settle_stopped_run(
                    state,
                    store,
                    &run,
                    spec.as_ref(),
                    policy.max_consecutive_failures,
                    StateDisposition::Discarded,
                    None,
                    now,
                )
                .await;
                continue;
            }
            // Started run with offline Machine: keep slot & pending fence until reconnect.
            state
                .automations
                .record_backoff(&run.id, &run.execution_machine_id, now);
            continue;
        }

        if !send_machine_stop(state, &run).await {
            state
                .automations
                .record_backoff(&run.id, &run.execution_machine_id, now);
            continue;
        }
        let checkpoint = commit_machine_checkpoint(
            state,
            &run.execution_machine_id,
            &run.automation_id,
            &run.id,
            run.base_state_version,
            false,
        )
        .await;
        let (disp, committed_state) = match checkpoint {
            Ok((StateDisposition::Committed, ver, dig)) => {
                (StateDisposition::Committed, Some((ver, dig)))
            }
            Ok((disp, _, _)) => (disp, None),
            Err(_) => {
                state
                    .automations
                    .record_backoff(&run.id, &run.execution_machine_id, now);
                continue;
            }
        };
        let _ = store.confirm_automation_fence(&run.id, now).await;
        state.automations.clear_backoff(&run.id);
        settle_stopped_run(
            state,
            store,
            &run,
            spec.as_ref(),
            policy.max_consecutive_failures,
            disp,
            committed_state,
            now,
        )
        .await;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn settle_stopped_run(
    state: &AppState,
    store: &Store,
    run: &AutomationRunRecord,
    spec: Option<&AutomationSpecV1>,
    max_consecutive_failures: i64,
    disposition: StateDisposition,
    committed_state: Option<(i64, String)>,
    now: i64,
) {
    if run.stop_reason.as_deref() == Some("run_timeout") {
        let _ = settle_failed(
            state,
            store,
            run,
            spec,
            max_consecutive_failures,
            "run_timeout",
            "Automation run exceeded timeout and was stopped",
            disposition,
            committed_state,
            now,
        )
        .await;
    } else {
        let _ = settle_cancelled(
            state,
            store,
            run,
            spec,
            max_consecutive_failures,
            run.stop_reason.as_deref().unwrap_or("stopped"),
            disposition,
            committed_state,
            now,
        )
        .await;
    }
}

/// F22: Continuous post-restart reconciliation of active runs without an
/// in-process observer. Enforces deadlines, resolves `Settling` checkpoint
/// uncertainty via `ReconcileAutomationRun`, and inspects true broker liveness.
async fn reconcile_orphaned_active_runs(
    state: &Arc<AppState>,
    store: &Store,
    policy: ServicePolicy,
    startup_ms: i64,
    now: i64,
) -> anyhow::Result<()> {
    let active = store.active_automation_runs_for_recovery().await?;
    for run in active {
        if matches!(
            run.state,
            RunState::Admitted
                | RunState::DeferredQuota
                | RunState::DeferredCapacity
                | RunState::Stopping
        ) {
            continue;
        }
        if state.automations.has_observer(&run.id) || state.automations.is_backed_off(&run.id, now)
        {
            continue;
        }
        if run.state == RunState::Settling {
            reconcile_settling_run(state, store, &run, policy, now).await;
            continue;
        }
        reconcile_one_orphaned_run(state, store, &run, policy, startup_ms, now).await;
    }
    Ok(())
}

async fn reconcile_settling_run(
    state: &Arc<AppState>,
    store: &Store,
    run: &AutomationRunRecord,
    policy: ServicePolicy,
    now: i64,
) {
    let machine_ready = state.machine_control.machine_supports(
        &run.execution_machine_id,
        AUTOMATION_EXECUTION_PROTOCOL_VERSION,
    );
    if !machine_ready {
        if is_machine_revoked_or_missing(store, &run.execution_machine_id).await {
            let spec = load_run_spec(store, &run.revision_id).await;
            settle_revoked_machine_run(
                state,
                store,
                run,
                spec.as_ref(),
                policy,
                "Execution Machine was revoked before checkpoint reconciliation completed",
                now,
            )
            .await;
            return;
        }
        state
            .automations
            .record_backoff(&run.id, &run.execution_machine_id, now);
        return;
    }
    let Some(spec) = load_run_spec(store, &run.revision_id).await else {
        return;
    };
    let resp = state
        .machine_control
        .execution_request(
            &run.execution_machine_id,
            ExecRequest {
                service_id: state.service_id.clone(),
                machine_id: run.execution_machine_id.clone(),
                action: ExecAction::ReconcileAutomationRun {
                    automation_id: run.automation_id.clone(),
                    run_id: run.id.clone(),
                    session_id: run.session_id.clone(),
                },
            },
        )
        .await;
    let already_committed = match resp {
        Ok(ExecResponse::AutomationReconciled {
            checkpoint_disposition,
            state_version,
            state_digest,
            ..
        }) => (checkpoint_disposition.as_deref() == Some("committed"))
            .then_some((state_version, state_digest)),
        _ => {
            state
                .automations
                .record_backoff(&run.id, &run.execution_machine_id, now);
            return;
        }
    };

    let (terminal, unstructured, headline, commit_state) = if run.session_id.is_none() {
        (
            RunState::Quiet,
            false,
            format!("{} (quiet preflight)", spec.title),
            true,
        )
    } else if run.malformed_outcome_attempted {
        (
            RunState::Failed,
            false,
            "Malformed structured outcome payload".to_owned(),
            false,
        )
    } else {
        let (t, u, h) = resolve_turn_outcome(run, &spec);
        let commit = matches!(
            t,
            RunState::Completed | RunState::Quiet | RunState::NeedsAttention
        );
        (t, u, h, commit)
    };

    let (committed_ver, state_digest, disposition) = match resolve_settling_checkpoint(
        state,
        store,
        run,
        &spec,
        policy,
        already_committed,
        commit_state,
        now,
    )
    .await
    {
        Some(resolved) => resolved,
        None => return,
    };

    let notify_cat = notify_category_for(&spec, terminal);
    let is_scheduled = run.trigger_source != TriggerSource::Manual;
    let next_after = if is_scheduled {
        next_slot_after_completion(&run.automation_id, &spec, now)
    } else {
        None
    };
    let _ = store
        .settle_automation_run_terminal(&SettleRunInput {
            run_id: run.id.clone(),
            terminal_state: terminal,
            max_consecutive_failures: policy.max_consecutive_failures,
            headline: Some(headline),
            summary_md: run.summary_md.clone(),
            outcome_json: run.outcome_json.clone(),
            artifacts_json: run.artifacts_json.clone(),
            unstructured,
            usage_json: run.usage_json.clone(),
            error_code: (terminal == RunState::Failed)
                .then(|| "malformed_outcome_payload".to_owned()),
            error_detail: None,
            committed_state_version: committed_ver,
            state_digest,
            state_disposition: Some(disposition),
            notify_category: notify_cat.map(str::to_owned),
            notify_expires_at_ms: notify_cat.map(|_| now.saturating_add(NOTIFY_EXPIRY_MS)),
            next_slot_after_completion: next_after,
            update_schedule_anchor: is_scheduled,
            now_ms: now,
        })
        .await;
    if let Some(sid) = run.session_id.as_deref() {
        let _ = state.supervisor.stop_automation_worker(sid);
    }
    state.automations.clear_backoff(&run.id);
    state.automations.wake();
}

#[allow(clippy::too_many_arguments)]
async fn resolve_settling_checkpoint(
    state: &Arc<AppState>,
    store: &Store,
    run: &AutomationRunRecord,
    spec: &AutomationSpecV1,
    policy: ServicePolicy,
    already_committed: Option<(i64, String)>,
    commit_state: bool,
    now: i64,
) -> Option<(Option<i64>, Option<String>, StateDisposition)> {
    if let Some((ver, dig)) = already_committed {
        return Some((Some(ver), Some(dig), StateDisposition::Committed));
    }
    match commit_machine_checkpoint(
        state,
        &run.execution_machine_id,
        &run.automation_id,
        &run.id,
        run.base_state_version,
        commit_state,
    )
    .await
    {
        Ok((disp, ver, dig)) => Some((
            (disp == StateDisposition::Committed).then_some(ver),
            (disp == StateDisposition::Committed).then_some(dig),
            disp,
        )),
        Err(CheckpointError::Transport(_)) => {
            state
                .automations
                .record_backoff(&run.id, &run.execution_machine_id, now);
            None
        }
        Err(CheckpointError::Refused(code)) => {
            state.automations.clear_backoff(&run.id);
            let _ = settle_failed(
                state,
                store,
                run,
                Some(spec),
                policy.max_consecutive_failures,
                "checkpoint_refused",
                &format!("Machine refused checkpoint commit during reconciliation: {code}"),
                StateDisposition::Unchanged,
                None,
                now,
            )
            .await;
            None
        }
    }
}

async fn reconcile_one_orphaned_run(
    state: &Arc<AppState>,
    store: &Store,
    run: &AutomationRunRecord,
    policy: ServicePolicy,
    startup_ms: i64,
    now: i64,
) {
    // Check persisted TurnEnd first — handles cases where TurnEnd committed
    // right before Controller restart even before Machine reconnects.
    let evidence = try_finalize_persisted_turn_end(state, store, run, policy).await;
    if matches!(evidence, Ok(true)) {
        return;
    }

    let spec = load_run_spec(store, &run.revision_id).await;
    let timeout_ms = spec
        .as_ref()
        .and_then(|s| parse_duration_ms(&s.agent.timeout).ok())
        .unwrap_or(policy.default_timeout_ms)
        .clamp(60_000, policy.max_timeout_ms);
    let started_at = run.started_at_ms.unwrap_or(run.created_at_ms);
    // Always enforce the run deadline BEFORE trusting `worker_alive: true`.
    if now.saturating_sub(started_at) >= timeout_ms {
        if run.session_id.is_some() || run.worker_epoch.is_some() {
            let _ = store
                .request_stop_automation_run(&run.id, "run_timeout", now)
                .await;
            if let Some(sid) = run.session_id.as_deref() {
                let _ = state.supervisor.cancel_automation_turn(sid);
                let _ = state.supervisor.stop_automation_worker(sid);
            }
            state.automations.clear_backoff(&run.id);
            state.automations.notify_stop();
        } else {
            let _ = settle_failed(
                state,
                store,
                run,
                spec.as_ref(),
                policy.max_consecutive_failures,
                "run_timeout",
                "Automation run exceeded timeout before launch",
                StateDisposition::NeverStaged,
                None,
                now,
            )
            .await;
        }
        return;
    }

    if evidence.is_err() {
        state
            .automations
            .record_backoff(&run.id, &run.execution_machine_id, now);
        return;
    }

    // Re-attach live observer ONLY if Hub holds a genuinely live runtime worker.
    if let Some(session_id) = run.session_id.as_deref()
        && let Some(info) = state.hub.session_info(session_id)
        && matches!(info.meta.status, Status::Busy | Status::Running)
        && state.supervisor.has_live_worker(session_id)
    {
        if let Some(guard) = ObserverGuard::acquire(state, &run.id) {
            let st = Arc::clone(state);
            let run_clone = run.clone();
            tokio::spawn(async move {
                let _guard = guard;
                observe_bound_run(st, run_clone, None).await;
            });
        }
        return;
    }

    let machine_ready = state.machine_control.machine_supports(
        &run.execution_machine_id,
        AUTOMATION_EXECUTION_PROTOCOL_VERSION,
    );
    if machine_ready {
        reconcile_orphaned_on_machine(state, store, run, spec.as_ref(), policy, now).await;
        return;
    }

    // Execution Machine offline after restart: permanently revoked Machines fail
    // closed immediately; otherwise only pre-session runs fail after reconnect
    // grace while started runs wait for reconnect (or enter `Stopping` on timeout).
    if is_machine_revoked_or_missing(store, &run.execution_machine_id).await {
        settle_revoked_machine_run(
            state,
            store,
            run,
            spec.as_ref(),
            policy,
            "Execution Machine was revoked before run reconciliation completed",
            now,
        )
        .await;
        return;
    }
    let pre_session = run.session_id.is_none() && run.worker_epoch.is_none();
    if pre_session && now.saturating_sub(startup_ms) >= RECONNECT_RECOVERY_GRACE_MS {
        state.automations.clear_backoff(&run.id);
        let _ = settle_failed(
            state,
            store,
            run,
            spec.as_ref(),
            policy.max_consecutive_failures,
            "controller_restarted_interrupted",
            "Run could not be reconciled after Controller restart before reconnect grace",
            StateDisposition::NeverStaged,
            None,
            now,
        )
        .await;
    } else {
        state
            .automations
            .record_backoff(&run.id, &run.execution_machine_id, now);
    }
}

async fn reconcile_orphaned_on_machine(
    state: &Arc<AppState>,
    store: &Store,
    run: &AutomationRunRecord,
    spec: Option<&AutomationSpecV1>,
    policy: ServicePolicy,
    now: i64,
) {
    let resp = state
        .machine_control
        .execution_request(
            &run.execution_machine_id,
            ExecRequest {
                service_id: state.service_id.clone(),
                machine_id: run.execution_machine_id.clone(),
                action: ExecAction::ReconcileAutomationRun {
                    automation_id: run.automation_id.clone(),
                    run_id: run.id.clone(),
                    session_id: run.session_id.clone(),
                },
            },
        )
        .await;
    match resp {
        Ok(ExecResponse::AutomationReconciled {
            worker_alive: true, ..
        }) => {
            // Worker is confirmed alive on Machine; back off and re-check TurnEnd/deadline.
            state
                .automations
                .record_backoff(&run.id, &run.execution_machine_id, now);
        }
        Ok(ExecResponse::AutomationReconciled {
            worker_alive: false,
            checkpoint_disposition,
            state_version,
            state_digest,
        }) => {
            match try_finalize_persisted_turn_end(state, store, run, policy).await {
                Ok(true) => return,
                Ok(false) => {}
                Err(()) => {
                    state
                        .automations
                        .record_backoff(&run.id, &run.execution_machine_id, now);
                    return;
                }
            }
            let (disp, committed) = if checkpoint_disposition.as_deref() == Some("committed") {
                (
                    StateDisposition::Committed,
                    Some((state_version, state_digest)),
                )
            } else {
                match commit_machine_checkpoint(
                    state,
                    &run.execution_machine_id,
                    &run.automation_id,
                    &run.id,
                    run.base_state_version,
                    false,
                )
                .await
                {
                    Ok((StateDisposition::Committed, ver, dig)) => {
                        (StateDisposition::Committed, Some((ver, dig)))
                    }
                    Ok((disp, _, _)) => (disp, None),
                    Err(_) => {
                        state
                            .automations
                            .record_backoff(&run.id, &run.execution_machine_id, now);
                        return;
                    }
                }
            };
            state.automations.clear_backoff(&run.id);
            let _ = settle_failed(
                state,
                store,
                run,
                spec,
                policy.max_consecutive_failures,
                "worker_lost_after_restart",
                "Execution Machine confirmed worker exited without TurnEnd",
                disp,
                committed,
                now,
            )
            .await;
        }
        _ => {
            state
                .automations
                .record_backoff(&run.id, &run.execution_machine_id, now);
        }
    }
}

async fn try_finalize_persisted_turn_end(
    state: &Arc<AppState>,
    store: &Store,
    run: &AutomationRunRecord,
    policy: ServicePolicy,
) -> Result<bool, ()> {
    let Some(session_id) = run.session_id.as_deref() else {
        return Ok(false);
    };
    let stop_reason = match persisted_turn_end(state, session_id, run.command_id.as_deref()).await {
        Ok(Some(reason)) => reason,
        Ok(None) => return Ok(false),
        Err(error) => {
            tracing::warn!(%error, run = %run.id, "automation history unavailable; defer settlement");
            // A transient read failure must not authorize a negative checkpoint.
            return Err(());
        }
    };
    let Ok(Some(revision)) = store.get_automation_revision(&run.revision_id).await else {
        return Err(());
    };
    let Ok(spec) = serde_json::from_str::<AutomationSpecV1>(&revision.canonical_config_json) else {
        return Err(());
    };
    let res = if matches!(stop_reason.as_str(), "end_turn" | "EndTurn") {
        Ok(())
    } else {
        Err((
            "turn_aborted",
            format!("Recovered turn ended with stop_reason `{stop_reason}`"),
        ))
    };
    finalize_observed_turn(state, store, &revision, &spec, run, session_id, policy, res).await;
    Ok(true)
}

// Evidence can change after a scan. Refuse just that item, keeping SQL
// errors visible to the scheduler.
fn eligible<T>(result: anyhow::Result<Option<T>>) -> anyhow::Result<Option<T>> {
    match result {
        Err(error) if crate::store::automations::binding_refused(&error) => {
            tracing::warn!(%error,"automation grant refused");
            Ok(None)
        }
        other => other,
    }
}

/// F15/F16: Due scheduled automation evaluation with full CAS snapshot fencing.
async fn process_due_automations(
    state: &Arc<AppState>,
    store: &Store,
    policy: ServicePolicy,
    now: i64,
) -> anyhow::Result<()> {
    let due = store.due_automations(now, 32).await?;
    for automation in due {
        let Some(rev_id) = automation.active_revision_id.as_deref() else {
            continue;
        };
        let Some(revision) = eligible(store.executable_automation_revision(rev_id).await)? else {
            continue;
        };
        let Ok(spec) = serde_json::from_str::<AutomationSpecV1>(&revision.canonical_config_json)
        else {
            continue;
        };
        let (Some(slot_ms), Some(due_ms)) = (automation.next_slot_at_ms, automation.next_due_at_ms)
        else {
            continue;
        };
        let anchor = automation.schedule_anchor_ms.unwrap_or(now);
        match evaluate_misfire(&automation.id, &spec.trigger, anchor, slot_ms, due_ms, now)? {
            MisfireDecision::NotDueYet => continue,
            MisfireDecision::SkippedMisfire {
                skipped_slot_ms,
                next_slot,
                ..
            } => {
                let Some(_) = eligible(
                    store
                        .advance_automation_schedule_neutral(&AdvanceScheduleNeutralInput {
                            automation_id: automation.id.clone(),
                            expected_revision_id: rev_id.to_owned(),
                            expected_pause_epoch: automation.pause_epoch,
                            expected_next_slot_at_ms: slot_ms,
                            expected_next_due_at_ms: due_ms,
                            last_scheduled_slot_ms: skipped_slot_ms,
                            next_slot_at_ms: next_slot.map(|s| s.nominal_slot_ms),
                            next_due_at_ms: next_slot.map(|s| s.due_at_ms),
                            now_ms: now,
                        })
                        .await
                        .map(Some),
                )?
                else {
                    continue;
                };
            }
            MisfireDecision::RunNow {
                nominal_slot_ms,
                due_at_ms,
                next_slot,
                ..
            } => {
                let is_after_completion = spec.trigger.kind == TriggerKind::Interval
                    && spec.trigger.interval_anchor == IntervalAnchor::AfterCompletion;
                let (next_slot_ms, next_due_ms, next_on_skip) = if is_after_completion {
                    let skip_next = compute_next_slot(
                        &automation.id,
                        &spec.trigger,
                        anchor,
                        Some(nominal_slot_ms),
                        now,
                    )?
                    .map(|s| (s.nominal_slot_ms, s.due_at_ms));
                    (None, None, skip_next)
                } else {
                    (
                        next_slot.map(|s| s.nominal_slot_ms),
                        next_slot.map(|s| s.due_at_ms),
                        None,
                    )
                };
                let Some(outcome) = eligible(
                    store
                        .claim_scheduled_automation_slot(&ClaimScheduledSlotInput {
                            automation_id: automation.id.clone(),
                            expected_revision_id: rev_id.to_owned(),
                            expected_pause_epoch: automation.pause_epoch,
                            expected_next_slot_at_ms: slot_ms,
                            expected_next_due_at_ms: due_ms,
                            nominal_slot_ms,
                            due_at_ms,
                            next_slot_at_ms: next_slot_ms,
                            next_due_at_ms: next_due_ms,
                            next_slot_on_skip: next_on_skip,
                            overlap_policy: overlap_policy_str(&spec).to_owned(),
                            limits: policy.admission_limits(),
                            now_ms: now,
                        })
                        .await
                        .map(Some),
                )?
                else {
                    continue;
                };
                match outcome {
                    AdmitRunOutcome::QueuedFollowup {
                        stopping_previous_run_id: Some(_),
                        ..
                    } => {
                        state.automations.notify_stop();
                    }
                    AdmitRunOutcome::Admitted { .. } | AdmitRunOutcome::QueuedFollowup { .. } => {
                        state.automations.wake();
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

/// F14/F16: Re-admit due deferred runs under shared capacity locks (preserving
/// `defer_expires_at_ms`) or expire them while advancing `after_completion`.
async fn process_due_deferred_runs(
    state: &Arc<AppState>,
    store: &Store,
    policy: ServicePolicy,
    now: i64,
) -> anyhow::Result<()> {
    let deferred = store.due_deferred_automation_runs(now, 32).await?;
    for run in deferred {
        if run.defer_expires_at_ms.is_some_and(|exp| exp <= now) {
            let spec = load_run_spec(store, &run.revision_id).await;
            let is_scheduled = run.trigger_source != TriggerSource::Manual;
            let next_after = if is_scheduled {
                spec.as_ref()
                    .and_then(|s| next_slot_after_completion(&run.automation_id, s, now))
            } else {
                None
            };
            let _ = store
                .settle_automation_run_terminal(&SettleRunInput {
                    run_id: run.id.clone(),
                    terminal_state: RunState::DeferredExpired,
                    max_consecutive_failures: policy.max_consecutive_failures,
                    headline: Some("Run expired while deferred".to_owned()),
                    summary_md: None,
                    outcome_json: None,
                    artifacts_json: None,
                    unstructured: false,
                    usage_json: None,
                    error_code: Some("defer_expired".to_owned()),
                    error_detail: run.defer_reason.clone(),
                    committed_state_version: None,
                    state_digest: None,
                    state_disposition: Some(StateDisposition::NeverStaged),
                    notify_category: None,
                    notify_expires_at_ms: None,
                    next_slot_after_completion: next_after,
                    update_schedule_anchor: is_scheduled,
                    now_ms: now,
                })
                .await?;
            state.automations.clear_backoff(&run.id);
            state.automations.wake();
            continue;
        }
        let next_backoff = bounded_defer_backoff_ms(run.defer_attempts + 1);
        if eligible(
            store
                .re_admit_deferred_automation_run(
                    &run.id,
                    policy.admission_limits(),
                    next_backoff,
                    now,
                )
                .await,
        )?
        .is_some()
        {
            state.automations.wake();
        }
    }
    Ok(())
}

/// F13: Durable admitted-work dispatcher — claims every `admitted` run (whether
/// scheduled, manual, promoted `queue_one` follow-up, or recovered after restart)
/// atomically into `PreflightRunning` under capacity locks before spawning.
async fn dispatch_admitted_runs(
    state: &Arc<AppState>,
    store: &Store,
    policy: ServicePolicy,
    now: i64,
) -> anyhow::Result<()> {
    let admitted = store.list_admitted_automation_runs(32).await?;
    for run in admitted {
        let Some(guard) = ObserverGuard::acquire(state, &run.id) else {
            continue;
        };
        let claimed = eligible(
            store
                .claim_admitted_run_for_dispatch(
                    &run.id,
                    RunState::PreflightRunning,
                    policy.admission_limits(),
                    now,
                )
                .await,
        )?;
        let Some(claimed_run) = claimed else {
            continue;
        };
        let st = Arc::clone(state);
        let store_clone = store.clone();
        tokio::spawn(async move {
            execute_claimed_run(st, store_clone, claimed_run, guard).await;
        });
    }
    Ok(())
}

async fn load_run_spec(store: &Store, revision_id: &str) -> Option<AutomationSpecV1> {
    let rev = store
        .executable_automation_revision(revision_id)
        .await
        .ok()??;
    serde_json::from_str(&rev.canonical_config_json).ok()
}

pub(super) fn next_slot_after_completion(
    automation_id: &str,
    spec: &AutomationSpecV1,
    now: i64,
) -> Option<(i64, i64)> {
    if spec.trigger.kind != TriggerKind::Interval
        || spec.trigger.interval_anchor != IntervalAnchor::AfterCompletion
    {
        return None;
    }
    compute_next_slot(automation_id, &spec.trigger, now, None, now)
        .ok()
        .flatten()
        .map(|s| (s.nominal_slot_ms, s.due_at_ms))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn settle_failed(
    state: &AppState,
    store: &Store,
    run: &AutomationRunRecord,
    spec: Option<&AutomationSpecV1>,
    max_consecutive_failures: i64,
    error_code: &str,
    error_detail: &str,
    disposition: StateDisposition,
    committed_state: Option<(i64, String)>,
    now: i64,
) -> anyhow::Result<()> {
    let bounded_detail: String = error_detail.chars().take(1024).collect();
    let is_scheduled = run.trigger_source != TriggerSource::Manual;
    let next_after = if is_scheduled {
        spec.and_then(|s| next_slot_after_completion(&run.automation_id, s, now))
    } else {
        None
    };
    let notify_failed = spec.is_none_or(|s| s.outcome.notify_on.iter().any(|k| k == "failed"));
    let (committed_state_version, state_digest) = match committed_state {
        Some((ver, dig)) => (Some(ver), Some(dig)),
        None => (None, None),
    };
    let _ = store
        .settle_automation_run_terminal(&SettleRunInput {
            run_id: run.id.clone(),
            terminal_state: RunState::Failed,
            max_consecutive_failures,
            headline: Some(format!("Run failed: {error_code}")),
            summary_md: None,
            outcome_json: None,
            artifacts_json: None,
            unstructured: false,
            usage_json: None,
            error_code: Some(error_code.to_owned()),
            error_detail: Some(bounded_detail),
            committed_state_version,
            state_digest,
            state_disposition: Some(disposition),
            notify_category: notify_failed.then(|| "failed".to_owned()),
            notify_expires_at_ms: notify_failed.then(|| now.saturating_add(NOTIFY_EXPIRY_MS)),
            next_slot_after_completion: next_after,
            update_schedule_anchor: is_scheduled,
            now_ms: now,
        })
        .await?;
    state.automations.clear_backoff(&run.id);
    state.automations.wake();
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn settle_cancelled(
    state: &AppState,
    store: &Store,
    run: &AutomationRunRecord,
    spec: Option<&AutomationSpecV1>,
    max_consecutive_failures: i64,
    error_code: &str,
    disposition: StateDisposition,
    committed_state: Option<(i64, String)>,
    now: i64,
) -> anyhow::Result<()> {
    let is_scheduled = run.trigger_source != TriggerSource::Manual;
    let next_after = if is_scheduled {
        spec.and_then(|s| next_slot_after_completion(&run.automation_id, s, now))
    } else {
        None
    };
    let (committed_state_version, state_digest) = match committed_state {
        Some((ver, dig)) => (Some(ver), Some(dig)),
        None => (None, None),
    };
    let _ = store
        .settle_automation_run_terminal(&SettleRunInput {
            run_id: run.id.clone(),
            terminal_state: RunState::Cancelled,
            max_consecutive_failures,
            headline: Some("Run cancelled".to_owned()),
            summary_md: None,
            outcome_json: None,
            artifacts_json: None,
            unstructured: false,
            usage_json: None,
            error_code: Some(error_code.to_owned()),
            error_detail: None,
            committed_state_version,
            state_digest,
            state_disposition: Some(disposition),
            notify_category: None,
            notify_expires_at_ms: None,
            next_slot_after_completion: next_after,
            update_schedule_anchor: is_scheduled,
            now_ms: now,
        })
        .await?;
    state.automations.clear_backoff(&run.id);
    state.automations.wake();
    Ok(())
}

pub fn overlap_policy_str(spec: &AutomationSpecV1) -> &'static str {
    match spec.trigger.overlap {
        crate::automations::spec::OverlapPolicy::Skip => "skip",
        crate::automations::spec::OverlapPolicy::QueueOne => "queue_one",
        crate::automations::spec::OverlapPolicy::CancelPrevious => "cancel_previous",
    }
}

#[tokio::test]
async fn refused_bindings_do_not_starve_due_runs() {
    use crate::store::automations::StageRevisionInput;
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    for n in 0..34 {
        let staged = store
            .stage_automation_revision(&StageRevisionInput {
                owner_user_id: "u-1".into(),
                operation_id: format!("op-{n}"),
                request_hash: "h-s1".into(),
                existing_automation_id: None,
                slug: format!("job-{n}"),
                title: "Push Job".into(),
                description: String::new(),
                definition_digest: if n == 33 {
                    "sha256:d1".into()
                } else {
                    "v2:sha256:missing".into()
                },
                bundle_definition_digest: "sha256:bd1".into(),
                context_tree_digest: "sha256:t1".into(),
                bundle_bytes: 256,
                canonical_config_json: "{}".into(),
                prompt_text: "hi".into(),
                context_files_json: "{}".into(),
                pinned_files_json: "{}".into(),
                execution_machine_id: "hawk".into(),
                execution_machine_fingerprint: "sha256:fp-hawk".into(),
                runtime_machine_id: "hawk".into(),
                runtime_machine_fingerprint: "sha256:fp-hawk".into(),
                workspace_id: String::new(),
                workspace_canonical_path: String::new(),
                pinned_runtime_id: None,
                pinned_exec_sha256: None,
                execution_profile: "read_only_offline".into(),
                provider_id: "codex".into(),
                provider_account_id: None,
                staged_by_session_id: None,
                caller_placement: None,
                max_automations_per_owner: 64,
                max_pending_revisions_per_automation: 5,
                max_owner_bytes: 32 * 1024 * 1024,
                now_ms: 1_700_000_000_000,
            })
            .await
            .unwrap();

        store.execute_for_test(&format!("UPDATE automations SET state='active', active_revision_id='{}', pending_revision_id=NULL,next_due_at_ms={n},next_slot_at_ms={n} WHERE id='{}'",staged.revision.id,staged.automation.id)).await.unwrap();
    }
    let due = store.due_automations(100, 32).await.unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].slug, "job-33");
    assert_eq!(
        store.earliest_automation_wake_ms(true).await.unwrap(),
        Some(33)
    );
    store
        .execute_for_test("UPDATE automation_revisions SET definition_digest='v2:sha256:missing'")
        .await
        .unwrap();
    let now = now_ms();
    assert!(
        store
            .earliest_automation_wake_ms(true)
            .await
            .unwrap()
            .unwrap()
            >= now + 30000
    );
}
