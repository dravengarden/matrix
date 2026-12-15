//! Single-transaction legacy session verification, freeze checking, admission
//! persistence, worst-case bound clamping/reservation, and idempotent replay.

use super::super::admission_shadow::{ActiveSessionAgent, SessionCohort, SessionShadowRecord};
use super::super::{StorageBackend, Store, observed_sql as sql};
use super::types::{
    ADMISSION_COLS, AdmissionRow, NewP10AdmissionRecord, NewP10Reservation, P10AdmissionDecision,
    P10AdmissionRecord, P10AtomicLegacyAdmissionOutcome, P10AtomicLegacyAdmissionRequest,
    P10ReservationKey, P10ReservationRecord, RESERVATION_COLS, RESERVATION_WHERE, ReservationRow,
    clamp_reservations_to_derived_maximum, collect_freeze_pairs, compute_legacy_binding_digest,
    derive_legacy_cohort_and_maximum, encode_freeze_pairs, freeze_lock_keys, is_lower_hex64,
    prepare_reservation_batch, valid_text, verify_legacy_session_enrollments,
};
use anyhow::{Context as _, Result, ensure};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(sqlx::FromRow)]
pub(super) struct TxSessionRow {
    id: String,
    owner_user_id: Option<String>,
    required_policy_schema: Option<i64>,
    machine_id: String,
    provider: String,
    provider_account_id: String,
    provider_version: String,
    provider_generation_digest: String,
    provider_auth_generation: Option<i64>,
    execution_binding: Option<String>,
    created_at_ms: i64,
}

#[derive(sqlx::FromRow)]
pub(super) struct TxActiveAgentRow {
    agent_no: i32,
    provider: String,
    provider_account_id: String,
    provider_version: String,
    provider_generation_digest: String,
    provider_auth_generation: Option<i64>,
    execution_binding: Option<String>,
    agent_id: Option<String>,
    agent_revision: Option<i64>,
    backend_id: Option<String>,
    policy_digest: Option<String>,
    policy_snapshot: Option<String>,
}

pub(super) const PG_SESSION_SQL: &str = "SELECT id, owner_user_id, required_policy_schema, machine_id, \
    provider, provider_account_id, provider_version, provider_generation_digest, \
    provider_auth_generation, execution_binding::text AS execution_binding, \
    round(extract(epoch FROM created_at) * 1000)::bigint AS created_at_ms \
    FROM sessions \
    WHERE id = $1 AND (($2 = 'local' AND owner_user_id IS NULL) OR owner_user_id = $2)";

pub(super) const SQLITE_SESSION_SQL: &str = "SELECT id, owner_user_id, required_policy_schema, machine_id, \
    provider, provider_account_id, provider_version, provider_generation_digest, \
    provider_auth_generation, execution_binding, created_at_ms \
    FROM sessions \
    WHERE id = $1 AND (($2 = 'local' AND owner_user_id IS NULL) OR owner_user_id = $2)";

pub(super) const PG_ACTIVE_AGENT_SQL: &str = "SELECT agent_no, provider, provider_account_id, \
    provider_version, provider_generation_digest, provider_auth_generation, \
    execution_binding::text AS execution_binding, agent_id, agent_revision, backend_id, \
    policy_digest, policy_snapshot \
    FROM session_agents WHERE session_id = $1 AND state = 'active'";

pub(super) const SQLITE_ACTIVE_AGENT_SQL: &str = "SELECT agent_no, provider, provider_account_id, \
    provider_version, provider_generation_digest, provider_auth_generation, \
    execution_binding, agent_id, agent_revision, backend_id, \
    policy_digest, policy_snapshot \
    FROM session_agents WHERE session_id = $1 AND state = 'active'";

fn parse_optional_json(raw: Option<String>, label: &str) -> Result<Option<Value>> {
    raw.map(|text| {
        serde_json::from_str::<Value>(&text).with_context(|| format!("invalid JSON in {label}"))
    })
    .transpose()
}

