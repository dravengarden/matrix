//! Types, row decoders, validation, and pure ledger state transitions for P10-B.

use super::super::admission_shadow::{SessionCohort, SessionShadowRecord};
use super::super::policy_profiles::{EffectivePolicy, Floor, snapshot::Snapshot};
use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Maximum freshness window (90s) for fresh evidence required to reopen a freeze.
pub const MAX_UNFREEZE_EVIDENCE_AGE_MS: i64 = 90_000;

macro_rules! str_enum {
    ($vis:vis enum $name:ident { $($variant:ident => $str:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        $vis enum $name { $($variant),+ }
        impl $name {
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $str),+ }
            }
            pub fn parse(raw: &str) -> Result<Self> {
                match raw { $($str => Ok(Self::$variant),)+ other => bail!("invalid {} {other:?}", stringify!($name)) }
            }
        }
    };
}

str_enum!(pub enum P10FreezeState { Frozen => "frozen", Open => "open" });
str_enum!(pub enum P10AdmissionCohort { PreP7 => "pre_p7", P7SchemaV1 => "p7_schema_v1", P10Native => "p10_native" });
str_enum!(pub enum P10AdmissionDecision { Admitted => "admitted", Denied => "denied", Deferred => "deferred" });
str_enum!(pub enum P10HardKind { UsdMicros => "usd_micros", Tokens => "tokens", Reviews => "reviews", Concurrency => "concurrency", ToolRate => "tool_rate" });
str_enum!(pub enum P10ReservationState { Prepared => "prepared", Dispatched => "dispatched", Unknown => "unknown", NonDispatch => "non_dispatch", Final => "final" });

/// Persisted row in `p10_admission_freezes`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct P10AdmissionFreezeRecord {
    pub scope: String,
    pub capability: String,
    pub state: P10FreezeState,
    pub enforcement_enabled: bool,
    pub reason: String,
    pub freeze_epoch: i64,
    pub evidence_digest: Option<String>,
    pub evidence_observed_at_ms: Option<i64>,
    pub frozen_at_ms: i64,
    pub updated_at_ms: i64,
    pub unfrozen_at_ms: Option<i64>,
    pub queued_intent_preserved: bool,
    pub in_flight_drained: bool,
    pub min_reader_schema: i64,
}

/// Request to persist or refresh a restart-safe admission freeze.
#[derive(Clone, Debug)]
pub struct P10FreezeRequest {
    pub scope: String,
    pub capability: String,
    pub reason: String,
    pub in_flight_drained: bool,
    pub min_reader_schema: i64,
    pub now_ms: i64,
}

/// Request to reopen a frozen scope after fresh verified evidence.
#[derive(Clone, Debug)]
pub struct P10UnfreezeRequest {
    pub scope: String,
    pub capability: String,
    pub expected_freeze_epoch: i64,
    pub evidence_digest: String,
    pub evidence_observed_at_ms: i64,
    pub explicit_unfreeze: bool,
    pub enable_enforcement: bool,
    pub now_ms: i64,
}

/// Persisted row in `p10_admission_records`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct P10AdmissionRecord {
    pub owner_user_id: String,
    pub admission_id: String,
    pub session_id: String,
    pub incarnation: i64,
    pub effect_id: String,
    pub operation_id: String,
    pub intent_digest: String,
    pub policy_revision: i64,
    pub pricing_revision: i64,
    pub freeze_keys: Vec<(String, String)>,
    pub legacy_binding_digest: String,
    pub cohort: P10AdmissionCohort,
    pub required_policy_schema: Option<i64>,
    pub policy_digest: Option<String>,
    pub derived_maximum_json: String,
    pub runtime_enrollment: String,
    pub execution_enrollment: String,
    pub supply_generation: String,
    pub floor_digest: String,
    pub lease_epoch: i64,
    pub decision: P10AdmissionDecision,
    pub refusal_code: Option<String>,
    pub created_at_ms: i64,
}

