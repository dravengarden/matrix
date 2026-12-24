//! The clients that are connected, in SQLite.

use crate::store::sqlite::SqliteStorage;
use crate::store::*;

#[derive(sqlx::FromRow)]
struct SqliteActiveClientLeaseRow {
    client_id: String,
    user_id: Option<String>,
    principal_class: String,
    session_id: Option<String>,
    client_kind: String,
    fencing_token: i64,
    acquired_at_ms: i64,
    heartbeat_at_ms: i64,
    expires_at_ms: i64,
}

impl SqliteActiveClientLeaseRow {
    fn into_lease(self) -> ActiveClientLease {
        ActiveClientLease {
            client_id: self.client_id,
            user_id: self.user_id,
            principal_class: self.principal_class,
            session_id: self.session_id,
            client_kind: self.client_kind,
            fencing_token: self.fencing_token,
            acquired_at_ms: self.acquired_at_ms,
            heartbeat_at_ms: self.heartbeat_at_ms,
            expires_at_ms: self.expires_at_ms,
        }
    }
}

pub(in crate::store) async fn revoke_active_client_session_sqlite(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: &str,
    reason: &str,
    revoked_at_ms: i64,
) -> Result<()> {
    sql::query(
        "UPDATE active_client_leases SET revoked_at_ms = ?3, revoke_reason = ?2 \
         WHERE session_id = ?1 AND revoked_at_ms IS NULL",
    )
    .bind(session_id)
    .bind(reason)
    .bind(revoked_at_ms)
    .execute(&mut **transaction)
    .await
    .context("REVOKE SQLite active-client leases for session")?;
    sql::query("DELETE FROM capacity_waiters WHERE session_id = ?1")
        .bind(session_id)
        .execute(&mut **transaction)
        .await
        .context("DELETE SQLite capacity waiter for session")?;
    Ok(())
}

