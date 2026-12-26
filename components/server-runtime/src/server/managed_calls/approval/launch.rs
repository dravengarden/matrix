//! Pre-admission deferred calls and their durable outcome notices
//! (`chg-0hf36e` §3/§4).
//!
//! An approved deferred MCP call (`deferred_dispatch_state = 'pending'`) is
//! launched idempotently through `dispatch_calls_with_options`, which
//! deduplicates on `(parent_session_id, request_id)`. A started call settles
//! the row `dispatched`; a terminal start error atomically writes
//! `approval-notice:<approval_id>:failed`; a parent that is gone, closing or
//! in Trash discards the launch. A declined deferred call's
//! `approval-notice:<approval_id>:declined` is written in the decision
//! transaction. Each outcome notice is then queued under its completion id.

use std::future::Future;
use std::sync::Arc;

use serde_json::{Value, json};

use super::super::super::background_tasks::CallOrigin;
use super::durable::now_ms;
use super::{Decision, DeferredCall, Target};
use crate::core::WorkOwner;
use crate::managed_calls::Request;
use crate::server::AppState;
use crate::server::managed_calls::leased;
use crate::store::{
    ApprovalNoticeInput, ApprovalNoticeOutcome, DeferredSettlement, ManagedCallApproval, Store,
    approval_notice_completion_id,
};

/// The Cowboy delivery source of approval outcome notices.
pub const NOTICE_SOURCE: &str = "approval_notice";

/// Serialized pre-admission deferred call (`deferred_call_json`).
pub(super) fn encode(call: &DeferredCall) -> String {
    let origin = match &call.origin {
        CallOrigin::Mcp { action, operation } => {
            json!({"kind": "mcp", "action": action, "operation": operation})
        }
        CallOrigin::Gateway => json!({"kind": "gateway"}),
        CallOrigin::Repaired => json!({"kind": "repaired"}),
    };
    json!({
        "schema": 1,
        "requested": call.requested,
        "request": call.request,
        "preset": call.preset,
        "origin": origin,
    })
    .to_string()
}

pub(super) fn decode(approval_id: &str, raw: &str) -> Option<DeferredCall> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let request: Request = serde_json::from_value(value.get("request")?.clone()).ok()?;
    let origin = &value["origin"];
    let origin = match origin["kind"].as_str()? {
        "mcp" => CallOrigin::Mcp {
            action: origin["action"].as_str()?.to_owned(),
            operation: origin["operation"].as_str()?.to_owned(),
        },
        "gateway" => CallOrigin::Gateway,
        _ => CallOrigin::Repaired,
    };
    Some(DeferredCall {
        approval_id: approval_id.to_owned(),
        requested: value["requested"].as_str()?.to_owned(),
        request,
        preset: value["preset"].as_str().map(str::to_owned),
        origin,
    })
}

/// An approved deferred call delivers its completion to the parent.
pub fn ensure_approval_notice(request: &mut Request) {
    let key = crate::managed_calls::review::NOTIFY;
    if !request.labels.contains_key(key) && request.labels.len() < crate::managed_calls::MAX_LABELS
    {
        request.labels.insert(key.to_owned(), "parent".to_owned());
        if !crate::managed_calls::valid_labels(&request.labels) {
            request.labels.remove(key);
        }
    }
}

pub(super) fn declined_text(target: &Target) -> String {
    let title = target
        .deferred
        .as_ref()
        .and_then(|call| call.request.labels.get("title"))
        .map(String::as_str)
        .filter(|title| !title.is_empty())
        .unwrap_or("restricted preset call");
    let preset = target.preset.as_deref().unwrap_or("astra-max");
    format!(
        "[Matrix] Owner declined {preset} approval for operation {} ({title}). Fall back to automatic routing (omit preset) instead of retrying {preset}.",
        target.request_id
    )
}

fn failed_text(row: &ManagedCallApproval, detail: &str) -> String {
    let preset = row.preset.as_deref().unwrap_or("astra-max");
    format!(
        "[Matrix] Owner approved {preset} for operation {}, but the call could not start ({detail}).",
        row.request_id
    )
}