/// Request to persist a durable P10 admission record linked to a session effect.
#[derive(Clone, Debug)]
pub struct NewP10AdmissionRecord {
    pub owner_user_id: String,
    pub admission_id: String,
    pub session_id: String,
    pub incarnation: i64,
    pub effect_id: String,
    pub operation_id: String,
    pub intent_digest: String,
    pub policy_revision: i64,
    pub pricing_revision: i64,
    pub legacy_binding_digest: String,
    pub cohort: P10AdmissionCohort,
    pub required_policy_schema: Option<i64>,
    pub policy_digest: Option<String>,
    pub derived_maximum_json: String,
    pub runtime_enrollment: String,
    pub execution_enrollment: String,
    pub supply_generation: String,
    pub floor_digest: String,
    pub lease_epoch: i64,
    pub decision: P10AdmissionDecision,
    pub refusal_code: Option<String>,
    pub verify_legacy_session: bool,
    pub freeze_scopes: Vec<String>,
    pub freeze_capabilities: Vec<String>,
    pub now_ms: i64,
}

/// Composite primary key for a `p10_reservation_ledger` row.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct P10ReservationKey {
    pub owner_user_id: String,
    pub operation_id: String,
    pub effect_id: String,
    pub pool: String,
    pub window_id: String,
    pub kind: P10HardKind,
}

/// Persisted row in `p10_reservation_ledger`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct P10ReservationRecord {
    pub owner_user_id: String,
    pub operation_id: String,
    pub effect_id: String,
    pub pool: String,
    pub window_id: String,
    pub kind: P10HardKind,
    pub intent_digest: String,
    pub policy_revision: i64,
    pub pricing_revision: i64,
    pub lease_epoch: i64,
    pub limit_amount: i64,
    pub bound_amount: i64,
    pub charged_amount: Option<i64>,
    pub state: P10ReservationState,
    pub dispatched: bool,
    pub receipt_ref: Option<String>,
    pub admission_id: Option<String>,
    pub freeze_keys: Vec<(String, String)>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Atomic reservation request for a single hard-reservable budget dimension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewP10Reservation {
    pub owner_user_id: String,
    pub operation_id: String,
    pub effect_id: String,
    pub pool: String,
    pub window_id: String,
    pub kind: P10HardKind,
    pub intent_digest: String,
    pub policy_revision: i64,
    pub pricing_revision: i64,
    pub lease_epoch: i64,
    pub limit_amount: i64,
    pub bound_amount: Option<i64>,
    pub admission_id: Option<String>,
    pub now_ms: i64,
}

/// Input for atomically verifying a legacy session, checking freezes, persisting
/// `p10_admission_records`, and reserving all worst-case bounds in one transaction.
pub struct P10AtomicLegacyAdmissionRequest<'a> {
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
    pub budget_limits: &'a [(String, String, P10HardKind, i64, Option<i64>)],
    pub freeze_scopes: &'a [&'a str],
    pub freeze_capabilities: &'a [&'a str],
    pub now_ms: i64,
}

/// Persisted result of one atomic legacy admission + reservation transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct P10AtomicLegacyAdmissionOutcome {
    pub admission: P10AdmissionRecord,
    pub reservations: Vec<P10ReservationRecord>,
    pub derived_maximum: EffectivePolicy,
}

/// State transition applied to an existing reservation ledger row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum P10ReservationTransition {
    MarkDispatched,
    MarkUnknown,
    MarkNonDispatch {
        receipt_ref: String,
    },
    SettleFinal {
        receipt_ref: String,
        charged_amount: i64,
    },
}

/// Aggregated owner-scoped exposure for one `(pool, window_id, kind)` dimension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct P10PoolExposure {
    pub settled: i64,
    pub held: i64,
    pub uncertain_held: i64,
    pub remaining: i64,
}

/// Enforcement guards present on a Class B downgrade target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnforcementGuardSupport {
    pub guard_a: bool,
    pub guard_b: bool,
    pub machine_local_floor: bool,
}

/// Restart-persistent path-disable posture when downgrading to an older reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DowngradePathDisable {
    pub affected_paths_across_restart: bool,
    pub legacy_entry_points_across_restart: bool,
}

