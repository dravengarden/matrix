//! Startup identity reconciliation, post-commit TurnEnd/prompt-echo consumers,
//! Plan-mode ConfigOptions watcher, independent 45 s HeartbeatLease loop, and
//! 10 s Reconciler (with Target orphan discovery & purge) for Stage 4 workflows.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use tokio::sync::{mpsc, watch};

use crate::account_controls::AccountState;
use crate::acp::AgentCommand;
use crate::core::{Outbound, Status};
use crate::machine_protocol::workflow::{
    Command as MachineWorkflowCommand, DEFAULT_LEASE_TTL_MS, ReconcileEntry,
    Response as MachineWorkflowResponse,
};
use crate::provider_account::ProviderAccountId;
use crate::runtime_wire::WorkflowAgentLaunchPolicy;
use crate::store::NoticeDeliveryState;
use crate::store::workflows::{
    SettleWorkflowTerminal, WorkflowAgentState, WorkflowCleanupState, WorkflowState,
};

use super::super::AppState;
use super::super::subagents::confirmed_session_mode;
use super::rpc::{on_child_turn_end_committed, recover_committed_turn_end_for_agent};
use super::spawn::cleanup_workflow_agent;
use super::{
    cancel_workflows_for_account, cancel_workflows_for_parent, current_boot_id,
    handle_terminal_report, is_start_in_flight, notify_sync_waiter, now_ms,
    on_parent_config_updated, stop_workflow_on_target_and_children,
    submit_workflow_notice_if_enqueued,
};

const RECONCILE_INTERVAL: Duration = Duration::from_secs(10);
const HEARTBEAT_LEASE_INTERVAL: Duration = Duration::from_secs(45);
const NOTICE_PAGE_SIZE: i64 = 100;
const IN_FLIGHT_START_GRACE_MS: i64 = 20_000;
const STALE_NOTICE_CLAIM_MS: i64 = 60_000;
const ORPHAN_PENDING_RPC_AGE_MS: i64 = 30_000;
const FULL_MANIFEST_SWEEP_EVERY_TICKS: u64 = 6;
const TARGET_PURGE_BATCH_LIMIT: i64 = 50;

static POST_COMMIT_TURN_END_TX: Mutex<Option<mpsc::UnboundedSender<(String, u64, String)>>> =
    Mutex::new(None);
static POST_COMMIT_PROMPT_ECHO_TX: Mutex<Option<mpsc::UnboundedSender<(String, u64)>>> =
    Mutex::new(None);

/// Called strictly AFTER `upsert_event_batch_with_anchors` commits in `store_writer.rs`.
pub fn notify_turn_ends_committed(turn_ends: Vec<(String, u64, String)>) {
    if turn_ends.is_empty() {
        return;
    }
    if let Some(tx) = POST_COMMIT_TURN_END_TX.lock().clone() {
        for item in turn_ends {
            let _ = tx.send(item);
        }
    }
}

/// Called strictly AFTER `upsert_event_batch_with_anchors` commits prompt echo
/// (`user_message_chunk`) events in `store_writer.rs`.
pub fn notify_prompt_echoes_committed(echoes: Vec<(String, u64)>) {
    if echoes.is_empty() {
        return;
    }
    if let Some(tx) = POST_COMMIT_PROMPT_ECHO_TX.lock().clone() {
        for item in echoes {
            let _ = tx.send(item);
        }
    }
}

/// Fail-closed startup reconciliation of Hub workflow child identities against
/// durable `workflow_agents` rows.
pub async fn reconcile_startup_identities(state: &AppState) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let Ok(agents) = store.non_confirmed_workflow_agents().await else {
        return;
    };
    let durable: Vec<(String, WorkflowAgentLaunchPolicy)> = agents
        .into_iter()
        .map(|a| {
            (
                a.session_id,
                WorkflowAgentLaunchPolicy {
                    workflow_id: a.workflow_id,
                    agent_id: a.agent_id,
                    parent_session_id: a.parent_session_id,
                    role: a.role,
                    type_name: a.type_name,
                    enable_write_tools: a.enable_write_tools,
                    enable_mcp_tools: a.enable_mcp_tools,
                    system_prompt: a.system_prompt,
                },
            )
        })
        .collect();
    state.hub.reconcile_workflow_agent_identities(&durable);
}