/// Queue a durable outcome notice under its completion id through the
/// rollback-safe confirmed queue writer before waking the parent. The
/// `approval_notices` row already exists; if the queue write fails, notice
/// recovery retries from that ledger.
pub(super) async fn enqueue_notice(
    state: &Arc<AppState>,
    row: &ManagedCallApproval,
    outcome: ApprovalNoticeOutcome,
    text: &str,
) {
    if state.hub.work_owner(&row.parent_session_id) != WorkOwner::Hub {
        return leased::outcomes_soon(state, &row.parent_session_id);
    }
    if let Some(store) = &state.store {
        match store.notices_tell_themselves().await {
            Ok(false) => {}
            // The parent hears of it from its notices.
            Ok(true) => return,
            Err(error) => {
                let error = format!("{error:#}");
                tracing::warn!(error, "nobody knows where the notices are; trying again");
                return retry_notices(state);
            }
        }
    }
    let parent = &row.parent_session_id;
    let Some(owner) = state
        .hub
        .session_info(parent)
        .map(|info| info.meta.owner_user_id)
    else {
        return;
    };
    let cmid = approval_notice_completion_id(&row.approval_id, outcome);
    let commit = crate::server::peer_notices::begin_confirmed_notice(&state.hub, parent).await;
    match crate::server::peer_notices::write_confirmed_notice(
        &state.hub,
        &commit,
        owner.as_deref(),
        &cmid,
        text,
    )
    .await
    {
        Ok(row_id) => {
            drop(commit);
            crate::server::peer_notices::wake_confirmed_notice(&state.hub, parent, &row_id);
        }
        Err(error) => {
            tracing::warn!(
                parent,
                cmid,
                %error,
                "approval outcome notice queue write failed; scheduling retry"
            );
            retry_notices(state);
        }
    }
}

fn retry_notices(state: &AppState) {
    if let Some(store) = state.store.clone() {
        let hub = state.hub.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            super::super::notice_delivery::recover_approval_notices(&hub, &store).await;
        });
    }
}

/// Without a Store nothing can launch (calls need their ledger); a decline
/// still tells the parent's agent to fall back.
pub(super) fn declined_without_store(
    state: &AppState,
    parent: &str,
    decision: Decision,
    deferred: Vec<DeferredCall>,
) {
    if decision != Decision::Decline {
        return;
    }
    for call in deferred {
        let target = Target {
            approval_id: call.approval_id.clone(),
            request_id: call.request.request_id.clone(),
            preset: call.preset.clone(),
            deferred: Some(call),
        };
        state.hub.submit_automatic(
            parent,
            declined_text(&target),
            approval_notice_completion_id(&target.approval_id, ApprovalNoticeOutcome::Declined),
            NOTICE_SOURCE,
        );
    }
}

/// What one launch attempt did.
#[derive(Debug, PartialEq, Eq)]
pub enum Launch {
    Dispatched(String),
    Failed,
    Discarded,
    /// Already settled elsewhere, or launching in this process now.
    Settled,
    /// Retryable; the row stays pending for the next sweep.
    Retry,
}

/// Launch approved deferred calls in the background.
pub(super) fn spawn(state: Arc<AppState>, rows: Vec<ManagedCallApproval>) {
    let Some(store) = state.store.clone() else {
        return;
    };
    tokio::spawn(async move {
        for row in rows {
            launch(&state, &store, &row, live_dispatch).await;
        }
    });
}

