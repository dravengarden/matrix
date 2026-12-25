//! Durable per-(owner, account, Machine) advisory renewal observations and
//! login-finalization watermarks for named native logins (e.g., Claude Code
//! OAuth refresh token time-limit expiry).
//!
//! Strictly monotonic by `(generation, observed_at_ms / cleared_at_ms)`:
//! - A stale generation that has already been superseded by a newer committed
//!   native login cannot write a renewal observation.
//! - A successful usage/reset check advances `cleared_at_ms` and sets
//!   `active = 0` without erasing the watermark, so older failures or
//!   reprojected snapshots arriving later can never resurrect renewal.
//! - `bind_native_login_identity` atomically deactivates older renewals and
//!   records `superseded_by_generation = new_generation` while keeping
//!   `finalized_generation < new_generation` until post-binding finalization
//!   (limiter backoff release & idle stale-worker hibernation) completes.

use super::{ProviderAccountId, Receipt, Result, StorageBackend, Store};
use crate::store::observed_sql as sql;
use crate::store::provider_accounts::registry_rows::RegistryRows as _;
use anyhow::ensure;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeLoginRenewal {
    pub generation: u64,
    pub request_id: String,
    pub reason: String,
    pub observed_at_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeLoginFinalizationState {
    pub needs_finalization: bool,
    pub had_superseded_renewal: bool,
}

fn renewal_target_is_current(
    values: &[String],
    account: &ProviderAccountId,
    machine: &str,
    generation: u64,
    request_id: &str,
) -> bool {
    let mut target_admitted = false;
    for value in values {
        let Ok(receipt) = serde_json::from_str::<Receipt>(value) else {
            continue;
        };
        if &receipt.input.account_id != account || receipt.input.machine_id != machine {
            continue;
        }
        let Some(receipt_gen) = receipt.native_generation else {
            continue;
        };
        let bound = !receipt.cancel_requested
            && receipt.dispatch_rejection.is_none()
            && receipt.native_logout.is_none()
            && receipt.native_binding_revision.is_some()
            && receipt.native_completion.is_some();
        if bound && receipt_gen > generation {
            return false;
        }
        if bound && receipt_gen == generation && receipt.request_id == request_id {
            target_admitted = true;
        }
    }
    target_admitted
}

impl Store {
    /// Read the current active advisory renewal observation for
    /// `(owner, account, machine)`.
    pub async fn native_login_renewal(
        &self,
        owner: &str,
        account: &ProviderAccountId,
        machine: &str,
    ) -> Result<Option<NativeLoginRenewal>> {
        if account.is_default() {
            return Ok(None);
        }
        let query = "SELECT generation, request_id, reason, observed_at_ms FROM provider_native_login_renewals WHERE owner_user_id=$1 AND account_id=$2 AND machine_id=$3 AND active != 0";
        let row: Option<(i64, String, String, i64)> = match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_as(query)
                    .bind(owner)
                    .bind(account.as_str())
                    .bind(machine)
                    .fetch_optional(&db.pool)
                    .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_as(query)
                    .bind(owner)
                    .bind(account.as_str())
                    .bind(machine)
                    .fetch_optional(&db.pool)
                    .await?
            }
        };
        let Some((generation, request_id, reason, observed_at_ms)) = row else {
            return Ok(None);
        };
        let Ok(generation) = u64::try_from(generation) else {
            return Ok(None);
        };
        if generation == 0 || request_id.is_empty() || reason.is_empty() {
            return Ok(None);
        }
        Ok(Some(NativeLoginRenewal {
            generation,
            request_id,
            reason,
            observed_at_ms,
        }))
    }

    /// Inspect durable post-binding finalization state for `new_generation` on
    /// `(owner, account, machine)`. Crash recovery checks this even when
    /// `receipt.native_binding_revision` is already set.
    pub async fn native_login_finalization_state(
        &self,
        owner: &str,
        account: &ProviderAccountId,
        machine: &str,
        new_generation: u64,
    ) -> Result<NativeLoginFinalizationState> {
        if account.is_default() || new_generation == 0 {
            return Ok(NativeLoginFinalizationState {
                needs_finalization: false,
                had_superseded_renewal: false,
            });
        }
        let gen_i64 = i64::try_from(new_generation)?;
        let query = "SELECT generation, finalized_generation FROM provider_native_login_renewals WHERE owner_user_id=$1 AND account_id=$2 AND machine_id=$3";
        let row: Option<(i64, i64)> = match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_as(query)
                    .bind(owner)
                    .bind(account.as_str())
                    .bind(machine)
                    .fetch_optional(&db.pool)
                    .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_as(query)
                    .bind(owner)
                    .bind(account.as_str())
                    .bind(machine)
                    .fetch_optional(&db.pool)
                    .await?
            }
        };
        let Some((renewal_gen, finalized_gen)) = row else {
            return Ok(NativeLoginFinalizationState {
                needs_finalization: true,
                had_superseded_renewal: false,
            });
        };
        Ok(NativeLoginFinalizationState {
            needs_finalization: finalized_gen < gen_i64,
            had_superseded_renewal: renewal_gen > 0 && renewal_gen < gen_i64,
        })
    }

    /// Transactionally record an advisory renewal observation for an admitted
    /// native login generation on `(owner, account, machine)`.
    ///
    /// Returns `Ok(true)` if the row was inserted or updated, `Ok(false)` if
    /// the observation was stale (superseded by a newer committed native login,
    /// superseded by a newer clear watermark, or an equal/newer observation
    /// already recorded).
    #[allow(clippy::too_many_arguments)]
    pub async fn record_native_login_renewal(
        &self,
        owner: &str,
        account: &ProviderAccountId,
        machine: &str,
        generation: u64,
        request_id: &str,
        reason: &str,
        observed_at_ms: i64,
    ) -> Result<bool> {
        ensure!(!account.is_default(), "named_account_required");
        ensure!(generation > 0, "invalid_native_generation");
        ensure!(
            !request_id.is_empty() && !reason.is_empty(),
            "invalid_renewal_observation"
        );
        let gen_i64 = i64::try_from(generation)?;
        macro_rules! record {
            ($db:expr) => {{
                let mut tx = sql::begin(&$db.pool).await?;
                let locked = sqlite_observe::query_origin("provider_accounts::renewals", tx.lock_registry(owner)).await?;
                if !locked {
                    sql::rollback(tx).await?;
                    return Ok(false);
                }
                let latest: Option<i64> = sql::query_scalar(
                    "SELECT generation FROM provider_native_generations WHERE owner_user_id=$1 AND account_id=$2 AND machine_id=$3",
                )
                .bind(owner)
                .bind(account.as_str())
                .bind(machine)
                .fetch_optional(&mut *tx)
                .await?;
                let Some(latest) = latest.and_then(|v| u64::try_from(v).ok()) else {
                    sql::rollback(tx).await?;
                    return Ok(false);
                };
                if generation > latest {
                    sql::rollback(tx).await?;
                    return Ok(false);
                }
                let values: Vec<String> = sql::query_scalar(
                    "SELECT value FROM provider_login_operations WHERE owner_user_id=$1",
                )
                .bind(owner)
                .fetch_all(&mut *tx)
                .await?;
                if !renewal_target_is_current(&values, account, machine, generation, request_id) {
                    sql::rollback(tx).await?;
                    return Ok(false);
                }
                let existing: Option<(i64, i64, i64, i64)> = sql::query_as(
                    "SELECT generation, observed_at_ms, cleared_at_ms, superseded_by_generation FROM provider_native_login_renewals WHERE owner_user_id=$1 AND account_id=$2 AND machine_id=$3",
                )
                .bind(owner)
                .bind(account.as_str())
                .bind(machine)
                .fetch_optional(&mut *tx)
                .await?;
                if let Some((existing_gen, existing_ts, cleared_ts, superseded_by)) = existing
                    && (superseded_by > gen_i64
                        || existing_gen > gen_i64
                        || (existing_gen == gen_i64
                            && (existing_ts >= observed_at_ms || cleared_ts >= observed_at_ms)))
                {
                    sql::rollback(tx).await?;
                    return Ok(false);
                }
                sql::query(
                    "INSERT INTO provider_native_login_renewals(owner_user_id, account_id, machine_id, generation, request_id, reason, observed_at_ms, active, cleared_at_ms, superseded_by_generation, finalized_generation) \
                     VALUES ($1,$2,$3,$4,$5,$6,$7,1,0,0,0) \
                     ON CONFLICT(owner_user_id, account_id, machine_id) DO UPDATE SET \
                       generation=excluded.generation, \
                       request_id=excluded.request_id, \
                       reason=excluded.reason, \
                       observed_at_ms=excluded.observed_at_ms, \
                       active=1, \
                       cleared_at_ms=CASE WHEN provider_native_login_renewals.generation < excluded.generation THEN 0 ELSE provider_native_login_renewals.cleared_at_ms END",
                )
                .bind(owner)
                .bind(account.as_str())
                .bind(machine)
                .bind(gen_i64)
                .bind(request_id)
                .bind(reason)
                .bind(observed_at_ms)
                .execute(&mut *tx)
                .await?;
                sql::commit(tx).await?;
                Ok(true)
            }};
        }
        match &self.backend {
            StorageBackend::Postgres(db) => record!(db),
            StorageBackend::Sqlite(db) => record!(db),
        }
    }

    /// Clear an active renewal observation and advance the monotonic clear
    /// watermark (`cleared_at_ms`) when a verified usage/reset attempt
    /// succeeded on `generation` and started strictly after `observed_at_ms`
    /// (or on a strictly newer generation).
    pub async fn clear_native_login_renewal(
        &self,
        owner: &str,
        account: &ProviderAccountId,
        machine: &str,
        generation: u64,
        attempt_started_at_ms: i64,
    ) -> Result<bool> {
        if account.is_default() || generation == 0 {
            return Ok(false);
        }
        let gen_i64 = i64::try_from(generation)?;
        let query = "UPDATE provider_native_login_renewals \
                     SET active = 0, \
                         cleared_at_ms = CASE WHEN generation = $4 AND cleared_at_ms < $5 THEN $5 ELSE cleared_at_ms END \
                     WHERE owner_user_id=$1 AND account_id=$2 AND machine_id=$3 \
                       AND active != 0 \
                       AND (generation < $4 OR (generation = $4 AND observed_at_ms < $5))";
        let affected = match &self.backend {
            StorageBackend::Postgres(db) => sql::query(query)
                .bind(owner)
                .bind(account.as_str())
                .bind(machine)
                .bind(gen_i64)
                .bind(attempt_started_at_ms)
                .execute(&db.pool)
                .await?
                .rows_affected(),
            StorageBackend::Sqlite(db) => sql::query(query)
                .bind(owner)
                .bind(account.as_str())
                .bind(machine)
                .bind(gen_i64)
                .bind(attempt_started_at_ms)
                .execute(&db.pool)
                .await?
                .rows_affected(),
        };
        Ok(affected > 0)
    }

    /// Deactivate any renewal strictly older than `new_generation` and record
    /// `finalized_generation = MAX(finalized_generation, new_generation)` once
    /// post-binding finalization (backoff release & idle worker hibernation)
    /// has settled.
    pub async fn mark_native_login_finalized(
        &self,
        owner: &str,
        account: &ProviderAccountId,
        machine: &str,
        new_generation: u64,
    ) -> Result<bool> {
        if account.is_default() || new_generation == 0 {
            return Ok(false);
        }
        let gen_i64 = i64::try_from(new_generation)?;
        let query = "INSERT INTO provider_native_login_renewals(owner_user_id, account_id, machine_id, generation, request_id, reason, observed_at_ms, active, cleared_at_ms, superseded_by_generation, finalized_generation) \
                     VALUES ($1,$2,$3,0,'','',0,0,0,$4,$4) \
                     ON CONFLICT(owner_user_id, account_id, machine_id) DO UPDATE SET \
                       active = CASE WHEN provider_native_login_renewals.generation < excluded.finalized_generation THEN 0 ELSE provider_native_login_renewals.active END, \
                       superseded_by_generation = CASE WHEN provider_native_login_renewals.superseded_by_generation < excluded.finalized_generation THEN excluded.finalized_generation ELSE provider_native_login_renewals.superseded_by_generation END, \
                       finalized_generation = CASE WHEN provider_native_login_renewals.finalized_generation < excluded.finalized_generation THEN excluded.finalized_generation ELSE provider_native_login_renewals.finalized_generation END";
        let affected = match &self.backend {
            StorageBackend::Postgres(db) => sql::query(query)
                .bind(owner)
                .bind(account.as_str())
                .bind(machine)
                .bind(gen_i64)
                .execute(&db.pool)
                .await?
                .rows_affected(),
            StorageBackend::Sqlite(db) => sql::query(query)
                .bind(owner)
                .bind(account.as_str())
                .bind(machine)
                .bind(gen_i64)
                .execute(&db.pool)
                .await?
                .rows_affected(),
        };
        Ok(affected > 0)
    }

    /// Back-compat alias used by tests: deactivate older renewals and mark
    /// `new_generation` finalized.
    pub async fn supersede_native_login_renewals(
        &self,
        owner: &str,
        account: &ProviderAccountId,
        machine: &str,
        new_generation: u64,
    ) -> Result<bool> {
        self.mark_native_login_finalized(owner, account, machine, new_generation)
            .await
    }
}
