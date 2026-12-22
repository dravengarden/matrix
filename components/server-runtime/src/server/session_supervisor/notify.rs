//! Prompt-free shared-cause owner notifications for `session-supervisor`.
//!
//! All notifications route through the existing `notification_intents` pipeline
//! and `WebPushPreferences`. Before recording and again directly before push
//! delivery (`input_still_waits`), Rust re-checks live Controller state.

use super::NotificationProposal;
use super::snapshot::session_waits_for_cause_sync;
use crate::config::schema::SESSIONS_SUPERVISOR_ENABLED;
use crate::core::SessionMeta;
use crate::server::AppState;
use crate::store::task_notifications::Intent;
use crate::task_notifications::{Occurrence, parse_supervisor_quota_key};

/// Record one shared-cause owner notification if and only if live Controller
/// state still confirms the global switch, opt-in, hold, and waiting work.
pub(super) async fn record_if_still_waiting(
    state: &AppState,
    meta: &SessionMeta,
    proposal: &NotificationProposal,
    now_ms: i64,
) -> bool {
    if !state.service_config.get(&SESSIONS_SUPERVISOR_ENABLED) {
        return false;
    }
    let Some(owner) = meta.owner_user_id.as_deref() else {
        return false;
    };
    let Some(store) = state.store.as_ref() else {
        return false;
    };
    if !store
        .session_supervisor_opt_in(owner, &meta.id)
        .await
        .unwrap_or(false)
    {
        return false;
    }
    if !session_waits_for_cause_sync(
        state,
        &meta.id,
        owner,
        &proposal.cause_id,
        &proposal.cause_epoch,
        now_ms,
    ) {
        return false;
    }
    let occurrence =
        Occurrence::supervisor_quota(&meta.id, owner, &proposal.cause_id, &proposal.cause_epoch);
    match store.record_occurrence(&occurrence, now_ms).await {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(
                session = %meta.id,
                cause_id = %proposal.cause_id,
                %error,
                "session supervisor notification could not be recorded"
            );
            false
        }
    }
}

/// Synchronous pre-send recheck invoked by `notifications::input_still_waits`.
/// Fails closed if the global switch is off, opt-in was removed, the session
/// was deleted/cleared, the hold ended, or no opted-in session still waits.
pub(in crate::server) fn notification_still_waits(
    state: &AppState,
    intent: &Intent,
    rest: &str,
) -> bool {
    if !state.service_config.get(&SESSIONS_SUPERVISOR_ENABLED) {
        return false;
    }
    let Some((owner, cause_id, cause_epoch)) = parse_supervisor_quota_key(rest) else {
        return false;
    };
    if owner != intent.owner_user_id {
        return false;
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    let sessions = state.session_supervisor.opted_in_sessions_for(owner);
    sessions.iter().any(|session_id| {
        session_waits_for_cause_sync(state, session_id, owner, cause_id, cause_epoch, now_ms)
    })
}