/// Target reader capabilities supplied to a Class B downgrade safety check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetReaderCapabilities {
    pub reader_schema_version: i64,
    pub guards: EnforcementGuardSupport,
    pub supports_p10_admission_ledger: bool,
    pub preserves_additive_tables: bool,
    pub disabled_paths: DowngradePathDisable,
}

/// Reasons a Class B downgrade is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ClassBDowngradeRefusal {
    FreezeNotPersisted,
    InFlightNotDrained,
    AdditiveDataLoss,
    MissingEnforcementGuard,
    IncompatibleReader,
}

/// Result of evaluating Class B downgrade readiness against durable store state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassBDowngradeAssessment {
    pub allowed: bool,
    pub refusals: Vec<ClassBDowngradeRefusal>,
    pub preserved_freeze_rows: i64,
    pub preserved_admission_rows: i64,
    pub preserved_reservation_rows: i64,
    pub preserved_uncertain_holds: i64,
    pub required_min_reader_schema: i64,
}

#[derive(sqlx::FromRow)]
pub(super) struct FreezeRow {
    pub scope: String,
    pub capability: String,
    pub state: String,
    pub enforcement_enabled: bool,
    pub reason: String,
    pub freeze_epoch: i64,
    pub evidence_digest: Option<String>,
    pub evidence_observed_at_ms: Option<i64>,
    pub frozen_at_ms: i64,
    pub updated_at_ms: i64,
    pub unfrozen_at_ms: Option<i64>,
    pub queued_intent_preserved: bool,
    pub in_flight_drained: bool,
    pub min_reader_schema: i64,
}

impl FreezeRow {
    pub(super) fn into_record(self) -> Result<P10AdmissionFreezeRecord> {
        Ok(P10AdmissionFreezeRecord {
            scope: self.scope,
            capability: self.capability,
            state: P10FreezeState::parse(&self.state)?,
            enforcement_enabled: self.enforcement_enabled,
            reason: self.reason,
            freeze_epoch: self.freeze_epoch,
            evidence_digest: self.evidence_digest,
            evidence_observed_at_ms: self.evidence_observed_at_ms,
            frozen_at_ms: self.frozen_at_ms,
            updated_at_ms: self.updated_at_ms,
            unfrozen_at_ms: self.unfrozen_at_ms,
            queued_intent_preserved: self.queued_intent_preserved,
            in_flight_drained: self.in_flight_drained,
            min_reader_schema: self.min_reader_schema,
        })
    }
}

#[derive(sqlx::FromRow)]
pub(super) struct AdmissionRow {
    pub owner_user_id: String,
    pub admission_id: String,
    pub session_id: String,
    pub incarnation: i64,
    pub effect_id: String,
    pub operation_id: String,
    pub intent_digest: String,
    pub policy_revision: i64,
    pub pricing_revision: i64,
    pub freeze_keys_json: String,
    pub legacy_binding_digest: String,
    pub cohort: String,
    pub required_policy_schema: Option<i64>,
    pub policy_digest: Option<String>,
    pub derived_maximum_json: String,
    pub runtime_enrollment: String,
    pub execution_enrollment: String,
    pub supply_generation: String,
    pub floor_digest: String,
    pub lease_epoch: i64,
    pub decision: String,
    pub refusal_code: Option<String>,
    pub created_at_ms: i64,
}

impl AdmissionRow {
    pub(super) fn into_record(self) -> Result<P10AdmissionRecord> {
        Ok(P10AdmissionRecord {
            owner_user_id: self.owner_user_id,
            admission_id: self.admission_id,
            session_id: self.session_id,
            incarnation: self.incarnation,
            effect_id: self.effect_id,
            operation_id: self.operation_id,
            intent_digest: self.intent_digest,
            policy_revision: self.policy_revision,
            pricing_revision: self.pricing_revision,
            freeze_keys: decode_freeze_pairs(&self.freeze_keys_json)?,
            legacy_binding_digest: self.legacy_binding_digest,
            cohort: P10AdmissionCohort::parse(&self.cohort)?,
            required_policy_schema: self.required_policy_schema,
            policy_digest: self.policy_digest,
            derived_maximum_json: self.derived_maximum_json,
            runtime_enrollment: self.runtime_enrollment,
            execution_enrollment: self.execution_enrollment,
            supply_generation: self.supply_generation,
            floor_digest: self.floor_digest,
            lease_epoch: self.lease_epoch,
            decision: P10AdmissionDecision::parse(&self.decision)?,
            refusal_code: self.refusal_code,
            created_at_ms: self.created_at_ms,
        })
    }
}

