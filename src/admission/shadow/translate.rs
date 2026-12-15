//! Read-only Legacy / P7 / P9 -> P10 shadow translators and comparator.
//!
//! Translates captured [`ShadowStoreSnapshot`] records into deterministic
//! [`AdmissionEvaluator`] inputs by exact revision and operation ID, compares
//! against captured legacy decisions with zero dispatch and zero double
//! reservation, and quarantines ambiguous or unmappable legacy bindings.

use super::*;
use crate::store::admission_shadow::{
    PiDispatchReservationShadowRecord, SessionCohort, SessionShadowRecord, ShadowStoreSnapshot,
    SupplyOfferingShadowRecord,
};
use crate::store::policy_profiles::{EffectivePolicy, Floor};
use crate::store::supply::{Lineage, Protocol, Task};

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

/// Closed provider mapping for legacy and P9 identifiers. Never guesses or
/// silently substitutes unknown aliases.
pub fn map_legacy_provider(
    provider_id: &str,
    backend_id: Option<&str>,
    protocol: Option<Protocol>,
) -> Result<(Provider, Runtime), QuarantineReason> {
    match provider_id {
        "claude-code" => Ok((Provider::ClaudeCode, Runtime::Claude)),
        "antigravity" => Ok((Provider::Antigravity, Runtime::Antigravity)),
        "claude-deepseek" => Ok((Provider::ClaudeDeepseek, Runtime::Claude)),
        "codex" | "codex-deepseek" => Ok((Provider::Ordinary, Runtime::Native)),
        "matrix-pi" => match (backend_id, protocol) {
            (Some("pi.anthropic_messages"), None | Some(Protocol::AnthropicMessages))
            | (None, Some(Protocol::AnthropicMessages)) => {
                Ok((Provider::MatrixPiAnthropic, Runtime::Pi))
            }
            (Some("pi.google_ai_ultra"), _) => Ok((Provider::PiGoogleAiUltra, Runtime::Pi)),
            (Some("pi.openai_chat"), None | Some(Protocol::OpenaiChat))
            | (Some("pi.openai_responses"), None | Some(Protocol::OpenaiResponses))
            | (None, Some(Protocol::OpenaiChat | Protocol::OpenaiResponses)) => {
                Ok((Provider::Ordinary, Runtime::Pi))
            }
            _ => Err(QuarantineReason::AmbiguousProviderMapping(format!(
                "{provider_id}:{backend_id:?}:{protocol:?}"
            ))),
        },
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
    if let Some(binding) = &session.execution_binding {
        let Some(obj) = binding.as_object() else {
            return Err(QuarantineReason::AmbiguousExecutionBinding);
        };
        if let Some(bound_machine) = obj.get("machine_id").and_then(serde_json::Value::as_str)
            && !bound_machine.eq_ignore_ascii_case(&session.machine_id)
        {
            return Err(QuarantineReason::AmbiguousExecutionBinding);
        }
    }
    let backend_id = session
        .active_agent
        .as_ref()
        .and_then(|a| a.backend_id.as_deref());
    let protocol = offering.map(|o| o.protocol);
    map_legacy_provider(&session.provider, backend_id, protocol)
}

fn translate_legacy_limits(limits: &[LegacyLimit]) -> Result<Vec<Budget>, QuarantineReason> {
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
        budgets.push(Budget {
            pool: item.pool.clone(),
            window: item.window.clone(),
            dimension: BudgetDimension::HardReservable {
                kind,
                limit,
                settled,
                held,
                bound,
            },
        });
    }
    Ok(budgets)
}

fn fold_pi_dispatch_hold(
    owner: &str,
    record: Option<&PiDispatchReservationShadowRecord>,
    expected: Option<&ExpectedPiDispatchHold>,
    budgets: &mut Vec<Budget>,
) -> Result<(Option<Exposure>, Option<Refusal>, Condition), QuarantineReason> {
    match (record, expected) {
        (None, None) => Ok((None, None, Condition::Verified)),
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
                    // Fold the uncertain hold once without creating a duplicate budget dimension.
                    let already_counted = budgets.iter().any(|b| {
                        b.pool == exp.pool
                            && b.window == exp.window
                            && matches!(
                                &b.dimension,
                                BudgetDimension::HardReservable { kind, held, .. }
                                    if *kind == exp.kind && *held >= exp_result.held
                            )
                    });
                    if !already_counted {
                        budgets.push(Budget {
                            pool: exp.pool.clone(),
                            window: exp.window.clone(),
                            dimension: BudgetDimension::HardReservable {
                                kind: exp.kind.clone(),
                                limit: exp.limit,
                                settled: 0,
                                held: exp_result.held,
                                bound: Some(exp.bound),
                            },
                        });
                    }
                    Ok((Some(exp_result), None, Condition::Verified))
                }
                Err(refusal) => Ok((None, Some(refusal), Condition::Failed)),
            }
        }
    }
}

