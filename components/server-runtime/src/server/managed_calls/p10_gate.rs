//! P10-B2 managed call, review, and delegation admission/reservation hooks.
//!
//! Default-off (`EnforcementMode::DefaultOff`) until persisted
//! `p10_admission_freezes.enforcement_enabled = true`:
//! - Frozen capability always fails closed (`admission_frozen`).
//! - Active mode derives deterministic reservation keys from durable call
//!   records (surviving Controller restarts without in-memory guard maps),
//!   resolves and pins the exact target child runtime Machine before reserving
//!   and rechecks it before claim, enforces independent design vs
//!   implementation review round pools, refuses escalation/fallback when prior
//!   call outcome is unknown/dispatched/unresolvable, keeps queued calls
//!   `Queued` during freezes or transient store errors, and reconciles
//!   terminal calls at startup (`runner::recover`).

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
    Condition, EgressVendor, EnforcementMode, P10_CAP_MANAGED_CALL, P10_CAP_REVIEW,
    P10_SCOPE_GLOBAL, P10LiveGateError, canonical_hex64_digest, check_capability_gate,
    check_independent_review_rounds, global_egress_tracker, reserve_controller_operation_if_active,
    settle_charge_for_kind,
};
use serde_json::Value;

/// Outcome of checking P10 gate + reservation immediately before `runner::claim`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClaimGateDecision {
    Proceed,
    /// Freeze or transient store error: keep call `Queued` (`Step::Wait`).
    Wait(&'static str),
    /// Permanent policy/ledger refusal: fail the call cleanly.
    Fail(&'static str),
}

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

/// Deterministically derive the durable [`P10ReservationKey`] for one managed
/// call from its persisted identity (`owner`, `parent_session_id`,
/// `request_id`, `purpose`, `owner_turn`). Survives Controller restarts.
#[cfg(test)]
pub(crate) fn reservation_key(
    owner: &str,
    parent_session_id: &str,
    request_id: &str,
    purpose: Purpose,
    owner_turn: i64,
) -> P10ReservationKey {
    let (pool, window_id, kind, _) = pool_and_kind(parent_session_id, purpose, owner_turn);
    P10ReservationKey {
        owner_user_id: owner.to_owned(),
        operation_id: request_id.to_owned(),
        effect_id: request_id.to_owned(),
        pool,
        window_id,
        kind,
    }
}

fn expected_intent_digest(
    owner: &str,
    request_id: &str,
    purpose: Purpose,
    provider: &str,
    runtime_machine: &str,
    pool: &str,
    window: &str,
) -> String {
    let (_, primary) = capabilities_for(purpose);
    canonical_hex64_digest(&[
        owner,
        request_id,
        primary,
        provider,
        runtime_machine,
        pool,
        window,
    ])
}

fn key_from_record(
    row: &crate::store::admission_ledger::P10ReservationRecord,
) -> P10ReservationKey {
    P10ReservationKey {
        owner_user_id: row.owner_user_id.clone(),
        operation_id: row.operation_id.clone(),
        effect_id: row.effect_id.clone(),
        pool: row.pool.clone(),
        window_id: row.window_id.clone(),
        kind: row.kind,
    }
}

async fn find_active_or_latest_reservation(
    store: &Store,
    owner: &str,
    parent_session_id: &str,
    request_id: &str,
    purpose: Purpose,
    owner_turn: i64,
) -> anyhow::Result<Option<crate::store::admission_ledger::P10ReservationRecord>> {
    let (pool, window, kind, _) = pool_and_kind(parent_session_id, purpose, owner_turn);
    let rows: Vec<_> = store
        .list_p10_reservations_for_operation(owner, request_id)
        .await?
        .into_iter()
        .filter(|r| r.pool == pool && r.window_id == window && r.kind == kind)
        .collect();
    if let Some(row) = rows
        .iter()
        .find(|r| r.state == P10ReservationState::Unknown)
    {
        return Ok(Some(row.clone()));
    }
    if let Some(row) = rows
        .iter()
        .find(|r| r.state == P10ReservationState::Dispatched)
    {
        return Ok(Some(row.clone()));
    }
    if let Some(row) = rows
        .iter()
        .find(|r| r.state == P10ReservationState::Prepared)
    {
        return Ok(Some(row.clone()));
    }
    Ok(rows.into_iter().last())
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

async fn sync_gate_from_store(
    state: &AppState,
    store: &Store,
    caps: &[&str],
    primary: &str,
) -> Result<EnforcementMode, P10LiveGateError> {
    match check_capability_gate(store, &[P10_SCOPE_GLOBAL], caps, P10_SCOPE_GLOBAL, primary).await {
        Ok(mode) => {
            state.supervisor.p10_gate().set_capability_state(
                P10_SCOPE_GLOBAL,
                primary,
                false,
                mode,
            );
            Ok(mode)
        }
        Err(err) => {
            if matches!(err, P10LiveGateError::Frozen { .. }) {
                state.supervisor.p10_gate().set_capability_state(
                    P10_SCOPE_GLOBAL,
                    primary,
                    true,
                    EnforcementMode::DefaultOff,
                );
            }
            Err(err)
        }
    }
}

/// Resolve `escalated_from` (call_id, child_session_id, or request_id) to its
/// durable prior call record and original `owner_turn`, refusing escalation
/// whenever the prior record is unresolvable or its reservation is `Unknown`
/// or still `Dispatched`.
async fn check_escalated_from_prior(
    store: &Store,
    owner: &str,
    parent_session_id: &str,
    escalated_from: &str,
) -> Result<(), Value> {
    let found = store
        .find_managed_call_for_escalation(parent_session_id, escalated_from)
        .await
        .map_err(|err| {
            tracing::warn!(%err, parent = %parent_session_id, escalated_from, "P10 escalated_from lookup failed");
            error("capacity", "not_submitted")
        })?;
    let Some((prior, prior_turn)) = found else {
        tracing::warn!(
            parent = %parent_session_id,
            escalated_from,
            "P10 refusing escalation: prior call record unresolvable"
        );
        return Err(error("uncertain_prior_dispatch", "not_submitted"));
    };
    let Some(prior_turn) = prior_turn else {
        // Prior call has no durable owner_turn binding; refuse escalation unless
        // it is already confirmed terminal Completed.
        if prior.state != State::Completed {
            return Err(error("uncertain_prior_dispatch", "not_submitted"));
        }
        return Ok(());
    };
    let prior_res = find_active_or_latest_reservation(
        store,
        owner,
        parent_session_id,
        &prior.request_id,
        prior.purpose,
        prior_turn,
    )
    .await
    .map_err(|err| {
        tracing::warn!(%err, prior_call = %prior.call_id, "P10 prior reservation lookup failed");
        error("capacity", "not_submitted")
    })?;
    match prior_res.map(|row| row.state) {
        Some(P10ReservationState::Unknown | P10ReservationState::Dispatched) => {
            Err(error("uncertain_prior_dispatch", "not_submitted"))
        }
        Some(P10ReservationState::Prepared) => {
            if matches!(prior.state, State::Completed) {
                Ok(())
            } else {
                Err(error("uncertain_prior_dispatch", "not_submitted"))
            }
        }
        Some(P10ReservationState::Final | P10ReservationState::NonDispatch) => Ok(()),
        None => {
            // No reservation exists (e.g. pre-cutover call): allow only if the
            // prior call reached proven terminal Completed; block non-terminal
            // or ambiguous Failed/Cancelled prior calls.
            if prior.state == State::Completed {
                Ok(())
            } else {
                Err(error("uncertain_prior_dispatch", "not_submitted"))
            }
        }
    }
}

/// Gate and atomically reserve a managed call / review / delegation under the
/// Coordinator admission lock against the exact pinned `target_runtime_machine`.
/// Preserves exact existing behavior in `DefaultOff` mode when unfrozen.
pub(super) async fn check_and_reserve_managed_call(
    state: &AppState,
    meta: &SessionMeta,
    target_provider: &str,
    target_runtime_machine: &str,
    request: &Request,
    owner_turn: i64,
) -> Result<(), Value> {
    let Some(store) = state.store.as_ref() else {
        return Ok(());
    };
    let (caps, primary) = capabilities_for(request.purpose);
    match sync_gate_from_store(state, store, caps, primary).await {
        Err(err) => return Err(refusal_from_gate_error(err)),
        Ok(EnforcementMode::DefaultOff) => return Ok(()),
        Ok(EnforcementMode::Active) => {}
    }

    let owner = meta.owner_user_id.as_deref().unwrap_or("local");
    let (pool, window, kind, limit_amount) = pool_and_kind(&meta.id, request.purpose, owner_turn);
    let existing_rows: Vec<_> = store
        .list_p10_reservations_for_operation(owner, &request.request_id)
        .await
        .map_err(|err| {
            tracing::warn!(%err, request_id = %request.request_id, "P10 reservation list failed");
            error("capacity", "not_submitted")
        })?
        .into_iter()
        .filter(|r| r.pool == pool && r.window_id == window && r.kind == kind)
        .collect();
    if existing_rows.iter().any(|r| {
        matches!(
            r.state,
            P10ReservationState::Unknown | P10ReservationState::Dispatched
        )
    }) {
        return Err(error("uncertain_prior_dispatch", "not_submitted"));
    }
    if let Some(prepared) = existing_rows
        .iter()
        .find(|r| r.state == P10ReservationState::Prepared)
    {
        let expected = expected_intent_digest(
            owner,
            &request.request_id,
            request.purpose,
            target_provider,
            target_runtime_machine,
            &pool,
            &window,
        );
        if prepared.intent_digest == expected {
            // Identical Prepared intent without a committed call yet is an idempotent replay.
            return Ok(());
        }
        return Err(error("conflicting_intent", "not_submitted"));
    }
    let prior_non_dispatch = existing_rows
        .iter()
        .filter(|r| r.state == P10ReservationState::NonDispatch)
        .count();
    let effect_id = if prior_non_dispatch == 0 {
        request.request_id.clone()
    } else {
        format!("{}:attempt:{prior_non_dispatch}", request.request_id)
    };

    // Resolve `escalated_from` to its real durable prior call record and original
    // reservation key across turns, refusing fallback if Unknown/Dispatched/unresolvable.
    if let Some(escalated_from) = request.labels.get("escalated_from") {
        check_escalated_from_prior(store, owner, &meta.id, escalated_from).await?;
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

    let allowed = state
        .supervisor
        .runtime_allowed(target_provider, target_runtime_machine);
    let cond = if allowed {
        Condition::Verified
    } else {
        Condition::Failed
    };

    let _guard = reserve_controller_operation_if_active(
        store,
        owner,
        &request.request_id,
        &effect_id,
        target_provider,
        Some(target_runtime_machine),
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
    Ok(())
}

/// Cancel a `Prepared` managed-call reservation when pre-insert admission
/// (`preflight::admission_fence`, input preflight, or `ledger.admit`) fails.
/// Reads back `ledger.observe` first when uncertain so a committed call never
/// loses its reservation.
pub(super) async fn cancel_prepared_on_preinsert_failure(
    state: &AppState,
    meta: &SessionMeta,
    ledger: &crate::managed_calls::service::Ledger,
    request: &Request,
    owner_turn: i64,
    check_ledger_first: bool,
) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    if check_ledger_first {
        match ledger.observe(&request.request_id).await {
            Ok(Some(_)) => return,
            Ok(None) => {}
            Err(err) => {
                tracing::warn!(
                    %err,
                    request_id = %request.request_id,
                    "ledger read-back uncertain after admit error; retaining P10 reservation"
                );
                return;
            }
        }
    }
    let owner = meta.owner_user_id.as_deref().unwrap_or("local");
    let Ok(Some(row)) = find_active_or_latest_reservation(
        store,
        owner,
        &meta.id,
        &request.request_id,
        request.purpose,
        owner_turn,
    )
    .await
    else {
        return;
    };
    let key = key_from_record(&row);
    if row.state == P10ReservationState::Prepared
        && let Err(err) = store
            .p10_transition_reservation(
                &key,
                &P10ReservationTransition::MarkNonDispatch {
                    receipt_ref: format!("preinsert-refused:{}", row.effect_id),
                },
                now_ms(),
            )
            .await
    {
        tracing::error!(
            %err,
            request_id = %request.request_id,
            "failed to cancel Prepared P10 managed-call reservation after pre-insert refusal"
        );
    }
}

/// Recheck freeze status, Guard A/Guard B/egress for the exact `target_runtime`,
/// durable reservation presence, and transition `Prepared -> Dispatched`
/// immediately before `runner::claim`.
///
/// Survives Controller restarts (derives key from durable DB state, never
/// relies on in-memory maps). Keeps calls `Queued` (`ClaimGateDecision::Wait`)
/// on freeze or transient store errors.
pub(super) async fn check_and_mark_dispatched(
    state: &AppState,
    store: &Store,
    parent: &SessionMeta,
    record: &Record,
    target_runtime: &str,
) -> ClaimGateDecision {
    let (caps, primary) = capabilities_for(record.purpose);
    match sync_gate_from_store(state, store, caps, primary).await {
        Err(P10LiveGateError::Frozen { .. }) => return ClaimGateDecision::Wait("admission_frozen"),
        Err(P10LiveGateError::StoreUnavailable(_)) => return ClaimGateDecision::Wait("capacity"),
        Err(_) => return ClaimGateDecision::Fail("placement_denied"),
        Ok(EnforcementMode::DefaultOff) => return ClaimGateDecision::Proceed,
        Ok(EnforcementMode::Active) => {}
    }

    // Recheck Guard A, Guard B, and fresh authenticated egress for the exact
    // resolved child runtime Machine right before claim.
    if !state
        .supervisor
        .runtime_allowed(&record.provider, target_runtime)
    {
        return ClaimGateDecision::Fail("placement_denied");
    }
    let vendor = EgressVendor::from_provider(&record.provider);
    if vendor != EgressVendor::Ordinary {
        let tracker = global_egress_tracker();
        if tracker.egress_condition(
            target_runtime,
            vendor,
            None,
            None,
            None,
            tracker.monotonic_secs(),
        ) != Condition::Verified
        {
            return ClaimGateDecision::Fail("placement_denied");
        }
    }

    let owner = parent.owner_user_id.as_deref().unwrap_or("local");
    let owner_turn = match store
        .managed_call_owner_turn(&record.placement.parent_session_id, &record.call_id)
        .await
    {
        Ok(Some(turn)) => turn,
        Ok(None) => return ClaimGateDecision::Fail("missing_p10_reservation"),
        Err(err) => {
            tracing::warn!(%err, call = %record.call_id, "P10 owner_turn lookup failed before claim");
            return ClaimGateDecision::Wait("capacity");
        }
    };
    let row = match find_active_or_latest_reservation(
        store,
        owner,
        &record.placement.parent_session_id,
        &record.request_id,
        record.purpose,
        owner_turn,
    )
    .await
    {
        Ok(Some(row)) => row,
        Ok(None) => return ClaimGateDecision::Fail("missing_p10_reservation"),
        Err(err) => {
            tracing::warn!(%err, call = %record.call_id, "P10 reservation lookup failed before claim");
            return ClaimGateDecision::Wait("capacity");
        }
    };
    let key = key_from_record(&row);
    // Verify the exact runtime Machine matches what was pinned at admission!
    let expected_digest = expected_intent_digest(
        owner,
        &record.request_id,
        record.purpose,
        &record.provider,
        target_runtime,
        &key.pool,
        &key.window_id,
    );
    if row.intent_digest != expected_digest {
        tracing::warn!(
            call = %record.call_id,
            target_runtime,
            "P10 refusing claim: child runtime Machine drifted from pinned admission reservation"
        );
        return ClaimGateDecision::Fail("placement_denied");
    }

    match row.state {
        P10ReservationState::Unknown => ClaimGateDecision::Fail("uncertain_prior_dispatch"),
        P10ReservationState::Dispatched => ClaimGateDecision::Proceed,
        P10ReservationState::Final | P10ReservationState::NonDispatch => {
            ClaimGateDecision::Fail("reservation_already_settled")
        }
        P10ReservationState::Prepared => match store
            .p10_transition_reservation(&key, &P10ReservationTransition::MarkDispatched, now_ms())
            .await
        {
            Ok(_) => ClaimGateDecision::Proceed,
            Err(err) => {
                let msg = err.to_string();
                tracing::warn!(%err, call = %record.call_id, "P10 MarkDispatched failed before claim");
                if msg.contains("frozen") {
                    ClaimGateDecision::Wait("admission_frozen")
                } else {
                    ClaimGateDecision::Wait("capacity")
                }
            }
        },
    }
}

async fn resolve_owner_for_record(state: &AppState, store: &Store, record: &Record) -> String {
    if let Some(parent) = state.hub.session_info(&record.placement.parent_session_id)
        && let Some(owner) = parent.meta.owner_user_id
    {
        return owner;
    }
    match store
        .managed_call_parent_owner(&record.placement.parent_session_id)
        .await
    {
        Ok(Some(owner)) => owner,
        _ => "local".to_owned(),
    }
}

async fn settle_reservation_for_terminal_record(
    store: &Store,
    owner: &str,
    record: &Record,
    owner_turn: i64,
    pre_dispatch_terminal: bool,
) {
    let row = match find_active_or_latest_reservation(
        store,
        owner,
        &record.placement.parent_session_id,
        &record.request_id,
        record.purpose,
        owner_turn,
    )
    .await
    {
        Ok(Some(row)) => row,
        Ok(None) => return,
        Err(err) => {
            tracing::error!(%err, call = %record.call_id, "P10 reservation lookup failed during terminal settlement");
            return;
        }
    };
    let key = key_from_record(&row);
    if !matches!(
        row.state,
        P10ReservationState::Prepared | P10ReservationState::Dispatched
    ) {
        return;
    }
    let ts = now_ms();
    let transition = match record.state {
        State::Completed => {
            if row.state == P10ReservationState::Prepared
                && let Err(err) = store
                    .p10_transition_reservation(&key, &P10ReservationTransition::MarkDispatched, ts)
                    .await
            {
                tracing::error!(%err, call = %record.call_id, "P10 MarkDispatched failed during Completed reconciliation");
                return;
            }
            P10ReservationTransition::SettleFinal {
                receipt_ref: record.call_id.clone(),
                charged_amount: settle_charge_for_kind(key.kind, 1),
            }
        }
        State::Cancelled | State::Failed
            if pre_dispatch_terminal && row.state == P10ReservationState::Prepared =>
        {
            P10ReservationTransition::MarkNonDispatch {
                receipt_ref: record.call_id.clone(),
            }
        }
        State::Cancelled | State::Failed => P10ReservationTransition::MarkUnknown,
        _ => return,
    };
    if let Err(err) = store
        .p10_transition_reservation(&key, &transition, ts)
        .await
    {
        tracing::error!(
            %err,
            call = %record.call_id,
            state = ?record.state,
            "P10 managed-call terminal reservation settlement failed"
        );
    }
}

/// Settle P10 reservations when a managed call reaches a terminal state.
/// Derives the reservation key from durable store metadata so settlement
/// succeeds even after Controller restarts or parent detachment.
pub(super) async fn settle_terminal_call(
    state: &AppState,
    store: &Store,
    previous: &Record,
    next: &Record,
) {
    let owner = resolve_owner_for_record(state, store, next).await;
    let owner_turn = match store
        .managed_call_owner_turn(&next.placement.parent_session_id, &next.call_id)
        .await
    {
        Ok(Some(turn)) => turn,
        Ok(None) => return,
        Err(err) => {
            tracing::error!(%err, call = %next.call_id, "P10 owner_turn lookup failed during terminal settlement");
            return;
        }
    };
    let pre_dispatch = previous.state == State::Queued;
    settle_reservation_for_terminal_record(store, &owner, next, owner_turn, pre_dispatch).await;
}

/// Startup reconciliation invoked from `runner::recover`: settles any
/// non-terminal (`Prepared`/`Dispatched`) P10 reservations whose managed call
/// already reached a terminal state before a crash/restart.
pub(super) async fn reconcile_recovered_calls(state: &AppState, store: &Store) {
    let records = match store.terminal_managed_calls_for_reconciliation(500).await {
        Ok(records) => records,
        Err(err) => {
            tracing::warn!(%err, "P10 startup reconciliation of terminal managed calls unavailable");
            return;
        }
    };
    for (record, owner_turn) in records {
        let Some(owner_turn) = owner_turn else {
            continue;
        };
        let owner = resolve_owner_for_record(state, store, &record).await;
        // If `started_at_ms` is None, the call never entered Starting/Running
        // so a Prepared reservation can safely settle NonDispatch; otherwise
        // any Failed/Cancelled call settles Unknown (never auto-refunds).
        let pre_dispatch = record.started_at_ms.is_none();
        settle_reservation_for_terminal_record(store, &owner, &record, owner_turn, pre_dispatch)
            .await;
    }
    reconcile_orphaned_prepared_reservations(store).await;
}

async fn reconcile_orphaned_prepared_reservations(store: &Store) {
    let ts = now_ms();
    for prefix in ["managed_call:", "review_design:", "review_impl:"] {
        let rows = match store
            .list_p10_open_reservations_by_pool_prefix(prefix)
            .await
        {
            Ok(rows) => rows,
            Err(err) => {
                tracing::warn!(%err, prefix, "P10 startup orphan reservation scan unavailable");
                continue;
            }
        };
        for row in rows {
            if row.state != P10ReservationState::Prepared {
                continue;
            }
            let Some(parent_session_id) = row.pool.strip_prefix(prefix) else {
                continue;
            };
            match store
                .find_managed_call_for_escalation(parent_session_id, &row.operation_id)
                .await
            {
                Ok(None) => {
                    let key = key_from_record(&row);
                    if let Err(err) = store
                        .p10_transition_reservation(
                            &key,
                            &P10ReservationTransition::MarkNonDispatch {
                                receipt_ref: format!("startup-orphan-cleanup:{}", row.effect_id),
                            },
                            ts,
                        )
                        .await
                    {
                        tracing::error!(
                            %err,
                            operation = %row.operation_id,
                            effect = %row.effect_id,
                            "failed to cancel orphaned Prepared managed-call reservation"
                        );
                    }
                }
                Ok(Some(_)) => {}
                Err(err) => {
                    tracing::warn!(%err, operation = %row.operation_id, "orphan call lookup failed");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::managed_calls::lifecycle::{Record, State};
    use crate::managed_calls::{Purpose, Request};
    use crate::store::admission_ledger::{P10FreezeRequest, P10UnfreezeRequest};

    async fn enable_managed_call_p10(store: &Store) {
        for cap in [P10_CAP_MANAGED_CALL, P10_CAP_REVIEW] {
            let frozen = store
                .p10_freeze_admission(&P10FreezeRequest {
                    scope: P10_SCOPE_GLOBAL.into(),
                    capability: cap.into(),
                    reason: "r1-mc-test".into(),
                    in_flight_drained: true,
                    min_reader_schema: 1,
                    now_ms: 100_000,
                })
                .await
                .unwrap();
            store
                .p10_unfreeze_admission(&P10UnfreezeRequest {
                    scope: P10_SCOPE_GLOBAL.into(),
                    capability: cap.into(),
                    expected_freeze_epoch: frozen.freeze_epoch,
                    evidence_digest: "e".repeat(64),
                    evidence_observed_at_ms: 100_500,
                    explicit_unfreeze: true,
                    enable_enforcement: true,
                    now_ms: 101_000,
                })
                .await
                .unwrap();
        }
    }

    fn make_request(request_id: &str, purpose: Purpose, escalated_from: Option<&str>) -> Request {
        let mut labels = serde_json::Map::new();
        if let Some(prev) = escalated_from {
            labels.insert(
                "escalated_from".into(),
                serde_json::Value::String(prev.into()),
            );
        }
        serde_json::from_value(serde_json::json!({
            "schema": 1,
            "request_id": request_id,
            "purpose": purpose,
            "instruction": "Check code",
            "context": { "scope": "current-worktree" },
            "access": "read-only",
            "conversation": { "mode": "fresh" },
            "labels": labels,
        }))
        .unwrap()
    }

    fn make_record(call_id: &str, parent: &str, child: &str, request: &Request) -> Record {
        serde_json::from_value(serde_json::json!({
            "schema": 1,
            "call_id": call_id,
            "request_id": request.request_id,
            "request_digest": request.digest(),
            "provider": "codex",
            "purpose": request.purpose,
            "access": request.access,
            "labels": request.labels,
            "placement": {
                "service_id": "svc",
                "parent_session_id": parent,
                "parent_revision": "rev-1",
                "machine_id": "hawk",
                "cwd": "/tmp",
                "workspace_id": "matrix"
            },
            "child_session_id": child,
            "state": State::Queued,
            "revision": 1,
            "created_at_ms": 100_000,
            "updated_at_ms": 100_000,
            "started_at_ms": null,
            "finished_at_ms": null,
            "runtime_machine_id": "hawk",
            "selection": "explicit"
        }))
        .unwrap()
    }

    fn make_parent(id: &str) -> SessionMeta {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "provider": "codex",
            "machine_id": "hawk",
            "workspace_id": "matrix",
            "cwd": "/tmp",
            "title": "Parent",
            "status": "running",
            "owner_user_id": "alice",
            "provider_version": "1.0.0",
            "provider_generation_digest": "gen-1"
        }))
        .unwrap()
    }

    async fn seed_parent_user_and_machine(store: &Store) {
        store
            .execute_for_test(
                "INSERT INTO users(id, username, password_algo, password_hash) \
                 VALUES ('alice', 'alice', 'argon2id', 'hash') ON CONFLICT DO NOTHING",
            )
            .await
            .unwrap();
        store
            .execute_for_test(
                "INSERT INTO machines(id, display_name, connection_mode, platform, architecture) \
                 VALUES ('hawk', 'Hawk', 'outbound_wss', 'linux', 'x86_64') ON CONFLICT DO NOTHING",
            )
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn managed_call_restart_durability_freeze_wait_runtime_pin_and_preinsert_cleanup() {
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        enable_managed_call_p10(store).await;
        seed_parent_user_and_machine(store).await;

        let parent = make_parent("parent-r1-mc");
        store.insert_session(&parent).await.unwrap();
        let ledger =
            crate::managed_calls::service::Ledger::for_parent(store.clone(), "svc", &parent)
                .unwrap();

        // 1. Missing reservation in Active mode refuses claim (#5).
        let req_missing = make_request("req-missing", Purpose::Analysis, None);
        let rec_missing = make_record("call-missing", &parent.id, "child-missing", &req_missing);
        store
            .admit_managed_call_in_turn(&rec_missing, &req_missing, Some(1))
            .await
            .unwrap();
        assert_eq!(
            check_and_mark_dispatched(state, store, &parent, &rec_missing, "hawk").await,
            ClaimGateDecision::Fail("missing_p10_reservation")
        );

        // 2. Reserve against pinned runtime "hawk", admit into ledger, then verify:
        //    - Drifted runtime Machine fails claim (#12)
        //    - Frozen capability returns ClaimGateDecision::Wait (keeps Queued, #9)
        //    - Unfrozen claim transitions Prepared -> Dispatched purely from durable state (#5)
        //    - Terminal settlement + startup reconciliation settle cleanly (#5, #3).
        let req = make_request("req-durable-1", Purpose::Analysis, None);
        check_and_reserve_managed_call(state, &parent, "codex", "hawk", &req, 1)
            .await
            .unwrap();
        let rec = make_record("call-durable-1", &parent.id, "child-durable-1", &req);
        store
            .admit_managed_call_in_turn(&rec, &req, Some(1))
            .await
            .unwrap();

        assert_eq!(
            check_and_mark_dispatched(state, store, &parent, &rec, "ovh").await,
            ClaimGateDecision::Fail("placement_denied"),
            "runtime Machine drift between admission and claim must refuse"
        );

        // Freeze -> Wait (keeps call Queued, NOT permanent Fail).
        let frz = store
            .p10_freeze_admission(&P10FreezeRequest {
                scope: P10_SCOPE_GLOBAL.into(),
                capability: P10_CAP_MANAGED_CALL.into(),
                reason: "r1-wait-test".into(),
                in_flight_drained: false,
                min_reader_schema: 1,
                now_ms: 150_000,
            })
            .await
            .unwrap();
        assert_eq!(
            check_and_mark_dispatched(state, store, &parent, &rec, "hawk").await,
            ClaimGateDecision::Wait("admission_frozen")
        );
        store
            .p10_unfreeze_admission(&P10UnfreezeRequest {
                scope: P10_SCOPE_GLOBAL.into(),
                capability: P10_CAP_MANAGED_CALL.into(),
                expected_freeze_epoch: frz.freeze_epoch,
                evidence_digest: "e".repeat(64),
                evidence_observed_at_ms: 150_100,
                explicit_unfreeze: true,
                enable_enforcement: true,
                now_ms: 150_200,
            })
            .await
            .unwrap();

        // Claim succeeds from durable DB alone (no in-memory guard map!).
        assert_eq!(
            check_and_mark_dispatched(state, store, &parent, &rec, "hawk").await,
            ClaimGateDecision::Proceed
        );
        let key = reservation_key("alice", &parent.id, "req-durable-1", Purpose::Analysis, 1);
        assert_eq!(
            store
                .load_p10_reservation(&key)
                .await
                .unwrap()
                .unwrap()
                .state,
            P10ReservationState::Dispatched
        );

        // Simulate crash after call reached Completed before settlement -> startup recover reconciles!
        let mut starting = rec.clone();
        starting.state = State::Starting;
        starting.revision = 2;
        starting.updated_at_ms = 150_250;
        starting.started_at_ms = Some(150_250);
        store.advance_managed_call(&rec, &starting).await.unwrap();
        let mut running = starting.clone();
        running.state = State::Running;
        running.revision = 3;
        running.updated_at_ms = 150_300;
        running.input_revision = Some(format!("sha256:{}", "a".repeat(64)));
        store
            .advance_managed_call(&starting, &running)
            .await
            .unwrap();
        let mut completed = running.clone();
        completed.state = State::Completed;
        completed.revision = 4;
        completed.updated_at_ms = 150_400;
        completed.finished_at_ms = Some(150_400);
        completed.result = Some(serde_json::json!({ "ok": true }));
        store
            .advance_managed_call(&running, &completed)
            .await
            .unwrap();
        reconcile_recovered_calls(state, store).await;
        let settled = store.load_p10_reservation(&key).await.unwrap().unwrap();
        assert_eq!(settled.state, P10ReservationState::Final);
        assert_eq!(
            settled.charged_amount,
            Some(0),
            "concurrency call releases slot"
        );

        // 3. Pre-insert failure cancels Prepared reservation when not in ledger (#8).
        let req_abort = make_request("req-preinsert-abort", Purpose::Analysis, None);
        check_and_reserve_managed_call(state, &parent, "codex", "hawk", &req_abort, 1)
            .await
            .unwrap();
        cancel_prepared_on_preinsert_failure(state, &parent, &ledger, &req_abort, 1, true).await;
        let abort_key = reservation_key(
            "alice",
            &parent.id,
            "req-preinsert-abort",
            Purpose::Analysis,
            1,
        );
        assert_eq!(
            store
                .load_p10_reservation(&abort_key)
                .await
                .unwrap()
                .unwrap()
                .state,
            P10ReservationState::NonDispatch
        );
    }

    #[tokio::test]
    async fn escalated_from_resolves_real_call_id_across_distinct_owner_turns() {
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        enable_managed_call_p10(store).await;
        seed_parent_user_and_machine(store).await;

        let parent = make_parent("parent-r1-esc");
        store.insert_session(&parent).await.unwrap();

        // Admit prior review call in owner_turn = 1 with real call_id = "call-prior-turn1".
        let prior_req = make_request("req-prior-t1", Purpose::Review, None);
        check_and_reserve_managed_call(state, &parent, "codex", "hawk", &prior_req, 1)
            .await
            .unwrap();
        let prior_rec = make_record("call-prior-turn1", &parent.id, "child-prior-t1", &prior_req);
        store
            .admit_managed_call_in_turn(&prior_rec, &prior_req, Some(1))
            .await
            .unwrap();
        // Move prior reservation to Dispatched -> then Unknown.
        let prior_key = reservation_key("alice", &parent.id, "req-prior-t1", Purpose::Review, 1);
        store
            .p10_transition_reservation(
                &prior_key,
                &P10ReservationTransition::MarkDispatched,
                200_100,
            )
            .await
            .unwrap();

        // Escalation in owner_turn = 2 referencing real call_id must be refused while Dispatched.
        let esc_req = make_request("req-esc-t2", Purpose::Review, Some("call-prior-turn1"));
        let err_dispatched =
            check_and_reserve_managed_call(state, &parent, "codex", "hawk", &esc_req, 2)
                .await
                .expect_err("escalation must be refused while prior call is Dispatched");
        assert_eq!(err_dispatched["error"]["code"], "uncertain_prior_dispatch");

        // Move prior reservation to Unknown -> escalation in turn 2 still refused (by call_id AND child_session_id).
        store
            .p10_transition_reservation(&prior_key, &P10ReservationTransition::MarkUnknown, 200_200)
            .await
            .unwrap();
        let err_unknown =
            check_and_reserve_managed_call(state, &parent, "codex", "hawk", &esc_req, 2)
                .await
                .expect_err("escalation must be refused while prior call is Unknown");
        assert_eq!(err_unknown["error"]["code"], "uncertain_prior_dispatch");

        let esc_by_child =
            make_request("req-esc-child-t2", Purpose::Review, Some("child-prior-t1"));
        let err_child =
            check_and_reserve_managed_call(state, &parent, "codex", "hawk", &esc_by_child, 2)
                .await
                .expect_err("escalation by child_session_id must also resolve prior Unknown");
        assert_eq!(err_child["error"]["code"], "uncertain_prior_dispatch");

        // Unresolvable escalated_from ID must be refused.
        let esc_missing = make_request(
            "req-esc-missing",
            Purpose::Review,
            Some("call-does-not-exist"),
        );
        let err_missing =
            check_and_reserve_managed_call(state, &parent, "codex", "hawk", &esc_missing, 2)
                .await
                .expect_err("unresolvable escalated_from must refuse");
        assert_eq!(err_missing["error"]["code"], "uncertain_prior_dispatch");
    }

    #[tokio::test]
    async fn stable_request_id_retry_after_preinsert_refusal_and_orphan_prepared_cleanup() {
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        enable_managed_call_p10(store).await;
        seed_parent_user_and_machine(store).await;

        let parent = make_parent("parent-r2-retry");
        store.insert_session(&parent).await.unwrap();
        let ledger =
            crate::managed_calls::service::Ledger::for_parent(store.clone(), "svc", &parent)
                .unwrap();

        // 1. Reserve, idempotently replay identical Prepared intent, then fail pre-insert -> NonDispatch.
        let req = make_request("req-stable-retry", Purpose::Analysis, None);
        check_and_reserve_managed_call(state, &parent, "codex", "hawk", &req, 1)
            .await
            .unwrap();
        // Identical Prepared intent without ledger call succeeds as idempotent replay.
        check_and_reserve_managed_call(state, &parent, "codex", "hawk", &req, 1)
            .await
            .unwrap();
        cancel_prepared_on_preinsert_failure(state, &parent, &ledger, &req, 1, true).await;

        // 2. Retry with the EXACT SAME stable request_id succeeds under attempt 1 and claims cleanly!
        check_and_reserve_managed_call(state, &parent, "codex", "hawk", &req, 1)
            .await
            .unwrap();
        let rec = make_record("call-stable-retry", &parent.id, "child-stable-retry", &req);
        store
            .admit_managed_call_in_turn(&rec, &req, Some(1))
            .await
            .unwrap();
        assert_eq!(
            check_and_mark_dispatched(state, store, &parent, &rec, "hawk").await,
            ClaimGateDecision::Proceed
        );

        // 3. Orphaned Prepared hold with no ledger call is cleaned up on startup reconciliation!
        let orphan_req = make_request("req-orphan-crash", Purpose::Analysis, None);
        check_and_reserve_managed_call(state, &parent, "codex", "hawk", &orphan_req, 1)
            .await
            .unwrap();
        reconcile_recovered_calls(state, store).await;
        let orphan_key = reservation_key(
            "alice",
            &parent.id,
            "req-orphan-crash",
            Purpose::Analysis,
            1,
        );
        assert_eq!(
            store
                .load_p10_reservation(&orphan_key)
                .await
                .unwrap()
                .unwrap()
                .state,
            P10ReservationState::NonDispatch
        );
    }
}