#[derive(sqlx::FromRow)]
pub(super) struct ReservationRow {
    pub owner_user_id: String,
    pub operation_id: String,
    pub effect_id: String,
    pub pool: String,
    pub window_id: String,
    pub kind: String,
    pub intent_digest: String,
    pub policy_revision: i64,
    pub pricing_revision: i64,
    pub lease_epoch: i64,
    pub limit_amount: i64,
    pub bound_amount: i64,
    pub charged_amount: Option<i64>,
    pub state: String,
    pub dispatched: bool,
    pub receipt_ref: Option<String>,
    pub admission_id: Option<String>,
    pub freeze_keys_json: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl ReservationRow {
    pub(super) fn into_record(self) -> Result<P10ReservationRecord> {
        Ok(P10ReservationRecord {
            owner_user_id: self.owner_user_id,
            operation_id: self.operation_id,
            effect_id: self.effect_id,
            pool: self.pool,
            window_id: self.window_id,
            kind: P10HardKind::parse(&self.kind)?,
            intent_digest: self.intent_digest,
            policy_revision: self.policy_revision,
            pricing_revision: self.pricing_revision,
            lease_epoch: self.lease_epoch,
            limit_amount: self.limit_amount,
            bound_amount: self.bound_amount,
            charged_amount: self.charged_amount,
            state: P10ReservationState::parse(&self.state)?,
            dispatched: self.dispatched,
            receipt_ref: self.receipt_ref,
            admission_id: self.admission_id,
            freeze_keys: decode_freeze_pairs(&self.freeze_keys_json)?,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

pub(super) const FREEZE_COLS: &str = "scope, capability, state, enforcement_enabled, reason, \
    freeze_epoch, evidence_digest, evidence_observed_at_ms, frozen_at_ms, updated_at_ms, \
    unfrozen_at_ms, queued_intent_preserved, in_flight_drained, min_reader_schema";
pub(super) const ADMISSION_COLS: &str = "owner_user_id, admission_id, session_id, incarnation, \
    effect_id, operation_id, intent_digest, policy_revision, pricing_revision, freeze_keys_json, \
    legacy_binding_digest, cohort, required_policy_schema, policy_digest, derived_maximum_json, \
    runtime_enrollment, execution_enrollment, supply_generation, floor_digest, lease_epoch, \
    decision, refusal_code, created_at_ms";
pub(super) const RESERVATION_COLS: &str = "owner_user_id, operation_id, effect_id, pool, \
    window_id, kind, intent_digest, policy_revision, pricing_revision, lease_epoch, limit_amount, \
    bound_amount, charged_amount, state, dispatched, receipt_ref, admission_id, freeze_keys_json, \
    created_at_ms, updated_at_ms";
pub(super) const RESERVATION_WHERE: &str = "WHERE owner_user_id = $1 AND operation_id = $2 \
    AND effect_id = $3 AND pool = $4 AND window_id = $5 AND kind = $6";

pub(super) fn valid_text(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256
}

pub(super) fn is_lower_hex64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Compute the canonical SHA-256 digest of an immutable legacy session binding
/// without mutating `sessions` or `session_agents`.
pub fn compute_legacy_binding_digest(session: &SessionShadowRecord) -> Result<String> {
    let payload = serde_json::json!({
        "session_id": session.session_id,
        "owner_user_id": session.owner_user_id,
        "required_policy_schema": session.required_policy_schema,
        "machine_id": session.machine_id,
        "provider": session.provider,
        "provider_account_id": session.provider_account_id,
        "provider_version": session.provider_version,
        "provider_generation_digest": session.provider_generation_digest,
        "provider_auth_generation": session.provider_auth_generation,
        "execution_binding": session.execution_binding,
        "incarnation": session.incarnation,
        "active_agent": session.active_agent.as_ref().map(|a| serde_json::json!({
            "agent_no": a.agent_no,
            "provider": a.provider,
            "provider_account_id": a.provider_account_id,
            "provider_version": a.provider_version,
            "provider_generation_digest": a.provider_generation_digest,
            "provider_auth_generation": a.provider_auth_generation,
            "execution_binding": a.execution_binding,
            "agent_id": a.agent_id,
            "agent_revision": a.agent_revision,
            "backend_id": a.backend_id,
            "policy_digest": a.policy_digest,
        })),
    });
    Ok(crate::digest::hex_sha256(&serde_json::to_vec(&payload)?))
}

pub(super) fn collect_freeze_pairs<S: AsRef<str>, C: AsRef<str>>(
    scopes: &[S],
    capabilities: &[C],
) -> Result<Vec<(String, String)>> {
    ensure!(
        !scopes.is_empty() && !capabilities.is_empty(),
        "explicit non-empty freeze scopes and capabilities are required"
    );
    let mut pairs = BTreeSet::new();
    for scope in scopes {
        let s = scope.as_ref();
        ensure!(valid_text(s), "invalid freeze scope");
        for cap in capabilities {
            let c = cap.as_ref();
            ensure!(valid_text(c), "invalid freeze capability");
            pairs.insert((s.to_owned(), c.to_owned()));
        }
    }
    Ok(pairs.into_iter().collect())
}

pub(super) fn encode_freeze_pairs(pairs: &[(String, String)]) -> Result<String> {
    ensure!(!pairs.is_empty(), "empty freeze pairs");
    let canonical: BTreeSet<(String, String)> = pairs.iter().cloned().collect();
    let ordered: Vec<(String, String)> = canonical.into_iter().collect();
    serde_json::to_string(&ordered).context("encoding freeze_keys_json")
}

pub(super) fn decode_freeze_pairs(raw: &str) -> Result<Vec<(String, String)>> {
    let parsed: Vec<(String, String)> =
        serde_json::from_str(raw).context("decoding freeze_keys_json")?;
    ensure!(!parsed.is_empty(), "empty freeze_keys_json");
    let mut canonical = BTreeSet::new();
    for (scope, cap) in parsed {
        ensure!(
            valid_text(&scope) && valid_text(&cap),
            "invalid freeze key pair in freeze_keys_json"
        );
        canonical.insert((scope, cap));
    }
    Ok(canonical.into_iter().collect())
}

pub(super) fn freeze_lock_keys(pairs: &[(String, String)]) -> Vec<String> {
    let mut keys = BTreeSet::new();
    for (scope, cap) in pairs {
        keys.insert(format!("matrix:p10:freeze:{scope}:{cap}"));
    }
    keys.into_iter().collect()
}

pub(super) fn prepare_reservation_batch<'a>(
    owner: &str,
    reqs: &'a [NewP10Reservation],
) -> Result<Vec<(&'a NewP10Reservation, i64)>> {
    ensure!(valid_text(owner) && !reqs.is_empty(), "invalid batch");
    let mut deduped: BTreeMap<P10ReservationKey, (&NewP10Reservation, i64)> = BTreeMap::new();
    for req in reqs {
        ensure!(req.owner_user_id == owner, "cross-owner reservation batch");
        ensure!(
            valid_text(&req.operation_id)
                && valid_text(&req.effect_id)
                && valid_text(&req.pool)
                && valid_text(&req.window_id)
                && is_lower_hex64(&req.intent_digest)
                && req.policy_revision > 0
                && req.pricing_revision > 0
                && req.lease_epoch > 0
                && req.limit_amount >= 0
                && req.now_ms > 0
                && req.admission_id.as_deref().is_none_or(valid_text),
            "invalid reservation input"
        );
        let bound = req
            .bound_amount
            .context("unknown worst-case bound refused")?;
        ensure!(bound > 0, "non-positive worst-case bound refused");
        let key = P10ReservationKey {
            owner_user_id: req.owner_user_id.clone(),
            operation_id: req.operation_id.clone(),
            effect_id: req.effect_id.clone(),
            pool: req.pool.clone(),
            window_id: req.window_id.clone(),
            kind: req.kind,
        };
        if let Some((prev, _)) = deduped.insert(key, (req, bound)) {
            ensure!(prev == req, "conflicting duplicate dimension in batch");
        }
    }
    Ok(deduped.into_values().collect())
}

pub(super) fn clamp_reservations_to_derived_maximum(
    reqs: &[NewP10Reservation],
    derived_maximum: &EffectivePolicy,
) -> Result<Vec<NewP10Reservation>> {
    let spend_cap = derived_maximum
        .spend_micros
        .map(|cap| i64::try_from(cap).context("derived spend_micros exceeds i64"))
        .transpose()?;
    let conc_cap = derived_maximum.concurrency.map(i64::from);

    let mut has_spend = false;
    let mut has_conc = false;
    let mut clamped = Vec::with_capacity(reqs.len());
    for req in reqs {
        ensure!(req.limit_amount >= 0, "negative budget limit refused");
        let mut next = req.clone();
        match next.kind {
            P10HardKind::UsdMicros => {
                has_spend = true;
                if let Some(cap) = spend_cap {
                    next.limit_amount = next.limit_amount.min(cap);
                }
            }
            P10HardKind::Concurrency => {
                has_conc = true;
                if let Some(cap) = conc_cap {
                    next.limit_amount = next.limit_amount.min(cap);
                }
            }
            P10HardKind::Tokens | P10HardKind::Reviews | P10HardKind::ToolRate => {}
        }
        clamped.push(next);
    }
    ensure!(
        spend_cap.is_none() || has_spend,
        "derived_maximum spend_micros cap requires UsdMicros budget demand"
    );
    ensure!(
        conc_cap.is_none() || has_conc,
        "derived_maximum concurrency cap requires Concurrency budget demand"
    );
    Ok(clamped)
}

pub(super) fn validate_admission_input(req: &NewP10AdmissionRecord) -> Result<()> {
    ensure!(
        valid_text(&req.owner_user_id)
            && valid_text(&req.admission_id)
            && valid_text(&req.session_id)
            && req.incarnation >= 0
            && valid_text(&req.effect_id)
            && valid_text(&req.operation_id)
            && is_lower_hex64(&req.intent_digest)
            && req.policy_revision > 0
            && req.pricing_revision > 0
            && is_lower_hex64(&req.legacy_binding_digest)
            && !req.derived_maximum_json.is_empty()
            && valid_text(&req.runtime_enrollment)
            && valid_text(&req.execution_enrollment)
            && valid_text(&req.supply_generation)
            && is_lower_hex64(&req.floor_digest)
            && req.lease_epoch > 0
            && req.now_ms > 0,
        "invalid P10 admission record input"
    );
    collect_freeze_pairs(&req.freeze_scopes, &req.freeze_capabilities)?;
    match req.cohort {
        P10AdmissionCohort::PreP7 => ensure!(
            req.required_policy_schema.is_none() && req.policy_digest.is_none(),
            "pre-P7 record must not carry policy schema or digest"
        ),
        P10AdmissionCohort::P7SchemaV1 => ensure!(
            req.required_policy_schema == Some(1)
                && req.policy_digest.as_deref().is_some_and(is_lower_hex64),
            "P7 record requires schema 1 and valid policy digest"
        ),
        P10AdmissionCohort::P10Native => ensure!(
            req.required_policy_schema.is_some_and(|v| v >= 1)
                && req.policy_digest.as_deref().is_some_and(is_lower_hex64),
            "P10 native record requires policy schema and digest"
        ),
    }
    Ok(())
}

pub(super) fn verify_legacy_session_enrollments(
    runtime_enrollment: &str,
    execution_enrollment: &str,
    supply_generation: &str,
    shadow: &SessionShadowRecord,
) -> Result<()> {
    if let Some(agent) = &shadow.active_agent {
        ensure!(
            agent.execution_binding == shadow.execution_binding,
            "active agent execution_binding disagrees with session"
        );
        ensure!(
            agent.provider_generation_digest == shadow.provider_generation_digest,
            "active agent provider_generation_digest disagrees with session"
        );
    }
    ensure!(
        !shadow.provider_generation_digest.is_empty(),
        "legacy session missing provider_generation_digest"
    );
    ensure!(
        supply_generation == shadow.provider_generation_digest,
        "supply_generation mismatch"
    );
    let expected_execution = match &shadow.execution_binding {
        None => shadow.machine_id.clone(),
        Some(raw) => {
            let wire = crate::execution_environment::ExecutionBinding::from_record(raw.clone());
            ensure!(
                wire.preparation().is_none()
                    && wire.recovery().is_none()
                    && wire.colocated_pending().is_none(),
                "pending or recovering execution_binding cannot be resumed"
            );
            if let Ok(v1) = wire.decode() {
                ensure!(
                    v1.runtime.machine_id == shadow.machine_id,
                    "BindingV1 runtime.machine_id disagrees with session.machine_id"
                );
                v1.environment.machine_id
            } else if let Some(colocated) = wire.colocated() {
                ensure!(
                    colocated.pending.machine_id == shadow.machine_id
                        && colocated.pending.session_id == shadow.session_id,
                    "colocated execution_binding disagrees with session"
                );
                colocated.pending.machine_id
            } else if let Some(managed) = wire.managed_child() {
                ensure!(
                    managed.machine_id == shadow.machine_id
                        && managed.session_id == shadow.session_id,
                    "managed child execution_binding disagrees with session"
                );
                managed.machine_id
            } else if let Some(auto_run) = wire.automation_run() {
                ensure!(
                    auto_run.runtime_machine_id == shadow.machine_id
                        && auto_run.session_id == shadow.session_id
                        && auto_run.provider_generation_digest == shadow.provider_generation_digest,
                    "automation execution_binding disagrees with session"
                );
                auto_run.execution_machine_id
            } else {
                bail!("unrecognized or invalid execution_binding");
            }
        }
    };
    ensure!(
        runtime_enrollment == shadow.machine_id,
        "runtime_enrollment mismatch"
    );
    ensure!(
        execution_enrollment == expected_execution,
        "execution_enrollment mismatch"
    );
    Ok(())
}

pub(super) fn verify_legacy_session_cohort(
    req: &NewP10AdmissionRecord,
    shadow: &SessionShadowRecord,
) -> Result<()> {
    ensure!(
        shadow.owner_user_id == req.owner_user_id && shadow.incarnation == req.incarnation,
        "legacy session owner or incarnation mismatch"
    );
    verify_legacy_session_enrollments(
        &req.runtime_enrollment,
        &req.execution_enrollment,
        &req.supply_generation,
        shadow,
    )?;
    ensure!(
        compute_legacy_binding_digest(shadow)? == req.legacy_binding_digest,
        "legacy binding digest mismatch"
    );
    match (req.cohort, shadow.cohort) {
        (P10AdmissionCohort::PreP7, SessionCohort::PreP7) => Ok(()),
        (P10AdmissionCohort::P7SchemaV1, SessionCohort::P7SchemaV1) => {
            ensure!(!shadow.pending_policy_intent, "pending P7 policy intent");
            let scope = shadow.p7_scope().context("missing P7 scope")?;
            let agent = shadow.active_agent.as_ref().context("missing agent row")?;
            let digest = agent.policy_digest.as_deref().context("missing digest")?;
            let snap = agent
                .policy_snapshot
                .as_deref()
                .context("missing snapshot")?;
            ensure!(
                req.policy_digest.as_deref() == Some(digest),
                "P7 policy_digest mismatch"
            );
            Snapshot::verify(&scope, digest, snap).context("invalid P7 policy snapshot")?;
            Ok(())
        }
        _ => bail!("session cohort mismatch"),
    }
}

pub(super) fn derive_legacy_cohort_and_maximum(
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
            let recorded = recorded_pre_p7.context("pre-P7 recovery requires recorded maximum")?;
            let mut maximum = EffectivePolicy::resolve(current_floors).map_err(|refusal| {
                anyhow::anyhow!("resolving current floors refused: {refusal:?}")
            })?;
            maximum.restrict(recorded);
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
            let maximum = Snapshot::verify(&scope, digest, snapshot)
                .context("invalid P7 policy snapshot")?
                .enforce(current_floors.to_vec())
                .map_err(|refusal| {
                    anyhow::anyhow!("enforcing current floors on P7 snapshot refused: {refusal:?}")
                })?;
            Ok((
                P10AdmissionCohort::P7SchemaV1,
                Some(1),
                Some(digest.to_owned()),
                maximum,
            ))
        }
        SessionCohort::Unsupported(v) => bail!("unsupported required_policy_schema {v}"),
    }
}

pub(super) fn next_reservation_state(
    cur: &P10ReservationRecord,
    transition: &P10ReservationTransition,
) -> Result<(P10ReservationState, bool, Option<i64>, Option<String>)> {
    use P10ReservationState as S;
    match transition {
        P10ReservationTransition::MarkDispatched => match cur.state {
            S::Prepared => Ok((S::Dispatched, true, None, cur.receipt_ref.clone())),
            S::Dispatched => bail!("reservation already dispatched; duplicate dispatch refused"),
            S::Unknown => bail!(
                "reservation in unknown state cannot be dispatched; reconcile via receipt or proven non_dispatch"
            ),
            S::NonDispatch | S::Final => bail!("cannot dispatch terminal reservation"),
        },
        P10ReservationTransition::MarkUnknown => match cur.state {
            S::Prepared | S::Dispatched | S::Unknown => {
                Ok((S::Unknown, cur.dispatched, None, cur.receipt_ref.clone()))
            }
            S::NonDispatch | S::Final => bail!("cannot mark terminal reservation unknown"),
        },
        P10ReservationTransition::MarkNonDispatch { receipt_ref } => {
            ensure!(valid_text(receipt_ref), "invalid non_dispatch receipt_ref");
            match cur.state {
                S::NonDispatch => {
                    ensure!(
                        cur.receipt_ref.as_deref() == Some(receipt_ref.as_str()),
                        "contradictory non_dispatch replay"
                    );
                    Ok((S::NonDispatch, false, None, Some(receipt_ref.clone())))
                }
                S::Prepared | S::Unknown if !cur.dispatched => {
                    Ok((S::NonDispatch, false, None, Some(receipt_ref.clone())))
                }
                _ => bail!("cannot mark dispatched or final reservation as non_dispatch"),
            }
        }
        P10ReservationTransition::SettleFinal {
            receipt_ref,
            charged_amount,
        } => {
            ensure!(valid_text(receipt_ref), "invalid final receipt_ref");
            ensure!(
                *charged_amount >= 0 && *charged_amount <= cur.bound_amount,
                "final charge outside reserved bound"
            );
            match cur.state {
                S::Final => {
                    ensure!(
                        cur.receipt_ref.as_deref() == Some(receipt_ref.as_str())
                            && cur.charged_amount == Some(*charged_amount),
                        "contradictory final receipt replay"
                    );
                    Ok((
                        S::Final,
                        cur.dispatched,
                        Some(*charged_amount),
                        Some(receipt_ref.clone()),
                    ))
                }
                S::Dispatched | S::Unknown => Ok((
                    S::Final,
                    cur.dispatched,
                    Some(*charged_amount),
                    Some(receipt_ref.clone()),
                )),
                S::Prepared | S::NonDispatch => {
                    bail!("cannot settle reservation that was never dispatched")
                }
            }
        }
    }
}
