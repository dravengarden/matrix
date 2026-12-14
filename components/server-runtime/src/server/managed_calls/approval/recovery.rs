//! Startup recovery and the periodic expiry sweep of durable approvals
//! (`chg-0hf36e` §3), started by `managed_calls::Coordinator::start`.
//!
//! At start, pending `Decision::Session` policy widenings are replayed first,
//! then every live `waiting`/`decided` row and every pending pre-admission
//! deferred launch (regardless of `DECIDED_TTL`) is rehydrated into the
//! projection, active prompts are re-broadcast, and the pending launches are
//! driven to a durable settlement. The sweep expires elapsed rows, retries
//! unsettled launches and policy widenings, and prunes old terminal rows.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::durable::{apply_policy, now_ms, pending_launch};
use super::launch::{Launch, decode, launch, live_dispatch};
use super::{
    ApprovalKey, ApprovalScope, Approvals, Asked, DeferredCall, MCP_WAITING_TTL, WAITING_TTL,
    static_reason,
};
use crate::server::AppState;
use crate::store::{ApprovalState, ManagedCallApproval, PolicyApplyState, Store};

const SWEEP_INTERVAL: Duration = Duration::from_secs(30);
/// Prune terminal rows once an hour, keeping a week of history.
const PRUNE_EVERY_SWEEPS: u32 = 120;
const PRUNE_AFTER: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Recover durable approvals, then sweep them until shutdown.
pub fn spawn(state: &Arc<AppState>) {
    let Some(store) = state.store.clone() else {
        return;
    };
    let weak = Arc::downgrade(state);
    let mut shutdown = state.shutdown.clone();
    tokio::spawn(async move {
        let mut recovered = if let Some(state) = weak.upgrade() {
            recover_result(&state, &store, live_dispatch).await.is_ok()
        } else {
            return;
        };
        let mut sweeps: u32 = 0;
        loop {
            tokio::select! {
                _ = shutdown.wait_for(|stopping| *stopping) => return,
                () = tokio::time::sleep(SWEEP_INTERVAL) => {}
            }
            let Some(state) = weak.upgrade() else { return };
            sweeps = sweeps.wrapping_add(1);
            if !recovered {
                recovered = recover_result(&state, &store, live_dispatch).await.is_ok();
                if recovered {
                    continue;
                }
            }
            sweep(
                &state,
                &store,
                sweeps.is_multiple_of(PRUNE_EVERY_SWEEPS),
                live_dispatch,
            )
            .await;
        }
    });
}

/// Startup recovery; returns each pending launch's outcome.
#[cfg(test)]
pub(super) async fn recover<F, Fut>(
    state: &Arc<AppState>,
    store: &Store,
    dispatch: F,
) -> Vec<(String, Launch)>
where
    F: Fn(Arc<AppState>, crate::core::SessionMeta, DeferredCall) -> Fut,
    Fut: Future<Output = Value>,
{
    recover_result(state, store, dispatch)
        .await
        .unwrap_or_default()
}

async fn recover_result<F, Fut>(
    state: &Arc<AppState>,
    store: &Store,
    dispatch: F,
) -> Result<Vec<(String, Launch)>, ()>
where
    F: Fn(Arc<AppState>, crate::core::SessionMeta, DeferredCall) -> Fut,
    Fut: Future<Output = Value>,
{
    let now = now_ms();
    let rows = match store.load_recoverable_approvals(now).await {
        Ok(rows) => rows,
        Err(error) => {
            tracing::warn!(%error, "approval recovery unavailable; the sweep retries");
            return Err(());
        }
    };
    // A crash between a Session decision and its settings write must never
    // lose the widening: replay it before any prompt is shown again.
    replay_policies(state, store, &rows).await;
    let approvals = &state.managed_calls.approvals;
    let mut parents = BTreeSet::new();
    for row in &rows {
        if approvals.rehydrate(row, now) {
            parents.insert(row.parent_session_id.clone());
        }
    }
    for parent in &parents {
        if let Ok(revision) = store.approval_prompt_revision(parent).await {
            approvals.raise_revision(parent, revision);
        }
    }
    for row in rows
        .iter()
        .filter(|row| row.state == ApprovalState::Waiting)
    {
        state
            .hub
            .record_occurrence(crate::task_notifications::Occurrence::approval(
                &row.parent_session_id,
                &row.request_id,
            ));
    }
    for parent in &parents {
        broadcast(state, parent);
    }
    Ok(launch_pending(state, store, rows, &dispatch).await)
}