/// The production dispatcher: the parent's ledger and the managed-call
/// admission path, as if the agent submitted the call again.
pub(super) async fn live_dispatch(
    state: Arc<AppState>,
    meta: crate::core::SessionMeta,
    call: DeferredCall,
) -> Value {
    let Some(store) = state.store.clone() else {
        return retryable();
    };
    let Ok(ledger) =
        crate::managed_calls::service::Ledger::for_parent(store, &state.service_id, &meta)
    else {
        return retryable();
    };
    let preset = match call.request.conversation {
        crate::managed_calls::Conversation::Continue { .. } => None,
        crate::managed_calls::Conversation::Fresh {} => call.preset.clone(),
    };
    // Observe an already-committed call receipt before waiting for runtime
    // settlement or a live parent worker, verifying replay compatibility so an
    // unrelated call occupying the request id is settled as a conflict.
    match ledger.observe(&call.request.request_id).await {
        Ok(Some(existing)) => {
            if super::super::coordinator::replay::matches_replay(
                &existing,
                &call.requested,
                preset.as_deref(),
                &call.request,
            ) {
                super::super::runner::ensure_runner(&state, &existing);
                return json!({"schema":1,"state":"running","call_id":existing.call_id,"request_id":existing.request_id});
            }
            return super::super::coordinator::error("request_conflict", "not_submitted");
        }
        Ok(None) => {}
        Err(_) => return retryable(),
    }
    // Wait only while the parent's Machine is still reconnecting/reconciling
    // after a restart; a settled dormant (`Exited`) parent still launches its
    // approved deferred call and receives its completion notice.
    if state.hub.session_runtime_reconciliation_pending(&meta.id)
        || !crate::server::startup_tasks::runtime_machine_settled(
            &state.machine_control,
            &state.runtime_router,
            &meta.machine_id,
            false,
        )
    {
        return retryable();
    }
    let action = crate::managed_calls::protocol::Action::Start {
        provider: call.requested,
        request: Box::new(call.request),
        wait_ms: 0,
        preset,
    };
    super::super::coordinator::dispatch_calls_with_options(
        &state,
        &meta,
        &ledger,
        action,
        &call.origin,
        false,
    )
    .await
}

fn retryable() -> Value {
    json!({"schema":1,"state":"error","error":{"code":"capacity","admission":"not_submitted","retryable":true}})
}

/// Drive one pending deferred launch to a durable settlement.
pub(super) async fn launch<F, Fut>(
    state: &Arc<AppState>,
    store: &Store,
    row: &ManagedCallApproval,
    dispatch: F,
) -> Launch
where
    F: FnOnce(Arc<AppState>, crate::core::SessionMeta, DeferredCall) -> Fut,
    Fut: Future<Output = Value>,
{
    let approvals = &state.managed_calls.approvals;
    if !approvals.launching.lock().insert(row.approval_id.clone()) {
        return Launch::Settled;
    }
    let outcome = launch_once(state, store, row, dispatch).await;
    approvals.launching.lock().remove(&row.approval_id);
    if outcome == Launch::Retry {
        super::waiting_launch::waits(state, row);
    } else {
        approvals.forget(&row.parent_session_id, &row.approval_id);
        if (approvals.launches).forget(&row.parent_session_id, &row.approval_id) {
            super::waiting_launch::show(state, &row.parent_session_id);
        }
    }
    outcome
}

