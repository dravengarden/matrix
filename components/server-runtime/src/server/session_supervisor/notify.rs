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

/// Result of attempting to record one pending shared-cause notification.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum DeliveryOutcome {
    Inserted,
    AlreadyRecorded,
    NoLongerWaiting,
    RetryableFailure(String),
}

/// Record one shared-cause owner notification if and only if live Controller
/// state still confirms the global switch, opt-in, hold, and waiting work.
pub(super) async fn record_if_still_waiting(
    state: &AppState,
    meta: &SessionMeta,
    proposal: &NotificationProposal,
    now_ms: i64,
) -> DeliveryOutcome {
    if !state.service_config.get(&SESSIONS_SUPERVISOR_ENABLED) {
        return DeliveryOutcome::NoLongerWaiting;
    }
    let Some(owner) = meta.owner_user_id.as_deref() else {
        return DeliveryOutcome::NoLongerWaiting;
    };
    let Some(store) = state.store.as_ref() else {
        return DeliveryOutcome::RetryableFailure("store unavailable".into());
    };
    let (opted_in_db, pref_rev) = match store
        .session_supervisor_opt_in_with_revision(owner, &meta.id)
        .await
    {
        Ok(pair) => pair,
        Err(error) => {
            tracing::warn!(
                session = %meta.id,
                cause_id = %proposal.cause_id,
                %error,
                "failed to verify session supervisor opt-in before notifying"
            );
            return DeliveryOutcome::RetryableFailure(error.to_string());
        }
    };
    if !state
        .session_supervisor
        .set_cached_opt_in_at_rev(owner, &meta.id, opted_in_db, pref_rev)
    {
        return DeliveryOutcome::NoLongerWaiting;
    }
    if !session_waits_for_cause_sync(
        state,
        &meta.id,
        owner,
        &proposal.cause_id,
        &proposal.cause_epoch,
        now_ms,
    ) {
        return DeliveryOutcome::NoLongerWaiting;
    }
    let occurrence =
        Occurrence::supervisor_quota(&meta.id, owner, &proposal.cause_id, &proposal.cause_epoch);
    match store.record_occurrence_inserted(&occurrence, now_ms).await {
        Ok(true) => DeliveryOutcome::Inserted,
        Ok(false) => DeliveryOutcome::AlreadyRecorded,
        Err(error) => {
            tracing::warn!(
                session = %meta.id,
                cause_id = %proposal.cause_id,
                %error,
                "session supervisor notification could not be recorded"
            );
            DeliveryOutcome::RetryableFailure(error.to_string())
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