pub(super) fn decode_tx_session(
    row: TxSessionRow,
    pending_policy_intent: bool,
    agent_row: Option<TxActiveAgentRow>,
) -> Result<SessionShadowRecord> {
    let active_agent = agent_row
        .map(|agent| -> Result<ActiveSessionAgent> {
            Ok(ActiveSessionAgent {
                agent_no: agent.agent_no,
                provider: agent.provider,
                provider_account_id: agent.provider_account_id,
                provider_version: agent.provider_version,
                provider_generation_digest: agent.provider_generation_digest,
                provider_auth_generation: agent.provider_auth_generation,
                execution_binding: parse_optional_json(
                    agent.execution_binding,
                    "session_agents.execution_binding",
                )?,
                agent_id: agent.agent_id,
                agent_revision: agent.agent_revision,
                backend_id: agent.backend_id,
                policy_digest: agent.policy_digest,
                policy_snapshot: agent.policy_snapshot,
            })
        })
        .transpose()?;
    let cohort = match row.required_policy_schema {
        None => SessionCohort::PreP7,
        Some(1) => SessionCohort::P7SchemaV1,
        Some(other) => SessionCohort::Unsupported(other),
    };
    Ok(SessionShadowRecord {
        session_id: row.id,
        owner_user_id: row.owner_user_id.unwrap_or_else(|| "local".to_owned()),
        cohort,
        required_policy_schema: row.required_policy_schema,
        machine_id: row.machine_id,
        provider: row.provider,
        provider_account_id: row.provider_account_id,
        provider_version: row.provider_version,
        provider_generation_digest: row.provider_generation_digest,
        provider_auth_generation: row.provider_auth_generation,
        execution_binding: parse_optional_json(
            row.execution_binding,
            "sessions.execution_binding",
        )?,
        incarnation: row.created_at_ms,
        pending_policy_intent,
        active_agent,
    })
}

macro_rules! read_shadow_session_tx {
    ($tx:expr, $is_pg:expr, $owner:expr, $session_id:expr) => {{
        let session_sql = if $is_pg {
            $crate::store::admission_ledger::atomic::PG_SESSION_SQL
        } else {
            $crate::store::admission_ledger::atomic::SQLITE_SESSION_SQL
        };
        let agent_sql = if $is_pg {
            $crate::store::admission_ledger::atomic::PG_ACTIVE_AGENT_SQL
        } else {
            $crate::store::admission_ledger::atomic::SQLITE_ACTIVE_AGENT_SQL
        };
        let row: Option<$crate::store::admission_ledger::atomic::TxSessionRow> =
            $crate::store::observed_sql::query_as(session_sql)
                .bind($session_id)
                .bind($owner)
                .fetch_optional(&mut *$tx)
                .await?;
        match row {
            Some(session_row) => {
                let pending: bool = $crate::store::observed_sql::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM session_policy_intents WHERE session_id = $1)",
                )
                .bind($session_id)
                .fetch_one(&mut *$tx)
                .await?;
                let agent_row: Option<$crate::store::admission_ledger::atomic::TxActiveAgentRow> =
                    $crate::store::observed_sql::query_as(agent_sql)
                        .bind($session_id)
                        .fetch_optional(&mut *$tx)
                        .await?;
                Some($crate::store::admission_ledger::atomic::decode_tx_session(
                    session_row,
                    pending,
                    agent_row,
                )?)
            }
            None => None,
        }
    }};
}

pub(super) use read_shadow_session_tx;

fn validate_atomic_request(req: &P10AtomicLegacyAdmissionRequest<'_>) -> Result<()> {
    ensure!(
        !req.budget_limits.is_empty(),
        "admitted effect requires at least one reservation dimension"
    );
    ensure!(
        valid_text(req.owner_user_id)
            && valid_text(req.admission_id)
            && valid_text(req.session_id)
            && valid_text(req.effect_id)
            && valid_text(req.operation_id)
            && is_lower_hex64(req.intent_digest)
            && req.policy_revision > 0
            && req.pricing_revision > 0
            && req.lease_epoch > 0
            && valid_text(req.runtime_enrollment)
            && valid_text(req.execution_enrollment)
            && valid_text(req.supply_generation)
            && is_lower_hex64(req.floor_digest)
            && req.now_ms > 0,
        "invalid atomic legacy admission request"
    );
    Ok(())
}

