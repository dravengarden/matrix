//! P10-B2 managed call, review, and delegation admission/reservation hooks.
//!
//! Default-off (`EnforcementMode::DefaultOff`) until persisted
//! `p10_admission_freezes.enforcement_enabled = true`:
//! - Frozen capability always fails closed (`admission_frozen`).
//! - Active mode enforces Guard A + Guard B + authenticated egress evidence,
//!   independent design vs implementation review round pools, atomic
//!   reservations, and refusal of retries/fallbacks when prior dispatch
//!   outcome is unknown (`P10ReservationState::Unknown`).

use super::super::AppState;
use super::coordinator::error;
use crate::core::SessionMeta;
use crate::managed_calls::lifecycle::{Record, State};
use crate::managed_calls::{Purpose, Request};
use crate::store::Store;
use crate::store::admission_ledger::{
    P10HardKind, P10ReservationKey, P10ReservationState, P10ReservationTransition,
};
use crate::supervisor::p10::{
    Condition, EnforcementMode, P10_CAP_MANAGED_CALL, P10_CAP_REVIEW, P10_SCOPE_GLOBAL,
    P10EffectGuard, P10LiveGateError, check_capability_gate, check_independent_review_rounds,
    check_no_unknown_prior_dispatch, reserve_controller_operation_if_active,
};
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::LazyLock;

static ACTIVE_CALL_GUARDS: LazyLock<Mutex<HashMap<(String, String), P10EffectGuard>>> =
    LazyLock::new(Mutex::default);

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis().max(1)
}

fn capabilities_for(purpose: Purpose) -> (&'static [&'static str], &'static str) {
    if purpose.is_review() {
        (&[P10_CAP_MANAGED_CALL, P10_CAP_REVIEW], P10_CAP_REVIEW)
    } else {
        (&[P10_CAP_MANAGED_CALL], P10_CAP_MANAGED_CALL)
    }
}

fn pool_and_kind(
    parent_session_id: &str,
    purpose: Purpose,
    owner_turn: i64,
) -> (String, String, P10HardKind, i64) {
    let window = format!("turn:{owner_turn}");
    match purpose {
        Purpose::DesignReview => (
            format!("review_design:{parent_session_id}"),
            window,
            P10HardKind::Reviews,
            6,
        ),
        Purpose::Review => (
            format!("review_impl:{parent_session_id}"),
            window,
            P10HardKind::Reviews,
            6,
        ),
        _ => (
            format!("managed_call:{parent_session_id}"),
            window,
            P10HardKind::Concurrency,
            256,
        ),
    }
}

fn refusal_from_gate_error(err: P10LiveGateError) -> Value {
    match err {
        P10LiveGateError::Frozen { .. } => error("admission_frozen", "not_submitted"),
        P10LiveGateError::UnknownPriorDispatch { .. } => {
            error("uncertain_prior_dispatch", "not_submitted")
        }
        P10LiveGateError::ReviewRoundLimitExceeded { .. } => {
            error("review_rounds_exhausted", "not_submitted")
        }
        P10LiveGateError::EgressEvidenceUnavailable { .. } | P10LiveGateError::GuardRefused(_) => {
            error("placement_denied", "not_submitted")
        }
        P10LiveGateError::AdmissionRejected(_) => error("budget_exhausted", "not_submitted"),
        P10LiveGateError::StoreUnavailable(_) => error("capacity", "not_submitted"),
    }
}