impl SqliteStorage {
    #[allow(clippy::too_many_lines)] // one serialized fairness, reservation, and lease transaction
    pub(in crate::store) async fn claim_active_client(
        &self,
        claim: &ActiveClientClaim,
    ) -> Result<ActiveClientAdmission> {
        validate_active_client_claim(claim)?;
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite active-client admission")?;
        // This first write acquires SQLite's database-wide writer lock before
        // any capacity counts are read, giving the same serial admission
        // invariant as PostgreSQL's advisory transaction lock.
        sql::query(
            "UPDATE active_client_leases SET revoked_at_ms = ?1, \
             revoke_reason = 'lease_expired' WHERE revoked_at_ms IS NULL \
             AND expires_at_ms <= ?1",
        )
        .bind(claim.now_ms)
        .execute(&mut *transaction)
        .await
        .context("REVOKE expired SQLite active-client leases")?;
        sql::query(
            "DELETE FROM capacity_waiters WHERE expires_at_ms <= ?1 OR \
             (reserved_until_ms IS NOT NULL AND reserved_until_ms <= ?1)",
        )
        .bind(claim.now_ms)
        .execute(&mut *transaction)
        .await
        .context("DELETE expired SQLite active-client waiters")?;

        let existing = sql::query_as::<_, SqliteActiveClientLeaseRow>(
            "SELECT client_id, user_id, principal_class, session_id, client_kind, \
             fencing_token, acquired_at_ms, heartbeat_at_ms, expires_at_ms \
             FROM active_client_leases WHERE client_id = ?1 AND revoked_at_ms IS NULL \
             AND expires_at_ms > ?2",
        )
        .bind(&claim.client_id)
        .bind(claim.now_ms)
        .fetch_optional(&mut *transaction)
        .await
        .context("SELECT existing SQLite active-client lease")?;
        if let Some(existing) = existing {
            anyhow::ensure!(
                existing.user_id == claim.user_id
                    && existing.principal_class == claim.principal_class
                    && existing.session_id == claim.session_id,
                "active-client identity changed while its lease is live"
            );
            let lease = sql::query_as::<_, SqliteActiveClientLeaseRow>(
                "UPDATE active_client_leases SET heartbeat_at_ms = ?3, \
                 expires_at_ms = ?3 + ?4, client_kind = ?5 WHERE client_id = ?1 \
                 AND fencing_token = ?2 RETURNING client_id, user_id, principal_class, \
                 session_id, client_kind, fencing_token, acquired_at_ms, heartbeat_at_ms, \
                 expires_at_ms",
            )
            .bind(&claim.client_id)
            .bind(existing.fencing_token)
            .bind(claim.now_ms)
            .bind(claim.lease_ms)
            .bind(&claim.client_kind)
            .fetch_one(&mut *transaction)
            .await
            .context("RENEW SQLite active-client lease")?
            .into_lease();
            sql::query("DELETE FROM capacity_waiters WHERE client_id = ?1")
                .bind(&claim.client_id)
                .execute(&mut *transaction)
                .await
                .context("DELETE SQLite waiter for renewed client")?;
            let counts = sql::query_as::<_, (i64, i64, i64)>(
                "SELECT COUNT(CASE WHEN principal_class = 'human' AND user_id IS ?1 \
                 THEN 1 END), COUNT(CASE WHEN principal_class = 'human' THEN 1 END), \
                 COUNT(CASE WHEN principal_class = 'automation' THEN 1 END) \
                 FROM active_client_leases WHERE revoked_at_ms IS NULL AND expires_at_ms > ?2",
            )
            .bind(claim.user_id.as_deref())
            .bind(claim.now_ms)
            .fetch_one(&mut *transaction)
            .await
            .context("COUNT SQLite active clients after renewal")?;
            let capacity = active_client_capacity(counts, claim);
            let observed_overflow = match claim.principal_class.as_str() {
                "human" => {
                    capacity.active_for_user > capacity.per_user_limit
                        || capacity.active_for_service > capacity.service_limit
                }
                "automation" => capacity.active_automation > capacity.automation_limit,
                _ => false,
            };
            sql::commit(transaction)
                .await
                .context("COMMIT SQLite active-client renewal")?;
            return Ok(ActiveClientAdmission::Granted {
                lease,
                capacity,
                observed_overflow,
            });
        }

        let counts = sql::query_as::<_, (i64, i64, i64)>(
            "SELECT COUNT(CASE WHEN principal_class = 'human' AND user_id IS ?1 THEN 1 END), \
             COUNT(CASE WHEN principal_class = 'human' THEN 1 END), \
             COUNT(CASE WHEN principal_class = 'automation' THEN 1 END) \
             FROM active_client_leases WHERE revoked_at_ms IS NULL AND expires_at_ms > ?2",
        )
        .bind(claim.user_id.as_deref())
        .bind(claim.now_ms)
        .fetch_one(&mut *transaction)
        .await
        .context("COUNT SQLite active clients before admission")?;
        let capacity = active_client_capacity(counts, claim);
        let has_capacity = active_client_has_capacity(&capacity, &claim.principal_class);
        let waiter_expires_at_ms = claim
            .now_ms
            .saturating_add(claim.lease_ms.saturating_mul(3).max(300_000));
        if claim.enforce && claim.principal_class != "system" {
            let waiter_id = format!(
                "wait-{}",
                crate::digest::hex_sha256(claim.client_id.as_bytes())
            );
            sql::query(
                "INSERT INTO capacity_waiters (waiter_id, client_id, user_id, principal_class, \
                 session_id, client_kind, requested_at_ms, expires_at_ms, reserved_until_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL) ON CONFLICT(client_id) \
                 DO UPDATE SET user_id = excluded.user_id, principal_class = \
                 excluded.principal_class, session_id = excluded.session_id, client_kind = \
                 excluded.client_kind, expires_at_ms = excluded.expires_at_ms",
            )
            .bind(waiter_id)
            .bind(&claim.client_id)
            .bind(claim.user_id.as_deref())
            .bind(&claim.principal_class)
            .bind(claim.session_id.as_deref())
            .bind(&claim.client_kind)
            .bind(claim.now_ms)
            .bind(waiter_expires_at_ms)
            .execute(&mut *transaction)
            .await
            .context("UPSERT SQLite active-client waiter")?;
            let ordered = sql::query_scalar::<_, String>(
                "SELECT client_id FROM (SELECT client_id, requested_at_ms, waiter_id, \
                 ROW_NUMBER() OVER (PARTITION BY COALESCE(user_id, client_id) \
                 ORDER BY requested_at_ms, waiter_id) AS lane_position FROM capacity_waiters \
                 WHERE principal_class = ?1 AND expires_at_ms > ?2) ranked \
                 ORDER BY lane_position, requested_at_ms, waiter_id",
            )
            .bind(&claim.principal_class)
            .bind(claim.now_ms)
            .fetch_all(&mut *transaction)
            .await
            .context("ORDER SQLite active-client waiters")?;
            let first_eligible = sql::query_scalar::<_, String>(
                "SELECT client_id FROM (SELECT waiters.client_id, waiters.requested_at_ms, \
                 waiters.waiter_id, ROW_NUMBER() OVER (PARTITION BY \
                 COALESCE(waiters.user_id, waiters.client_id) ORDER BY waiters.requested_at_ms, \
                 waiters.waiter_id) AS lane_position FROM capacity_waiters AS waiters WHERE \
                 waiters.principal_class = ?1 AND waiters.expires_at_ms > ?2 AND \
                 (?1 <> 'human' OR (SELECT COUNT(*) FROM active_client_leases AS leases WHERE \
                 leases.principal_class = 'human' AND leases.user_id IS waiters.user_id AND \
                 leases.revoked_at_ms IS NULL AND leases.expires_at_ms > ?2) < ?3)) ranked \
                 ORDER BY lane_position, requested_at_ms, waiter_id LIMIT 1",
            )
            .bind(&claim.principal_class)
            .bind(claim.now_ms)
            .bind(i64::from(claim.per_user_limit))
            .fetch_optional(&mut *transaction)
            .await
            .context("SELECT first eligible SQLite active-client waiter")?;
            let position = ordered
                .iter()
                .position(|client_id| client_id == &claim.client_id)
                .map_or(u32::MAX, |position| {
                    u32::try_from(position + 1).unwrap_or(u32::MAX)
                });
            if !has_capacity || first_eligible.as_deref() != Some(claim.client_id.as_str()) {
                sql::commit(transaction)
                    .await
                    .context("COMMIT SQLite active-client waiter")?;
                return Ok(ActiveClientAdmission::Waiting {
                    position,
                    retry_after_ms: claim.reservation_ms,
                    capacity,
                });
            }
        }

        sql::query("DELETE FROM capacity_waiters WHERE client_id = ?1")
            .bind(&claim.client_id)
            .execute(&mut *transaction)
            .await
            .context("DELETE admitted SQLite active-client waiter")?;
        let lease = sql::query_as::<_, SqliteActiveClientLeaseRow>(
            "INSERT INTO active_client_leases (client_id, user_id, principal_class, session_id, \
             client_kind, fencing_token, acquired_at_ms, heartbeat_at_ms, expires_at_ms, \
             revoked_at_ms, revoke_reason) VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6, ?6, \
             ?6 + ?7, NULL, NULL) ON CONFLICT(client_id) DO UPDATE SET user_id = \
             excluded.user_id, principal_class = excluded.principal_class, session_id = \
             excluded.session_id, client_kind = excluded.client_kind, fencing_token = \
             active_client_leases.fencing_token + 1, acquired_at_ms = excluded.acquired_at_ms, \
             heartbeat_at_ms = excluded.heartbeat_at_ms, expires_at_ms = excluded.expires_at_ms, \
             revoked_at_ms = NULL, revoke_reason = NULL RETURNING client_id, user_id, \
             principal_class, session_id, client_kind, fencing_token, acquired_at_ms, \
             heartbeat_at_ms, expires_at_ms",
        )
        .bind(&claim.client_id)
        .bind(claim.user_id.as_deref())
        .bind(&claim.principal_class)
        .bind(claim.session_id.as_deref())
        .bind(&claim.client_kind)
        .bind(claim.now_ms)
        .bind(claim.lease_ms)
        .fetch_one(&mut *transaction)
        .await
        .context("UPSERT admitted SQLite active-client lease")?
        .into_lease();
        let final_counts = sql::query_as::<_, (i64, i64, i64)>(
            "SELECT COUNT(CASE WHEN principal_class = 'human' AND user_id IS ?1 THEN 1 END), \
             COUNT(CASE WHEN principal_class = 'human' THEN 1 END), \
             COUNT(CASE WHEN principal_class = 'automation' THEN 1 END) \
             FROM active_client_leases WHERE revoked_at_ms IS NULL AND expires_at_ms > ?2",
        )
        .bind(claim.user_id.as_deref())
        .bind(claim.now_ms)
        .fetch_one(&mut *transaction)
        .await
        .context("COUNT SQLite active clients after admission")?;
        let final_capacity = active_client_capacity(final_counts, claim);
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite active-client admission")?;
        Ok(ActiveClientAdmission::Granted {
            lease,
            capacity: final_capacity,
            observed_overflow: !has_capacity,
        })
    }

