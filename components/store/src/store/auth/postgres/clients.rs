//! The clients that are connected, in PostgreSQL.

use crate::store::*;

#[derive(sqlx::FromRow)]
struct ActiveClientLeaseRow {
    client_id: String,
    user_id: Option<String>,
    principal_class: String,
    session_id: Option<String>,
    client_kind: String,
    fencing_token: i64,
    acquired_at: DateTime<Utc>,
    heartbeat_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
}

impl ActiveClientLeaseRow {
    fn into_lease(self) -> ActiveClientLease {
        ActiveClientLease {
            client_id: self.client_id,
            user_id: self.user_id,
            principal_class: self.principal_class,
            session_id: self.session_id,
            client_kind: self.client_kind,
            fencing_token: self.fencing_token,
            acquired_at_ms: self.acquired_at.timestamp_millis(),
            heartbeat_at_ms: self.heartbeat_at.timestamp_millis(),
            expires_at_ms: self.expires_at.timestamp_millis(),
        }
    }
}

pub(in crate::store) async fn revoke_active_client_session_pg(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    session_id: &str,
    reason: &str,
    revoked_at_ms: Option<i64>,
) -> Result<()> {
    match revoked_at_ms {
        Some(revoked_at_ms) => {
            sql::query(
                "UPDATE active_client_leases SET revoked_at = \
                 to_timestamp($3::double precision / 1000), revoke_reason = $2 \
                 WHERE session_id = $1 AND revoked_at IS NULL",
            )
            .bind(session_id)
            .bind(reason)
            .bind(revoked_at_ms)
            .execute(&mut **transaction)
            .await
            .context("REVOKE active-client leases for session")?;
        }
        None => {
            sql::query(
                "UPDATE active_client_leases SET revoked_at = now(), revoke_reason = $2 \
                 WHERE session_id = $1 AND revoked_at IS NULL",
            )
            .bind(session_id)
            .bind(reason)
            .execute(&mut **transaction)
            .await
            .context("REVOKE active-client leases for session")?;
        }
    }
    sql::query("DELETE FROM capacity_waiters WHERE session_id = $1")
        .bind(session_id)
        .execute(&mut **transaction)
        .await
        .context("DELETE capacity waiter for session")?;
    Ok(())
}

