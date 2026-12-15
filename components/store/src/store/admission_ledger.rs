//! Durable P10-B admission freezes, legacy-linked P10 admission records,
//! atomic worst-case budget reservation & receipt ledger, and Class B rollback
//! assessment across PostgreSQL and SQLite (`chg-m084ea`, `req-v2a101`..`req-v2a107`).

use super::admission_shadow::{SessionCohort, SessionShadowRecord};
use super::policy_profiles::snapshot::Snapshot;
use super::{StorageBackend, Store, observed_sql as sql};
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
struct FreezeRow {
    scope: String,
    capability: String,
    state: String,
    enforcement_enabled: bool,
    reason: String,
    freeze_epoch: i64,
    evidence_digest: Option<String>,
    evidence_observed_at_ms: Option<i64>,
    frozen_at_ms: i64,
    updated_at_ms: i64,
    unfrozen_at_ms: Option<i64>,
    queued_intent_preserved: bool,
    in_flight_drained: bool,
    min_reader_schema: i64,
}

impl FreezeRow {
    fn into_record(self) -> Result<P10AdmissionFreezeRecord> {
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
struct AdmissionRow {
    owner_user_id: String,
    admission_id: String,
    session_id: String,
    incarnation: i64,
    effect_id: String,
    operation_id: String,
    legacy_binding_digest: String,
    cohort: String,
    required_policy_schema: Option<i64>,
    policy_digest: Option<String>,
    derived_maximum_json: String,
    runtime_enrollment: String,
    execution_enrollment: String,
    supply_generation: String,
    floor_digest: String,
    lease_epoch: i64,
    decision: String,
    refusal_code: Option<String>,
    created_at_ms: i64,
}

impl AdmissionRow {
    fn into_record(self) -> Result<P10AdmissionRecord> {
        Ok(P10AdmissionRecord {
            owner_user_id: self.owner_user_id,
            admission_id: self.admission_id,
            session_id: self.session_id,
            incarnation: self.incarnation,
            effect_id: self.effect_id,
            operation_id: self.operation_id,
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
struct ReservationRow {
    owner_user_id: String,
    operation_id: String,
    effect_id: String,
    pool: String,
    window_id: String,
    kind: String,
    intent_digest: String,
    policy_revision: i64,
    pricing_revision: i64,
    lease_epoch: i64,
    limit_amount: i64,
    bound_amount: i64,
    charged_amount: Option<i64>,
    state: String,
    dispatched: bool,
    receipt_ref: Option<String>,
    admission_id: Option<String>,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl ReservationRow {
    fn into_record(self) -> Result<P10ReservationRecord> {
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
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

const FREEZE_COLS: &str = "scope, capability, state, enforcement_enabled, reason, freeze_epoch, \
    evidence_digest, evidence_observed_at_ms, frozen_at_ms, updated_at_ms, unfrozen_at_ms, \
    queued_intent_preserved, in_flight_drained, min_reader_schema";
const ADMISSION_COLS: &str = "owner_user_id, admission_id, session_id, incarnation, effect_id, \
    operation_id, legacy_binding_digest, cohort, required_policy_schema, policy_digest, \
    derived_maximum_json, runtime_enrollment, execution_enrollment, supply_generation, \
    floor_digest, lease_epoch, decision, refusal_code, created_at_ms";
const RESERVATION_COLS: &str = "owner_user_id, operation_id, effect_id, pool, window_id, kind, \
    intent_digest, policy_revision, pricing_revision, lease_epoch, limit_amount, bound_amount, \
    charged_amount, state, dispatched, receipt_ref, admission_id, created_at_ms, updated_at_ms";
const RESERVATION_WHERE: &str = "WHERE owner_user_id = $1 AND operation_id = $2 \
    AND effect_id = $3 AND pool = $4 AND window_id = $5 AND kind = $6";

macro_rules! read_backend {
    ($store:expr, $db:ident, $body:expr) => {
        match &$store.backend {
            StorageBackend::Postgres($db) => $body,
            StorageBackend::Sqlite($db) => $body,
        }
    };
}

macro_rules! write_backend {
    ($store:expr, $label:literal, $tx:ident, $is_pg:ident, $body:block) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => {
                let mut $tx = sql::begin(&db.pool).await?;
                sql::query("SET LOCAL synchronous_commit = on")
                    .execute(&mut *$tx)
                    .await
                    .context("SET LOCAL synchronous_commit = on")?;
                let $is_pg = true;
                let out = { $body };
                sql::commit($tx).await?;
                out
            }
            StorageBackend::Sqlite(db) => {
                let mut $tx = sql::immediate(&db.pool, $label).await?;
                let $is_pg = false;
                let out = { $body };
                sql::commit($tx).await?;
                out
            }
        }
    };
}

macro_rules! pg_lock_key {
    ($is_pg:expr, $tx:expr, $key:expr) => {
        if $is_pg {
            sql::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                .bind($key)
                .execute(&mut *$tx)
                .await?;
        }
    };
}

macro_rules! ensure_unfrozen_tx {
    ($tx:expr, $scopes:expr, $caps:expr) => {
        for scope in $scopes {
            for cap in $caps {
                let n: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM p10_admission_freezes \
                     WHERE scope = $1 AND capability = $2 AND state = 'frozen'",
                )
                .bind(scope)
                .bind(cap)
                .fetch_one(&mut *$tx)
                .await?;
                ensure!(n == 0, "P10 admission frozen ({scope}/{cap})");
            }
        }
    };
}

macro_rules! reserve_one_tx {
    ($tx:expr, $req:expr, $bound:expr) => {{
        let bad: i64 = sql::query_scalar(
            "SELECT COUNT(*) FROM p10_reservation_ledger \
             WHERE owner_user_id = $1 AND operation_id = $2 AND intent_digest <> $3",
        )
        .bind(&$req.owner_user_id)
        .bind(&$req.operation_id)
        .bind(&$req.intent_digest)
        .fetch_one(&mut *$tx)
        .await?;
        ensure!(bad == 0, "operation_id bound to a different intent_digest");
        let dup: i64 = sql::query_scalar(&format!(
            "SELECT COUNT(*) FROM p10_reservation_ledger {RESERVATION_WHERE}"
        ))
        .bind(&$req.owner_user_id)
        .bind(&$req.operation_id)
        .bind(&$req.effect_id)
        .bind(&$req.pool)
        .bind(&$req.window_id)
        .bind($req.kind.as_str())
        .fetch_one(&mut *$tx)
        .await?;
        ensure!(dup == 0, "double reservation refused");
        let (settled, held): (i64, i64) = sql::query_as(
            "SELECT COALESCE(CAST(SUM(CASE WHEN state = 'final' THEN charged_amount ELSE 0 END) AS BIGINT), 0), \
                    COALESCE(CAST(SUM(CASE WHEN state IN ('prepared', 'dispatched', 'unknown') THEN bound_amount ELSE 0 END) AS BIGINT), 0) \
             FROM p10_reservation_ledger \
             WHERE owner_user_id = $1 AND pool = $2 AND window_id = $3 AND kind = $4",
        )
        .bind(&$req.owner_user_id)
        .bind(&$req.pool)
        .bind(&$req.window_id)
        .bind($req.kind.as_str())
        .fetch_one(&mut *$tx)
        .await?;
        let next = settled
            .checked_add(held)
            .and_then(|u| u.checked_add($bound))
            .context("reservation budget overflow")?;
        ensure!(next <= $req.limit_amount, "insufficient remaining budget");
        sql::query(
            "INSERT INTO p10_reservation_ledger \
             (owner_user_id, operation_id, effect_id, pool, window_id, kind, intent_digest, \
              policy_revision, pricing_revision, lease_epoch, limit_amount, bound_amount, \
              charged_amount, state, dispatched, receipt_ref, admission_id, created_at_ms, updated_at_ms) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,NULL,'prepared',FALSE,NULL,$13,$14,$14)",
        )
        .bind(&$req.owner_user_id)
        .bind(&$req.operation_id)
        .bind(&$req.effect_id)
        .bind(&$req.pool)
        .bind(&$req.window_id)
        .bind($req.kind.as_str())
        .bind(&$req.intent_digest)
        .bind($req.policy_revision)
        .bind($req.pricing_revision)
        .bind($req.lease_epoch)
        .bind($req.limit_amount)
        .bind($bound)
        .bind(&$req.admission_id)
        .bind($req.now_ms)
        .execute(&mut *$tx)
        .await
        .context("INSERT p10_reservation_ledger")?;
        sql::query_as::<_, ReservationRow>(&format!(
            "SELECT {RESERVATION_COLS} FROM p10_reservation_ledger {RESERVATION_WHERE}"
        ))
        .bind(&$req.owner_user_id)
        .bind(&$req.operation_id)
        .bind(&$req.effect_id)
        .bind(&$req.pool)
        .bind(&$req.window_id)
        .bind($req.kind.as_str())
        .fetch_one(&mut *$tx)
        .await?
    }};
}

fn valid_text(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256
}

fn is_lower_hex64(value: &str) -> bool {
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

fn prepare_reservation_batch<'a>(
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

fn validate_admission_input(req: &NewP10AdmissionRecord) -> Result<()> {
    ensure!(
        valid_text(&req.owner_user_id)
            && valid_text(&req.admission_id)
            && valid_text(&req.session_id)
            && req.incarnation >= 0
            && valid_text(&req.effect_id)
            && valid_text(&req.operation_id)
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

fn verify_legacy_session_cohort(
    req: &NewP10AdmissionRecord,
    shadow: &SessionShadowRecord,
) -> Result<()> {
    ensure!(
        shadow.owner_user_id == req.owner_user_id && shadow.incarnation == req.incarnation,
        "legacy session owner or incarnation mismatch"
    );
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

fn next_reservation_state(
    cur: &P10ReservationRecord,
    transition: &P10ReservationTransition,
) -> Result<(P10ReservationState, bool, Option<i64>, Option<String>)> {
    use P10ReservationState as S;
    match transition {
        P10ReservationTransition::MarkDispatched => match cur.state {
            S::Prepared | S::Unknown | S::Dispatched => {
                Ok((S::Dispatched, true, None, cur.receipt_ref.clone()))
            }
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

fn check_freeze_pairs_slice(
    scopes: &[&str],
    capabilities: &[&str],
) -> Result<(Vec<String>, Vec<String>)> {
    let mut s = BTreeSet::new();
    for scope in scopes {
        ensure!(valid_text(scope), "invalid freeze scope");
        s.insert((*scope).to_owned());
    }
    let mut c = BTreeSet::new();
    for cap in capabilities {
        ensure!(valid_text(cap), "invalid freeze capability");
        c.insert((*cap).to_owned());
    }
    Ok((s.into_iter().collect(), c.into_iter().collect()))
}

impl Store {
    /// Persist or refresh a restart-safe admission freeze for `(scope, capability)`.
    /// New rows default `enforcement_enabled = FALSE` (default-off live cutover).
    pub async fn p10_freeze_admission(
        &self,
        req: &P10FreezeRequest,
    ) -> Result<P10AdmissionFreezeRecord> {
        ensure!(
            valid_text(&req.scope)
                && valid_text(&req.capability)
                && valid_text(&req.reason)
                && req.min_reader_schema > 0
                && req.now_ms > 0,
            "invalid freeze request"
        );
        let lock_key = format!("matrix:p10:freeze:{}:{}", req.scope, req.capability);
        let row: FreezeRow = write_backend!(self, "p10_admission_ledger::freeze", tx, is_pg, {
            pg_lock_key!(is_pg, tx, &lock_key);
            let lock = if is_pg { " FOR UPDATE" } else { "" };
            let existing: Option<FreezeRow> = sql::query_as(&format!(
                "SELECT {FREEZE_COLS} FROM p10_admission_freezes \
                 WHERE scope = $1 AND capability = $2{lock}"
            ))
            .bind(&req.scope)
            .bind(&req.capability)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(prev) = existing {
                let next_epoch = prev.freeze_epoch.checked_add(1).context("epoch overflow")?;
                let min_reader = prev.min_reader_schema.max(req.min_reader_schema);
                sql::query(
                    "UPDATE p10_admission_freezes SET state='frozen', reason=$3, freeze_epoch=$4, \
                     frozen_at_ms=$5, updated_at_ms=$5, unfrozen_at_ms=NULL, \
                     queued_intent_preserved=TRUE, in_flight_drained=$6, min_reader_schema=$7 \
                     WHERE scope=$1 AND capability=$2",
                )
                .bind(&req.scope)
                .bind(&req.capability)
                .bind(&req.reason)
                .bind(next_epoch)
                .bind(req.now_ms)
                .bind(req.in_flight_drained)
                .bind(min_reader)
                .execute(&mut *tx)
                .await?;
            } else {
                sql::query(
                    "INSERT INTO p10_admission_freezes \
                     (scope,capability,state,enforcement_enabled,reason,freeze_epoch,\
                      evidence_digest,evidence_observed_at_ms,frozen_at_ms,updated_at_ms,\
                      unfrozen_at_ms,queued_intent_preserved,in_flight_drained,min_reader_schema) \
                     VALUES ($1,$2,'frozen',FALSE,$3,1,NULL,NULL,$4,$4,NULL,TRUE,$5,$6)",
                )
                .bind(&req.scope)
                .bind(&req.capability)
                .bind(&req.reason)
                .bind(req.now_ms)
                .bind(req.in_flight_drained)
                .bind(req.min_reader_schema)
                .execute(&mut *tx)
                .await?;
            }
            sql::query_as(&format!(
                "SELECT {FREEZE_COLS} FROM p10_admission_freezes WHERE scope=$1 AND capability=$2"
            ))
            .bind(&req.scope)
            .bind(&req.capability)
            .fetch_one(&mut *tx)
            .await?
        });
        row.into_record()
    }

    /// Record that in-flight effects for a frozen `(scope, capability)` have drained.
    pub async fn p10_mark_freeze_drained(
        &self,
        scope: &str,
        capability: &str,
        now_ms: i64,
    ) -> Result<P10AdmissionFreezeRecord> {
        ensure!(
            valid_text(scope) && valid_text(capability) && now_ms > 0,
            "invalid drain request"
        );
        let lock_key = format!("matrix:p10:freeze:{scope}:{capability}");
        let row: FreezeRow = write_backend!(self, "p10_admission_ledger::drain", tx, is_pg, {
            pg_lock_key!(is_pg, tx, &lock_key);
            let updated = sql::query(
                "UPDATE p10_admission_freezes SET in_flight_drained=TRUE, updated_at_ms=$3 \
                 WHERE scope=$1 AND capability=$2 AND state='frozen'",
            )
            .bind(scope)
            .bind(capability)
            .bind(now_ms)
            .execute(&mut *tx)
            .await?;
            ensure!(updated.rows_affected() == 1, "missing or unfrozen scope");
            sql::query_as(&format!(
                "SELECT {FREEZE_COLS} FROM p10_admission_freezes WHERE scope=$1 AND capability=$2"
            ))
            .bind(scope)
            .bind(capability)
            .fetch_one(&mut *tx)
            .await?
        });
        row.into_record()
    }

    /// Reopen a frozen `(scope, capability)` ONLY with fresh verified evidence
    /// (< 90s old), matching `freeze_epoch`, and explicit unfreeze confirmation.
    pub async fn p10_unfreeze_admission(
        &self,
        req: &P10UnfreezeRequest,
    ) -> Result<P10AdmissionFreezeRecord> {
        ensure!(req.explicit_unfreeze, "explicit unfreeze is required");
        ensure!(
            valid_text(&req.scope)
                && valid_text(&req.capability)
                && req.expected_freeze_epoch > 0
                && is_lower_hex64(&req.evidence_digest)
                && req.evidence_observed_at_ms > 0
                && req.now_ms > 0,
            "invalid unfreeze request"
        );
        let age = req
            .now_ms
            .checked_sub(req.evidence_observed_at_ms)
            .context("unfreeze evidence timestamp is in the future")?;
        ensure!(
            (0..MAX_UNFREEZE_EVIDENCE_AGE_MS).contains(&age),
            "unfreeze evidence is stale"
        );
        let lock_key = format!("matrix:p10:freeze:{}:{}", req.scope, req.capability);
        let row: FreezeRow = write_backend!(self, "p10_admission_ledger::unfreeze", tx, is_pg, {
            pg_lock_key!(is_pg, tx, &lock_key);
            let lock = if is_pg { " FOR UPDATE" } else { "" };
            let existing: FreezeRow = sql::query_as(&format!(
                "SELECT {FREEZE_COLS} FROM p10_admission_freezes \
                 WHERE scope=$1 AND capability=$2{lock}"
            ))
            .bind(&req.scope)
            .bind(&req.capability)
            .fetch_one(&mut *tx)
            .await
            .context("missing P10 freeze row")?;
            ensure!(existing.state == "frozen", "scope is not frozen");
            ensure!(
                existing.freeze_epoch == req.expected_freeze_epoch,
                "stale freeze_epoch"
            );
            let next_epoch = existing
                .freeze_epoch
                .checked_add(1)
                .context("epoch overflow")?;
            sql::query(
                "UPDATE p10_admission_freezes SET state='open', enforcement_enabled=$3, \
                 freeze_epoch=$4, evidence_digest=$5, evidence_observed_at_ms=$6, \
                 updated_at_ms=$7, unfrozen_at_ms=$7 WHERE scope=$1 AND capability=$2",
            )
            .bind(&req.scope)
            .bind(&req.capability)
            .bind(req.enable_enforcement)
            .bind(next_epoch)
            .bind(&req.evidence_digest)
            .bind(req.evidence_observed_at_ms)
            .bind(req.now_ms)
            .execute(&mut *tx)
            .await?;
            sql::query_as(&format!(
                "SELECT {FREEZE_COLS} FROM p10_admission_freezes WHERE scope=$1 AND capability=$2"
            ))
            .bind(&req.scope)
            .bind(&req.capability)
            .fetch_one(&mut *tx)
            .await?
        });
        row.into_record()
    }

    /// Load one persisted freeze/capability gate row.
    pub async fn load_p10_admission_freeze(
        &self,
        scope: &str,
        capability: &str,
    ) -> Result<Option<P10AdmissionFreezeRecord>> {
        ensure!(valid_text(scope) && valid_text(capability), "invalid key");
        let q = format!(
            "SELECT {FREEZE_COLS} FROM p10_admission_freezes WHERE scope=$1 AND capability=$2"
        );
        let row: Option<FreezeRow> = read_backend!(
            self,
            db,
            sql::query_as(&q)
                .bind(scope)
                .bind(capability)
                .fetch_optional(&db.pool)
                .await?
        );
        row.map(FreezeRow::into_record).transpose()
    }

    /// List all persisted freeze/capability gate rows in deterministic order.
    pub async fn list_p10_admission_freezes(&self) -> Result<Vec<P10AdmissionFreezeRecord>> {
        let q = format!(
            "SELECT {FREEZE_COLS} FROM p10_admission_freezes ORDER BY scope ASC, capability ASC"
        );
        let rows: Vec<FreezeRow> =
            read_backend!(self, db, sql::query_as(&q).fetch_all(&db.pool).await?);
        rows.into_iter().map(FreezeRow::into_record).collect()
    }

    /// Whether any `(scope, capability)` pair is currently frozen.
    pub async fn is_p10_admission_frozen(
        &self,
        scopes: &[&str],
        capabilities: &[&str],
    ) -> Result<bool> {
        let (scopes, capabilities) = check_freeze_pairs_slice(scopes, capabilities)?;
        for scope in &scopes {
            for cap in &capabilities {
                let n: i64 = read_backend!(
                    self,
                    db,
                    sql::query_scalar(
                        "SELECT COUNT(*) FROM p10_admission_freezes \
                         WHERE scope=$1 AND capability=$2 AND state='frozen'",
                    )
                    .bind(scope)
                    .bind(cap)
                    .fetch_one(&db.pool)
                    .await?
                );
                if n > 0 {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Whether live P10 enforcement is explicitly enabled for `(scope, capability)`.
    /// Defaults to `false` when no row exists or while frozen.
    pub async fn is_p10_enforcement_enabled(&self, scope: &str, capability: &str) -> Result<bool> {
        Ok(self
            .load_p10_admission_freeze(scope, capability)
            .await?
            .is_some_and(|r| r.state == P10FreezeState::Open && r.enforcement_enabled))
    }

    /// Persist a durable P10 admission record linked to a legacy or native session
    /// without mutating `sessions` or `session_agents`.
    pub async fn p10_append_admission(
        &self,
        req: &NewP10AdmissionRecord,
    ) -> Result<P10AdmissionRecord> {
        validate_admission_input(req)?;
        if req.verify_legacy_session {
            let shadow = self
                .read_shadow_session(&req.owner_user_id, &req.session_id)
                .await?
                .context("legacy session not found")?;
            verify_legacy_session_cohort(req, &shadow)?;
        }
        let lock_key = format!("matrix:p10:ledger:{}", req.owner_user_id);
        let row: AdmissionRow = write_backend!(self, "p10_admission_ledger::record", tx, is_pg, {
            pg_lock_key!(is_pg, tx, &lock_key);
            ensure_unfrozen_tx!(tx, &req.freeze_scopes, &req.freeze_capabilities);
            sql::query(
                "INSERT INTO p10_admission_records \
                 (owner_user_id,admission_id,session_id,incarnation,effect_id,operation_id,\
                  legacy_binding_digest,cohort,required_policy_schema,policy_digest,\
                  derived_maximum_json,runtime_enrollment,execution_enrollment,supply_generation,\
                  floor_digest,lease_epoch,decision,refusal_code,created_at_ms) \
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19)",
            )
            .bind(&req.owner_user_id)
            .bind(&req.admission_id)
            .bind(&req.session_id)
            .bind(req.incarnation)
            .bind(&req.effect_id)
            .bind(&req.operation_id)
            .bind(&req.legacy_binding_digest)
            .bind(req.cohort.as_str())
            .bind(req.required_policy_schema)
            .bind(&req.policy_digest)
            .bind(&req.derived_maximum_json)
            .bind(&req.runtime_enrollment)
            .bind(&req.execution_enrollment)
            .bind(&req.supply_generation)
            .bind(&req.floor_digest)
            .bind(req.lease_epoch)
            .bind(req.decision.as_str())
            .bind(&req.refusal_code)
            .bind(req.now_ms)
            .execute(&mut *tx)
            .await
            .context("INSERT p10_admission_records")?;
            sql::query_as(&format!(
                "SELECT {ADMISSION_COLS} FROM p10_admission_records \
                 WHERE owner_user_id=$1 AND admission_id=$2"
            ))
            .bind(&req.owner_user_id)
            .bind(&req.admission_id)
            .fetch_one(&mut *tx)
            .await?
        });
        row.into_record()
    }

    /// Load a single P10 admission record by `(owner_user_id, admission_id)`.
    pub async fn load_p10_admission(
        &self,
        owner_user_id: &str,
        admission_id: &str,
    ) -> Result<Option<P10AdmissionRecord>> {
        ensure!(
            valid_text(owner_user_id) && valid_text(admission_id),
            "invalid lookup"
        );
        let q = format!(
            "SELECT {ADMISSION_COLS} FROM p10_admission_records \
             WHERE owner_user_id=$1 AND admission_id=$2"
        );
        let row: Option<AdmissionRow> = read_backend!(
            self,
            db,
            sql::query_as(&q)
                .bind(owner_user_id)
                .bind(admission_id)
                .fetch_optional(&db.pool)
                .await?
        );
        row.map(AdmissionRow::into_record).transpose()
    }

    /// List P10 admission records linked to `(owner_user_id, session_id, incarnation)`.
    pub async fn list_p10_admissions_for_session(
        &self,
        owner_user_id: &str,
        session_id: &str,
        incarnation: i64,
    ) -> Result<Vec<P10AdmissionRecord>> {
        ensure!(
            valid_text(owner_user_id) && valid_text(session_id) && incarnation >= 0,
            "invalid session lookup"
        );
        let q = format!(
            "SELECT {ADMISSION_COLS} FROM p10_admission_records \
             WHERE owner_user_id=$1 AND session_id=$2 AND incarnation=$3 \
             ORDER BY created_at_ms ASC, admission_id ASC"
        );
        let rows: Vec<AdmissionRow> = read_backend!(
            self,
            db,
            sql::query_as(&q)
                .bind(owner_user_id)
                .bind(session_id)
                .bind(incarnation)
                .fetch_all(&db.pool)
                .await?
        );
        rows.into_iter().map(AdmissionRow::into_record).collect()
    }

    /// Atomically reserve one worst-case budget bound in `p10_reservation_ledger`.
    pub async fn p10_hold_bound(&self, req: &NewP10Reservation) -> Result<P10ReservationRecord> {
        let mut rows = self
            .p10_hold_bounds(&req.owner_user_id, &[], &[], std::slice::from_ref(req))
            .await?;
        rows.pop().context("missing reserved row")
    }

    /// Atomically reserve worst-case budget bounds for one owner inside one
    /// serializable transaction (`SET LOCAL synchronous_commit = on` + per-owner
    /// `pg_advisory_xact_lock` on PostgreSQL; `BEGIN IMMEDIATE` on SQLite).
    pub async fn p10_hold_bounds(
        &self,
        owner_user_id: &str,
        freeze_scopes: &[&str],
        freeze_capabilities: &[&str],
        reqs: &[NewP10Reservation],
    ) -> Result<Vec<P10ReservationRecord>> {
        let (scopes, caps) = check_freeze_pairs_slice(freeze_scopes, freeze_capabilities)?;
        let ordered = prepare_reservation_batch(owner_user_id, reqs)?;
        let lock_key = format!("matrix:p10:ledger:{owner_user_id}");
        let rows: Vec<ReservationRow> =
            write_backend!(self, "p10_admission_ledger::reserve", tx, is_pg, {
                pg_lock_key!(is_pg, tx, &lock_key);
                ensure_unfrozen_tx!(tx, &scopes, &caps);
                let mut out = Vec::with_capacity(ordered.len());
                for (req, bound) in &ordered {
                    out.push(reserve_one_tx!(tx, req, *bound));
                }
                out
            });
        rows.into_iter().map(ReservationRow::into_record).collect()
    }

    /// Transition an existing reservation ledger row through its fenced receipt lifecycle.
    pub async fn p10_transition_reservation(
        &self,
        key: &P10ReservationKey,
        transition: &P10ReservationTransition,
        now_ms: i64,
    ) -> Result<P10ReservationRecord> {
        ensure!(
            valid_text(&key.owner_user_id)
                && valid_text(&key.operation_id)
                && valid_text(&key.effect_id)
                && valid_text(&key.pool)
                && valid_text(&key.window_id)
                && now_ms > 0,
            "invalid reservation transition key"
        );
        let lock_key = format!("matrix:p10:ledger:{}", key.owner_user_id);
        let row: ReservationRow = write_backend!(
            self,
            "p10_admission_ledger::transition",
            tx,
            is_pg,
            {
                pg_lock_key!(is_pg, tx, &lock_key);
                let lock = if is_pg { " FOR UPDATE" } else { "" };
                let current_row: ReservationRow = sql::query_as(&format!(
                    "SELECT {RESERVATION_COLS} FROM p10_reservation_ledger {RESERVATION_WHERE}{lock}"
                ))
                .bind(&key.owner_user_id)
                .bind(&key.operation_id)
                .bind(&key.effect_id)
                .bind(&key.pool)
                .bind(&key.window_id)
                .bind(key.kind.as_str())
                .fetch_one(&mut *tx)
                .await
                .context("missing reservation ledger row")?;
                let existing = current_row.into_record()?;
                let (next_state, next_dispatched, next_charged, next_receipt) =
                    next_reservation_state(&existing, transition)?;
                sql::query(&format!(
                    "UPDATE p10_reservation_ledger SET state=$7, dispatched=$8, \
                     charged_amount=$9, receipt_ref=$10, updated_at_ms=$11 {RESERVATION_WHERE}"
                ))
                .bind(&key.owner_user_id)
                .bind(&key.operation_id)
                .bind(&key.effect_id)
                .bind(&key.pool)
                .bind(&key.window_id)
                .bind(key.kind.as_str())
                .bind(next_state.as_str())
                .bind(next_dispatched)
                .bind(next_charged)
                .bind(&next_receipt)
                .bind(now_ms)
                .execute(&mut *tx)
                .await?;
                sql::query_as(&format!(
                    "SELECT {RESERVATION_COLS} FROM p10_reservation_ledger {RESERVATION_WHERE}"
                ))
                .bind(&key.owner_user_id)
                .bind(&key.operation_id)
                .bind(&key.effect_id)
                .bind(&key.pool)
                .bind(&key.window_id)
                .bind(key.kind.as_str())
                .fetch_one(&mut *tx)
                .await?
            }
        );
        row.into_record()
    }

    /// Load a single reservation ledger row by its composite primary key.
    pub async fn load_p10_reservation(
        &self,
        key: &P10ReservationKey,
    ) -> Result<Option<P10ReservationRecord>> {
        let q =
            format!("SELECT {RESERVATION_COLS} FROM p10_reservation_ledger {RESERVATION_WHERE}");
        let row: Option<ReservationRow> = read_backend!(
            self,
            db,
            sql::query_as(&q)
                .bind(&key.owner_user_id)
                .bind(&key.operation_id)
                .bind(&key.effect_id)
                .bind(&key.pool)
                .bind(&key.window_id)
                .bind(key.kind.as_str())
                .fetch_optional(&db.pool)
                .await?
        );
        row.map(ReservationRow::into_record).transpose()
    }

    /// Compute owner-scoped settled, held, uncertain-held, and remaining totals
    /// for one `(pool, window_id, kind)` without double counting.
    pub async fn p10_pool_exposure(
        &self,
        owner_user_id: &str,
        pool: &str,
        window_id: &str,
        kind: P10HardKind,
        limit_amount: i64,
    ) -> Result<P10PoolExposure> {
        ensure!(
            valid_text(owner_user_id)
                && valid_text(pool)
                && valid_text(window_id)
                && limit_amount >= 0,
            "invalid pool exposure query"
        );
        let (settled, held, uncertain_held): (i64, i64, i64) = read_backend!(
            self,
            db,
            sql::query_as(
                "SELECT COALESCE(CAST(SUM(CASE WHEN state='final' THEN charged_amount ELSE 0 END) AS BIGINT), 0), \
                        COALESCE(CAST(SUM(CASE WHEN state IN ('prepared','dispatched','unknown') THEN bound_amount ELSE 0 END) AS BIGINT), 0), \
                        COALESCE(CAST(SUM(CASE WHEN state='unknown' THEN bound_amount ELSE 0 END) AS BIGINT), 0) \
                 FROM p10_reservation_ledger \
                 WHERE owner_user_id=$1 AND pool=$2 AND window_id=$3 AND kind=$4",
            )
            .bind(owner_user_id)
            .bind(pool)
            .bind(window_id)
            .bind(kind.as_str())
            .fetch_one(&db.pool)
            .await?
        );
        let committed = settled.checked_add(held).context("exposure overflow")?;
        Ok(P10PoolExposure {
            settled,
            held,
            uncertain_held,
            remaining: limit_amount.saturating_sub(committed).max(0),
        })
    }

    /// Evaluate Class B rollback readiness against durable store state.
    pub async fn evaluate_class_b_downgrade(
        &self,
        target: &TargetReaderCapabilities,
    ) -> Result<ClassBDowngradeAssessment> {
        let freezes = self.list_p10_admission_freezes().await?;
        let preserved_freeze_rows = i64::try_from(freezes.len()).unwrap_or(i64::MAX);
        let preserved_admission_rows: i64 = read_backend!(
            self,
            db,
            sql::query_scalar("SELECT COUNT(*) FROM p10_admission_records")
                .fetch_one(&db.pool)
                .await?
        );
        let preserved_reservation_rows: i64 = read_backend!(
            self,
            db,
            sql::query_scalar("SELECT COUNT(*) FROM p10_reservation_ledger")
                .fetch_one(&db.pool)
                .await?
        );
        let preserved_uncertain_holds: i64 = read_backend!(
            self,
            db,
            sql::query_scalar(
                "SELECT COUNT(*) FROM p10_reservation_ledger WHERE state = 'unknown'",
            )
            .fetch_one(&db.pool)
            .await?
        );
        let required_min_reader_schema = freezes
            .iter()
            .map(|r| r.min_reader_schema)
            .max()
            .unwrap_or(1);
        let mut refusals = BTreeSet::new();
        let active: Vec<_> = freezes
            .iter()
            .filter(|r| r.state == P10FreezeState::Frozen)
            .collect();
        if active.is_empty() {
            refusals.insert(ClassBDowngradeRefusal::FreezeNotPersisted);
        } else if active.iter().any(|r| !r.in_flight_drained) {
            refusals.insert(ClassBDowngradeRefusal::InFlightNotDrained);
        }
        if !target.preserves_additive_tables {
            refusals.insert(ClassBDowngradeRefusal::AdditiveDataLoss);
        }
        if !(target.guards.guard_a && target.guards.guard_b && target.guards.machine_local_floor) {
            refusals.insert(ClassBDowngradeRefusal::MissingEnforcementGuard);
        }
        let reader_ok = target.supports_p10_admission_ledger
            && target.reader_schema_version >= required_min_reader_schema;
        let disabled_ok = target.disabled_paths.affected_paths_across_restart
            && target.disabled_paths.legacy_entry_points_across_restart;
        if !reader_ok && !disabled_ok {
            refusals.insert(ClassBDowngradeRefusal::IncompatibleReader);
        }
        let refusals: Vec<_> = refusals.into_iter().collect();
        Ok(ClassBDowngradeAssessment {
            allowed: refusals.is_empty(),
            refusals,
            preserved_freeze_rows,
            preserved_admission_rows,
            preserved_reservation_rows,
            preserved_uncertain_holds,
            required_min_reader_schema,
        })
    }
}