/// Gate and atomically reserve a managed call / review / delegation under the
/// Coordinator admission lock. Preserves exact existing behavior in `DefaultOff`
/// mode when unfrozen.
pub(super) async fn check_and_reserve_managed_call(
    state: &AppState,
    meta: &SessionMeta,
    target_provider: &str,
    request: &Request,
    owner_turn: i64,
) -> Result<(), Value> {
    let Some(store) = state.store.as_ref() else {
        return Ok(());
    };
    let (caps, primary) = capabilities_for(request.purpose);
    match check_capability_gate(store, &[P10_SCOPE_GLOBAL], caps, P10_SCOPE_GLOBAL, primary).await {
        Err(err) => return Err(refusal_from_gate_error(err)),
        Ok(EnforcementMode::DefaultOff) => return Ok(()),
        Ok(EnforcementMode::Active) => {}
    }

    let owner = meta.owner_user_id.as_deref().unwrap_or("local");
    let (pool, window, kind, limit_amount) = pool_and_kind(&meta.id, request.purpose, owner_turn);
    let own_key = P10ReservationKey {
        owner_user_id: owner.to_owned(),
        operation_id: request.request_id.clone(),
        effect_id: request.request_id.clone(),
        pool: pool.clone(),
        window_id: window.clone(),
        kind,
    };
    check_no_unknown_prior_dispatch(store, &own_key)
        .await
        .map_err(refusal_from_gate_error)?;
    // Never allow fallback/escalation if the prior call's dispatch outcome is unknown.
    if let Some(escalated_from) = request.labels.get("escalated_from") {
        let prev_key = P10ReservationKey {
            owner_user_id: owner.to_owned(),
            operation_id: escalated_from.clone(),
            effect_id: escalated_from.clone(),
            pool: pool.clone(),
            window_id: window.clone(),
            kind,
        };
        check_no_unknown_prior_dispatch(store, &prev_key)
            .await
            .map_err(refusal_from_gate_error)?;
    }
    if request.purpose.is_review() {
        let design_exp = store
            .p10_pool_exposure(
                owner,
                &format!("review_design:{}", meta.id),
                &window,
                P10HardKind::Reviews,
                limit_amount,
            )
            .await
            .map_err(|err| {
                tracing::warn!(%err, session = %meta.id, "P10 design review exposure query failed");
                error("capacity", "not_submitted")
            })?;
        let impl_exp = store
            .p10_pool_exposure(
                owner,
                &format!("review_impl:{}", meta.id),
                &window,
                P10HardKind::Reviews,
                limit_amount,
            )
            .await
            .map_err(|err| {
                tracing::warn!(%err, session = %meta.id, "P10 impl review exposure query failed");
                error("capacity", "not_submitted")
            })?;
        let design_used =
            u32::try_from(design_exp.settled.saturating_add(design_exp.held)).unwrap_or(u32::MAX);
        let impl_used =
            u32::try_from(impl_exp.settled.saturating_add(impl_exp.held)).unwrap_or(u32::MAX);
        let max_u32 = u32::try_from(limit_amount).unwrap_or(6);
        check_independent_review_rounds(
            request.purpose == Purpose::DesignReview,
            design_used,
            impl_used,
            max_u32,
            max_u32,
        )
        .map_err(refusal_from_gate_error)?;
    }

    let runtime_machine = state
        .supervisor
        .single_allowed_runtime_machine(target_provider)
        .unwrap_or(&meta.machine_id);
    let allowed = state
        .supervisor
        .runtime_allowed(target_provider, runtime_machine);
    let cond = if allowed {
        Condition::Verified
    } else {
        Condition::Failed
    };

    let guard = reserve_controller_operation_if_active(
        store,
        owner,
        &request.request_id,
        &request.request_id,
        target_provider,
        Some(runtime_machine),
        caps,
        primary,
        cond,
        cond,
        &pool,
        &window,
        kind,
        limit_amount,
        1,
        now_ms(),
    )
    .await
    .map_err(refusal_from_gate_error)?;
    if let Some(guard) = guard {
        ACTIVE_CALL_GUARDS
            .lock()
            .insert((meta.id.clone(), request.request_id.clone()), guard);
    }
    Ok(())
}

/// Recheck freeze status and transition any prepared P10 reservation to
/// `Dispatched` before the runner claims and launches the child worker.
pub(super) async fn check_and_mark_dispatched(
    store: &Store,
    _parent: &SessionMeta,
    record: &Record,
) -> Result<(), &'static str> {
    let (caps, primary) = capabilities_for(record.purpose);
    match check_capability_gate(store, &[P10_SCOPE_GLOBAL], caps, P10_SCOPE_GLOBAL, primary).await {
        Err(P10LiveGateError::Frozen { .. }) => return Err("admission_frozen"),
        Err(_) => return Err("capacity"),
        Ok(EnforcementMode::DefaultOff) => return Ok(()),
        Ok(EnforcementMode::Active) => {}
    }
    let guard = ACTIVE_CALL_GUARDS
        .lock()
        .get(&(
            record.placement.parent_session_id.clone(),
            record.request_id.clone(),
        ))
        .cloned();
    let Some(guard) = guard else {
        return Ok(());
    };
    let ts = now_ms();
    for key in &guard.keys {
        if let Some(row) = store.load_p10_reservation(key).await.map_err(|err| {
            tracing::warn!(%err, call = %record.call_id, "P10 reservation lookup failed");
            "capacity"
        })? {
            if row.state == P10ReservationState::Unknown {
                return Err("uncertain_prior_dispatch");
            }
            if row.state == P10ReservationState::Prepared {
                store
                    .p10_transition_reservation(key, &P10ReservationTransition::MarkDispatched, ts)
                    .await
                    .map_err(|err| {
                        tracing::warn!(%err, call = %record.call_id, "P10 MarkDispatched transition failed");
                        "admission_frozen"
                    })?;
            }
        }
    }
    Ok(())
}

/// Settle P10 reservations when a managed call reaches a terminal state.
/// - `Completed` -> `SettleFinal` with receipt ref `call_id`.
/// - `Cancelled`/`Failed` from `Queued` (proven non-dispatch) -> `MarkNonDispatch`.
/// - `Cancelled`/`Failed` after dispatch (timeout, crash, ambiguous send) ->
///   `MarkUnknown` (never auto-refunds).
pub(super) async fn settle_terminal_call(
    _state: &AppState,
    store: &Store,
    previous: &Record,
    next: &Record,
) {
    let Some(guard) = ACTIVE_CALL_GUARDS.lock().remove(&(
        next.placement.parent_session_id.clone(),
        next.request_id.clone(),
    )) else {
        return;
    };
    let ts = now_ms();
    let transition = match next.state {
        State::Completed => P10ReservationTransition::SettleFinal {
            receipt_ref: next.call_id.clone(),
            charged_amount: 1,
        },
        State::Cancelled | State::Failed if previous.state == State::Queued => {
            P10ReservationTransition::MarkNonDispatch {
                receipt_ref: next.call_id.clone(),
            }
        }
        State::Cancelled | State::Failed => P10ReservationTransition::MarkUnknown,
        _ => return,
    };
    for key in &guard.keys {
        if let Ok(Some(row)) = store.load_p10_reservation(key).await
            && matches!(
                row.state,
                P10ReservationState::Prepared | P10ReservationState::Dispatched
            )
        {
            let _ = store.p10_transition_reservation(key, &transition, ts).await;
        }
    }
}