/// Main Controller background task for Stage 4 Target-hosted workflows.
pub async fn run_reconciler(state: Arc<AppState>, mut shutdown: watch::Receiver<bool>) {
    let (turn_tx, mut turn_rx) = mpsc::unbounded_channel::<(String, u64, String)>();
    *POST_COMMIT_TURN_END_TX.lock() = Some(turn_tx);
    let (echo_tx, mut echo_rx) = mpsc::unbounded_channel::<(String, u64)>();
    *POST_COMMIT_PROMPT_ECHO_TX.lock() = Some(echo_tx);

    let turn_state = Arc::clone(&state);
    let mut turn_shutdown = shutdown.clone();
    let turn_worker = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = turn_shutdown.changed() => {
                    if *turn_shutdown.borrow() {
                        return;
                    }
                }
                maybe = turn_rx.recv() => {
                    let Some((session_id, seq, stop_reason)) = maybe else {
                        return;
                    };
                    let st = Arc::clone(&turn_state);
                    tokio::spawn(async move {
                        on_child_turn_end_committed(&st, &session_id, seq, &stop_reason).await;
                    });
                }
                maybe = echo_rx.recv() => {
                    let Some((session_id, seq)) = maybe else {
                        return;
                    };
                    if let Some(store) = turn_state.store.as_ref() {
                        let _ = store
                            .stamp_workflow_agent_prompt_echo(
                                &session_id,
                                i64::try_from(seq).unwrap_or(0),
                                now_ms(),
                            )
                            .await;
                    }
                }
            }
        }
    });

    let cfg_state = Arc::clone(&state);
    let mut cfg_shutdown = shutdown.clone();
    let cfg_watcher = tokio::spawn(async move {
        let mut events = cfg_state.hub.subscribe();
        loop {
            tokio::select! {
                _ = cfg_shutdown.changed() => {
                    if *cfg_shutdown.borrow() {
                        return;
                    }
                }
                recv = events.recv() => {
                    match recv {
                        Ok(frame) => {
                            if let Outbound::ConfigOptions { session_id, .. } = frame.outbound()
                                && !cfg_state.hub.is_orchestrated_child(session_id)
                            {
                                let st = Arc::clone(&cfg_state);
                                let sid = session_id.clone();
                                tokio::spawn(async move {
                                    on_parent_config_updated(&st, &sid).await;
                                });
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    }
                }
            }
        }
    });

    // Dedicated independent task for 45 s HeartbeatLease renewal so slow Target
    // cleanup or reconciliation never starves healthy leases (M4).
    let lease_state = Arc::clone(&state);
    let mut lease_shutdown = shutdown.clone();
    let lease_worker = tokio::spawn(async move {
        let mut lease_tick = tokio::time::interval(HEARTBEAT_LEASE_INTERVAL);
        lease_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = lease_shutdown.changed() => {
                    if *lease_shutdown.borrow() {
                        return;
                    }
                }
                _ = lease_tick.tick() => {
                    heartbeat_active_leases(&lease_state).await;
                }
            }
        }
    });

    reconcile_once_with_sweep(&state, true).await;

    let mut reconcile_tick = tokio::time::interval(RECONCILE_INTERVAL);
    reconcile_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut tick_count: u64 = 0;

    loop {
        tokio::select! {
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    break;
                }
            }
            _ = reconcile_tick.tick() => {
                tick_count = tick_count.wrapping_add(1);
                let full_sweep = tick_count.is_multiple_of(FULL_MANIFEST_SWEEP_EVERY_TICKS);
                reconcile_once_with_sweep(&state, full_sweep).await;
            }
        }
    }

    *POST_COMMIT_TURN_END_TX.lock() = None;
    *POST_COMMIT_PROMPT_ECHO_TX.lock() = None;
    turn_worker.abort();
    cfg_watcher.abort();
    lease_worker.abort();
}

async fn account_is_stopped_or_revoking(
    store: &crate::store::Store,
    owner_user_id: &str,
    account_id: &str,
) -> bool {
    if account_id.is_empty() {
        return false;
    }
    if let Ok(Some(ctrl)) = store.account_control(account_id).await
        && ctrl.state != AccountState::Ok
    {
        return true;
    }
    if !owner_user_id.is_empty()
        && let Ok(parsed) = account_id.parse::<ProviderAccountId>()
        && matches!(
            store
                .provider_account_revocation(owner_user_id, &parsed)
                .await,
            Ok(Some(_))
        )
    {
        return true;
    }
    false
}

