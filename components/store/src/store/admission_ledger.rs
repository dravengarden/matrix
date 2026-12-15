//! Durable P10-B admission freezes, legacy-linked P10 admission records,
//! atomic worst-case budget reservation & receipt ledger, and Class B rollback
//! assessment across PostgreSQL and SQLite (`chg-m084ea`, `req-v2a101`..`req-v2a107`).

use super::{StorageBackend, Store, observed_sql as sql};
use anyhow::{Context as _, Result, ensure};
use std::collections::BTreeSet;

macro_rules! read_backend {
    ($store:expr, $db:ident, $body:expr) => {
        match &$store.backend {
            StorageBackend::Postgres($db) => $body,
            StorageBackend::Sqlite($db) => $body,
        }
    };
}

macro_rules! read_snapshot_backend {
    ($store:expr, $tx:ident, $body:block) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => {
                let mut $tx = sql::begin(&db.pool).await?;
                sql::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
                    .execute(&mut *$tx)
                    .await
                    .context("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")?;
                let out = { $body };
                sql::commit($tx).await?;
                out
            }
            StorageBackend::Sqlite(db) => {
                let mut $tx = sql::begin(&db.pool).await?;
                let out = { $body };
                sql::commit($tx).await?;
                out
            }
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

macro_rules! pg_lock_shared_keys {
    ($is_pg:expr, $tx:expr, $keys:expr) => {
        if $is_pg {
            for key in $keys {
                sql::query("SELECT pg_advisory_xact_lock_shared(hashtextextended($1, 0))")
                    .bind(key)
                    .execute(&mut *$tx)
                    .await?;
            }
        }
    };
}

macro_rules! ensure_unfrozen_pairs_tx {
    ($tx:expr, $pairs:expr) => {
        for (scope, cap) in $pairs {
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
    };
}

macro_rules! reserve_one_tx {
    ($tx:expr, $req:expr, $bound:expr, $freeze_keys_json:expr) => {{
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
              charged_amount, state, dispatched, receipt_ref, admission_id, freeze_keys_json, \
              created_at_ms, updated_at_ms) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,NULL,'prepared',FALSE,NULL,$13,$14,$15,$15)",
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
        .bind($freeze_keys_json)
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

mod atomic;
mod types;

pub use types::*;

use types::{
    ADMISSION_COLS, AdmissionRow, FREEZE_COLS, FreezeRow, RESERVATION_COLS, RESERVATION_WHERE,
    ReservationRow, collect_freeze_pairs, decode_freeze_pairs, encode_freeze_pairs,
    freeze_lock_keys, is_lower_hex64, next_reservation_state, prepare_reservation_batch,
    valid_text, validate_admission_input, verify_legacy_session_cohort,
};

struct DowngradeSnapshot {
    freezes: Vec<P10AdmissionFreezeRecord>,
    preserved_admission_rows: i64,
    preserved_reservation_rows: i64,
    preserved_uncertain_holds: i64,
    undrained_in_flight: i64,
    affected_freeze_pairs: BTreeSet<(String, String)>,
}

fn evaluate_downgrade_snapshot(
    snap: &DowngradeSnapshot,
    target: &TargetReaderCapabilities,
) -> ClassBDowngradeAssessment {
    let preserved_freeze_rows = i64::try_from(snap.freezes.len()).unwrap_or(i64::MAX);
    let required_min_reader_schema = snap
        .freezes
        .iter()
        .map(|r| r.min_reader_schema)
        .max()
        .unwrap_or(1);
    let mut refusals = BTreeSet::new();
    let frozen_pairs: BTreeSet<(String, String)> = snap
        .freezes
        .iter()
        .filter(|r| r.state == P10FreezeState::Frozen && !r.enforcement_enabled)
        .map(|r| (r.scope.clone(), r.capability.clone()))
        .collect();
    let any_open_or_enabled = snap
        .freezes
        .iter()
        .any(|r| r.state != P10FreezeState::Frozen || r.enforcement_enabled);
    let missing_affected = snap
        .affected_freeze_pairs
        .iter()
        .any(|pair| !frozen_pairs.contains(pair));
    if snap.freezes.is_empty() || any_open_or_enabled || missing_affected {
        refusals.insert(ClassBDowngradeRefusal::FreezeNotPersisted);
    }
    if snap.undrained_in_flight > 0 || snap.freezes.iter().any(|r| !r.in_flight_drained) {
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
    ClassBDowngradeAssessment {
        allowed: refusals.is_empty(),
        refusals,
        preserved_freeze_rows,
        preserved_admission_rows: snap.preserved_admission_rows,
        preserved_reservation_rows: snap.preserved_reservation_rows,
        preserved_uncertain_holds: snap.preserved_uncertain_holds,
        required_min_reader_schema,
    }
}

impl Store {
    /// Persist or refresh a restart-safe admission freeze for `(scope, capability)`.
    /// New or re-frozen rows set `enforcement_enabled = FALSE` (default-off live cutover).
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
            if req.in_flight_drained {
                let in_flight: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM p10_reservation_ledger \
                     WHERE state IN ('prepared', 'dispatched')",
                )
                .fetch_one(&mut *tx)
                .await?;
                ensure!(
                    in_flight == 0,
                    "cannot mark freeze drained while {in_flight} prepared/dispatched reservations remain"
                );
            }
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
                    "UPDATE p10_admission_freezes SET state='frozen', enforcement_enabled=FALSE, \
                     reason=$3, freeze_epoch=$4, frozen_at_ms=$5, updated_at_ms=$5, \
                     unfrozen_at_ms=NULL, queued_intent_preserved=TRUE, in_flight_drained=$6, \
                     min_reader_schema=$7 WHERE scope=$1 AND capability=$2",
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

    /// Record that in-flight effects for a frozen `(scope, capability)` have drained,
    /// refusing while any `prepared` or `dispatched` reservation remains.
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
            let in_flight: i64 = sql::query_scalar(
                "SELECT COUNT(*) FROM p10_reservation_ledger \
                 WHERE state IN ('prepared', 'dispatched')",
            )
            .fetch_one(&mut *tx)
            .await?;
            ensure!(
                in_flight == 0,
                "cannot mark freeze drained while {in_flight} prepared/dispatched reservations remain"
            );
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
        let pairs = collect_freeze_pairs(scopes, capabilities)?;
        for (scope, cap) in &pairs {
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

    /// Persist a non-admitted (`denied` / `deferred`) P10 admission audit record
    /// without mutating `sessions` or `session_agents`. `admitted` effects MUST
    /// be recorded atomically with reservations via [`Self::p10_admit_legacy_and_hold`].
    pub async fn p10_append_admission(
        &self,
        req: &NewP10AdmissionRecord,
    ) -> Result<P10AdmissionRecord> {
        ensure!(
            req.decision != P10AdmissionDecision::Admitted,
            "admitted effects must be recorded atomically with reservations via p10_admit_legacy_and_hold"
        );
        validate_admission_input(req)?;
        let freeze_pairs = collect_freeze_pairs(&req.freeze_scopes, &req.freeze_capabilities)?;
        let freeze_keys_json = encode_freeze_pairs(&freeze_pairs)?;
        let freeze_locks = freeze_lock_keys(&freeze_pairs);
        let lock_key = format!("matrix:p10:ledger:{}", req.owner_user_id);
        let row: AdmissionRow = write_backend!(self, "p10_admission_ledger::record", tx, is_pg, {
            pg_lock_key!(is_pg, tx, &lock_key);
            pg_lock_shared_keys!(is_pg, tx, &freeze_locks);
            ensure_unfrozen_pairs_tx!(tx, &freeze_pairs);
            if req.verify_legacy_session {
                let shadow =
                    atomic::read_shadow_session_tx!(tx, is_pg, &req.owner_user_id, &req.session_id)
                        .context("legacy session not found")?;
                verify_legacy_session_cohort(req, &shadow)?;
            }
            sql::query(
                "INSERT INTO p10_admission_records \
                 (owner_user_id,admission_id,session_id,incarnation,effect_id,operation_id,\
                  intent_digest,policy_revision,pricing_revision,freeze_keys_json,\
                  legacy_binding_digest,cohort,required_policy_schema,policy_digest,\
                  derived_maximum_json,runtime_enrollment,execution_enrollment,supply_generation,\
                  floor_digest,lease_epoch,decision,refusal_code,created_at_ms) \
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23)",
            )
            .bind(&req.owner_user_id)
            .bind(&req.admission_id)
            .bind(&req.session_id)
            .bind(req.incarnation)
            .bind(&req.effect_id)
            .bind(&req.operation_id)
            .bind(&req.intent_digest)
            .bind(req.policy_revision)
            .bind(req.pricing_revision)
            .bind(&freeze_keys_json)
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

    /// Atomically reserve one worst-case budget bound in `p10_reservation_ledger`,
    /// requiring explicit non-empty freeze scopes and capabilities.
    pub async fn p10_hold_bound(
        &self,
        freeze_scopes: &[&str],
        freeze_capabilities: &[&str],
        req: &NewP10Reservation,
    ) -> Result<P10ReservationRecord> {
        let mut rows = self
            .p10_hold_bounds(
                &req.owner_user_id,
                freeze_scopes,
                freeze_capabilities,
                std::slice::from_ref(req),
            )
            .await?;
        rows.pop().context("missing reserved row")
    }

    /// Atomically reserve worst-case budget bounds for one owner inside one
    /// serializable transaction (`SET LOCAL synchronous_commit = on` + per-owner
    /// `pg_advisory_xact_lock` + sorted shared freeze locks on PostgreSQL;
    /// `BEGIN IMMEDIATE` on SQLite).
    pub async fn p10_hold_bounds(
        &self,
        owner_user_id: &str,
        freeze_scopes: &[&str],
        freeze_capabilities: &[&str],
        reqs: &[NewP10Reservation],
    ) -> Result<Vec<P10ReservationRecord>> {
        let freeze_pairs = collect_freeze_pairs(freeze_scopes, freeze_capabilities)?;
        let freeze_keys_json = encode_freeze_pairs(&freeze_pairs)?;
        let freeze_locks = freeze_lock_keys(&freeze_pairs);
        let ordered = prepare_reservation_batch(owner_user_id, reqs)?;
        let lock_key = format!("matrix:p10:ledger:{owner_user_id}");
        let rows: Vec<ReservationRow> =
            write_backend!(self, "p10_admission_ledger::reserve", tx, is_pg, {
                pg_lock_key!(is_pg, tx, &lock_key);
                pg_lock_shared_keys!(is_pg, tx, &freeze_locks);
                ensure_unfrozen_pairs_tx!(tx, &freeze_pairs);
                let mut out = Vec::with_capacity(ordered.len());
                for (req, bound) in &ordered {
                    out.push(reserve_one_tx!(tx, req, *bound, &freeze_keys_json));
                }
                out
            });
        rows.into_iter().map(ReservationRow::into_record).collect()
    }

    /// Transition an existing reservation ledger row through its fenced receipt lifecycle.
    /// `MarkDispatched` is permitted ONLY from `Prepared` and rechecks persisted
    /// freeze scopes/capabilities under shared advisory locks.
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
                if matches!(transition, P10ReservationTransition::MarkDispatched) {
                    let freeze_locks = freeze_lock_keys(&existing.freeze_keys);
                    pg_lock_shared_keys!(is_pg, tx, &freeze_locks);
                    ensure_unfrozen_pairs_tx!(tx, &existing.freeze_keys);
                }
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

    /// Load all reservation ledger rows for an `(owner_user_id, operation_id)` pair
    /// across all attempt-scoped `effect_id`s, ordered oldest-first.
    pub async fn list_p10_reservations_for_operation(
        &self,
        owner_user_id: &str,
        operation_id: &str,
    ) -> Result<Vec<P10ReservationRecord>> {
        ensure!(
            valid_text(owner_user_id) && valid_text(operation_id),
            "invalid reservation operation query"
        );
        let q = format!(
            "SELECT {RESERVATION_COLS} FROM p10_reservation_ledger \
             WHERE owner_user_id = $1 AND operation_id = $2 \
             ORDER BY created_at_ms ASC, effect_id ASC"
        );
        let rows: Vec<ReservationRow> = read_backend!(
            self,
            db,
            sql::query_as(&q)
                .bind(owner_user_id)
                .bind(operation_id)
                .fetch_all(&db.pool)
                .await?
        );
        rows.into_iter().map(ReservationRow::into_record).collect()
    }

    /// List open (`prepared` or `dispatched`) reservations whose `pool` starts
    /// with `pool_prefix` for startup crash/orphan reconciliation.
    pub async fn list_p10_open_reservations_by_pool_prefix(
        &self,
        pool_prefix: &str,
    ) -> Result<Vec<P10ReservationRecord>> {
        ensure!(valid_text(pool_prefix), "invalid reservation pool prefix");
        let pattern = format!("{pool_prefix}%");
        let q = format!(
            "SELECT {RESERVATION_COLS} FROM p10_reservation_ledger \
             WHERE pool LIKE $1 AND state IN ('prepared', 'dispatched') \
             ORDER BY created_at_ms ASC"
        );
        let rows: Vec<ReservationRow> = read_backend!(
            self,
            db,
            sql::query_as(&q).bind(&pattern).fetch_all(&db.pool).await?
        );
        rows.into_iter().map(ReservationRow::into_record).collect()
    }

    /// Check whether a durable `sessions` row exists for `(session_id, owner_user_id)`.
    pub async fn p10_session_exists_for_owner(
        &self,
        session_id: &str,
        owner_user_id: &str,
    ) -> Result<bool> {
        const SQL: &str = "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = $1 \
             AND (($2 = 'local' AND owner_user_id IS NULL) OR owner_user_id = $2))";
        let exists: bool = read_backend!(
            self,
            db,
            sql::query_scalar(SQL)
                .bind(session_id)
                .bind(owner_user_id)
                .fetch_one(&db.pool)
                .await?
        );
        Ok(exists)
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

    /// Evaluate Class B rollback readiness against a single consistent snapshot
    /// of durable store state.
    pub async fn evaluate_class_b_downgrade(
        &self,
        target: &TargetReaderCapabilities,
    ) -> Result<ClassBDowngradeAssessment> {
        let snap = read_snapshot_backend!(self, tx, {
            let freeze_rows: Vec<FreezeRow> = sql::query_as(&format!(
                "SELECT {FREEZE_COLS} FROM p10_admission_freezes \
                 ORDER BY scope ASC, capability ASC"
            ))
            .fetch_all(&mut *tx)
            .await?;
            let freezes = freeze_rows
                .into_iter()
                .map(FreezeRow::into_record)
                .collect::<Result<Vec<_>>>()?;
            let preserved_admission_rows: i64 =
                sql::query_scalar("SELECT COUNT(*) FROM p10_admission_records")
                    .fetch_one(&mut *tx)
                    .await?;
            let preserved_reservation_rows: i64 =
                sql::query_scalar("SELECT COUNT(*) FROM p10_reservation_ledger")
                    .fetch_one(&mut *tx)
                    .await?;
            let preserved_uncertain_holds: i64 = sql::query_scalar(
                "SELECT COUNT(*) FROM p10_reservation_ledger WHERE state = 'unknown'",
            )
            .fetch_one(&mut *tx)
            .await?;
            let undrained_in_flight: i64 = sql::query_scalar(
                "SELECT COUNT(*) FROM p10_reservation_ledger \
                 WHERE state IN ('prepared', 'dispatched')",
            )
            .fetch_one(&mut *tx)
            .await?;
            let res_keys: Vec<String> =
                sql::query_scalar("SELECT DISTINCT freeze_keys_json FROM p10_reservation_ledger")
                    .fetch_all(&mut *tx)
                    .await?;
            let adm_keys: Vec<String> = sql::query_scalar(
                "SELECT DISTINCT freeze_keys_json FROM p10_admission_records \
                 WHERE decision = 'admitted'",
            )
            .fetch_all(&mut *tx)
            .await?;
            let mut affected_freeze_pairs = BTreeSet::new();
            for raw in res_keys.into_iter().chain(adm_keys) {
                for pair in decode_freeze_pairs(&raw)? {
                    affected_freeze_pairs.insert(pair);
                }
            }
            DowngradeSnapshot {
                freezes,
                preserved_admission_rows,
                preserved_reservation_rows,
                preserved_uncertain_holds,
                undrained_in_flight,
                affected_freeze_pairs,
            }
        });
        Ok(evaluate_downgrade_snapshot(&snap, target))
    }
}
