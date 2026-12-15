//! P10-B enforcement orchestration bridging [`AdmissionEvaluator`], durable
//! `Store` freezes/admission records/reservations, and sealed
//! [`matrix_policy_floor`] gates while keeping live cutover default-off.

use super::*;
use crate::store::Store;
use crate::store::admission_ledger::{
    ClassBDowngradeAssessment, NewP10AdmissionRecord, NewP10Reservation, P10AdmissionCohort,
    P10AdmissionDecision, P10AdmissionRecord, P10HardKind, P10ReservationRecord,
    TargetReaderCapabilities, compute_legacy_binding_digest,
};
use crate::store::admission_shadow::{SessionCohort, SessionShadowRecord};
use anyhow::{Context as _, Result, ensure};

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

fn derive_legacy_cohort_and_maximum(
    shadow: &SessionShadowRecord,
    current_floors: &[Floor],
    recorded_pre_p7: Option<&EffectivePolicy>,
) -> Result<(
    P10AdmissionCohort,
    Option<i64>,
    Option<String>,
    EffectivePolicy,
)> {
    match shadow.cohort {
        SessionCohort::PreP7 => {
            let row = CreationRow {
                required_policy_schema: None,
                recorded_legacy: recorded_pre_p7,
                active_agent: None,
                policy_digest: None,
                policy_snapshot: None,
            };
            let maximum = recover(Some(row), current_floors)
                .map_err(|refusal| anyhow::anyhow!("pre-P7 recovery refused: {refusal:?}"))?;
            Ok((P10AdmissionCohort::PreP7, None, None, maximum))
        }
        SessionCohort::P7SchemaV1 => {
            ensure!(
                !shadow.pending_policy_intent,
                "pending P7 policy intent refuses recovery"
            );
            let scope = shadow
                .p7_scope()
                .context("P7-required session missing active session_agents scope")?;
            let agent = shadow
                .active_agent
                .as_ref()
                .context("P7-required session missing active session_agents row")?;
            let digest = agent
                .policy_digest
                .as_deref()
                .context("P7-required session missing policy_digest")?;
            let snapshot = agent
                .policy_snapshot
                .as_deref()
                .context("P7-required session missing policy_snapshot")?;
            let row = CreationRow {
                required_policy_schema: Some(1),
                recorded_legacy: None,
                active_agent: Some(&scope),
                policy_digest: Some(digest),
                policy_snapshot: Some(snapshot),
            };
            let maximum = recover(Some(row), current_floors)
                .map_err(|refusal| anyhow::anyhow!("P7-required recovery refused: {refusal:?}"))?;
            Ok((
                P10AdmissionCohort::P7SchemaV1,
                Some(1),
                Some(digest.to_owned()),
                maximum,
            ))
        }
        SessionCohort::Unsupported(v) => {
            anyhow::bail!("unsupported required_policy_schema {v}")
        }
    }
}

/// Resume a pre-P7 or P7-required session on its immutable original binding,
/// verify freeze state, record a separate durable `p10_admission_records` row,
/// and atomically reserve worst-case budget bounds in `p10_reservation_ledger`.
pub async fn admit_and_reserve_legacy_session_effect(
    store: &Store,
    req: &LegacyEffectResumeRequest<'_>,
) -> Result<DurableEffectAdmission> {
    if store
        .is_p10_admission_frozen(req.freeze_scopes, req.freeze_capabilities)
        .await?
    {
        anyhow::bail!("admission frozen ({:?})", Refusal::Frozen);
    }
    let shadow = store
        .read_shadow_session(req.owner_user_id, req.session_id)
        .await?
        .context("legacy session not found")?;
    let (cohort, required_policy_schema, policy_digest, derived_maximum) =
        derive_legacy_cohort_and_maximum(
            &shadow,
            req.current_floors,
            req.recorded_pre_p7_legacy_maximum,
        )?;
    let legacy_binding_digest = compute_legacy_binding_digest(&shadow)?;
    let derived_maximum_json =
        serde_json::to_string(&derived_maximum).context("serializing derived maximum")?;
    let admission = store
        .p10_append_admission(&NewP10AdmissionRecord {
            owner_user_id: req.owner_user_id.to_owned(),
            admission_id: req.admission_id.to_owned(),
            session_id: req.session_id.to_owned(),
            incarnation: shadow.incarnation,
            effect_id: req.effect_id.to_owned(),
            operation_id: req.operation_id.to_owned(),
            legacy_binding_digest,
            cohort,
            required_policy_schema,
            policy_digest,
            derived_maximum_json,
            runtime_enrollment: req.runtime_enrollment.to_owned(),
            execution_enrollment: req.execution_enrollment.to_owned(),
            supply_generation: req.supply_generation.to_owned(),
            floor_digest: req.floor_digest.to_owned(),
            lease_epoch: req.lease_epoch,
            decision: P10AdmissionDecision::Admitted,
            refusal_code: None,
            verify_legacy_session: true,
            freeze_scopes: req.freeze_scopes.iter().map(|s| (*s).to_owned()).collect(),
            freeze_capabilities: req
                .freeze_capabilities
                .iter()
                .map(|c| (*c).to_owned())
                .collect(),
            now_ms: req.now_ms,
        })
        .await?;
    let reservations = if req.budget_limits.is_empty() {
        Vec::new()
    } else {
        let batch: Vec<NewP10Reservation> = req
            .budget_limits
            .iter()
            .map(|(pool, window, kind, limit, bound)| NewP10Reservation {
                owner_user_id: req.owner_user_id.to_owned(),
                operation_id: req.operation_id.to_owned(),
                effect_id: req.effect_id.to_owned(),
                pool: pool.clone(),
                window_id: window.clone(),
                kind: hard_kind_to_store(kind),
                intent_digest: req.intent_digest.to_owned(),
                policy_revision: req.policy_revision,
                pricing_revision: req.pricing_revision,
                lease_epoch: req.lease_epoch,
                limit_amount: *limit,
                bound_amount: *bound,
                admission_id: Some(req.admission_id.to_owned()),
                now_ms: req.now_ms,
            })
            .collect();
        store
            .p10_hold_bounds(
                req.owner_user_id,
                req.freeze_scopes,
                req.freeze_capabilities,
                &batch,
            )
            .await?
    };
    Ok(DurableEffectAdmission {
        admission,
        reservations,
        derived_maximum,
    })
}

/// Evaluate Class B rollback readiness for a target reader against the durable store.
pub async fn check_class_b_rollback(
    store: &Store,
    target: &TargetReaderCapabilities,
) -> Result<ClassBDowngradeAssessment> {
    store.evaluate_class_b_downgrade(target).await
}