async fn launch_once<F, Fut>(
    state: &Arc<AppState>,
    store: &Store,
    row: &ManagedCallApproval,
    dispatch: F,
) -> Launch
where
    F: FnOnce(Arc<AppState>, crate::core::SessionMeta, DeferredCall) -> Fut,
    Fut: Future<Output = Value>,
{
    if !super::durable::pending_launch(row) {
        return Launch::Settled;
    }
    let parent = &row.parent_session_id;
    // It is on its way, or somebody has to look at it first.
    if state.hub.work_owner(parent) == WorkOwner::Nobody {
        return Launch::Retry;
    }
    let meta = state
        .hub
        .session_info(parent)
        .map(|info| info.meta)
        .filter(|meta| !meta.closing && meta.trashed_at_ms.is_none());
    let Some(meta) = meta else {
        return discard(store, row).await;
    };
    let call = row
        .deferred_call_json
        .as_deref()
        .and_then(|raw| decode(&row.approval_id, raw));
    let Some(mut call) = call else {
        return fail(state, store, row, "the approved call could not be restored").await;
    };
    ensure_approval_notice(&mut call.request);
    let check_preset = match call.request.conversation {
        crate::managed_calls::Conversation::Continue { .. } => None,
        crate::managed_calls::Conversation::Fresh {} => call.preset.clone(),
    };
    // Expiry closes admission, even for a deferred decision. A call that
    // already committed still needs its original settlement after a crash.
    if row.expires_at_ms <= now_ms() {
        let Ok(ledger) = crate::managed_calls::service::Ledger::for_parent(
            store.clone(),
            &state.service_id,
            &meta,
        ) else {
            return Launch::Retry;
        };
        return match ledger.observe(&row.request_id).await {
            Ok(Some(existing))
                if super::super::coordinator::replay::matches_replay(
                    &existing,
                    &call.requested,
                    check_preset.as_deref(),
                    &call.request,
                ) =>
            {
                settle_dispatched(store, row, &existing.call_id).await
            }
            Ok(_) => discard(store, row).await,
            Err(error) => retry(&error, row),
        };
    }
    let check_requested = call.requested.clone();
    let check_request = call.request.clone();
    let dispatched = dispatch(Arc::clone(state), meta.clone(), call);
    let outcome = leased::LAUNCH.scope(row.approval_id.clone(), dispatched);
    let outcome = outcome.await;
    if let Some(call_id) = outcome.get("call_id").and_then(Value::as_str) {
        return settle_dispatched(store, row, call_id).await;
    }
    let code = outcome
        .pointer("/error/code")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    if outcome.pointer("/error/retryable") == Some(&Value::Bool(true))
        || matches!(code, "capacity" | "ledger_unavailable")
    {
        return Launch::Retry;
    }
    // Re-check durable ledger before committing a terminal failure: the call
    // may already have committed before a late error or read failure. Only a
    // replay-compatible receipt settles as dispatched; an incompatible call is
    // settled as a conflict failure.
    if let Ok(ledger) =
        crate::managed_calls::service::Ledger::for_parent(store.clone(), &state.service_id, &meta)
    {
        match ledger.observe(&row.request_id).await {
            Ok(Some(existing)) => {
                if super::super::coordinator::replay::matches_replay(
                    &existing,
                    &check_requested,
                    check_preset.as_deref(),
                    &check_request,
                ) {
                    super::super::runner::ensure_runner(state, &existing);
                    return settle_dispatched(store, row, &existing.call_id).await;
                }
                return fail(state, store, row, "request_conflict").await;
            }
            Ok(None) => {}
            Err(error) => return retry(&error, row),
        }
    }
    let hint = outcome
        .pointer("/error/hint")
        .and_then(Value::as_str)
        .unwrap_or("");
    let detail = if hint.is_empty() {
        code.to_owned()
    } else {
        format!("{code}: {hint}")
    };
    fail(state, store, row, &detail).await
}

async fn settle_dispatched(store: &Store, row: &ManagedCallApproval, call_id: &str) -> Launch {
    match store
        .settle_deferred_approval_dispatched(
            &row.parent_session_id,
            &row.approval_id,
            &row.request_fingerprint,
            call_id,
            now_ms(),
        )
        .await
    {
        Ok(_) => Launch::Dispatched(call_id.to_owned()),
        Err(error) => retry(&error, row),
    }
}

fn retry(error: &anyhow::Error, row: &ManagedCallApproval) -> Launch {
    tracing::warn!(%error, approval = %row.approval_id, "deferred launch not settled; retrying");
    Launch::Retry
}

async fn discard(store: &Store, row: &ManagedCallApproval) -> Launch {
    match store
        .discard_deferred_approval(&row.parent_session_id, &row.approval_id, now_ms())
        .await
    {
        Ok(true) => Launch::Discarded,
        Ok(false) => Launch::Settled,
        Err(error) => retry(&error, row),
    }
}

async fn fail(
    state: &Arc<AppState>,
    store: &Store,
    row: &ManagedCallApproval,
    detail: &str,
) -> Launch {
    let parent = &row.parent_session_id;
    let notice = ApprovalNoticeInput {
        notice_text: failed_text(row, detail),
        clear_generation: store.session_widget_generation(parent).await.unwrap_or(0),
    };
    match store
        .settle_deferred_approval_failed(parent, &row.approval_id, &notice, now_ms())
        .await
    {
        Ok(DeferredSettlement::Settled) => {
            enqueue_notice(
                state,
                row,
                ApprovalNoticeOutcome::Failed,
                &notice.notice_text,
            )
            .await;
            Launch::Failed
        }
        Ok(DeferredSettlement::NotPending) => Launch::Settled,
        Ok(DeferredSettlement::ParentUnavailable) => discard(store, row).await,
        Err(error) => retry(&error, row),
    }
}
