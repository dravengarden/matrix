//! Live Controller P10-B2 wiring helpers bridging [`resolve_controller_guard_gate`],
//! [`admit_and_reserve_legacy_session_effect`], [`EgressEvidenceTracker`], and
//! durable [`P10ReservationTransition`] settlement while keeping live cutover
//! strictly default-off (`enforcement_enabled = false`).

use super::egress_tracker::{EgressEvidenceTracker, EgressVendor, global_egress_tracker};
use super::{
    DurableEffectAdmission, LegacyEffectResumeRequest, admit_and_reserve_legacy_session_effect,
    resolve_controller_guard_gate,
};
use crate::admission::HardKind;
use crate::matrix_policy_floor::{
    Condition, Denial, DualGuardGate, EnforcementDenial, EnforcementMode,
};
use crate::store::Store;
use crate::store::admission_ledger::{
    NewP10Reservation, P10FreezeState, P10HardKind, P10ReservationKey, P10ReservationRecord,
    P10ReservationState, P10ReservationTransition,
};
use crate::store::policy_profiles::{EffectivePolicy, Floor};
use anyhow::Result;
use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};

pub const P10_SCOPE_GLOBAL: &str = "global";
pub const P10_CAP_CREATE: &str = "create";
pub const P10_CAP_LAUNCH: &str = "launch";
pub const P10_CAP_DELIVER: &str = "deliver";
pub const P10_CAP_MANAGED_CALL: &str = "managed_call";
pub const P10_CAP_REVIEW: &str = "review";
pub const P10_CAP_CREDENTIAL: &str = "credential";

/// Decision produced by evaluating a persisted [`DualGuardGate`] alongside
/// legacy Guard A / Guard B and optional authenticated egress evidence.
#[derive(Debug, PartialEq, Eq)]
pub enum ControllerGateDecision {
    DefaultOffAllow { shadow_would_allow: bool },
    ActiveAllow,
    Denied(EnforcementDenial),
}

impl ControllerGateDecision {
    pub fn is_allowed(&self) -> bool {
        matches!(self, Self::DefaultOffAllow { .. } | Self::ActiveAllow)
    }
}

/// Evaluate a Controller dual-guard decision:
/// - Frozen capability ALWAYS fails closed (`EnforcementDenial::Frozen`).
/// - `DefaultOff` preserves exact legacy behavior (`legacy_allowed`) while
///   computing whether P10 active enforcement would have allowed.
/// - `Active` requires unanimous `GuardA == Verified`, `GuardB == Verified`,
///   `legacy_allowed == true`, and verified authenticated egress evidence.
pub fn evaluate_controller_gate(
    gate: DualGuardGate,
    legacy_allowed: bool,
    egress_condition: Option<Condition>,
) -> ControllerGateDecision {
    if gate.frozen {
        return ControllerGateDecision::Denied(EnforcementDenial::Frozen);
    }
    let egress_ok = egress_condition.unwrap_or(Condition::Verified) == Condition::Verified;
    let unanimous = gate.guard_a == Condition::Verified
        && gate.guard_b == Condition::Verified
        && legacy_allowed
        && egress_ok;
    match gate.mode {
        EnforcementMode::DefaultOff => {
            if legacy_allowed {
                ControllerGateDecision::DefaultOffAllow {
                    shadow_would_allow: unanimous,
                }
            } else if gate.guard_a != Condition::Verified {
                ControllerGateDecision::Denied(EnforcementDenial::GuardA)
            } else {
                ControllerGateDecision::Denied(EnforcementDenial::GuardB)
            }
        }
        EnforcementMode::Active => {
            if gate.guard_a != Condition::Verified {
                return ControllerGateDecision::Denied(EnforcementDenial::GuardA);
            }
            if gate.guard_b != Condition::Verified || !legacy_allowed {
                return ControllerGateDecision::Denied(EnforcementDenial::GuardB);
            }
            if !egress_ok {
                let denial = match egress_condition {
                    Some(Condition::Failed) => Denial::Confinement,
                    _ => Denial::Expired,
                };
                return ControllerGateDecision::Denied(EnforcementDenial::Floor(denial));
            }
            ControllerGateDecision::ActiveAllow
        }
    }
}

/// Snapshot of Controller P10 gate observations for shadow/cutover auditing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct P10GateAuditSnapshot {
    pub default_off_observations: u64,
    pub default_off_shadow_denials: u64,
    pub active_allows: u64,
    pub frozen_denials: u64,
    pub guard_a_denials: u64,
    pub guard_b_denials: u64,
    pub egress_denials: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CachedCapabilityGate {
    pub frozen: bool,
    pub mode: EnforcementMode,
}

/// Thread-safe Controller gate cache attached to [`crate::supervisor::Supervisor`].
///
/// Defaults to `EnforcementMode::DefaultOff` and `frozen = false` for all
/// capabilities so live traffic is never disrupted prior to explicit cutover.
/// Loaded from `p10_admission_freezes` at Controller startup before any
/// dispatch; fails closed if startup hydration fails.
#[derive(Default)]
pub struct P10ControllerGateState {
    capabilities: Mutex<HashMap<(String, String), CachedCapabilityGate>>,
    audit: Mutex<P10GateAuditSnapshot>,
    load_failed: AtomicBool,
}

