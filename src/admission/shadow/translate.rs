//! Read-only Legacy / P7 / P9 -> P10 shadow translators and comparator.
//!
//! Translates captured [`ShadowStoreSnapshot`] records into deterministic
//! [`AdmissionEvaluator`] inputs by exact revision and operation ID, compares
//! against captured legacy decisions with zero dispatch and zero double
//! reservation, and quarantines ambiguous or unmappable legacy bindings.

use super::*;
use crate::execution_environment::ExecutionBinding as WireExecutionBinding;
use crate::store::admission_shadow::{
    PiDispatchReservationShadowRecord, SessionCohort, SessionShadowRecord, ShadowStoreSnapshot,
    SupplyOfferingShadowRecord,
};
use crate::store::policy_profiles::{EffectivePolicy, Floor};
use crate::store::supply::{Lineage, Protocol, Task};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LegacyBudgetUnit {
    UsdMicros,
    Tokens,
    Reviews,
    Concurrency,
    ToolRate,
    Unknown(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyLimit {
    pub pool: String,
    pub window: String,
    pub unit: LegacyBudgetUnit,
    pub limit: i64,
    pub settled: i64,
    pub held: i64,
    pub bound: Option<i64>,
    /// Operation IDs explicitly known to be included in `held`.
    pub included_operations: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpectedPiDispatchHold {
    pub operation_id: String,
    pub effect_id: String,
    pub recipient_digest: String,
    pub dispatch_digest: String,
    pub revision: u64,
    pub pricing_revision: u64,
    pub epoch: u64,
    pub pool: String,
    pub window: String,
    pub kind: HardKind,
    pub limit: u64,
    pub bound: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuarantineReason {
    AmbiguousProviderMapping(String),
    AmbiguousSessionBinding,
    AmbiguousExecutionBinding,
    AmbiguousLegacyBudget(String),
    UnsupportedCohort(i64),
    MismatchedOperationIdentity,
    MismatchedSupplyIntent(&'static str),
    MissingLegacyDecision,
}

/// Captured pre-cutover state for a pure read-only shadow comparison.
pub struct ShadowCapture {
    pub now: u64,
    pub stage: Stage,
    pub snapshot: ShadowStoreSnapshot,
    pub call: Revision<CallPolicy>,
    pub intent: InvocationIntent,
    pub candidates: Vec<Candidate>,
    pub legacy_limits: Vec<LegacyLimit>,
    pub extra_budgets: Vec<Budget>,
    pub recorded_legacy_policy: Option<EffectivePolicy>,
    pub binding: Option<ExecutionBinding>,
    pub expected_pi_hold: Option<ExpectedPiDispatchHold>,
    pub require_account: bool,
    pub require_portable_credentials: bool,
    pub require_offering: bool,
    pub authority: Condition,
    pub ancestry: Condition,
    pub profiles: Condition,
    pub approval: Condition,
    pub prior_non_dispatch: Condition,
    pub legacy_decision: Option<Decision>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ShadowEvaluation {
    pub comparison: Comparison,
    pub decision: Option<AdmissionDecision>,
    pub exposure: Option<Exposure>,
    pub exposure_refusal: Option<Refusal>,
    pub quarantine: Option<QuarantineReason>,
    pub supply_revisions: Vec<(String, u64)>,
}

enum SupplyBindError {
    Quarantine(QuarantineReason),
    Deny(Refusal),
}

fn quarantined(reason: QuarantineReason, exposure: Option<Exposure>) -> ShadowEvaluation {
    ShadowEvaluation {
        comparison: Comparison::Quarantine,
        decision: None,
        exposure,
        exposure_refusal: None,
        quarantine: Some(reason),
        supply_revisions: Vec::new(),
    }
}

/// Closed legacy provider -> backend table matching the signed provider SDK contract.
pub fn legacy_backend(provider: &str) -> Option<&'static str> {
    Some(match provider {
        "claude-code" => "claude-code.anthropic",
        "claude-deepseek" => "claude-code.deepseek",
        "codex" => "codex.openai",
        "codex-deepseek" => "codex.deepseek",
        "matrix-pi-openai" => "matrix-pi.openai",
        "matrix-pi-anthropic" => "matrix-pi.anthropic",
        "matrix-pi-deepseek" => "matrix-pi.deepseek",
        "matrix-pi-gemini" => "matrix-pi.google",
        "antigravity" => "antigravity.google",
        "grok" => "grok.xai",
        "deepseek-harness" => "deepseek-harness.deepseek",
        _ => return None,
    })
}

/// Closed provider mapping for shipped legacy packages and P9 `matrix-pi`.
/// Never guesses or silently substitutes unknown aliases or contradictory backends.
pub fn map_legacy_provider(
    provider_id: &str,
    backend_id: Option<&str>,
    protocol: Option<Protocol>,
) -> Result<(Provider, Runtime), QuarantineReason> {
    if provider_id == "matrix-pi" {
        return match (backend_id, protocol) {
            (Some("pi.anthropic_messages"), None | Some(Protocol::AnthropicMessages))
            | (None, Some(Protocol::AnthropicMessages)) => {
                Ok((Provider::MatrixPiAnthropic, Runtime::Pi))
            }
            (Some("pi.google_ai_ultra"), None) => Ok((Provider::PiGoogleAiUltra, Runtime::Pi)),
            (Some("pi.openai_chat"), None | Some(Protocol::OpenaiChat))
            | (Some("pi.openai_responses"), None | Some(Protocol::OpenaiResponses))
            | (None, Some(Protocol::OpenaiChat | Protocol::OpenaiResponses)) => {
                Ok((Provider::Ordinary, Runtime::Pi))
            }
            _ => Err(QuarantineReason::AmbiguousProviderMapping(format!(
                "{provider_id}:{backend_id:?}:{protocol:?}"
            ))),
        };
    }

    let Some(expected_backend) = legacy_backend(provider_id) else {
        return Err(QuarantineReason::AmbiguousProviderMapping(
            provider_id.to_owned(),
        ));
    };
    if let Some(actual) = backend_id
        && actual != expected_backend
    {
        return Err(QuarantineReason::AmbiguousProviderMapping(format!(
            "{provider_id}:{actual}"
        )));
    }

    match provider_id {
        "claude-code" => Ok((Provider::ClaudeCode, Runtime::Claude)),
        "claude-deepseek" => Ok((Provider::ClaudeDeepseek, Runtime::Claude)),
        "antigravity" => Ok((Provider::Antigravity, Runtime::Antigravity)),
        "matrix-pi-anthropic" => Ok((Provider::MatrixPiAnthropic, Runtime::Pi)),
        "matrix-pi-openai" | "matrix-pi-deepseek" | "matrix-pi-gemini" => {
            Ok((Provider::Ordinary, Runtime::Pi))
        }
        "codex" | "codex-deepseek" | "grok" | "deepseek-harness" => {
            Ok((Provider::Ordinary, Runtime::Native))
        }
        other => Err(QuarantineReason::AmbiguousProviderMapping(other.to_owned())),
    }
}

fn supply_task_name(task: Task) -> &'static str {
    match task {
        Task::Agentic => "agentic",
        Task::Apply => "apply",
        Task::Embed => "embed",
        Task::Rerank => "rerank",
        Task::Search => "search",
        Task::Compact => "compact",
        Task::Image => "image",
    }
}

fn validate_wire_execution_binding(session: &SessionShadowRecord) -> Result<(), QuarantineReason> {
    if let Some(agent) = &session.active_agent
        && agent.execution_binding != session.execution_binding
    {
        return Err(QuarantineReason::AmbiguousExecutionBinding);
    }
    let Some(raw) = &session.execution_binding else {
        return Ok(());
    };
    let wire = WireExecutionBinding::from_record(raw.clone());
    if wire.preparation().is_some()
        || wire.recovery().is_some()
        || wire.colocated_pending().is_some()
    {
        return Err(QuarantineReason::AmbiguousExecutionBinding);
    }
    if let Ok(v1) = wire.decode() {
        return if v1.runtime.machine_id == session.machine_id {
            Ok(())
        } else {
            Err(QuarantineReason::AmbiguousExecutionBinding)
        };
    }
    if let Some(colocated) = wire.colocated() {
        return if colocated.pending.machine_id == session.machine_id
            && colocated.pending.session_id == session.session_id
        {
            Ok(())
        } else {
            Err(QuarantineReason::AmbiguousExecutionBinding)
        };
    }
    if let Some(managed) = wire.managed_child() {
        return if managed.machine_id == session.machine_id
            && managed.session_id == session.session_id
        {
            Ok(())
        } else {
            Err(QuarantineReason::AmbiguousExecutionBinding)
        };
    }
    if let Some(auto_run) = wire.automation_run() {
        return if auto_run.runtime_machine_id == session.machine_id
            && auto_run.session_id == session.session_id
        {
            Ok(())
        } else {
            Err(QuarantineReason::AmbiguousExecutionBinding)
        };
    }
    Err(QuarantineReason::AmbiguousExecutionBinding)
}

fn validate_session_mapping(
    session: &SessionShadowRecord,
    offering: Option<&SupplyOfferingShadowRecord>,
) -> Result<(Provider, Runtime), QuarantineReason> {
    if let SessionCohort::Unsupported(schema) = session.cohort {
        return Err(QuarantineReason::UnsupportedCohort(schema));
    }
    if let Some(agent) = &session.active_agent
        && (agent.provider != session.provider
            || agent.provider_account_id != session.provider_account_id)
    {
        return Err(QuarantineReason::AmbiguousSessionBinding);
    }
    validate_wire_execution_binding(session)?;
    let backend_id = session
        .active_agent
        .as_ref()
        .and_then(|a| a.backend_id.as_deref());
    let protocol = offering.map(|o| o.protocol);
    map_legacy_provider(&session.provider, backend_id, protocol)
}

fn translate_legacy_limits(
    limits: &[LegacyLimit],
) -> Result<Vec<(Budget, BTreeSet<String>)>, QuarantineReason> {
    let mut budgets = Vec::with_capacity(limits.len());
    for item in limits {
        let kind = match &item.unit {
            LegacyBudgetUnit::UsdMicros => HardKind::UsdMicros,
            LegacyBudgetUnit::Tokens => HardKind::Tokens,
            LegacyBudgetUnit::Reviews => HardKind::Reviews,
            LegacyBudgetUnit::Concurrency => HardKind::Concurrency,
            LegacyBudgetUnit::ToolRate => HardKind::ToolRate,
            LegacyBudgetUnit::Unknown(name) => {
                return Err(QuarantineReason::AmbiguousLegacyBudget(name.clone()));
            }
        };
        let to_u64 = |v: i64| {
            u64::try_from(v).map_err(|error| {
                QuarantineReason::AmbiguousLegacyBudget(format!(
                    "{}:{}:{error}",
                    item.pool, item.window
                ))
            })
        };
        let limit = to_u64(item.limit)?;
        let settled = to_u64(item.settled)?;
        let held = to_u64(item.held)?;
        let bound = item.bound.map(to_u64).transpose()?;
        budgets.push((
            Budget {
                pool: item.pool.clone(),
                window: item.window.clone(),
                dimension: BudgetDimension::HardReservable {
                    kind,
                    limit,
                    settled,
                    held,
                    bound,
                },
            },
            item.included_operations.clone(),
        ));
    }
    Ok(budgets)
}

fn merge_hold_into_budgets(
    exp: &ExpectedPiDispatchHold,
    exp_result: &Exposure,
    budgets: &mut Vec<(Budget, BTreeSet<String>)>,
) -> Result<(), QuarantineReason> {
    let mut matched = None;
    for (idx, (budget, _)) in budgets.iter().enumerate() {
        if budget.pool == exp.pool
            && budget.window == exp.window
            && matches!(
                &budget.dimension,
                BudgetDimension::HardReservable { kind, .. } if *kind == exp.kind
            )
        {
            if matched.is_some() {
                return Err(QuarantineReason::AmbiguousLegacyBudget(format!(
                    "{}:{}:duplicate",
                    exp.pool, exp.window
                )));
            }
            matched = Some(idx);
        }
    }

    let Some(idx) = matched else {
        // Count the current operation's hold once as demand (`bound`), never
        // double-charging it as both `held` and `bound`.
        budgets.push((
            Budget {
                pool: exp.pool.clone(),
                window: exp.window.clone(),
                dimension: BudgetDimension::HardReservable {
                    kind: exp.kind.clone(),
                    limit: exp.limit,
                    settled: 0,
                    held: 0,
                    bound: Some(exp.bound),
                },
            },
            BTreeSet::from([exp.operation_id.clone()]),
        ));
        return Ok(());
    };

    let (budget, included) = &mut budgets[idx];
    let BudgetDimension::HardReservable {
        limit, held, bound, ..
    } = &mut budget.dimension
    else {
        return Err(QuarantineReason::AmbiguousLegacyBudget(format!(
            "{}:{}:dimension",
            exp.pool, exp.window
        )));
    };
    if *limit != exp.limit || bound.is_some_and(|b| b != exp.bound) {
        return Err(QuarantineReason::AmbiguousLegacyBudget(format!(
            "{}:{}:mismatch",
            exp.pool, exp.window
        )));
    }
    if included.contains(&exp.operation_id) {
        let Some(other_held) = held.checked_sub(exp_result.held) else {
            return Err(QuarantineReason::AmbiguousLegacyBudget(format!(
                "{}:{}:underflow",
                exp.pool, exp.window
            )));
        };
        *held = other_held;
        *bound = Some(exp.bound);
        Ok(())
    } else if *held > 0 {
        // Cannot prove whether `held` already includes this operation -> quarantine.
        Err(QuarantineReason::AmbiguousLegacyBudget(format!(
            "{}:{}:unproven_inclusion",
            exp.pool, exp.window
        )))
    } else {
        *bound = Some(exp.bound);
        Ok(())
    }
}

fn fold_pi_dispatch_hold(
    owner: &str,
    intent_operation_id: &str,
    requested_operation_id: Option<&str>,
    record: Option<&PiDispatchReservationShadowRecord>,
    expected: Option<&ExpectedPiDispatchHold>,
    budgets: &mut Vec<(Budget, BTreeSet<String>)>,
) -> Result<(Option<Exposure>, Option<Refusal>, Condition), QuarantineReason> {
    if let Some(exp) = expected
        && exp.operation_id != intent_operation_id
    {
        return Err(QuarantineReason::MismatchedOperationIdentity);
    }
    match (record, expected) {
        (None, None) => {
            let cond = if requested_operation_id.is_some() {
                Condition::Failed
            } else {
                Condition::Verified
            };
            Ok((None, None, cond))
        }
        (None, Some(_)) => Ok((None, None, Condition::Failed)),
        (Some(_), None) => Err(QuarantineReason::MismatchedOperationIdentity),
        (Some(row), Some(exp)) => {
            if row.owner_user_id != owner || row.operation_id != exp.operation_id {
                return Err(QuarantineReason::MismatchedOperationIdentity);
            }
            let expected_key = ReservationKey {
                owner: owner.to_owned(),
                operation: exp.operation_id.clone(),
                effect: exp.effect_id.clone(),
                intent_digest: format!("{}:{}", exp.recipient_digest, exp.dispatch_digest),
                revision: exp.revision,
                pricing_revision: exp.pricing_revision,
                epoch: exp.epoch,
                demand: Demand {
                    pool: exp.pool.clone(),
                    window: exp.window.clone(),
                    kind: exp.kind.clone(),
                    bound: exp.bound,
                    checked_total: exp.bound,
                },
            };
            let observed_key = ReservationKey {
                intent_digest: format!("{}:{}", row.recipient_digest, row.dispatch_digest),
                ..expected_key.clone()
            };
            let prepared = Receipt::Prepared;
            let dispatched = Receipt::Dispatched;
            let unknown = Receipt::Unknown;
            match exposure(
                &expected_key,
                [
                    (&observed_key, &prepared),
                    (&observed_key, &dispatched),
                    (&observed_key, &unknown),
                ],
            ) {
                Ok(exp_result) => {
                    merge_hold_into_budgets(exp, &exp_result, budgets)?;
                    Ok((Some(exp_result), None, Condition::Verified))
                }
                Err(refusal) => Ok((None, Some(refusal), Condition::Failed)),
            }
        }
    }
}

fn profile_record_to_floor(
    profile: &crate::store::admission_shadow::PolicyProfileFloorRecord,
    allow_archived_head: bool,
) -> Result<Floor, Refusal> {
    if profile.revision <= 0 || profile.id.is_empty() {
        return Err(Refusal::Context);
    }
    if !allow_archived_head && (profile.archived || profile.head_archived) {
        return Err(Refusal::Policy);
    }
    Ok(Floor {
        kind: crate::store::policy_profiles::Input::Profile,
        id: profile.id.clone(),
        revision: profile.revision.unsigned_abs(),
        policy: profile.policy.clone(),
    })
}

fn collect_profile_floors(
    snapshot: &ShadowStoreSnapshot,
    intent: &InvocationIntent,
    allow_archived_head: bool,
) -> Result<Vec<Floor>, Refusal> {
    if !snapshot.missing_policy_profiles.is_empty() {
        return Err(Refusal::Policy);
    }
    if let Some((req_agent, req_rev)) = &snapshot.requested_agent_policy_pin {
        if *req_rev <= 0 || req_agent != &intent.agent {
            return Err(Refusal::Policy);
        }
        if let Some(active) = snapshot
            .session
            .as_ref()
            .and_then(|s| s.active_agent.as_ref())
            && (active.agent_id.as_deref() != Some(req_agent.as_str())
                || active.agent_revision != Some(*req_rev))
        {
            return Err(Refusal::Policy);
        }
        if snapshot.agent_policy_profiles.is_empty() {
            return Err(Refusal::Policy);
        }
    }
    let mut floors = Vec::new();
    for profile in &snapshot.policy_profiles {
        floors.push(profile_record_to_floor(profile, allow_archived_head)?);
    }
    for bound in &snapshot.agent_policy_profiles {
        let mut floor = profile_record_to_floor(&bound.profile, allow_archived_head)?;
        if let Some(limits) = &bound.constraints {
            floor.policy.restrict(limits);
        }
        floors.push(floor);
    }
    Ok(floors)
}

fn build_recovery_context(
    session: Option<&SessionShadowRecord>,
    binding: Option<&ExecutionBinding>,
    intent: &InvocationIntent,
    recorded_legacy: Option<&EffectivePolicy>,
    current_floors: &[Floor],
) -> Result<Option<RecoveryContext>, Refusal> {
    if intent.kind != InvocationKind::Recovery {
        return Ok(None);
    }
    let session = session.ok_or(Refusal::Recovery)?;
    if session.pending_policy_intent {
        return Err(Refusal::Recovery);
    }
    let binding = binding.ok_or(Refusal::Recovery)?;
    let scope = session.p7_scope();
    let row = match session.cohort {
        SessionCohort::PreP7 => CreationRow {
            required_policy_schema: None,
            recorded_legacy,
            active_agent: None,
            policy_digest: None,
            policy_snapshot: None,
        },
        SessionCohort::P7SchemaV1 => {
            let agent = session.active_agent.as_ref();
            CreationRow {
                required_policy_schema: Some(1),
                recorded_legacy: None,
                active_agent: scope.as_ref(),
                policy_digest: agent.and_then(|a| a.policy_digest.as_deref()),
                policy_snapshot: agent.and_then(|a| a.policy_snapshot.as_deref()),
            }
        }
        SessionCohort::Unsupported(_) => return Err(Refusal::Recovery),
    };
    RecoveryContext::verify(binding, intent, row, current_floors).map(Some)
}

fn offering_matches_supply(offering: &SupplyOfferingShadowRecord, supply: &Supply) -> bool {
    match offering.protocol {
        Protocol::AnthropicMessages => supply.credential_realm == Realm::Anthropic,
        Protocol::OpenaiChat | Protocol::OpenaiResponses | Protocol::EmbeddingsV1 => {
            matches!(supply.credential_realm, Realm::Ordinary | Realm::Google)
        }
        Protocol::Native => true,
    }
}

fn deny_decision(refusal: Refusal) -> AdmissionDecision {
    AdmissionDecision {
        explain: PlacementExplain {
            decision: Decision::Deny,
            topology: None,
            runtime: None,
            execution: None,
            excluded: vec![refusal],
            refusal_code: Some(refusal),
        },
        plan: None,
    }
}

fn verify_supply_matches_intent(
    offering: &SupplyOfferingShadowRecord,
    intent: &InvocationIntent,
    expected_pi_hold: Option<&ExpectedPiDispatchHold>,
) -> Result<(), SupplyBindError> {
    if intent.offering != offering.pin.id {
        return Err(SupplyBindError::Quarantine(
            QuarantineReason::MismatchedSupplyIntent("offering"),
        ));
    }
    if intent.task != supply_task_name(offering.task) {
        return Err(SupplyBindError::Quarantine(
            QuarantineReason::MismatchedSupplyIntent("task"),
        ));
    }
    match offering.model.lineage {
        Lineage::Exact => {
            if intent.lineage != offering.model.canonical_id {
                return Err(SupplyBindError::Quarantine(
                    QuarantineReason::MismatchedSupplyIntent("lineage"),
                ));
            }
        }
        Lineage::Family => {
            if intent.lineage != offering.model.maker {
                return Err(SupplyBindError::Quarantine(
                    QuarantineReason::MismatchedSupplyIntent("lineage"),
                ));
            }
        }
        Lineage::Unknown => return Err(SupplyBindError::Deny(Refusal::Lineage)),
    }
    if let Some(exp) = expected_pi_hold
        && u64::try_from(offering.pricing_revision).ok() != Some(exp.pricing_revision)
    {
        return Err(SupplyBindError::Quarantine(
            QuarantineReason::MismatchedOperationIdentity,
        ));
    }
    Ok(())
}

fn bind_supply_revisions(
    owner: &str,
    capture: &mut ShadowCapture,
    mapped_session: Option<(Provider, Runtime)>,
    account_provider: Option<(Provider, Runtime)>,
) -> Result<Vec<(String, u64)>, SupplyBindError> {
    let mut supply_revisions = Vec::new();
    if let Some(account) = &capture.snapshot.account
        && let Ok(rev) = u64::try_from(account.registry_revision)
    {
        supply_revisions.push((format!("account_registry:{}", account.account_id), rev));
    }
    let offering_requested =
        capture.require_offering || capture.snapshot.requested_offering.is_some();
    let offering_ok = if let Some(offering) = &capture.snapshot.offering {
        if offering.owner_user_id != owner {
            false
        } else {
            verify_supply_matches_intent(
                offering,
                &capture.intent,
                capture.expected_pi_hold.as_ref(),
            )?;
            if let Ok(r) = u64::try_from(offering.provider.pin.revision) {
                supply_revisions.push((format!("provider:{}", offering.provider.pin.id), r));
            }
            if let Ok(r) = u64::try_from(offering.model.pin.revision) {
                supply_revisions.push((format!("model:{}", offering.model.pin.id), r));
            }
            if let Ok(r) = u64::try_from(offering.pin.revision) {
                supply_revisions.push((format!("offering:{}", offering.pin.id), r));
            }
            true
        }
    } else {
        !offering_requested
    };

    let allow_archived_head = capture.intent.kind == InvocationKind::Recovery;
    let profile_floors =
        collect_profile_floors(&capture.snapshot, &capture.intent, allow_archived_head)
            .map_err(SupplyBindError::Deny)?;
    for candidate in &mut capture.candidates {
        if !offering_ok {
            candidate.compatibility = Condition::Failed;
        }
        if let Some(offering) = &capture.snapshot.offering
            && !offering_matches_supply(offering, candidate.controller.supply())
        {
            candidate.compatibility = Condition::Failed;
        }
        for mapped in [mapped_session, account_provider].into_iter().flatten() {
            let supply = candidate.controller.supply();
            if (supply.provider, supply.runtime) != mapped {
                candidate.compatibility = Condition::Failed;
            }
        }
        for floor in &profile_floors {
            if !candidate.floors.contains(floor) {
                candidate.floors.push(floor.clone());
            }
        }
    }
    Ok(supply_revisions)
}

fn denied_eval(
    refusal: Refusal,
    legacy_decision: Option<Decision>,
    exposure: Option<Exposure>,
    exposure_refusal: Option<Refusal>,
    supply_revisions: Vec<(String, u64)>,
) -> ShadowEvaluation {
    let decision = deny_decision(refusal);
    let comparison = decision.compare(legacy_decision);
    let quarantine =
        (comparison == Comparison::Quarantine).then_some(QuarantineReason::MissingLegacyDecision);
    ShadowEvaluation {
        comparison,
        decision: Some(decision),
        exposure,
        exposure_refusal,
        quarantine,
        supply_revisions,
    }
}

fn evaluate_recovery_per_candidate(
    base: &AdmissionEvaluator,
    capture: &ShadowCapture,
) -> AdmissionDecision {
    if capture.candidates.is_empty() {
        return match build_recovery_context(
            capture.snapshot.session.as_ref(),
            capture.binding.as_ref(),
            &capture.intent,
            capture.recorded_legacy_policy.as_ref(),
            &[],
        ) {
            Ok(recovery) => {
                let evaluator = AdmissionEvaluator {
                    recovery,
                    now: base.now,
                    stage: base.stage,
                    call: base.call.clone(),
                    budgets: base.budgets.clone(),
                    authority: base.authority,
                    ancestry: base.ancestry,
                    profiles: base.profiles,
                    approval: base.approval,
                    prior_non_dispatch: base.prior_non_dispatch,
                    binding: base.binding.clone(),
                    reservation: base.reservation,
                };
                evaluator.evaluate(&capture.intent, &[])
            }
            Err(refusal) => deny_decision(refusal),
        };
    }

    let mut excluded = BTreeSet::new();
    let mut best = None;
    for candidate in &capture.candidates {
        let recovery = match build_recovery_context(
            capture.snapshot.session.as_ref(),
            capture.binding.as_ref(),
            &capture.intent,
            capture.recorded_legacy_policy.as_ref(),
            &candidate.floors,
        ) {
            Ok(ctx) => ctx,
            Err(refusal) => {
                excluded.insert(refusal);
                continue;
            }
        };
        let evaluator = AdmissionEvaluator {
            recovery,
            now: base.now,
            stage: base.stage,
            call: base.call.clone(),
            budgets: base.budgets.clone(),
            authority: base.authority,
            ancestry: base.ancestry,
            profiles: base.profiles,
            approval: base.approval,
            prior_non_dispatch: base.prior_non_dispatch,
            binding: base.binding.clone(),
            reservation: base.reservation,
        };
        let result = evaluator.evaluate(&capture.intent, std::slice::from_ref(candidate));
        excluded.extend(result.explain.excluded);
        if let Some(plan) = result.plan {
            let sites = &plan.binding.sites;
            let rank = (
                std::cmp::Reverse(plan.score),
                sites.runtime.enrollment.clone(),
                sites.execution.enrollment.clone(),
                sites.runtime.environment.clone(),
                sites.execution.environment.clone(),
            );
            if best.as_ref().is_none_or(|(old, _)| rank < *old) {
                best = Some((rank, plan));
            }
        }
    }

    let plan = best.map(|(_, plan)| plan);
    let sites = plan.as_ref().map(|p| &p.binding.sites);
    let refusal_code = plan
        .is_none()
        .then(|| excluded.first().copied().unwrap_or(Refusal::NoCandidate));
    let decision = match refusal_code {
        None => Decision::Eligible,
        Some(Refusal::Quota) if capture.intent.kind == InvocationKind::Automation => {
            Decision::Defer
        }
        _ => Decision::Deny,
    };
    AdmissionDecision {
        explain: PlacementExplain {
            decision,
            topology: sites.map(|s| {
                if s.runtime.enrollment == s.execution.enrollment {
                    Topology::Colocated
                } else {
                    Topology::Split
                }
            }),
            runtime: sites.map(|s| s.runtime.enrollment.clone()),
            execution: sites.map(|s| s.execution.enrollment.clone()),
            excluded: excluded.into_iter().collect(),
            refusal_code,
        },
        plan,
    }
}

struct CheckedIdentity {
    authority: Condition,
    account_provider: Option<(Provider, Runtime)>,
}

fn check_identity_and_account(
    owner: &str,
    capture: &ShadowCapture,
    exposure_value: Option<Exposure>,
) -> Result<CheckedIdentity, Box<ShadowEvaluation>> {
    if owner != capture.intent.scope.identity.owner {
        return Err(Box::new(denied_eval(
            Refusal::Context,
            capture.legacy_decision,
            exposure_value,
            None,
            Vec::new(),
        )));
    }
    if let Some(req_sess) = &capture.snapshot.requested_session_id {
        match &capture.snapshot.session {
            None => {
                let code = if capture.intent.kind == InvocationKind::Recovery {
                    Refusal::Recovery
                } else {
                    Refusal::Context
                };
                return Err(Box::new(denied_eval(
                    code,
                    capture.legacy_decision,
                    exposure_value,
                    None,
                    Vec::new(),
                )));
            }
            Some(sess) if &sess.session_id != req_sess => {
                return Err(Box::new(quarantined(
                    QuarantineReason::AmbiguousSessionBinding,
                    exposure_value,
                )));
            }
            Some(_) => {}
        }
    }
    let mut authority = capture.authority;
    if let Some(sess) = &capture.snapshot.session
        && sess.provider_account_id != capture.intent.scope.identity.account
    {
        authority = Condition::Failed;
    }
    let account_requested = capture.require_account || capture.snapshot.requested_account.is_some();
    let mut account_provider = None;
    if let Some(account) = &capture.snapshot.account {
        let protocol = capture.snapshot.offering.as_ref().map(|o| o.protocol);
        let backend_id = capture
            .snapshot
            .session
            .as_ref()
            .and_then(|s| s.active_agent.as_ref())
            .and_then(|a| a.backend_id.as_deref());
        match map_legacy_provider(&account.provider_id, backend_id, protocol) {
            Ok(pair) => account_provider = Some(pair),
            Err(reason) => return Err(Box::new(quarantined(reason, exposure_value))),
        }
        if account.owner_user_id != owner
            || account.account_id != capture.intent.scope.identity.account
            || !account.is_admissible_at_exact_revision()
            || (capture.require_portable_credentials && !account.portable_credentials)
        {
            authority = Condition::Failed;
        }
    } else if account_requested {
        authority = Condition::Failed;
    }
    Ok(CheckedIdentity {
        authority,
        account_provider,
    })
}

/// Translate captured store snapshots and legacy limits into P10 evaluator inputs
/// and compare the deterministic P10 decision against the legacy decision.
pub fn evaluate_shadow(mut capture: ShadowCapture) -> ShadowEvaluation {
    let owner = capture.snapshot.owner_user_id.clone();

    if let Some(req_op) = &capture.snapshot.requested_pi_dispatch_operation_id
        && req_op != &capture.intent.scope.operation_id
    {
        return quarantined(QuarantineReason::MismatchedOperationIdentity, None);
    }

    let mapped_session_provider = match &capture.snapshot.session {
        Some(session) => {
            match validate_session_mapping(session, capture.snapshot.offering.as_ref()) {
                Ok(pair) => Some(pair),
                Err(reason) => return quarantined(reason, None),
            }
        }
        None => None,
    };

    let mut tagged_budgets = match translate_legacy_limits(&capture.legacy_limits) {
        Ok(b) => b,
        Err(reason) => return quarantined(reason, None),
    };

    let (exposure_value, exposure_refusal, reservation_cond) = match fold_pi_dispatch_hold(
        &owner,
        &capture.intent.scope.operation_id,
        capture
            .snapshot
            .requested_pi_dispatch_operation_id
            .as_deref(),
        capture.snapshot.pi_dispatch_reservation.as_ref(),
        capture.expected_pi_hold.as_ref(),
        &mut tagged_budgets,
    ) {
        Ok(res) => res,
        Err(reason) => return quarantined(reason, None),
    };
    if let Some(refusal) = exposure_refusal {
        return denied_eval(
            refusal,
            capture.legacy_decision,
            None,
            Some(refusal),
            Vec::new(),
        );
    }

    let CheckedIdentity {
        authority,
        account_provider,
    } = match check_identity_and_account(&owner, &capture, exposure_value.clone()) {
        Ok(checked) => checked,
        Err(eval) => return *eval,
    };

    let supply_revisions = match bind_supply_revisions(
        &owner,
        &mut capture,
        mapped_session_provider,
        account_provider,
    ) {
        Ok(revs) => revs,
        Err(SupplyBindError::Quarantine(reason)) => {
            return quarantined(reason, exposure_value);
        }
        Err(SupplyBindError::Deny(refusal)) => {
            return denied_eval(
                refusal,
                capture.legacy_decision,
                exposure_value,
                None,
                Vec::new(),
            );
        }
    };

    let mut budgets: Vec<Budget> = tagged_budgets.into_iter().map(|(b, _)| b).collect();
    budgets.extend(std::mem::take(&mut capture.extra_budgets));

    let prior_non_dispatch = if exposure_value.as_ref().is_some_and(|e| e.uncertain) {
        Condition::Unknown
    } else {
        capture.prior_non_dispatch
    };

    let evaluator = AdmissionEvaluator {
        now: capture.now,
        stage: capture.stage,
        call: capture.call.clone(),
        budgets,
        authority,
        ancestry: capture.ancestry,
        profiles: capture.profiles,
        approval: capture.approval,
        prior_non_dispatch,
        binding: capture.binding.clone(),
        recovery: None,
        reservation: reservation_cond,
    };

    let decision = if capture.intent.kind == InvocationKind::Recovery {
        evaluate_recovery_per_candidate(&evaluator, &capture)
    } else {
        evaluator.evaluate(&capture.intent, &capture.candidates)
    };
    let comparison = decision.compare(capture.legacy_decision);
    let quarantine =
        (comparison == Comparison::Quarantine).then_some(QuarantineReason::MissingLegacyDecision);

    ShadowEvaluation {
        comparison,
        decision: Some(decision),
        exposure: exposure_value,
        exposure_refusal: None,
        quarantine,
        supply_revisions,
    }
}