async fn heartbeat_active_leases(state: &Arc<AppState>) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let Ok(wfs) = store.non_terminal_or_unconfirmed_workflows().await else {
        return;
    };
    let mut join_set = tokio::task::JoinSet::new();
    for wf in wfs {
        if !matches!(wf.state, WorkflowState::Starting | WorkflowState::Running)
            || wf.plan_fence_pending
        {
            continue;
        }
        // Fail closed on Plan-mode downgrade or Account stop/revocation (H7, H12):
        // do NOT renew leases for workflows whose parent left default mode or
        // whose provider account is stopped/revoking; cancel them instead.
        if confirmed_session_mode(&state.hub, &wf.parent_session_id).as_deref() != Some("default") {
            let st = Arc::clone(state);
            let parent_id = wf.parent_session_id.clone();
            tokio::spawn(async move {
                cancel_workflows_for_parent(&st, &parent_id, true, "parent_left_default_mode")
                    .await;
            });
            continue;
        }
        if account_is_stopped_or_revoking(store, &wf.owner_user_id, &wf.provider_account_id).await {
            let st = Arc::clone(state);
            let acct_id = wf.provider_account_id.clone();
            tokio::spawn(async move {
                cancel_workflows_for_account(&st, &acct_id, "account_stopped_or_revoking").await;
            });
            continue;
        }
        let control = Arc::clone(&state.machine_control);
        join_set.spawn(async move {
            let _ = control
                .workflow_command(
                    &wf.target_machine_id,
                    MachineWorkflowCommand::HeartbeatLease {
                        workflow_id: wf.workflow_id,
                        run_incarnation: wf.run_incarnation,
                        lease_ttl_ms: DEFAULT_LEASE_TTL_MS,
                    },
                    Duration::from_secs(5),
                )
                .await;
        });
    }
    while join_set.join_next().await.is_some() {}
}

pub async fn reconcile_once(state: &Arc<AppState>) {
    reconcile_once_with_sweep(state, false).await;
}

async fn reconcile_once_with_sweep(state: &Arc<AppState>, full_manifest_sweep: bool) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let now = now_ms();
    reconcile_notices_and_agents(state, store, now).await;
    reconcile_workflows_with_targets(state, store, now, full_manifest_sweep).await;
    purge_confirmed_target_workflows(state, store, now).await;
}

/// Whether the transcript shows the notice, `None` when it cannot be read.
async fn notice_already_echoed_durably(
    store: &crate::store::Store,
    parent_session_id: &str,
    notice_text: &str,
) -> Option<bool> {
    const PAGE_SIZE: i64 = 500;
    let mut cursor = 0i64;
    loop {
        let rows = store
            .durable_session_events_after(parent_session_id, cursor, PAGE_SIZE)
            .await
            .ok()?;
        let count = i64::try_from(rows.len()).unwrap_or(0);
        if rows.is_empty() {
            return Some(false);
        }
        for (seq, payload) in rows {
            cursor = seq;
            if payload.get("kind").and_then(serde_json::Value::as_str) == Some("update")
                && payload
                    .pointer("/update/sessionUpdate")
                    .and_then(serde_json::Value::as_str)
                    == Some("user_message_chunk")
                && payload
                    .pointer("/update/content/text")
                    .and_then(serde_json::Value::as_str)
                    == Some(notice_text)
            {
                return Some(true);
            }
        }
        if count < PAGE_SIZE {
            return Some(false);
        }
    }
}

async fn reconcile_notices_and_agents(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    now: i64,
) {
    // 0. Fail ownerless pending RPC receipts left behind by a crashed Controller (M6).
    let _ = store
        .fail_orphaned_pending_rpc_receipts(now.saturating_sub(ORPHAN_PENDING_RPC_AGE_MS), now)
        .await;

    // The recovery of the calls does it for all notices that the actors have.
    if matches!(store.notices_tell_themselves().await, Ok(false)) {
        recover_notices(state, store, now).await;
    }

    // 3. Recover TurnEnds durably committed before a Controller restart (H15).
    if let Ok(running_agents) = store.running_workflow_agents_with_dispatch().await {
        for agent in running_agents {
            recover_committed_turn_end_for_agent(state, store, &agent).await;
        }
    }

    // 4. Reconcile workflow child agents (stopping cleanup + multi-turn cancel retry).
    if let Ok(agents) = store.non_confirmed_workflow_agents().await {
        for agent in agents {
            if agent.state == WorkflowAgentState::Stopping
                || (agent.state.is_terminal()
                    && agent.cleanup_state != WorkflowCleanupState::Confirmed)
            {
                let _ = cleanup_workflow_agent(state, &agent).await;
            } else if agent.cancel_requested_turn_seq == Some(agent.active_turn_seq)
                && matches!(
                    agent.state,
                    WorkflowAgentState::Starting | WorkflowAgentState::Running
                )
            {
                let _ = state
                    .supervisor
                    .send(&agent.session_id, AgentCommand::Cancel);
            }
        }
    }
}