impl P10ControllerGateState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Hydrate all persisted `p10_admission_freezes` rows from the durable
    /// store. Fails closed if the store query fails so no dispatch can proceed
    /// with stale or unknown freeze state.
    pub async fn load_all_from_store(&self, store: &Store) -> Result<()> {
        match store.list_p10_admission_freezes().await {
            Ok(rows) => {
                let mut next = HashMap::with_capacity(rows.len());
                for row in rows {
                    let frozen = row.state == P10FreezeState::Frozen;
                    let mode = if row.enforcement_enabled {
                        EnforcementMode::Active
                    } else {
                        EnforcementMode::DefaultOff
                    };
                    next.insert(
                        (row.scope, row.capability),
                        CachedCapabilityGate { frozen, mode },
                    );
                }
                *self.capabilities.lock() = next;
                self.load_failed.store(false, Ordering::Release);
                Ok(())
            }
            Err(error) => {
                self.load_failed.store(true, Ordering::Release);
                Err(error)
            }
        }
    }

    /// Mark store freeze hydration failed (fails all synchronous gates closed
    /// until a subsequent `load_all_from_store` succeeds).
    pub fn mark_load_failed(&self) {
        self.load_failed.store(true, Ordering::Release);
    }

    /// Refresh a capability's persisted freeze/enforcement state from the durable store.
    pub async fn sync_from_store(
        &self,
        store: &Store,
        scopes: &[&str],
        capabilities: &[&str],
        capability_scope: &str,
        capability: &str,
    ) -> Result<CachedCapabilityGate> {
        let gate = resolve_controller_guard_gate(
            store,
            scopes,
            capabilities,
            capability_scope,
            capability,
            Condition::Verified,
            Condition::Verified,
        )
        .await?;
        let cached = CachedCapabilityGate {
            frozen: gate.frozen,
            mode: gate.mode,
        };
        self.set_capability_state(capability_scope, capability, cached.frozen, cached.mode);
        Ok(cached)
    }

    /// Set the cached freeze and enforcement state for `(scope, capability)`.
    pub fn set_capability_state(
        &self,
        scope: &str,
        capability: &str,
        frozen: bool,
        mode: EnforcementMode,
    ) {
        self.capabilities.lock().insert(
            (scope.to_owned(), capability.to_owned()),
            CachedCapabilityGate { frozen, mode },
        );
    }

    /// Clear cached capability state back to default-off, unfrozen.
    pub fn reset(&self) {
        self.capabilities.lock().clear();
        self.load_failed.store(false, Ordering::Release);
    }

    /// Read cached state for `(scope, capability)`, inheriting any global freeze.
    /// If startup freeze hydration failed, returns frozen/active (fail closed).
    pub fn capability_state(&self, scope: &str, capability: &str) -> CachedCapabilityGate {
        if self.load_failed.load(Ordering::Acquire) {
            return CachedCapabilityGate {
                frozen: true,
                mode: EnforcementMode::Active,
            };
        }
        let map = self.capabilities.lock();
        let exact = map
            .get(&(scope.to_owned(), capability.to_owned()))
            .copied()
            .unwrap_or_default();
        let global = if scope == P10_SCOPE_GLOBAL {
            exact
        } else {
            map.get(&(P10_SCOPE_GLOBAL.to_owned(), capability.to_owned()))
                .copied()
                .unwrap_or_default()
        };
        CachedCapabilityGate {
            frozen: exact.frozen || global.frozen,
            mode: if exact.mode == EnforcementMode::Active || global.mode == EnforcementMode::Active
            {
                EnforcementMode::Active
            } else {
                EnforcementMode::DefaultOff
            },
        }
    }

    /// Evaluate and audit a synchronous Supervisor gate decision.
    pub fn evaluate_and_record(
        &self,
        scope: &str,
        capability: &str,
        guard_a: Condition,
        guard_b: Condition,
        legacy_allowed: bool,
        egress_condition: Option<Condition>,
    ) -> ControllerGateDecision {
        let cached = self.capability_state(scope, capability);
        let gate = DualGuardGate {
            guard_a,
            guard_b,
            frozen: cached.frozen,
            mode: cached.mode,
        };
        let decision = evaluate_controller_gate(gate, legacy_allowed, egress_condition);
        let mut audit = self.audit.lock();
        match decision {
            ControllerGateDecision::DefaultOffAllow { shadow_would_allow } => {
                audit.default_off_observations = audit.default_off_observations.saturating_add(1);
                if !shadow_would_allow {
                    audit.default_off_shadow_denials =
                        audit.default_off_shadow_denials.saturating_add(1);
                }
            }
            ControllerGateDecision::ActiveAllow => {
                audit.active_allows = audit.active_allows.saturating_add(1);
            }
            ControllerGateDecision::Denied(EnforcementDenial::Frozen) => {
                audit.frozen_denials = audit.frozen_denials.saturating_add(1);
            }
            ControllerGateDecision::Denied(EnforcementDenial::GuardA) => {
                audit.guard_a_denials = audit.guard_a_denials.saturating_add(1);
            }
            ControllerGateDecision::Denied(EnforcementDenial::GuardB) => {
                audit.guard_b_denials = audit.guard_b_denials.saturating_add(1);
            }
            ControllerGateDecision::Denied(EnforcementDenial::Floor(_)) => {
                audit.egress_denials = audit.egress_denials.saturating_add(1);
            }
            ControllerGateDecision::Denied(_) => {}
        }
        decision
    }

    pub fn audit_snapshot(&self) -> P10GateAuditSnapshot {
        *self.audit.lock()
    }
}