fn build_clamped_reservations(
    req: &P10AtomicLegacyAdmissionRequest<'_>,
    derived_maximum: &super::super::policy_profiles::EffectivePolicy,
) -> Result<Vec<NewP10Reservation>> {
    let raw: Vec<NewP10Reservation> = req
        .budget_limits
        .iter()
        .map(|(pool, window, kind, limit, bound)| NewP10Reservation {
            owner_user_id: req.owner_user_id.to_owned(),
            operation_id: req.operation_id.to_owned(),
            effect_id: req.effect_id.to_owned(),
            pool: pool.clone(),
            window_id: window.clone(),
            kind: *kind,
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
    clamp_reservations_to_derived_maximum(&raw, derived_maximum)
}

fn reservation_key(row: &P10ReservationRecord) -> P10ReservationKey {
    P10ReservationKey {
        owner_user_id: row.owner_user_id.clone(),
        operation_id: row.operation_id.clone(),
        effect_id: row.effect_id.clone(),
        pool: row.pool.clone(),
        window_id: row.window_id.clone(),
        kind: row.kind,
    }
}

fn verify_idempotent_replay(
    existing_adm: &P10AdmissionRecord,
    expected_adm: &NewP10AdmissionRecord,
    existing_res: &[P10ReservationRecord],
    expected_batch: &[(&NewP10Reservation, i64)],
    expected_freeze_pairs: &[(String, String)],
) -> Result<()> {
    ensure!(
        existing_adm.owner_user_id == expected_adm.owner_user_id
            && existing_adm.admission_id == expected_adm.admission_id
            && existing_adm.session_id == expected_adm.session_id
            && existing_adm.incarnation == expected_adm.incarnation
            && existing_adm.effect_id == expected_adm.effect_id
            && existing_adm.operation_id == expected_adm.operation_id
            && existing_adm.intent_digest == expected_adm.intent_digest
            && existing_adm.policy_revision == expected_adm.policy_revision
            && existing_adm.pricing_revision == expected_adm.pricing_revision
            && existing_adm.freeze_keys == expected_freeze_pairs
            && existing_adm.legacy_binding_digest == expected_adm.legacy_binding_digest
            && existing_adm.cohort == expected_adm.cohort
            && existing_adm.required_policy_schema == expected_adm.required_policy_schema
            && existing_adm.policy_digest == expected_adm.policy_digest
            && existing_adm.derived_maximum_json == expected_adm.derived_maximum_json
            && existing_adm.runtime_enrollment == expected_adm.runtime_enrollment
            && existing_adm.execution_enrollment == expected_adm.execution_enrollment
            && existing_adm.supply_generation == expected_adm.supply_generation
            && existing_adm.floor_digest == expected_adm.floor_digest
            && existing_adm.lease_epoch == expected_adm.lease_epoch
            && existing_adm.decision == expected_adm.decision
            && existing_adm.refusal_code == expected_adm.refusal_code,
        "conflicting replay for existing P10 admission record"
    );
    ensure!(
        existing_res.len() == expected_batch.len(),
        "conflicting replay reservation count for existing P10 admission"
    );
    let by_key: BTreeMap<P10ReservationKey, &P10ReservationRecord> = existing_res
        .iter()
        .map(|row| (reservation_key(row), row))
        .collect();
    ensure!(
        by_key.len() == expected_batch.len(),
        "duplicate reservation keys on replay"
    );
    for (exp, bound) in expected_batch {
        let key = P10ReservationKey {
            owner_user_id: exp.owner_user_id.clone(),
            operation_id: exp.operation_id.clone(),
            effect_id: exp.effect_id.clone(),
            pool: exp.pool.clone(),
            window_id: exp.window_id.clone(),
            kind: exp.kind,
        };
        let row = by_key
            .get(&key)
            .context("conflicting replay reservation dimension for existing P10 admission")?;
        ensure!(
            row.intent_digest == exp.intent_digest
                && row.policy_revision == exp.policy_revision
                && row.pricing_revision == exp.pricing_revision
                && row.lease_epoch == exp.lease_epoch
                && row.limit_amount == exp.limit_amount
                && row.bound_amount == *bound
                && row.admission_id == exp.admission_id
                && row.freeze_keys == expected_freeze_pairs,
            "conflicting replay reservation payload for existing P10 admission"
        );
    }
    Ok(())
}

fn build_expected_admission(
    req: &P10AtomicLegacyAdmissionRequest<'_>,
    shadow: &SessionShadowRecord,
    cohort: super::types::P10AdmissionCohort,
    required_policy_schema: Option<i64>,
    policy_digest: Option<String>,
    legacy_binding_digest: String,
    derived_maximum_json: String,
) -> NewP10AdmissionRecord {
    NewP10AdmissionRecord {
        owner_user_id: req.owner_user_id.to_owned(),
        admission_id: req.admission_id.to_owned(),
        session_id: req.session_id.to_owned(),
        incarnation: shadow.incarnation,
        effect_id: req.effect_id.to_owned(),
        operation_id: req.operation_id.to_owned(),
        intent_digest: req.intent_digest.to_owned(),
        policy_revision: req.policy_revision,
        pricing_revision: req.pricing_revision,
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
    }
}

macro_rules! insert_admission_tx {
    ($tx:expr, $adm:expr, $freeze_keys_json:expr) => {{
        sql::query(
            "INSERT INTO p10_admission_records \
             (owner_user_id,admission_id,session_id,incarnation,effect_id,operation_id,\
              intent_digest,policy_revision,pricing_revision,freeze_keys_json,\
              legacy_binding_digest,cohort,required_policy_schema,policy_digest,\
              derived_maximum_json,runtime_enrollment,execution_enrollment,supply_generation,\
              floor_digest,lease_epoch,decision,refusal_code,created_at_ms) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23)",
        )
        .bind(&$adm.owner_user_id)
        .bind(&$adm.admission_id)
        .bind(&$adm.session_id)
        .bind($adm.incarnation)
        .bind(&$adm.effect_id)
        .bind(&$adm.operation_id)
        .bind(&$adm.intent_digest)
        .bind($adm.policy_revision)
        .bind($adm.pricing_revision)
        .bind($freeze_keys_json)
        .bind(&$adm.legacy_binding_digest)
        .bind($adm.cohort.as_str())
        .bind($adm.required_policy_schema)
        .bind(&$adm.policy_digest)
        .bind(&$adm.derived_maximum_json)
        .bind(&$adm.runtime_enrollment)
        .bind(&$adm.execution_enrollment)
        .bind(&$adm.supply_generation)
        .bind(&$adm.floor_digest)
        .bind($adm.lease_epoch)
        .bind($adm.decision.as_str())
        .bind(&$adm.refusal_code)
        .bind($adm.now_ms)
        .execute(&mut *$tx)
        .await
        .context("INSERT p10_admission_records")?;
        let adm_row: AdmissionRow = sql::query_as(&format!(
            "SELECT {ADMISSION_COLS} FROM p10_admission_records \
             WHERE owner_user_id = $1 AND admission_id = $2"
        ))
        .bind(&$adm.owner_user_id)
        .bind(&$adm.admission_id)
        .fetch_one(&mut *$tx)
        .await?;
        adm_row.into_record()?
    }};
}

fn prepare_atomic_plan(
    req: &P10AtomicLegacyAdmissionRequest<'_>,
    shadow: &SessionShadowRecord,
) -> Result<(
    NewP10AdmissionRecord,
    Vec<NewP10Reservation>,
    super::super::policy_profiles::EffectivePolicy,
)> {
    verify_legacy_session_enrollments(
        req.runtime_enrollment,
        req.execution_enrollment,
        req.supply_generation,
        shadow,
    )?;
    let (cohort, required_policy_schema, policy_digest, derived_maximum) =
        derive_legacy_cohort_and_maximum(
            shadow,
            req.current_floors,
            req.recorded_pre_p7_legacy_maximum,
        )?;
    let legacy_binding_digest = compute_legacy_binding_digest(shadow)?;
    let derived_maximum_json =
        serde_json::to_string(&derived_maximum).context("serializing derived maximum")?;
    let clamped = build_clamped_reservations(req, &derived_maximum)?;
    let expected_adm = build_expected_admission(
        req,
        shadow,
        cohort,
        required_policy_schema,
        policy_digest,
        legacy_binding_digest,
        derived_maximum_json,
    );
    Ok((expected_adm, clamped, derived_maximum))
}

macro_rules! load_existing_admissions_tx {
    ($tx:expr, $adm:expr) => {
        sql::query_as::<_, AdmissionRow>(&format!(
            "SELECT {ADMISSION_COLS} FROM p10_admission_records \
             WHERE (owner_user_id = $1 AND admission_id = $2) \
                OR (owner_user_id = $1 AND session_id = $3 AND incarnation = $4 \
                    AND effect_id = $5 AND legacy_binding_digest = $6)"
        ))
        .bind(&$adm.owner_user_id)
        .bind(&$adm.admission_id)
        .bind(&$adm.session_id)
        .bind($adm.incarnation)
        .bind(&$adm.effect_id)
        .bind(&$adm.legacy_binding_digest)
        .fetch_all(&mut *$tx)
        .await?
    };
}

macro_rules! load_admission_reservations_tx {
    ($tx:expr, $owner:expr, $admission_id:expr) => {{
        let res_rows: Vec<ReservationRow> = sql::query_as(&format!(
            "SELECT {RESERVATION_COLS} FROM p10_reservation_ledger \
             WHERE owner_user_id = $1 AND admission_id = $2 \
             ORDER BY operation_id ASC, effect_id ASC, pool ASC, window_id ASC, kind ASC"
        ))
        .bind($owner)
        .bind($admission_id)
        .fetch_all(&mut *$tx)
        .await?;
        res_rows
            .into_iter()
            .map(ReservationRow::into_record)
            .collect::<Result<Vec<P10ReservationRecord>>>()?
    }};
}

impl Store {
    /// Atomically verify a legacy (pre-P7 or P7-required) session cohort and
    /// immutable binding, check freeze state under owner + shared freeze locks,
    /// clamp reservations to `derived_maximum`, and persist both the
    /// `p10_admission_records` row and all `p10_reservation_ledger` holds in
    /// one transaction. Identical replays return existing rows; changed inputs
    /// or budget exhaustion roll back cleanly with zero stranded rows.
    pub async fn p10_admit_legacy_and_hold(
        &self,
        req: &P10AtomicLegacyAdmissionRequest<'_>,
    ) -> Result<P10AtomicLegacyAdmissionOutcome> {
        validate_atomic_request(req)?;
        let freeze_pairs = collect_freeze_pairs(req.freeze_scopes, req.freeze_capabilities)?;
        let freeze_keys_json = encode_freeze_pairs(&freeze_pairs)?;
        let freeze_locks = freeze_lock_keys(&freeze_pairs);
        let owner_lock = format!("matrix:p10:ledger:{}", req.owner_user_id);

        let outcome = write_backend!(self, "p10_admission_ledger::atomic_admit", tx, is_pg, {
            pg_lock_key!(is_pg, tx, &owner_lock);
            pg_lock_shared_keys!(is_pg, tx, &freeze_locks);
            ensure_unfrozen_pairs_tx!(tx, &freeze_pairs);

            let shadow = read_shadow_session_tx!(tx, is_pg, req.owner_user_id, req.session_id)
                .context("legacy session not found")?;
            let (expected_adm, clamped, derived_maximum) = prepare_atomic_plan(req, &shadow)?;
            let batch = prepare_reservation_batch(req.owner_user_id, &clamped)?;
            let existing_rows = load_existing_admissions_tx!(tx, &expected_adm);
            if existing_rows.is_empty() {
                let admission = insert_admission_tx!(tx, &expected_adm, &freeze_keys_json);
                let mut reservations = Vec::with_capacity(batch.len());
                for (res_req, bound) in &batch {
                    let row = reserve_one_tx!(tx, res_req, *bound, &freeze_keys_json);
                    reservations.push(row.into_record()?);
                }
                P10AtomicLegacyAdmissionOutcome {
                    admission,
                    reservations,
                    derived_maximum,
                }
            } else {
                ensure!(
                    existing_rows.len() == 1,
                    "conflicting existing P10 admission rows"
                );
                let existing_adm = existing_rows
                    .into_iter()
                    .next()
                    .context("missing existing admission")?
                    .into_record()?;
                let existing_res = load_admission_reservations_tx!(
                    tx,
                    &expected_adm.owner_user_id,
                    &expected_adm.admission_id
                );
                verify_idempotent_replay(
                    &existing_adm,
                    &expected_adm,
                    &existing_res,
                    &batch,
                    &freeze_pairs,
                )?;
                P10AtomicLegacyAdmissionOutcome {
                    admission: existing_adm,
                    reservations: existing_res,
                    derived_maximum,
                }
            }
        });
        Ok(outcome)
    }
}