    pub(in crate::store) async fn heartbeat_active_client(
        &self,
        client_id: &str,
        fencing_token: i64,
        now_ms: i64,
        lease_ms: i64,
    ) -> Result<bool> {
        let result = sql::query(
            "UPDATE active_client_leases SET heartbeat_at_ms = ?3, expires_at_ms = ?3 + ?4 \
             WHERE client_id = ?1 AND fencing_token = ?2 AND revoked_at_ms IS NULL \
             AND expires_at_ms > ?3",
        )
        .bind(client_id)
        .bind(fencing_token)
        .bind(now_ms)
        .bind(lease_ms)
        .execute(&self.pool)
        .await
        .context("HEARTBEAT SQLite active-client lease")?;
        Ok(result.rows_affected() == 1)
    }

    pub(in crate::store) async fn release_active_client(
        &self,
        release: &ActiveClientRelease<'_>,
    ) -> Result<bool> {
        let ActiveClientRelease {
            client_id,
            fencing_token,
            reason,
            now_ms,
            reservation_ms,
            per_user_limit,
        } = *release;
        anyhow::ensure!(
            (1..=128).contains(&reason.len()),
            "invalid lease release reason"
        );
        anyhow::ensure!(per_user_limit > 0, "invalid per-user active-client limit");
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite active-client release")?;
        // Acquire the writer lock before selecting the next waiter.
        let released_class = sql::query_scalar::<_, String>(
            "UPDATE active_client_leases SET revoked_at_ms = ?4, revoke_reason = ?3 \
             WHERE client_id = ?1 AND fencing_token = ?2 AND revoked_at_ms IS NULL \
             RETURNING principal_class",
        )
        .bind(client_id)
        .bind(fencing_token)
        .bind(reason)
        .bind(now_ms)
        .fetch_optional(&mut *transaction)
        .await
        .context("RELEASE SQLite active-client lease")?;
        if let Some(released_class) = released_class.as_deref() {
            let next = sql::query_scalar::<_, String>(
                "SELECT client_id FROM (SELECT waiters.client_id, waiters.requested_at_ms, \
                 waiters.waiter_id, ROW_NUMBER() OVER (PARTITION BY \
                 COALESCE(waiters.user_id, waiters.client_id) ORDER BY waiters.requested_at_ms, \
                 waiters.waiter_id) AS lane_position FROM capacity_waiters AS waiters WHERE \
                 waiters.expires_at_ms > ?1 AND waiters.principal_class = ?2 AND \
                 (?2 <> 'human' OR (SELECT COUNT(*) FROM active_client_leases AS leases WHERE \
                 leases.principal_class = 'human' AND leases.user_id IS waiters.user_id AND \
                 leases.revoked_at_ms IS NULL AND leases.expires_at_ms > ?1) < ?3)) ranked \
                 ORDER BY lane_position, requested_at_ms, \
                 waiter_id LIMIT 1",
            )
            .bind(now_ms)
            .bind(released_class)
            .bind(i64::from(per_user_limit))
            .fetch_optional(&mut *transaction)
            .await
            .context("SELECT next SQLite active-client waiter")?;
            if let Some(next) = next {
                sql::query(
                    "UPDATE capacity_waiters SET reserved_until_ms = ?2 + ?3 \
                     WHERE client_id = ?1",
                )
                .bind(next)
                .bind(now_ms)
                .bind(reservation_ms)
                .execute(&mut *transaction)
                .await
                .context("RESERVE released SQLite active-client slot")?;
            }
        }
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite active-client release")?;
        Ok(released_class.is_some())
    }