async fn recover_notices(state: &Arc<AppState>, store: &crate::store::Store, now: i64) {
    // 1. Notice-driven promotion of orphaned/expired `pending_sync` notices -> `enqueued`.
    if let Ok(promoted) = store
        .promote_orphaned_pending_sync_notices(current_boot_id(), now)
        .await
    {
        for notice in promoted {
            submit_workflow_notice_if_enqueued(
                state,
                &notice.parent_session_id,
                &notice.completion_id,
            )
            .await;
        }
    }

    // 2. Dispatch unsettled `enqueued` workflow notices and recover stale claims (H19).
    let mut after: Option<(i64, String)> = None;
    loop {
        let cursor = after.as_ref().map(|(ms, id)| (*ms, id.as_str()));
        let Ok(page) = store
            .unsettled_workflow_notices_page(cursor, NOTICE_PAGE_SIZE)
            .await
        else {
            break;
        };
        if page.is_empty() {
            break;
        }
        for notice in &page {
            if notice.state != NoticeDeliveryState::Enqueued {
                continue;
            }
            if notice.dispatch_started_at_ms.is_none() {
                submit_workflow_notice_if_enqueued(
                    state,
                    &notice.parent_session_id,
                    &notice.completion_id,
                )
                .await;
            } else if let Some(started_ms) = notice.dispatch_started_at_ms
                && now.saturating_sub(started_ms) >= STALE_NOTICE_CLAIM_MS
            {
                let parent_idle = state
                    .hub
                    .session_info(&notice.parent_session_id)
                    .is_some_and(|info| {
                        !info.meta.closing && !matches!(info.meta.status, Status::Busy)
                    });
                if parent_idle
                    && notice_already_echoed_durably(
                        store,
                        &notice.parent_session_id,
                        &notice.notice_text,
                    )
                    .await
                        == Some(false)
                    && matches!(
                        store
                            .release_stale_workflow_notice_claim(&notice.completion_id, now)
                            .await,
                        Ok(true)
                    )
                {
                    submit_workflow_notice_if_enqueued(
                        state,
                        &notice.parent_session_id,
                        &notice.completion_id,
                    )
                    .await;
                }
            }
        }
        if i64::try_from(page.len()).unwrap_or(0) < NOTICE_PAGE_SIZE {
            break;
        }
        let last = page.last().expect("non-empty page");
        after = Some((last.created_at_ms, last.completion_id.clone()));
    }
}