impl PostgresStorage {
    #[allow(clippy::too_many_lines)] // one serialized PostgreSQL fairness, reservation, and lease transaction
    pub(in crate::store) async fn claim_active_client(
        &self,
        claim: &ActiveClientClaim,
    ) -> Result<ActiveClientAdmission> {
        validate_active_client_claim(claim)?;
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN active-client admission")?;
        sql::query("SELECT pg_advisory_xact_lock(hashtext('cowboy-active-client-capacity-v1'))")
            .execute(&mut *transaction)
            .await
            .context("LOCK active-client capacity")?;
        sql::query(
            "UPDATE active_client_leases SET revoked_at = \
             to_timestamp($1::double precision / 1000), revoke_reason = 'lease_expired' \
             WHERE revoked_at IS NULL AND expires_at <= \
             to_timestamp($1::double precision / 1000)",
        )
        .bind(claim.now_ms)
        .execute(&mut *transaction)
        .await
        .context("REVOKE expired active-client leases")?;
        sql::query(
            "DELETE FROM capacity_waiters WHERE expires_at <= \
             to_timestamp($1::double precision / 1000) OR (reserved_until IS NOT NULL AND \
             reserved_until <= to_timestamp($1::double precision / 1000))",
        )
        .bind(claim.now_ms)
        .execute(&mut *transaction)
        .await
        .context("DELETE expired active-client waiters")?;

        let existing = sql::query_as::<_, ActiveClientLeaseRow>(
            "SELECT client_id, user_id, principal_class, session_id, client_kind, \
             fencing_token, acquired_at, heartbeat_at, expires_at FROM active_client_leases \
             WHERE client_id = $1 AND revoked_at IS NULL AND expires_at > \
             to_timestamp($2::double precision / 1000) FOR UPDATE",
        )
        .bind(&claim.client_id)
        .bind(claim.now_ms)
        .fetch_optional(&mut *transaction)
        .await
        .context("SELECT existing active-client lease")?;
        if let Some(existing) = existing {
            anyhow::ensure!(
                existing.user_id == claim.user_id
                    && existing.principal_class == claim.principal_class
                    && existing.session_id == claim.session_id,
                "active-client identity changed while its lease is live"
            );
            let lease = sql::query_as::<_, ActiveClientLeaseRow>(
                "UPDATE active_client_leases SET heartbeat_at = \
                 to_timestamp($3::double precision / 1000), expires_at = \
                 to_timestamp(($3 + $4)::double precision / 1000), client_kind = $5 \
                 WHERE client_id = $1 AND fencing_token = $2 RETURNING client_id, user_id, \
                 principal_class, session_id, client_kind, fencing_token, acquired_at, \
                 heartbeat_at, expires_at",
            )
            .bind(&claim.client_id)
            .bind(existing.fencing_token)
            .bind(claim.now_ms)
            .bind(claim.lease_ms)
            .bind(&claim.client_kind)
            .fetch_one(&mut *transaction)
            .await
            .context("RENEW existing active-client lease")?
            .into_lease();
            sql::query("DELETE FROM capacity_waiters WHERE client_id = $1")
                .bind(&claim.client_id)
                .execute(&mut *transaction)
                .await
                .context("DELETE waiter for renewed active client")?;
            let counts = sql::query_as::<_, (i64, i64, i64)>(
                "SELECT count(*) FILTER (WHERE principal_class = 'human' AND user_id = $1), \
                 count(*) FILTER (WHERE principal_class = 'human'), \
                 count(*) FILTER (WHERE principal_class = 'automation') \
                 FROM active_client_leases WHERE revoked_at IS NULL AND expires_at > \
                 to_timestamp($2::double precision / 1000)",
            )
            .bind(claim.user_id.as_deref())
            .bind(claim.now_ms)
            .fetch_one(&mut *transaction)
            .await
            .context("COUNT active clients after renewal")?;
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
                .context("COMMIT active-client renewal")?;
            return Ok(ActiveClientAdmission::Granted {
                lease,
                capacity,
                observed_overflow,
            });
        }

        let counts = sql::query_as::<_, (i64, i64, i64)>(
            "SELECT count(*) FILTER (WHERE principal_class = 'human' AND user_id = $1), \
             count(*) FILTER (WHERE principal_class = 'human'), \
             count(*) FILTER (WHERE principal_class = 'automation') \
             FROM active_client_leases WHERE revoked_at IS NULL AND expires_at > \
             to_timestamp($2::double precision / 1000)",
        )
        .bind(claim.user_id.as_deref())
        .bind(claim.now_ms)
        .fetch_one(&mut *transaction)
        .await
        .context("COUNT active clients before admission")?;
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
                 session_id, client_kind, requested_at, expires_at, reserved_until) VALUES ( \
                 $1, $2, $3, $4, $5, $6, to_timestamp($7::double precision / 1000), \
                 to_timestamp($8::double precision / 1000), NULL) ON CONFLICT (client_id) \
                 DO UPDATE SET user_id = EXCLUDED.user_id, principal_class = \
                 EXCLUDED.principal_class, session_id = EXCLUDED.session_id, client_kind = \
                 EXCLUDED.client_kind, expires_at = EXCLUDED.expires_at",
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
            .context("UPSERT active-client waiter")?;
            let ordered = sql::query_scalar::<_, String>(
                "SELECT client_id FROM (SELECT client_id, requested_at, waiter_id, \
                 row_number() OVER (PARTITION BY COALESCE(user_id, client_id) \
                 ORDER BY requested_at, waiter_id) AS lane_position FROM capacity_waiters \
                 WHERE principal_class = $1 AND expires_at > \
                 to_timestamp($2::double precision / 1000)) ranked \
                 ORDER BY lane_position, requested_at, waiter_id",
            )
            .bind(&claim.principal_class)
            .bind(claim.now_ms)
            .fetch_all(&mut *transaction)
            .await
            .context("ORDER active-client waiters")?;
            let first_eligible = sql::query_scalar::<_, String>(
                "SELECT client_id FROM (SELECT waiters.client_id, waiters.requested_at, \
                 waiters.waiter_id, row_number() OVER (PARTITION BY \
                 COALESCE(waiters.user_id, waiters.client_id) ORDER BY waiters.requested_at, \
                 waiters.waiter_id) AS lane_position FROM capacity_waiters AS waiters WHERE \
                 waiters.principal_class = $1 AND waiters.expires_at > \
                 to_timestamp($2::double precision / 1000) AND ($1 <> 'human' OR (SELECT \
                 count(*) FROM active_client_leases AS leases WHERE leases.principal_class = \
                 'human' AND leases.user_id = waiters.user_id AND leases.revoked_at IS NULL AND \
                 leases.expires_at > to_timestamp($2::double precision / 1000)) < $3)) ranked \
                 ORDER BY lane_position, requested_at, waiter_id LIMIT 1",
            )
            .bind(&claim.principal_class)
            .bind(claim.now_ms)
            .bind(i64::from(claim.per_user_limit))
            .fetch_optional(&mut *transaction)
            .await
            .context("SELECT first eligible active-client waiter")?;
            let position = ordered
                .iter()
                .position(|client_id| client_id == &claim.client_id)
                .map_or(u32::MAX, |position| {
                    u32::try_from(position + 1).unwrap_or(u32::MAX)
                });
            if !has_capacity || first_eligible.as_deref() != Some(claim.client_id.as_str()) {
                sql::commit(transaction)
                    .await
                    .context("COMMIT active-client waiter")?;
                return Ok(ActiveClientAdmission::Waiting {
                    position,
                    retry_after_ms: claim.reservation_ms,
                    capacity,
                });
            }
        }

        sql::query("DELETE FROM capacity_waiters WHERE client_id = $1")
            .bind(&claim.client_id)
            .execute(&mut *transaction)
            .await
            .context("DELETE admitted active-client waiter")?;
        let lease = sql::query_as::<_, ActiveClientLeaseRow>(
            "INSERT INTO active_client_leases (client_id, user_id, principal_class, session_id, \
             client_kind, fencing_token, acquired_at, heartbeat_at, expires_at, revoked_at, \
             revoke_reason) VALUES ($1, $2, $3, $4, $5, 1, \
             to_timestamp($6::double precision / 1000), \
             to_timestamp($6::double precision / 1000), \
             to_timestamp(($6 + $7)::double precision / 1000), NULL, NULL) \
             ON CONFLICT (client_id) DO UPDATE SET user_id = EXCLUDED.user_id, \
             principal_class = EXCLUDED.principal_class, session_id = EXCLUDED.session_id, \
             client_kind = EXCLUDED.client_kind, fencing_token = \
             active_client_leases.fencing_token + 1, acquired_at = EXCLUDED.acquired_at, \
             heartbeat_at = EXCLUDED.heartbeat_at, expires_at = EXCLUDED.expires_at, \
             revoked_at = NULL, revoke_reason = NULL RETURNING client_id, user_id, \
             principal_class, session_id, client_kind, fencing_token, acquired_at, \
             heartbeat_at, expires_at",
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
        .context("UPSERT admitted active-client lease")?
        .into_lease();
        let final_counts = sql::query_as::<_, (i64, i64, i64)>(
            "SELECT count(*) FILTER (WHERE principal_class = 'human' AND user_id = $1), \
             count(*) FILTER (WHERE principal_class = 'human'), \
             count(*) FILTER (WHERE principal_class = 'automation') \
             FROM active_client_leases WHERE revoked_at IS NULL AND expires_at > \
             to_timestamp($2::double precision / 1000)",
        )
        .bind(claim.user_id.as_deref())
        .bind(claim.now_ms)
        .fetch_one(&mut *transaction)
        .await
        .context("COUNT active clients after admission")?;
        let final_capacity = active_client_capacity(final_counts, claim);
        sql::commit(transaction)
            .await
            .context("COMMIT active-client admission")?;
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
            "UPDATE active_client_leases SET heartbeat_at = \
             to_timestamp($3::double precision / 1000), expires_at = \
             to_timestamp(($3 + $4)::double precision / 1000) WHERE client_id = $1 \
             AND fencing_token = $2 AND revoked_at IS NULL AND expires_at > \
             to_timestamp($3::double precision / 1000)",
        )
        .bind(client_id)
        .bind(fencing_token)
        .bind(now_ms)
        .bind(lease_ms)
        .execute(&self.pool)
        .await
        .context("HEARTBEAT active-client lease")?;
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
            .context("BEGIN active-client release")?;
        sql::query("SELECT pg_advisory_xact_lock(hashtext('cowboy-active-client-capacity-v1'))")
            .execute(&mut *transaction)
            .await
            .context("LOCK active-client release")?;
        let released_class = sql::query_scalar::<_, String>(
            "UPDATE active_client_leases SET revoked_at = \
             to_timestamp($4::double precision / 1000), revoke_reason = $3 \
             WHERE client_id = $1 AND fencing_token = $2 AND revoked_at IS NULL \
             RETURNING principal_class",
        )
        .bind(client_id)
        .bind(fencing_token)
        .bind(reason)
        .bind(now_ms)
        .fetch_optional(&mut *transaction)
        .await
        .context("RELEASE active-client lease")?;
        if let Some(released_class) = released_class.as_deref() {
            let next = sql::query_scalar::<_, String>(
                "SELECT client_id FROM (SELECT waiters.client_id, waiters.requested_at, \
                 waiters.waiter_id, row_number() OVER (PARTITION BY \
                 COALESCE(waiters.user_id, waiters.client_id) ORDER BY waiters.requested_at, \
                 waiters.waiter_id) AS lane_position FROM capacity_waiters AS waiters WHERE \
                 waiters.expires_at > to_timestamp($1::double precision / 1000) AND \
                 waiters.principal_class = $2 AND ($2 <> 'human' OR (SELECT count(*) FROM \
                 active_client_leases AS leases WHERE leases.principal_class = 'human' AND \
                 leases.user_id = waiters.user_id AND leases.revoked_at IS NULL AND \
                 leases.expires_at > to_timestamp($1::double precision / 1000)) < $3)) ranked \
                 ORDER BY lane_position, requested_at, waiter_id LIMIT 1",
            )
            .bind(now_ms)
            .bind(released_class)
            .bind(i64::from(per_user_limit))
            .fetch_optional(&mut *transaction)
            .await
            .context("SELECT next active-client waiter")?;
            if let Some(next) = next {
                sql::query(
                    "UPDATE capacity_waiters SET reserved_until = \
                     to_timestamp(($2 + $3)::double precision / 1000) WHERE client_id = $1",
                )
                .bind(next)
                .bind(now_ms)
                .bind(reservation_ms)
                .execute(&mut *transaction)
                .await
                .context("RESERVE released active-client slot")?;
            }
        }
        sql::commit(transaction)
            .await
            .context("COMMIT active-client release")?;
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
            .context("BEGIN user active-client release")?;
        sql::query("SELECT pg_advisory_xact_lock(hashtext('cowboy-active-client-capacity-v1'))")
            .execute(&mut *transaction)
            .await
            .context("LOCK user active-client release")?;
        let released_class = sql::query_scalar::<_, String>(
            "UPDATE active_client_leases SET revoked_at = \
             to_timestamp($4::double precision / 1000), revoke_reason = $3 \
             WHERE client_id = $1 AND fencing_token = $2 AND user_id = $5 \
             AND revoked_at IS NULL RETURNING principal_class",
        )
        .bind(client_id)
        .bind(fencing_token)
        .bind(reason)
        .bind(now_ms)
        .bind(user_id)
        .fetch_optional(&mut *transaction)
        .await
        .context("RELEASE user active-client lease")?;
        if let Some(released_class) = released_class.as_deref() {
            let next = sql::query_scalar::<_, String>(
                "SELECT client_id FROM (SELECT waiters.client_id, waiters.requested_at, \
                 waiters.waiter_id, row_number() OVER (PARTITION BY \
                 COALESCE(waiters.user_id, waiters.client_id) ORDER BY waiters.requested_at, \
                 waiters.waiter_id) AS lane_position FROM capacity_waiters AS waiters WHERE \
                 waiters.expires_at > to_timestamp($1::double precision / 1000) AND \
                 waiters.principal_class = $2 AND ($2 <> 'human' OR (SELECT count(*) FROM \
                 active_client_leases AS leases WHERE leases.principal_class = 'human' AND \
                 leases.user_id = waiters.user_id AND leases.revoked_at IS NULL AND \
                 leases.expires_at > to_timestamp($1::double precision / 1000)) < $3)) ranked \
                 ORDER BY lane_position, requested_at, waiter_id LIMIT 1",
            )
            .bind(now_ms)
            .bind(released_class)
            .bind(i64::from(per_user_limit))
            .fetch_optional(&mut *transaction)
            .await
            .context("SELECT next waiter after user release")?;
            if let Some(next) = next {
                sql::query(
                    "UPDATE capacity_waiters SET reserved_until = \
                     to_timestamp(($2 + $3)::double precision / 1000) WHERE client_id = $1",
                )
                .bind(next)
                .bind(now_ms)
                .bind(reservation_ms)
                .execute(&mut *transaction)
                .await
                .context("RESERVE slot after user active-client release")?;
            }
            sql::query(
                "INSERT INTO auth_audit_events (occurred_at, event_type, actor_user_id, \
                 principal_class, detail) VALUES (to_timestamp($3::double precision / 1000), \
                 'active_client_reclaimed', $1, 'human', jsonb_build_object('client_id', $2))",
            )
            .bind(user_id)
            .bind(client_id)
            .bind(now_ms)
            .execute(&mut *transaction)
            .await
            .context("AUDIT user active-client release")?;
        }
        sql::commit(transaction)
            .await
            .context("COMMIT user active-client release")?;
        Ok(released_class.is_some())
    }

    pub(in crate::store) async fn list_active_clients_for_user(
        &self,
        user_id: &str,
        now_ms: i64,
    ) -> Result<Vec<ActiveClientLease>> {
        let rows = sql::query_as::<_, ActiveClientLeaseRow>(
            "SELECT client_id, user_id, principal_class, session_id, client_kind, \
             fencing_token, acquired_at, heartbeat_at, expires_at FROM active_client_leases \
             WHERE user_id = $1 AND revoked_at IS NULL AND expires_at > \
             to_timestamp($2::double precision / 1000) ORDER BY heartbeat_at DESC, client_id",
        )
        .bind(user_id)
        .bind(now_ms)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("LIST active clients for {user_id}"))?;
        Ok(rows
            .into_iter()
            .map(ActiveClientLeaseRow::into_lease)
            .collect())
    }
}