/// Refusal emitted by async Controller P10-B2 call-site admission helpers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum P10LiveGateError {
    Frozen { capability: String },
    GuardRefused(String),
    EgressEvidenceUnavailable { machine_id: String },
    UnknownPriorDispatch { operation_id: String },
    ReviewRoundLimitExceeded { kind: &'static str, limit: u32 },
    AdmissionRejected(String),
    StoreUnavailable(String),
}

impl std::fmt::Display for P10LiveGateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Frozen { capability } => write!(f, "P10 admission frozen for {capability}"),
            Self::GuardRefused(msg) => write!(f, "P10 dual-guard refused: {msg}"),
            Self::EgressEvidenceUnavailable { machine_id } => {
                write!(
                    f,
                    "fresh authenticated egress evidence unavailable for {machine_id}"
                )
            }
            Self::UnknownPriorDispatch { operation_id } => {
                write!(
                    f,
                    "prior dispatch outcome for operation {operation_id} is unknown; retry/fallback refused"
                )
            }
            Self::ReviewRoundLimitExceeded { kind, limit } => {
                write!(f, "{kind} review round limit ({limit}) exhausted")
            }
            Self::AdmissionRejected(msg) => write!(f, "P10 admission rejected: {msg}"),
            Self::StoreUnavailable(msg) => write!(f, "P10 admission store error: {msg}"),
        }
    }
}

impl std::error::Error for P10LiveGateError {}

/// Canonical lowercase 64-hex SHA-256 digest over length-prefixed components.
pub fn canonical_hex64_digest(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

/// Settled charge for one hard dimension on proven completion.
///
/// `Concurrency` slots are released on proven completion (`charged_amount = 0`)
/// so only open holds (`Prepared`/`Dispatched`/`Unknown`) occupy concurrency
/// capacity; cumulative dimensions (`UsdMicros`, `Tokens`, `Reviews`, `ToolRate`)
/// charge their actual consumed amount.
pub fn settle_charge_for_kind(kind: P10HardKind, requested_charge: i64) -> i64 {
    match kind {
        P10HardKind::Concurrency => 0,
        P10HardKind::UsdMicros
        | P10HardKind::Tokens
        | P10HardKind::Reviews
        | P10HardKind::ToolRate => requested_charge,
    }
}

/// Outcome of attempting to transition a [`P10EffectGuard`] to `Dispatched`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum P10DispatchTransition {
    DispatchedNow,
    AlreadyDispatched,
    AlreadyFinal,
    AlreadyNonDispatch,
}

/// Active P10 reservation guard holding composite keys for one admitted effect.
/// Rows remain `Prepared` until immediately before the actual side effect so
/// pre-dispatch refusals cleanly settle `Prepared -> NonDispatch`. On proven
/// completion, `Concurrency` dimensions settle with `charged_amount = 0` so
/// slots are released while `Unknown` holds stay retained until reconciled.
#[derive(Clone, Debug)]
pub struct P10EffectGuard {
    pub admission_id: Option<String>,
    pub keys: Vec<P10ReservationKey>,
    pub bound_amounts: Vec<i64>,
    pub replayed_state: Option<P10ReservationState>,
}

impl P10EffectGuard {
    pub fn from_records(admission_id: Option<String>, records: &[P10ReservationRecord]) -> Self {
        let replayed_state = records
            .iter()
            .map(|r| r.state)
            .find(|state| *state != P10ReservationState::Prepared);
        let bound_amounts = records.iter().map(|r| r.bound_amount).collect();
        let keys = records
            .iter()
            .map(|r| P10ReservationKey {
                owner_user_id: r.owner_user_id.clone(),
                operation_id: r.operation_id.clone(),
                effect_id: r.effect_id.clone(),
                pool: r.pool.clone(),
                window_id: r.window_id.clone(),
                kind: r.kind,
            })
            .collect();
        Self {
            admission_id,
            keys,
            bound_amounts,
            replayed_state,
        }
    }

    pub async fn mark_dispatched(&self, store: &Store, now_ms: i64) -> Result<()> {
        for key in &self.keys {
            store
                .p10_transition_reservation(key, &P10ReservationTransition::MarkDispatched, now_ms)
                .await?;
        }
        Ok(())
    }