async fn reconcile_workflows_with_targets(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    now: i64,
    full_manifest_sweep: bool,
) {
    let Ok(wfs) = store.non_terminal_or_unconfirmed_workflows().await else {
        return;
    };
    let mut by_machine: BTreeMap<String, Vec<crate::store::workflows::WorkflowRecord>> =
        BTreeMap::new();
    for wf in wfs {
        if wf.state == WorkflowState::Cancelling {
            let _ = stop_workflow_on_target_and_children(state, &wf, "reconcile_cancelling").await;
            continue;
        }
        if wf.state.is_active() && now >= wf.deadline_ms.saturating_add(30_000) {
            let _ = store
                .mark_workflow_cancelling(&wf.workflow_id, false, now)
                .await;
            let _ = stop_workflow_on_target_and_children(state, &wf, "deadline_expired").await;
            continue;
        }
        // Never ask the Target to reconcile (and tombstone) a freshly admitted
        // in-flight Start before its Start RPC has completed (M2).
        if wf.state == WorkflowState::Starting
            && (is_start_in_flight(&wf.workflow_id)
                || now.saturating_sub(wf.created_at_ms) < IN_FLIGHT_START_GRACE_MS)
        {
            continue;
        }
        if !wf.target_cleanup_confirmed {
            by_machine
                .entry(wf.target_machine_id.clone())
                .or_default()
                .push(wf);
        }
    }

    if full_manifest_sweep {
        for machine_id in state.machine_control.connected_workflow_machines() {
            if state.machine_control.workflows_ready(&machine_id) {
                by_machine.entry(machine_id).or_default();
            }
        }
    }

    for (machine_id, rows) in by_machine {
        if !state
            .machine_control
            .supports_workflows_protocol(&machine_id)
        {
            continue;
        }
        let expected_ids: Vec<String> = rows.iter().map(|w| w.workflow_id.clone()).collect();
        let expected_set: HashSet<&str> = expected_ids.iter().map(String::as_str).collect();
        let Ok(MachineWorkflowResponse::Reconciled { entries, .. }) = state
            .machine_control
            .workflow_command(
                &machine_id,
                MachineWorkflowCommand::Reconcile {
                    expected_ids: expected_ids.clone(),
                    include_all_manifests: full_manifest_sweep,
                },
                Duration::from_secs(15),
            )
            .await
        else {
            continue;
        };
        for entry in entries {
            match entry {
                ReconcileEntry::Running { workflow_id, .. } => {
                    if !expected_set.contains(workflow_id.as_str())
                        && !is_start_in_flight(&workflow_id)
                        && matches!(store.get_workflow_by_id(&workflow_id).await, Ok(None))
                    {
                        let _ = state
                            .machine_control
                            .workflow_command(
                                &machine_id,
                                MachineWorkflowCommand::Stop {
                                    workflow_id,
                                    reason: "orphan_unknown_to_controller".to_owned(),
                                },
                                Duration::from_secs(15),
                            )
                            .await;
                    }
                }
                ReconcileEntry::Terminal(report) => {
                    let wf_id = report.workflow_id.clone();
                    let confirmed = report.cleanup_confirmed;
                    handle_terminal_report(state, &machine_id, *report).await;
                    if confirmed
                        && !expected_set.contains(wf_id.as_str())
                        && matches!(store.get_workflow_by_id(&wf_id).await, Ok(None))
                    {
                        let _ = state
                            .machine_control
                            .workflow_command(
                                &machine_id,
                                MachineWorkflowCommand::Purge { workflow_id: wf_id },
                                Duration::from_secs(10),
                            )
                            .await;
                    }
                }
                ReconcileEntry::NotFoundTombstoned { workflow_id } => {
                    if let Some(wf) = rows.iter().find(|r| r.workflow_id == workflow_id) {
                        if !wf.state.is_terminal() {
                            let _ = store
                                .settle_workflow_terminal(SettleWorkflowTerminal {
                                    workflow_id: wf.workflow_id.clone(),
                                    terminal_state: WorkflowState::Interrupted,
                                    exit_code: None,
                                    error_line: None,
                                    error_message: Some(
                                        "workflow unit absent on Target Machine (tombstoned)"
                                            .to_owned(),
                                    ),
                                    output_tail: String::new(),
                                    output_total_bytes: 0,
                                    output_truncated: false,
                                    target_cleanup_confirmed: true,
                                    notice_text: format!(
                                        "[Matrix] Workflow {} interrupted (Target unit absent)",
                                        wf.workflow_id
                                    ),
                                    current_boot_id: current_boot_id().to_owned(),
                                    suppress_notice: wf.clear_generation > 0,
                                    now_ms: now_ms(),
                                })
                                .await;
                            notify_sync_waiter(&wf.workflow_id);
                        } else {
                            let _ = store
                                .mark_workflow_target_cleanup_confirmed(&wf.workflow_id, now_ms())
                                .await;
                        }
                    }
                }
            }
        }
    }
}

async fn purge_confirmed_target_workflows(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    now: i64,
) {
    let Ok(pending) = store
        .list_workflows_pending_target_purge(TARGET_PURGE_BATCH_LIMIT)
        .await
    else {
        return;
    };
    for wf in pending {
        if !state
            .machine_control
            .supports_workflows_protocol(&wf.target_machine_id)
        {
            continue;
        }
        if matches!(
            state
                .machine_control
                .workflow_command(
                    &wf.target_machine_id,
                    MachineWorkflowCommand::Purge {
                        workflow_id: wf.workflow_id.clone(),
                    },
                    Duration::from_secs(10),
                )
                .await,
            Ok(MachineWorkflowResponse::Purged { .. })
        ) {
            let _ = store
                .mark_workflow_target_purged(&wf.workflow_id, now)
                .await;
        }
    }
}