fn profile_record_to_floor(
    profile: &crate::store::admission_shadow::PolicyProfileFloorRecord,
) -> Result<Floor, Refusal> {
    if profile.revision <= 0 || profile.id.is_empty() {
        return Err(Refusal::Context);
    }
    Ok(Floor {
        kind: crate::store::policy_profiles::Input::Profile,
        id: profile.id.clone(),
        revision: profile.revision.unsigned_abs(),
        policy: profile.policy.clone(),
    })
}

fn collect_profile_floors(snapshot: &ShadowStoreSnapshot) -> Result<Vec<Floor>, Refusal> {
    let mut floors = Vec::new();
    for profile in &snapshot.policy_profiles {
        floors.push(profile_record_to_floor(profile)?);
    }
    for bound in &snapshot.agent_policy_profiles {
        let mut floor = profile_record_to_floor(&bound.profile)?;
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

fn bind_supply_revisions(
    owner: &str,
    capture: &mut ShadowCapture,
    mapped_session: Option<(Provider, Runtime)>,
    account_provider: Option<(Provider, Runtime)>,
) -> Result<Vec<(String, u64)>, Refusal> {
    let mut supply_revisions = Vec::new();
    if let Some(account) = &capture.snapshot.account
        && let Ok(rev) = u64::try_from(account.registry_revision)
    {
        supply_revisions.push((format!("account_registry:{}", account.account_id), rev));
    }
    let offering_ok = if let Some(offering) = &capture.snapshot.offering {
        if offering.owner_user_id != owner {
            false
        } else {
            capture.intent.offering = offering.pin.id.clone();
            capture.intent.task = supply_task_name(offering.task).to_owned();
            capture.intent.lineage = match offering.model.lineage {
                Lineage::Exact => offering.model.canonical_id.clone(),
                Lineage::Family => offering.model.maker.clone(),
                Lineage::Unknown => String::new(),
            };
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
        !capture.require_offering
    };

    let profile_floors = collect_profile_floors(&capture.snapshot)?;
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

/// Translate captured store snapshots and legacy limits into P10 evaluator inputs
/// and compare the deterministic P10 decision against the legacy decision.
pub fn evaluate_shadow(mut capture: ShadowCapture) -> ShadowEvaluation {
    let owner = capture.snapshot.owner_user_id.clone();

    let mapped_session_provider = match &capture.snapshot.session {
        Some(session) => {
            match validate_session_mapping(session, capture.snapshot.offering.as_ref()) {
                Ok(pair) => Some(pair),
                Err(reason) => return quarantined(reason, None),
            }
        }
        None => None,
    };

    let mut budgets = match translate_legacy_limits(&capture.legacy_limits) {
        Ok(b) => b,
        Err(reason) => return quarantined(reason, None),
    };
    budgets.extend(std::mem::take(&mut capture.extra_budgets));

    let (exposure_value, exposure_refusal, reservation_cond) = match fold_pi_dispatch_hold(
        &owner,
        capture.snapshot.pi_dispatch_reservation.as_ref(),
        capture.expected_pi_hold.as_ref(),
        &mut budgets,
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

    let mut authority = capture.authority;
    let mut account_provider: Option<(Provider, Runtime)> = None;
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
            Err(reason) => return quarantined(reason, exposure_value),
        }
        if account.owner_user_id != owner
            || !account.is_admissible_at_exact_revision()
            || (capture.require_portable_credentials && !account.portable_credentials)
        {
            authority = Condition::Failed;
        }
    } else if capture.require_account {
        authority = Condition::Failed;
    }

    let supply_revisions = match bind_supply_revisions(
        &owner,
        &mut capture,
        mapped_session_provider,
        account_provider,
    ) {
        Ok(revs) => revs,
        Err(refusal) => {
            return denied_eval(
                refusal,
                capture.legacy_decision,
                exposure_value,
                None,
                Vec::new(),
            );
        }
    };

    let recovery_floors = capture
        .candidates
        .first()
        .map_or(&[][..], |c| c.floors.as_slice());
    let recovery = match build_recovery_context(
        capture.snapshot.session.as_ref(),
        capture.binding.as_ref(),
        &capture.intent,
        capture.recorded_legacy_policy.as_ref(),
        recovery_floors,
    ) {
        Ok(ctx) => ctx,
        Err(refusal) => {
            return denied_eval(
                refusal,
                capture.legacy_decision,
                exposure_value,
                None,
                supply_revisions,
            );
        }
    };

    let prior_non_dispatch = if exposure_value.as_ref().is_some_and(|e| e.uncertain) {
        Condition::Unknown
    } else {
        capture.prior_non_dispatch
    };

    let evaluator = AdmissionEvaluator {
        now: capture.now,
        stage: capture.stage,
        call: capture.call,
        budgets,
        authority,
        ancestry: capture.ancestry,
        profiles: capture.profiles,
        approval: capture.approval,
        prior_non_dispatch,
        binding: capture.binding,
        recovery,
        reservation: reservation_cond,
    };
    let decision = evaluator.evaluate(&capture.intent, &capture.candidates);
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