    /// Idempotently transition `Prepared -> Dispatched` right before executing
    /// the real effect. Replaying an already `Dispatched`, `Final`, or
    /// `NonDispatch` operation returns its recorded state rather than a false
    /// `admission_frozen` error; `Unknown` always fails closed.
    ///
    /// For multi-key guards (e.g. `Concurrency` + `UsdMicros`), tracks ONLY
    /// keys newly transitioned from `Prepared -> Dispatched` in this call and
    /// settles those keys with `SettleFinal(0)` if a later key fails, so an
    /// earlier key is never stranded in `Dispatched` while keys that were
    /// already `Dispatched` on entry are never auto-settled.
    pub async fn mark_dispatched_checked(
        &self,
        store: &Store,
        now_ms: i64,
    ) -> std::result::Result<P10DispatchTransition, P10LiveGateError> {
        let ts = now_ms.max(1);
        let mut states = Vec::with_capacity(self.keys.len());
        let mut outcome = P10DispatchTransition::DispatchedNow;
        for key in &self.keys {
            let Some(row) = store
                .load_p10_reservation(key)
                .await
                .map_err(|e| P10LiveGateError::StoreUnavailable(e.to_string()))?
            else {
                return Err(P10LiveGateError::AdmissionRejected(
                    "missing_p10_reservation".into(),
                ));
            };
            match row.state {
                P10ReservationState::Unknown => {
                    return Err(P10LiveGateError::UnknownPriorDispatch {
                        operation_id: key.operation_id.clone(),
                    });
                }
                P10ReservationState::Final => outcome = P10DispatchTransition::AlreadyFinal,
                P10ReservationState::NonDispatch => {
                    outcome = P10DispatchTransition::AlreadyNonDispatch;
                }
                P10ReservationState::Dispatched => {
                    outcome = P10DispatchTransition::AlreadyDispatched;
                }
                P10ReservationState::Prepared => {}
            }
            states.push(row.state);
        }
        if outcome != P10DispatchTransition::DispatchedNow {
            return Ok(outcome);
        }

        let mut newly_dispatched: Vec<&P10ReservationKey> = Vec::new();
        for (key, state) in self.keys.iter().zip(states) {
            if state != P10ReservationState::Prepared {
                continue;
            }
            match store
                .p10_transition_reservation(key, &P10ReservationTransition::MarkDispatched, ts)
                .await
            {
                Ok(_) => newly_dispatched.push(key),
                Err(err) => {
                    rollback_newly_dispatched(store, &newly_dispatched, ts).await;
                    let msg = err.to_string();
                    tracing::warn!(%err, operation = %key.operation_id, "P10 MarkDispatched failed");
                    return Err(if msg.contains("frozen") {
                        P10LiveGateError::Frozen {
                            capability: key.pool.clone(),
                        }
                    } else {
                        P10LiveGateError::StoreUnavailable(msg)
                    });
                }
            }
        }
        Ok(P10DispatchTransition::DispatchedNow)
    }

    pub async fn settle_final(
        &self,
        store: &Store,
        receipt_ref: &str,
        charged_amount: i64,
        now_ms: i64,
    ) -> Result<()> {
        for (idx, key) in self.keys.iter().enumerate() {
            let bound = self
                .bound_amounts
                .get(idx)
                .copied()
                .unwrap_or(charged_amount);
            let effective_charge = settle_charge_for_kind(key.kind, charged_amount).min(bound);
            let transition = P10ReservationTransition::SettleFinal {
                receipt_ref: receipt_ref.to_owned(),
                charged_amount: effective_charge,
            };
            transition_with_retry(store, key, &transition, now_ms.max(1)).await?;
        }
        Ok(())
    }

    pub async fn mark_non_dispatch(
        &self,
        store: &Store,
        receipt_ref: &str,
        now_ms: i64,
    ) -> Result<()> {
        let transition = P10ReservationTransition::MarkNonDispatch {
            receipt_ref: receipt_ref.to_owned(),
        };
        for key in &self.keys {
            transition_with_retry(store, key, &transition, now_ms.max(1)).await?;
        }
        Ok(())
    }

    /// Retain full unresolved exposure on timeout, crash, or ambiguous send.
    /// Never auto-refunds.
    pub async fn mark_unknown(&self, store: &Store, now_ms: i64) -> Result<()> {
        for key in &self.keys {
            transition_with_retry(
                store,
                key,
                &P10ReservationTransition::MarkUnknown,
                now_ms.max(1),
            )
            .await?;
        }
        Ok(())
    }

    /// Settle a reservation when non-delivery / non-commit is positively proven
    /// (for example: Machine disconnected before handoff, second-gate fence
    /// requeue, worker `not_delivered` steer receipt, or client-error creation
    /// refusal):
    /// - If `dispatched == true`: transitions `Dispatched -> Final` with
    ///   `charged_amount = 0` so concurrency/spend holds are released cleanly
    ///   with an auditable proven-non-delivery receipt.
    /// - If `dispatched == false`: transitions `Prepared -> NonDispatch`.
    pub async fn settle_proven_non_delivery(
        &self,
        store: &Store,
        receipt_ref: &str,
        dispatched: bool,
        now_ms: i64,
    ) -> Result<()> {
        if matches!(
            self.replayed_state,
            Some(P10ReservationState::Final | P10ReservationState::NonDispatch)
        ) {
            return Ok(());
        }
        if dispatched {
            self.settle_final(store, receipt_ref, 0, now_ms).await
        } else {
            self.mark_non_dispatch(store, receipt_ref, now_ms).await
        }
    }

    /// Cancel any keys still in `Prepared` state (used when `MarkDispatched`
    /// itself fails or refuses so timestamped/attempt holds never leak).
    pub async fn cancel_if_prepared(&self, store: &Store, receipt_ref: &str, now_ms: i64) {
        let transition = P10ReservationTransition::MarkNonDispatch {
            receipt_ref: receipt_ref.to_owned(),
        };
        for key in &self.keys {
            match store.load_p10_reservation(key).await {
                Ok(Some(row)) if row.state == P10ReservationState::Prepared => {
                    let _ = transition_with_retry(store, key, &transition, now_ms.max(1)).await;
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::error!(
                        %error,
                        operation = %key.operation_id,
                        effect = %key.effect_id,
                        "failed to inspect P10 reservation during Prepared cleanup"
                    );
                }
            }
        }
    }
}

