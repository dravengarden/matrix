//! P10-B enforcement orchestration bridging [`AdmissionEvaluator`], durable
//! `Store` freezes/admission records/reservations, and sealed
//! [`matrix_policy_floor`] gates while keeping live cutover default-off.

mod egress_tracker;
mod wiring;
pub use egress_tracker::*;
pub use wiring::*;

use super::*;
use crate::store::Store;
use crate::store::admission_ledger::{
    ClassBDowngradeAssessment, P10AdmissionRecord, P10AtomicLegacyAdmissionRequest, P10HardKind,
    P10ReservationRecord, TargetReaderCapabilities,
};
use anyhow::Result;

/// Convert an admission [`HardKind`] into the durable store [`P10HardKind`].
pub fn hard_kind_to_store(kind: &HardKind) -> P10HardKind {
    match kind {
        HardKind::UsdMicros => P10HardKind::UsdMicros,
        HardKind::Tokens => P10HardKind::Tokens,
        HardKind::Reviews => P10HardKind::Reviews,
        HardKind::Concurrency => P10HardKind::Concurrency,
        HardKind::ToolRate => P10HardKind::ToolRate,
    }
}

/// Derive the strict [`Option2AContext`] from a normalized [`InvocationIntent`].
/// Option 2A can NEVER transfer to child sessions, browsers, Automations, forks,
/// managed children, `managed-read-only`, read-only subagents, or swarm/workflow agents.
pub fn option_2a_context_from_intent(
    intent: &InvocationIntent,
    managed_read_only: bool,
    swarm_or_workflow: bool,
) -> Option2AContext {
    let is_child_session = intent.parent.is_some() || intent.depth > 0;
    let is_browser =
        intent.scope.role == Role::Browser || intent.scope.operation == Operation::Browse;
    let is_automation = intent.kind == InvocationKind::Automation
        || intent.scope.initiation == Initiation::Automation;
    let is_fork =
        intent.kind == InvocationKind::Fork || intent.scope.initiation == Initiation::Fork;
    let is_managed_child = matches!(
        intent.kind,
        InvocationKind::Managed
            | InvocationKind::DesignReview
            | InvocationKind::ImplementationReview
            | InvocationKind::Delegate
    ) || intent.scope.initiation == Initiation::Managed
        || intent.scope.initiation == Initiation::Delegated;
    let is_read_only_subagent = intent.kind == InvocationKind::Subagent;
    let is_swarm_or_workflow = swarm_or_workflow || intent.scope.initiation == Initiation::Workflow;
    Option2AContext {
        is_child_session,
        is_browser,
        is_automation,
        is_fork,
        is_managed_child,
        is_managed_read_only: managed_read_only,
        is_read_only_subagent,
        is_swarm_or_workflow,
    }
}

/// Resolve the persisted Controller [`DualGuardGate`] for `(scope, capability)`
/// from the durable store, keeping live enforcement default-off until explicitly
/// opened with `enforcement_enabled = true`.
pub async fn resolve_controller_guard_gate(
    store: &Store,
    scopes: &[&str],
    capabilities: &[&str],
    capability_scope: &str,
    capability: &str,
    guard_a: Condition,
    guard_b: Condition,
) -> Result<DualGuardGate> {
    let frozen = store.is_p10_admission_frozen(scopes, capabilities).await?;
    let enabled = store
        .is_p10_enforcement_enabled(capability_scope, capability)
        .await?;
    let mode = if enabled {
        EnforcementMode::Active
    } else {
        EnforcementMode::DefaultOff
    };
    Ok(DualGuardGate {
        guard_a,
        guard_b,
        frozen,
        mode,
    })
}

/// Persisted P10-B admission + reservation outcome for a legacy session resume
/// or native effect.
#[derive(Debug, PartialEq, Eq)]
pub struct DurableEffectAdmission {
    pub admission: P10AdmissionRecord,
    pub reservations: Vec<P10ReservationRecord>,
    pub derived_maximum: EffectivePolicy,
}

/// Inputs for admitting a legacy (pre-P7 or P7-required) session effect into
/// durable P10-B tables without mutating `sessions` or `session_agents`.
pub struct LegacyEffectResumeRequest<'a> {
    pub owner_user_id: &'a str,
    pub admission_id: &'a str,
    pub session_id: &'a str,
    pub effect_id: &'a str,
    pub operation_id: &'a str,
    pub intent_digest: &'a str,
    pub policy_revision: i64,
    pub pricing_revision: i64,
    pub lease_epoch: i64,
    pub runtime_enrollment: &'a str,
    pub execution_enrollment: &'a str,
    pub supply_generation: &'a str,
    pub floor_digest: &'a str,
    pub current_floors: &'a [Floor],
    pub recorded_pre_p7_legacy_maximum: Option<&'a EffectivePolicy>,
    pub budget_limits: &'a [(String, String, HardKind, i64, Option<i64>)],
    pub freeze_scopes: &'a [&'a str],
    pub freeze_capabilities: &'a [&'a str],
    pub now_ms: i64,
}

/// Resume a pre-P7 or P7-required session on its immutable original binding,
/// verify freeze state and session enrollments, clamp budgets to the derived
/// maximum, record a separate durable `p10_admission_records` row, and
/// atomically reserve all worst-case budget bounds in `p10_reservation_ledger`
/// inside one single DB transaction.
pub async fn admit_and_reserve_legacy_session_effect(
    store: &Store,
    req: &LegacyEffectResumeRequest<'_>,
) -> Result<DurableEffectAdmission> {
    let store_budgets: Vec<(String, String, P10HardKind, i64, Option<i64>)> = req
        .budget_limits
        .iter()
        .map(|(pool, window, kind, limit, bound)| {
            (
                pool.clone(),
                window.clone(),
                hard_kind_to_store(kind),
                *limit,
                *bound,
            )
        })
        .collect();
    let outcome = store
        .p10_admit_legacy_and_hold(&P10AtomicLegacyAdmissionRequest {
            owner_user_id: req.owner_user_id,
            admission_id: req.admission_id,
            session_id: req.session_id,
            effect_id: req.effect_id,
            operation_id: req.operation_id,
            intent_digest: req.intent_digest,
            policy_revision: req.policy_revision,
            pricing_revision: req.pricing_revision,
            lease_epoch: req.lease_epoch,
            runtime_enrollment: req.runtime_enrollment,
            execution_enrollment: req.execution_enrollment,
            supply_generation: req.supply_generation,
            floor_digest: req.floor_digest,
            current_floors: req.current_floors,
            recorded_pre_p7_legacy_maximum: req.recorded_pre_p7_legacy_maximum,
            budget_limits: &store_budgets,
            freeze_scopes: req.freeze_scopes,
            freeze_capabilities: req.freeze_capabilities,
            now_ms: req.now_ms,
        })
        .await?;
    Ok(DurableEffectAdmission {
        admission: outcome.admission,
        reservations: outcome.reservations,
        derived_maximum: outcome.derived_maximum,
    })
}

/// Evaluate Class B rollback readiness for a target reader against the durable store.
pub async fn check_class_b_rollback(
    store: &Store,
    target: &TargetReaderCapabilities,
) -> Result<ClassBDowngradeAssessment> {
    store.evaluate_class_b_downgrade(target).await
}
