//! What an active call waits for before its agent can work: the result of an
//! identical review, or the end of a quota limit. Only an observation; the
//! gates decide on their own.

use serde_json::{Value, json};

use super::moved_session::round_state;
use super::runner::cmid;
use crate::managed_calls::lifecycle::{Record, State};
use crate::matrix_session_rules::work::RoundState;
use crate::server::AppState;
use crate::server::provider_accounts::controls::{
    ConfirmedQuotaHold, QuotaHoldCheck, inspect_quota_hold,
};
use crate::server::work_commands::Sessions;

/// Add `waiting_for` to an answer about `record`. A call whose prompt waits for
/// a quota is `queued` there: its agent does not run.
pub async fn add(state: &AppState, record: &Record, answer: &mut Value) {
    if let Some(hold) = held(state, record).await {
        answer["state"] = json!(State::Queued.code());
        answer["waiting_for"] = quota(&hold);
    } else if let Some(original) = original(state, record).await {
        answer["waiting_for"] = json!({"kind": "call", "call_id": original});
    }
}

/// The envelope of `record` with what it waits for.
pub async fn envelope(state: &AppState, record: &Record) -> Value {
    let mut answer = super::coordinator::envelope(record);
    add(state, record, &mut answer).await;
    answer
}

/// The same for the refusal to read a result that is not there yet.
pub async fn add_to_pending(
    state: &AppState,
    ledger: &crate::managed_calls::service::Ledger,
    call: &str,
    answer: &mut Value,
) {
    if answer["error"]["code"] != "not_ready" {
        return;
    }
    if let Ok(Some(record)) = ledger.inspect(call).await {
        let mut seen = json!({"state": record.state.code()});
        add(state, &record, &mut seen).await;
        answer["error"]["call_state"] = seen["state"].take();
        if let Some(waiting) = seen.get_mut("waiting_for") {
            answer["waiting_for"] = waiting.take();
        }
    }
}

fn quota(hold: &ConfirmedQuotaHold) -> Value {
    json!({"kind": "quota", "quota_group": hold.quota_group, "until_ms": hold.reset_at_ms})
}

/// The quota limit that keeps the prompt of a running call from its agent.
pub async fn held(state: &AppState, record: &Record) -> Option<ConfirmedQuotaHold> {
    if record.state != State::Running || record.cancel_requested_at_ms.is_some() {
        return None;
    }
    let child = record.child_session_id.as_str();
    let meta = state.hub.session_info(child)?.meta;
    let now = chrono::Utc::now().timestamp_millis();
    let QuotaHoldCheck::Confirmed(hold) = inspect_quota_hold(&state.accounts, &meta, now) else {
        return None;
    };
    unsent(state, child, &record.call_id).await.then_some(hold)
}

/// Whether the prompt still waits in the queue of the child.
async fn unsent(state: &AppState, child: &str, call: &str) -> bool {
    if !state.hub.is_actor_session(child) {
        return state.hub.has_queued_cmid(child, &cmid(call));
    }
    let desk = Sessions(state.session_maintenance.commands.clone());
    matches!(
        round_state(&desk, child, call).await,
        Ok(RoundState::Waiting)
    )
}

/// The earlier call whose result will answer this one.
async fn original(state: &AppState, record: &Record) -> Option<String> {
    let waits = record.state == State::Starting && record.cancel_requested_at_ms.is_none();
    if !waits || !record.purpose.is_review() {
        return None;
    }
    let parent = &record.placement.parent_session_id;
    let store = state.store.as_ref()?;
    let source = store.review_input_source(parent, &record.call_id).await;
    let original = source.ok()??.call_id;
    (original != record.call_id).then_some(original)
}

#[cfg(test)]
pub(in crate::server::managed_calls) mod tests;