/// Cancel a prior queued 202 `Prepared` hold (`effect_id == operation_id`) so
/// actual worker dispatch can admit an attempt-scoped reservation against
/// current live policy revisions, auth generation, and egress evidence.
///
/// Refuses with `UncertainPriorDispatch` if ANY prior attempt for
/// `(owner_user_id, operation_id)` is still `Dispatched` or `Unknown`.
pub async fn cancel_queued_prepared_session_hold(
    store: &Store,
    owner_user_id: &str,
    operation_id: &str,
    receipt_ref: &str,
    now_ms: i64,
) -> std::result::Result<bool, P10LiveGateError> {
    let rows = store
        .list_p10_reservations_for_operation(owner_user_id, operation_id)
        .await
        .map_err(|e| P10LiveGateError::StoreUnavailable(e.to_string()))?;
    for row in &rows {
        if matches!(
            row.state,
            P10ReservationState::Unknown | P10ReservationState::Dispatched
        ) {
            return Err(P10LiveGateError::UnknownPriorDispatch {
                operation_id: operation_id.to_owned(),
            });
        }
    }
    let mut cancelled = false;
    for row in rows {
        if row.effect_id == operation_id && row.state == P10ReservationState::Prepared {
            let key = P10ReservationKey {
                owner_user_id: row.owner_user_id,
                operation_id: row.operation_id,
                effect_id: row.effect_id,
                pool: row.pool,
                window_id: row.window_id,
                kind: row.kind,
            };
            transition_with_retry(
                store,
                &key,
                &P10ReservationTransition::MarkNonDispatch {
                    receipt_ref: receipt_ref.to_owned(),
                },
                now_ms.max(1),
            )
            .await
            .map_err(|e| P10LiveGateError::StoreUnavailable(e.to_string()))?;
            cancelled = true;
        }
    }
    Ok(cancelled)
}

async fn rollback_newly_dispatched(
    store: &Store,
    newly_dispatched: &[&P10ReservationKey],
    now_ms: i64,
) {
    for key in newly_dispatched {
        let transition = P10ReservationTransition::SettleFinal {
            receipt_ref: format!("partial-dispatch-rollback:{}", key.effect_id),
            charged_amount: 0,
        };
        if let Err(err) = transition_with_retry(store, key, &transition, now_ms).await {
            tracing::error!(
                %err,
                operation = %key.operation_id,
                effect = %key.effect_id,
                pool = %key.pool,
                "failed to roll back newly-dispatched P10 reservation key after partial failure"
            );
        }
    }
}

async fn transition_with_retry(
    store: &Store,
    key: &P10ReservationKey,
    transition: &P10ReservationTransition,
    now_ms: i64,
) -> Result<()> {
    let mut last_err = None;
    for attempt in 0..3u8 {
        match store
            .p10_transition_reservation(key, transition, now_ms)
            .await
        {
            Ok(_) => return Ok(()),
            Err(err) => {
                let msg = err.to_string();
                // Logical state conflicts are non-retryable.
                if msg.contains("invalid")
                    || msg.contains("conflict")
                    || msg.contains("frozen")
                    || msg.contains("missing")
                {
                    tracing::error!(
                        %err,
                        operation = %key.operation_id,
                        effect = %key.effect_id,
                        pool = %key.pool,
                        "P10 reservation settlement failed"
                    );
                    return Err(err);
                }
                tracing::warn!(
                    %err,
                    attempt,
                    operation = %key.operation_id,
                    "transient P10 reservation settlement error; retrying"
                );
                last_err = Some(err);
                tokio::time::sleep(std::time::Duration::from_millis(
                    25 * u64::from(attempt + 1),
                ))
                .await;
            }
        }
    }
    let err = last_err.unwrap_or_else(|| anyhow::anyhow!("p10 settlement failed"));
    tracing::error!(
        %err,
        operation = %key.operation_id,
        effect = %key.effect_id,
        "P10 reservation settlement exhausted retries"
    );
    Err(err)
}

/// Check persisted freeze and enforcement status for a Controller capability.
///
/// Returns `Ok(EnforcementMode::DefaultOff)` when unfrozen and not yet enabled,
/// `Ok(EnforcementMode::Active)` when enabled and unfrozen, or
/// `Err(P10LiveGateError::Frozen)` whenever frozen.
pub async fn check_capability_gate(
    store: &Store,
    scopes: &[&str],
    capabilities: &[&str],
    capability_scope: &str,
    capability: &str,
) -> std::result::Result<EnforcementMode, P10LiveGateError> {
    let gate = resolve_controller_guard_gate(
        store,
        scopes,
        capabilities,
        capability_scope,
        capability,
        Condition::Verified,
        Condition::Verified,
    )
    .await
    .map_err(|e| P10LiveGateError::StoreUnavailable(e.to_string()))?;
    if gate.frozen {
        return Err(P10LiveGateError::Frozen {
            capability: capability.to_owned(),
        });
    }
    Ok(gate.mode)
}

/// Verify whether a persisted reservation for `key` is in `Unknown` state,
/// blocking retries or fallbacks until reconciled.
pub async fn check_no_unknown_prior_dispatch(
    store: &Store,
    key: &P10ReservationKey,
) -> std::result::Result<(), P10LiveGateError> {
    if let Some(row) = store
        .load_p10_reservation(key)
        .await
        .map_err(|e| P10LiveGateError::StoreUnavailable(e.to_string()))?
        && row.state == P10ReservationState::Unknown
    {
        return Err(P10LiveGateError::UnknownPriorDispatch {
            operation_id: key.operation_id.clone(),
        });
    }
    Ok(())
}