/// One sweep: expire elapsed rows, retry unsettled work, maybe prune.
pub(super) async fn sweep<F, Fut>(
    state: &Arc<AppState>,
    store: &Store,
    prune: bool,
    dispatch: F,
) -> Vec<(String, Launch)>
where
    F: Fn(Arc<AppState>, crate::core::SessionMeta, DeferredCall) -> Fut,
    Fut: Future<Output = Value>,
{
    let now = now_ms();
    match store.expire_approvals(now).await {
        Ok(parents) => {
            for parent in parents {
                reconcile(state, store, &parent).await;
                broadcast(state, &parent);
            }
        }
        Err(error) => tracing::warn!(%error, "approval expiry sweep failed"),
    }
    if prune {
        let before = now.saturating_sub(i64::try_from(PRUNE_AFTER.as_millis()).unwrap_or(0));
        if let Err(error) = store.prune_terminal_approvals(before).await {
            tracing::warn!(%error, "approval prune failed");
        }
    }
    let Ok(rows) = store.load_recoverable_approvals(now).await else {
        return Vec::new();
    };
    replay_policies(state, store, &rows).await;
    super::super::notice_delivery::recover_approval_notices(&state.hub, store).await;
    launch_pending(state, store, rows, &dispatch).await
}

async fn replay_policies(state: &AppState, store: &Store, rows: &[ManagedCallApproval]) {
    let mut by_parent: BTreeMap<&str, Vec<ManagedCallApproval>> = BTreeMap::new();
    for row in rows {
        if row.policy_apply_state == Some(PolicyApplyState::Pending) {
            by_parent
                .entry(row.parent_session_id.as_str())
                .or_default()
                .push(row.clone());
        }
    }
    for (parent, rows) in by_parent {
        if let Some(info) = state.hub.session_info(parent) {
            apply_policy(state, store, &info.meta, &rows).await;
        }
    }
}

async fn launch_pending<F, Fut>(
    state: &Arc<AppState>,
    store: &Store,
    rows: Vec<ManagedCallApproval>,
    dispatch: &F,
) -> Vec<(String, Launch)>
where
    F: Fn(Arc<AppState>, crate::core::SessionMeta, DeferredCall) -> Fut,
    Fut: Future<Output = Value>,
{
    let mut outcomes = Vec::new();
    for row in rows.into_iter().filter(pending_launch) {
        let outcome = launch(state, store, &row, dispatch).await;
        outcomes.push((row.approval_id, outcome));
    }
    outcomes
}

/// Drop projected instances the store no longer holds live.
async fn reconcile(state: &AppState, store: &Store, parent: &str) {
    let approvals = &state.managed_calls.approvals;
    for id in approvals.ids(parent) {
        let live = store
            .managed_call_approval(parent, &id)
            .await
            .map(|row| {
                row.is_some_and(|row| {
                    matches!(row.state, ApprovalState::Waiting | ApprovalState::Decided)
                })
            })
            .unwrap_or(true);
        if !live {
            approvals.forget(parent, &id);
        }
    }
}

fn broadcast(state: &AppState, parent: &str) {
    if let Some(info) = state.hub.session_info(parent) {
        let view = state
            .managed_calls
            .approvals
            .view(parent, &info.meta.provider);
        state.hub.broadcast_call_approval(parent, view);
    }
}

impl Approvals {
    /// Project one recoverable row. Returns whether it is now shown or held.
    pub(super) fn rehydrate(&self, row: &ManagedCallApproval, now_ms: i64) -> bool {
        let live = row.expires_at_ms > now_ms;
        match row.state {
            ApprovalState::Waiting if live => {
                let deferred = row
                    .deferred_call_json
                    .as_deref()
                    .and_then(|raw| decode(&row.approval_id, raw));
                // A restarted prompt lasts as long as an agent would keep
                // asking; a deferred call's prompt keeps its durable horizon.
                let ttl = if deferred.is_some() {
                    let left = u64::try_from(row.expires_at_ms - now_ms).unwrap_or(0);
                    Duration::from_millis(left).min(MCP_WAITING_TTL)
                } else {
                    WAITING_TTL
                };
                let asked = Asked {
                    approval_id: row.approval_id.clone(),
                    fingerprint: row.request_fingerprint.clone(),
                    agent: row.agent.clone(),
                    purpose: serde_json::from_str(&row.purpose_json).unwrap_or(Value::Null),
                    summary: row.summary.clone(),
                    reason: static_reason(&row.reason),
                    preset: row.preset.clone(),
                    ttl,
                    deferred,
                };
                let key = ApprovalKey {
                    request_id: row.request_id.clone(),
                    scope: ApprovalScope::of(row),
                };
                let mut parents = self.parents.lock();
                let entry = parents.entry(row.parent_session_id.clone()).or_default();
                entry.ask(key, asked, Instant::now());
                true
            }
            ApprovalState::Decided if live || pending_launch(row) => {
                self.project_decided(row);
                true
            }
            _ => false,
        }
    }
}