    pub(in crate::store) async fn release_active_client_for_user(
        &self,
        user_id: &str,
        release: &ActiveClientRelease<'_>,
    ) -> Result<bool> {
        let ActiveClientRelease {
            client_id,
            fencing_token,
            reason,
            now_ms,
            reservation_ms,
            per_user_limit,
        } = *release;
        anyhow::ensure!(!user_id.is_empty(), "invalid active-client owner");
        anyhow::ensure!(
            (1..=128).contains(&reason.len()),
            "invalid lease release reason"
        );
        anyhow::ensure!(per_user_limit > 0, "invalid per-user active-client limit");
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite user active-client release")?;
        let released_class = sql::query_scalar::<_, String>(
            "UPDATE active_client_leases SET revoked_at_ms = ?4, revoke_reason = ?3 \
             WHERE client_id = ?1 AND fencing_token = ?2 AND user_id = ?5 \
             AND revoked_at_ms IS NULL RETURNING principal_class",
        )
        .bind(client_id)
        .bind(fencing_token)
        .bind(reason)
        .bind(now_ms)
        .bind(user_id)
        .fetch_optional(&mut *transaction)
        .await
        .context("RELEASE SQLite user active-client lease")?;
        if let Some(released_class) = released_class.as_deref() {
            let next = sql::query_scalar::<_, String>(
                "SELECT client_id FROM (SELECT waiters.client_id, waiters.requested_at_ms, \
                 waiters.waiter_id, ROW_NUMBER() OVER (PARTITION BY \
                 COALESCE(waiters.user_id, waiters.client_id) ORDER BY waiters.requested_at_ms, \
                 waiters.waiter_id) AS lane_position FROM capacity_waiters AS waiters WHERE \
                 waiters.expires_at_ms > ?1 AND waiters.principal_class = ?2 AND \
                 (?2 <> 'human' OR (SELECT COUNT(*) FROM active_client_leases AS leases WHERE \
                 leases.principal_class = 'human' AND leases.user_id IS waiters.user_id AND \
                 leases.revoked_at_ms IS NULL AND leases.expires_at_ms > ?1) < ?3)) ranked \
                 ORDER BY lane_position, requested_at_ms, waiter_id LIMIT 1",
            )
            .bind(now_ms)
            .bind(released_class)
            .bind(i64::from(per_user_limit))
            .fetch_optional(&mut *transaction)
            .await
            .context("SELECT next SQLite waiter after user release")?;
            if let Some(next) = next {
                sql::query(
                    "UPDATE capacity_waiters SET reserved_until_ms = ?2 + ?3 \
                     WHERE client_id = ?1",
                )
                .bind(next)
                .bind(now_ms)
                .bind(reservation_ms)
                .execute(&mut *transaction)
                .await
                .context("RESERVE SQLite slot after user active-client release")?;
            }
            sql::query(
                "INSERT INTO auth_audit_events (occurred_at_ms, event_type, actor_user_id, \
                 principal_class, detail_json) VALUES (?3, 'active_client_reclaimed', ?1, \
                 'human', json_object('client_id', ?2))",
            )
            .bind(user_id)
            .bind(client_id)
            .bind(now_ms)
            .execute(&mut *transaction)
            .await
            .context("AUDIT SQLite user active-client release")?;
        }
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite user active-client release")?;
        Ok(released_class.is_some())
    }

    pub(in crate::store) async fn list_active_clients_for_user(
        &self,
        user_id: &str,
        now_ms: i64,
    ) -> Result<Vec<ActiveClientLease>> {
        let rows = sql::query_as::<_, SqliteActiveClientLeaseRow>(
            "SELECT client_id, user_id, principal_class, session_id, client_kind, \
             fencing_token, acquired_at_ms, heartbeat_at_ms, expires_at_ms \
             FROM active_client_leases WHERE user_id = ?1 AND revoked_at_ms IS NULL \
             AND expires_at_ms > ?2 ORDER BY heartbeat_at_ms DESC, client_id",
        )
        .bind(user_id)
        .bind(now_ms)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("LIST SQLite active clients for {user_id}"))?;
        Ok(rows
            .into_iter()
            .map(SqliteActiveClientLeaseRow::into_lease)
            .collect())
    }
}