/// Enforce independent design vs implementation review round limits.
pub fn check_independent_review_rounds(
    is_design_review: bool,
    design_rounds_used: u32,
    implementation_rounds_used: u32,
    design_limit: u32,
    implementation_limit: u32,
) -> std::result::Result<(), P10LiveGateError> {
    if is_design_review {
        if design_rounds_used >= design_limit {
            return Err(P10LiveGateError::ReviewRoundLimitExceeded {
                kind: "design_review",
                limit: design_limit,
            });
        }
    } else if implementation_rounds_used >= implementation_limit {
        return Err(P10LiveGateError::ReviewRoundLimitExceeded {
            kind: "implementation_review",
            limit: implementation_limit,
        });
    }
    Ok(())
}

/// Inputs for gating and reserving a legacy session effect (resume, reload, or
/// queued delivery) when P10 enforcement is active.
pub struct LiveSessionEffectRequest<'a> {
    pub owner_user_id: &'a str,
    pub session_id: &'a str,
    pub provider: &'a str,
    pub runtime_machine_id: &'a str,
    pub execution_machine_id: &'a str,
    pub supply_generation: &'a str,
    pub operation_id: &'a str,
    pub effect_id: &'a str,
    pub capability: &'a str,
    pub guard_a: Condition,
    pub guard_b: Condition,
    pub expected_enrollment: Option<&'a str>,
    pub expected_floor_digest: Option<&'a str>,
    pub expected_ipv4: Option<Ipv4Addr>,
    pub policy_revision: i64,
    pub pricing_revision: i64,
    pub lease_epoch: i64,
    pub current_floors: &'a [Floor],
    pub recorded_pre_p7_legacy_maximum: Option<&'a EffectivePolicy>,
    pub budget_limits: &'a [(String, String, HardKind, i64, Option<i64>)],
    pub now_ms: i64,
}

/// Gate and atomically admit/reserve a legacy session effect when P10 is Active
/// (or fail closed if Frozen). Returns `Ok(None)` in `DefaultOff` mode so live
/// sessions experience zero disruption before cutover.
pub async fn admit_session_effect_if_active(
    store: &Store,
    tracker: &EgressEvidenceTracker,
    now_monotonic_secs: u64,
    req: &LiveSessionEffectRequest<'_>,
) -> std::result::Result<Option<(DurableEffectAdmission, P10EffectGuard)>, P10LiveGateError> {
    let scopes = [P10_SCOPE_GLOBAL];
    let caps = [req.capability];
    let gate = resolve_controller_guard_gate(
        store,
        &scopes,
        &caps,
        P10_SCOPE_GLOBAL,
        req.capability,
        req.guard_a,
        req.guard_b,
    )
    .await
    .map_err(|e| P10LiveGateError::StoreUnavailable(e.to_string()))?;

    let vendor = EgressVendor::from_provider(req.provider);
    let egress_cond = if vendor == EgressVendor::Ordinary {
        Condition::Verified
    } else {
        tracker.egress_condition(
            req.runtime_machine_id,
            vendor,
            req.expected_enrollment,
            req.expected_floor_digest,
            req.expected_ipv4,
            now_monotonic_secs,
        )
    };
    let decision = evaluate_controller_gate(gate, true, Some(egress_cond));
    match decision {
        ControllerGateDecision::DefaultOffAllow { .. } => return Ok(None),
        ControllerGateDecision::Denied(EnforcementDenial::Frozen) => {
            return Err(P10LiveGateError::Frozen {
                capability: req.capability.to_owned(),
            });
        }
        ControllerGateDecision::Denied(EnforcementDenial::Floor(_)) => {
            return Err(P10LiveGateError::EgressEvidenceUnavailable {
                machine_id: req.runtime_machine_id.to_owned(),
            });
        }
        ControllerGateDecision::Denied(other) => {
            return Err(P10LiveGateError::GuardRefused(format!("{other:?}")));
        }
        ControllerGateDecision::ActiveAllow => {}
    }

    for (pool, window, kind, _, _) in req.budget_limits {
        let key = P10ReservationKey {
            owner_user_id: req.owner_user_id.to_owned(),
            operation_id: req.operation_id.to_owned(),
            effect_id: req.effect_id.to_owned(),
            pool: pool.clone(),
            window_id: window.clone(),
            kind: super::hard_kind_to_store(kind),
        };
        check_no_unknown_prior_dispatch(store, &key).await?;
    }

    let floor_digest = tracker
        .observe_fresh(req.runtime_machine_id, now_monotonic_secs)
        .map(|obs| obs.floor_file_digest)
        .or_else(|| req.expected_floor_digest.map(str::to_owned))
        .unwrap_or_else(|| canonical_hex64_digest(&["floor", req.runtime_machine_id]));
    let intent_digest = canonical_hex64_digest(&[
        req.owner_user_id,
        req.session_id,
        req.operation_id,
        req.capability,
        req.provider,
        req.runtime_machine_id,
        req.execution_machine_id,
    ]);
    let admission_hash = canonical_hex64_digest(&[&intent_digest, req.effect_id]);
    let admission_id = format!("adm-{}", &admission_hash[..16]);
    let supply_gen = if req.supply_generation.is_empty() {
        "legacy-unpinned"
    } else {
        req.supply_generation
    };
    let outcome = admit_and_reserve_legacy_session_effect(
        store,
        &LegacyEffectResumeRequest {
            owner_user_id: req.owner_user_id,
            admission_id: &admission_id,
            session_id: req.session_id,
            effect_id: req.effect_id,
            operation_id: req.operation_id,
            intent_digest: &intent_digest,
            policy_revision: req.policy_revision.max(1),
            pricing_revision: req.pricing_revision.max(1),
            lease_epoch: req.lease_epoch.max(1),
            runtime_enrollment: req.runtime_machine_id,
            execution_enrollment: req.execution_machine_id,
            supply_generation: supply_gen,
            floor_digest: &floor_digest,
            current_floors: req.current_floors,
            recorded_pre_p7_legacy_maximum: req.recorded_pre_p7_legacy_maximum,
            budget_limits: req.budget_limits,
            freeze_scopes: &scopes,
            freeze_capabilities: &caps,
            now_ms: req.now_ms.max(1),
        },
    )
    .await
    .map_err(|e| P10LiveGateError::AdmissionRejected(e.to_string()))?;

    let guard = P10EffectGuard::from_records(
        Some(outcome.admission.admission_id.clone()),
        &outcome.reservations,
    );
    Ok(Some((outcome, guard)))
}

/// Reserve a non-session-linked Controller operation (such as fresh session
/// creation or managed call admission) when P10 enforcement is Active, or fail
/// closed when Frozen. Returns `Ok(None)` in `DefaultOff` mode.
#[allow(clippy::too_many_arguments)]
pub async fn reserve_controller_operation_if_active(
    store: &Store,
    owner_user_id: &str,
    operation_id: &str,
    effect_id: &str,
    provider: &str,
    runtime_machine_id: Option<&str>,
    capabilities: &[&str],
    primary_capability: &str,
    guard_a: Condition,
    guard_b: Condition,
    pool: &str,
    window_id: &str,
    kind: P10HardKind,
    limit_amount: i64,
    bound_amount: i64,
    now_ms: i64,
) -> std::result::Result<Option<P10EffectGuard>, P10LiveGateError> {
    let scopes = [P10_SCOPE_GLOBAL];
    let gate = resolve_controller_guard_gate(
        store,
        &scopes,
        capabilities,
        P10_SCOPE_GLOBAL,
        primary_capability,
        guard_a,
        guard_b,
    )
    .await
    .map_err(|e| P10LiveGateError::StoreUnavailable(e.to_string()))?;

    let vendor = EgressVendor::from_provider(provider);
    let egress_cond = match (vendor, runtime_machine_id) {
        (EgressVendor::Ordinary, _) | (_, None) => Condition::Verified,
        (protected, Some(machine)) => {
            let tracker = global_egress_tracker();
            tracker.egress_condition(
                machine,
                protected,
                None,
                None,
                None,
                tracker.monotonic_secs(),
            )
        }
    };
    let decision = evaluate_controller_gate(gate, true, Some(egress_cond));
    match decision {
        ControllerGateDecision::DefaultOffAllow { .. } => return Ok(None),
        ControllerGateDecision::Denied(EnforcementDenial::Frozen) => {
            return Err(P10LiveGateError::Frozen {
                capability: primary_capability.to_owned(),
            });
        }
        ControllerGateDecision::Denied(EnforcementDenial::Floor(_)) => {
            return Err(P10LiveGateError::EgressEvidenceUnavailable {
                machine_id: runtime_machine_id.unwrap_or("unknown").to_owned(),
            });
        }
        ControllerGateDecision::Denied(other) => {
            return Err(P10LiveGateError::GuardRefused(format!("{other:?}")));
        }
        ControllerGateDecision::ActiveAllow => {}
    }

    let prior_key = P10ReservationKey {
        owner_user_id: owner_user_id.to_owned(),
        operation_id: operation_id.to_owned(),
        effect_id: effect_id.to_owned(),
        pool: pool.to_owned(),
        window_id: window_id.to_owned(),
        kind,
    };
    check_no_unknown_prior_dispatch(store, &prior_key).await?;

    let intent_digest = canonical_hex64_digest(&[
        owner_user_id,
        operation_id,
        primary_capability,
        provider,
        runtime_machine_id.unwrap_or("local"),
        pool,
        window_id,
    ]);
    let req = NewP10Reservation {
        owner_user_id: owner_user_id.to_owned(),
        operation_id: operation_id.to_owned(),
        effect_id: effect_id.to_owned(),
        pool: pool.to_owned(),
        window_id: window_id.to_owned(),
        kind,
        intent_digest,
        policy_revision: 1,
        pricing_revision: 1,
        lease_epoch: 1,
        limit_amount,
        bound_amount: Some(bound_amount),
        admission_id: None,
        now_ms: now_ms.max(1),
    };
    let record = store
        .p10_hold_bound(&scopes, capabilities, &req)
        .await
        .map_err(|e| P10LiveGateError::AdmissionRejected(e.to_string()))?;
    Ok(Some(P10EffectGuard::from_records(None, &[record])))
}

/// Prepare a session effect reservation in `Prepared` state (leaving
/// `MarkDispatched` to immediately before the real worker/session effect).
///
/// Requires caller-supplied real P7-resolved current floors, policy revision,
/// and recorded pre-P7 legacy maximum (never fabricates empty default floors).
#[allow(clippy::too_many_arguments)]
pub async fn prepare_session_effect_with_floors(
    store: &Store,
    owner_user_id: &str,
    session_id: &str,
    provider: &str,
    runtime_machine_id: &str,
    execution_machine_id: &str,
    supply_generation: &str,
    capability: &str,
    operation_id: &str,
    effect_id: &str,
    runtime_allowed: bool,
    policy_revision: i64,
    current_floors: &[Floor],
    recorded_pre_p7_legacy_maximum: Option<&EffectivePolicy>,
    now_ms: i64,
) -> std::result::Result<Option<P10EffectGuard>, P10LiveGateError> {
    let cond = if runtime_allowed {
        Condition::Verified
    } else {
        Condition::Failed
    };
    let mut budgets = vec![(
        format!("session:{session_id}"),
        "active".to_owned(),
        HardKind::Concurrency,
        64,
        Some(1),
    )];
    let spend_cap = current_floors
        .iter()
        .filter_map(|f| f.policy.spend_micros)
        .chain(recorded_pre_p7_legacy_maximum.and_then(|m| m.spend_micros))
        .min();
    if let Some(cap) = spend_cap {
        let cap_i64 = i64::try_from(cap).unwrap_or(i64::MAX);
        budgets.push((
            format!("session_spend:{session_id}"),
            "lifetime".to_owned(),
            HardKind::UsdMicros,
            cap_i64,
            Some(cap_i64.min(1)),
        ));
    }
    let tracker = global_egress_tracker();
    let admitted = admit_session_effect_if_active(
        store,
        tracker,
        tracker.monotonic_secs(),
        &LiveSessionEffectRequest {
            owner_user_id,
            session_id,
            provider,
            runtime_machine_id,
            execution_machine_id,
            supply_generation,
            operation_id,
            effect_id,
            capability,
            guard_a: cond,
            guard_b: cond,
            expected_enrollment: None,
            expected_floor_digest: None,
            expected_ipv4: None,
            policy_revision: policy_revision.max(1),
            pricing_revision: 1,
            lease_epoch: 1,
            current_floors,
            recorded_pre_p7_legacy_maximum,
            budget_limits: &budgets,
            now_ms: now_ms.max(1),
        },
    )
    .await?;
    Ok(admitted.map(|(_, guard)| guard))
}

/// Prepare a session-creation reservation in `Prepared` state (leaving
/// `MarkDispatched` to immediately before creation commits).
#[allow(clippy::too_many_arguments)]
pub async fn prepare_session_create(
    store: &Store,
    owner_user_id: &str,
    session_id: &str,
    provider: &str,
    machine_id: &str,
    runtime_allowed: bool,
    now_ms: i64,
) -> std::result::Result<Option<P10EffectGuard>, P10LiveGateError> {
    let cond = if runtime_allowed {
        Condition::Verified
    } else {
        Condition::Failed
    };
    let op = format!("create:{session_id}");
    reserve_controller_operation_if_active(
        store,
        owner_user_id,
        &op,
        session_id,
        provider,
        (machine_id != "local").then_some(machine_id),
        &[P10_CAP_CREATE, P10_CAP_LAUNCH],
        P10_CAP_CREATE,
        cond,
        cond,
        "session_create",
        "active",
        P10HardKind::Concurrency,
        64,
        1,
        now_ms.max(1),
    )
    .await
}

/// Settle an active P10 guard from an HTTP status code and whether dispatch
/// actually began:
/// - Before dispatch (`dispatched == false`): 4xx -> `NonDispatch`, 2xx ->
///   `MarkDispatched` + `SettleFinal`, other -> `MarkUnknown`.
/// - After dispatch (`dispatched == true`): 2xx -> `SettleFinal` (0 charge for
///   Concurrency), non-2xx -> `MarkUnknown` (never attempts illegal
///   `Dispatched -> NonDispatch` and never auto-refunds).
///
/// Logs and returns settlement errors instead of discarding them.
pub async fn settle_guard_for_http_status(
    store: &Store,
    guard: &P10EffectGuard,
    receipt_ref: &str,
    status_code: u16,
    dispatched: bool,
    now_ms: i64,
) -> Result<()> {
    let ts = now_ms.max(1);
    if matches!(
        guard.replayed_state,
        Some(P10ReservationState::Final | P10ReservationState::NonDispatch)
    ) {
        return Ok(());
    }
    let result = if !dispatched {
        match status_code {
            200..=299 => {
                if let Err(err) = guard.mark_dispatched_checked(store, ts).await {
                    Err(anyhow::anyhow!("{err}"))
                } else {
                    guard.settle_final(store, receipt_ref, 1, ts).await
                }
            }
            400..=499 => guard.mark_non_dispatch(store, receipt_ref, ts).await,
            _ => guard.mark_unknown(store, ts).await,
        }
    } else {
        match status_code {
            200..=299 => guard.settle_final(store, receipt_ref, 1, ts).await,
            _ => guard.mark_unknown(store, ts).await,
        }
    };
    if let Err(ref error) = result {
        tracing::error!(
            %error,
            receipt_ref,
            status_code,
            dispatched,
            "failed to settle P10 HTTP effect guard"
        );
    }
    result
}
