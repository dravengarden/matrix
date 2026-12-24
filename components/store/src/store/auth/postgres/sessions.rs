//! The sign-ins of browsers, in PostgreSQL.

use super::revoke_active_client_session_pg;
use crate::store::*;

#[derive(sqlx::FromRow)]
struct ProductUserSessionRow {
    token_hash: String,
    session_id: String,
    user_id: String,
    client_kind: String,
    principal_class: String,
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    last_seen_at: DateTime<Utc>,
    user_agent: Option<String>,
    passkey_verified_at: Option<DateTime<Utc>>,
    primary_authenticated_at: DateTime<Utc>,
    primary_auth_method: Option<String>,
    revoked_at: Option<DateTime<Utc>>,
    revoke_reason: Option<String>,
    auth_provider_id: Option<String>,
    auth_issuer: Option<String>,
    auth_subject: Option<String>,
    auth_sid: Option<String>,
    id_token_ciphertext: Option<String>,
}

impl ProductUserSession {
    fn from_pg(row: ProductUserSessionRow) -> Self {
        Self {
            token_hash: row.token_hash,
            session_id: row.session_id,
            user_id: row.user_id,
            client_kind: row.client_kind,
            principal_class: row.principal_class,
            created_at_ms: row.created_at.timestamp_millis(),
            expires_at_ms: row.expires_at.timestamp_millis(),
            last_seen_at_ms: row.last_seen_at.timestamp_millis(),
            user_agent: row.user_agent,
            passkey_verified_at_ms: row
                .passkey_verified_at
                .map(|value| value.timestamp_millis()),
            primary_authenticated_at_ms: row.primary_authenticated_at.timestamp_millis(),
            primary_auth_method: row.primary_auth_method,
            revoked_at_ms: row.revoked_at.map(|value| value.timestamp_millis()),
            revoke_reason: row.revoke_reason,
            auth_provider_id: row.auth_provider_id,
            auth_issuer: row.auth_issuer,
            auth_subject: row.auth_subject,
            auth_sid: row.auth_sid,
            id_token_ciphertext: row.id_token_ciphertext,
        }
    }
}

impl PostgresStorage {
    pub(in crate::store) async fn insert_user_session(
        &self,
        session: &ProductUserSession,
    ) -> Result<()> {
        validate_product_user_session(session)?;
        let user_agent = truncate_user_agent(session.user_agent.as_deref());
        sql::query(
            "INSERT INTO user_sessions (token_hash, session_id, user_id, client_kind, \
             principal_class, created_at, expires_at, \
             last_seen_at, user_agent, passkey_verified_at, primary_authenticated_at, \
             primary_auth_method, revoked_at, revoke_reason, auth_provider_id, auth_issuer, \
             auth_subject, auth_sid, id_token_ciphertext) VALUES ( \
             $1, $2, $3, $4, $5, to_timestamp($6::double precision / 1000), \
             to_timestamp($7::double precision / 1000), \
             to_timestamp($8::double precision / 1000), $9, \
             to_timestamp($10::double precision / 1000), \
             to_timestamp($11::double precision / 1000), $12, \
             to_timestamp($13::double precision / 1000), $14, $15, $16, $17, $18, $19)",
        )
        .bind(&session.token_hash)
        .bind(&session.session_id)
        .bind(&session.user_id)
        .bind(&session.client_kind)
        .bind(&session.principal_class)
        .bind(session.created_at_ms)
        .bind(session.expires_at_ms)
        .bind(session.last_seen_at_ms)
        .bind(user_agent.as_deref())
        .bind(session.passkey_verified_at_ms)
        .bind(session.primary_authenticated_at_ms)
        .bind(session.primary_auth_method.as_deref())
        .bind(session.revoked_at_ms)
        .bind(session.revoke_reason.as_deref())
        .bind(session.auth_provider_id.as_deref())
        .bind(session.auth_issuer.as_deref())
        .bind(session.auth_subject.as_deref())
        .bind(session.auth_sid.as_deref())
        .bind(session.id_token_ciphertext.as_deref())
        .execute(&self.pool)
        .await
        .context("INSERT user session")?;
        Ok(())
    }

    #[allow(clippy::too_many_lines)] // one atomic PostgreSQL admission, eviction, fencing, and insert transaction
    pub(in crate::store) async fn admit_user_session(
        &self,
        session: &ProductUserSession,
        limit: u32,
        enforce: bool,
        newest_wins: bool,
    ) -> Result<ProductSessionAdmission> {
        validate_product_user_session(session)?;
        anyhow::ensure!(limit > 0, "signed-in session limit must be positive");
        let user_agent = truncate_user_agent(session.user_agent.as_deref());
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN user session admission")?;
        let locked =
            sql::query_scalar::<_, String>("SELECT id FROM users WHERE id = $1 FOR UPDATE")
                .bind(&session.user_id)
                .fetch_optional(&mut *transaction)
                .await
                .context("LOCK user for session admission")?;
        anyhow::ensure!(locked.is_some(), "user is unavailable");
        let expired_session_ids = sql::query_scalar::<_, String>(
            "UPDATE user_sessions SET revoked_at = now(), revoke_reason = 'expired' \
             WHERE user_id = $1 AND revoked_at IS NULL AND expires_at <= now() \
             RETURNING session_id",
        )
        .bind(&session.user_id)
        .fetch_all(&mut *transaction)
        .await
        .context("REVOKE expired sessions before admission")?;
        for expired_session_id in expired_session_ids {
            revoke_active_client_session_pg(&mut transaction, &expired_session_id, "expired", None)
                .await?;
        }

        let mut revoked_session_ids = Vec::new();
        if newest_wins {
            revoked_session_ids = sql::query_scalar::<_, String>(
                "UPDATE user_sessions SET revoked_at = now(), \
                 revoke_reason = 'single_session_replaced' WHERE user_id = $1 \
                 AND revoked_at IS NULL RETURNING session_id",
            )
            .bind(&session.user_id)
            .fetch_all(&mut *transaction)
            .await
            .context("REVOKE sessions for newest-wins admission")?;
            for revoked_session_id in &revoked_session_ids {
                revoke_active_client_session_pg(
                    &mut transaction,
                    revoked_session_id,
                    "single_session_replaced",
                    None,
                )
                .await?;
            }
        }
        let mut active = sql::query_scalar::<_, i64>(
            "SELECT count(*) FROM user_sessions WHERE user_id = $1 \
             AND revoked_at IS NULL AND expires_at > now()",
        )
        .bind(&session.user_id)
        .fetch_one(&mut *transaction)
        .await
        .context("COUNT active user sessions")?;
        let limit_i64 = i64::from(limit);
        if enforce && active > limit_i64 {
            sql::commit(transaction)
                .await
                .context("COMMIT over-limit session drain")?;
            return Ok(ProductSessionAdmission::CapacityFull {
                active_sessions: u32::try_from(active).unwrap_or(u32::MAX),
                limit,
            });
        }
        let observed_overflow = active >= limit_i64;
        if enforce && active == limit_i64 {
            let revoked = sql::query_scalar::<_, String>(
                "UPDATE user_sessions SET revoked_at = now(), \
                 revoke_reason = 'session_capacity_replaced' WHERE session_id = ( \
                   SELECT session_id FROM user_sessions WHERE user_id = $1 \
                   AND revoked_at IS NULL AND expires_at > now() \
                   ORDER BY last_seen_at ASC, created_at ASC, session_id ASC LIMIT 1 \
                   FOR UPDATE \
                 ) RETURNING session_id",
            )
            .bind(&session.user_id)
            .fetch_optional(&mut *transaction)
            .await
            .context("REVOKE least-active user session")?;
            let Some(revoked) = revoked else {
                anyhow::bail!("session capacity changed during admission");
            };
            revoke_active_client_session_pg(
                &mut transaction,
                &revoked,
                "session_capacity_replaced",
                None,
            )
            .await?;
            revoked_session_ids.push(revoked);
            active -= 1;
        }
        sql::query(
            "INSERT INTO user_sessions (token_hash, session_id, user_id, client_kind, \
             principal_class, created_at, expires_at, last_seen_at, user_agent, \
             passkey_verified_at, primary_authenticated_at, primary_auth_method, revoked_at, \
             revoke_reason, auth_provider_id, auth_issuer, auth_subject, auth_sid, \
             id_token_ciphertext) VALUES ($1, $2, $3, $4, $5, \
             to_timestamp($6::double precision / 1000), \
             to_timestamp($7::double precision / 1000), \
             to_timestamp($8::double precision / 1000), $9, \
             to_timestamp($10::double precision / 1000), \
             to_timestamp($11::double precision / 1000), $12, \
             to_timestamp($13::double precision / 1000), $14, $15, $16, $17, $18, $19)",
        )
        .bind(&session.token_hash)
        .bind(&session.session_id)
        .bind(&session.user_id)
        .bind(&session.client_kind)
        .bind(&session.principal_class)
        .bind(session.created_at_ms)
        .bind(session.expires_at_ms)
        .bind(session.last_seen_at_ms)
        .bind(user_agent.as_deref())
        .bind(session.passkey_verified_at_ms)
        .bind(session.primary_authenticated_at_ms)
        .bind(session.primary_auth_method.as_deref())
        .bind(session.revoked_at_ms)
        .bind(session.revoke_reason.as_deref())
        .bind(session.auth_provider_id.as_deref())
        .bind(session.auth_issuer.as_deref())
        .bind(session.auth_subject.as_deref())
        .bind(session.auth_sid.as_deref())
        .bind(session.id_token_ciphertext.as_deref())
        .execute(&mut *transaction)
        .await
        .context("INSERT admitted user session")?;
        active += 1;
        sql::commit(transaction)
            .await
            .context("COMMIT user session admission")?;
        Ok(ProductSessionAdmission::Admitted {
            active_sessions: u32::try_from(active).unwrap_or(u32::MAX),
            limit,
            observed_overflow,
            revoked_session_ids,
        })
    }

    pub(in crate::store) async fn user_session_by_token_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<ProductUserSession>> {
        let row = sql::query_as::<_, ProductUserSessionRow>(
            "SELECT token_hash, session_id, user_id, client_kind, principal_class, \
             created_at, expires_at, last_seen_at, user_agent, passkey_verified_at, \
             primary_authenticated_at, primary_auth_method, revoked_at, revoke_reason, \
             auth_provider_id, auth_issuer, auth_subject, auth_sid, id_token_ciphertext \
             FROM user_sessions WHERE token_hash = $1 AND revoked_at IS NULL",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await
        .context("SELECT user session")?;
        Ok(row.map(ProductUserSession::from_pg))
    }

    pub(in crate::store) async fn delete_user_session(&self, token_hash: &str) -> Result<()> {
        let mut transaction = sql::begin(&self.pool).await.context("BEGIN local logout")?;
        let session_id = sql::query_scalar::<_, String>(
            "UPDATE user_sessions SET revoked_at = now(), revoke_reason = 'local_logout' \
             WHERE token_hash = $1 AND revoked_at IS NULL RETURNING session_id",
        )
        .bind(token_hash)
        .fetch_optional(&mut *transaction)
        .await
        .context("DELETE user session")?;
        if let Some(session_id) = session_id {
            revoke_active_client_session_pg(&mut transaction, &session_id, "local_logout", None)
                .await?;
        }
        sql::commit(transaction)
            .await
            .context("COMMIT local logout")?;
        Ok(())
    }

    pub(in crate::store) async fn delete_user_sessions_for_user(
        &self,
        user_id: &str,
    ) -> Result<u64> {
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN all-sessions logout")?;
        sql::query(
            "UPDATE active_client_leases SET revoked_at = now(), \
             revoke_reason = 'all_sessions_logout' WHERE revoked_at IS NULL AND session_id IN \
             (SELECT session_id FROM user_sessions WHERE user_id = $1 AND revoked_at IS NULL)",
        )
        .bind(user_id)
        .execute(&mut *transaction)
        .await
        .context("REVOKE all active-client leases for user")?;
        sql::query(
            "DELETE FROM capacity_waiters WHERE session_id IN \
             (SELECT session_id FROM user_sessions WHERE user_id = $1 AND revoked_at IS NULL)",
        )
        .bind(user_id)
        .execute(&mut *transaction)
        .await
        .context("DELETE all capacity waiters for user")?;
        let result = sql::query(
            "UPDATE user_sessions SET revoked_at = now(), revoke_reason = 'all_sessions_logout' \
             WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(user_id)
        .execute(&mut *transaction)
        .await
        .with_context(|| format!("DELETE user sessions for {user_id}"))?;
        sql::commit(transaction)
            .await
            .context("COMMIT all-sessions logout")?;
        Ok(result.rows_affected())
    }

    pub(in crate::store) async fn list_user_sessions_for_user(
        &self,
        user_id: &str,
        now_ms: i64,
    ) -> Result<Vec<ProductUserSession>> {
        let rows = sql::query_as::<_, ProductUserSessionRow>(
            "SELECT token_hash, session_id, user_id, client_kind, principal_class, \
             created_at, expires_at, last_seen_at, user_agent, passkey_verified_at, \
             primary_authenticated_at, primary_auth_method, revoked_at, revoke_reason, \
             auth_provider_id, auth_issuer, auth_subject, auth_sid, id_token_ciphertext \
             FROM user_sessions WHERE user_id = $1 AND revoked_at IS NULL \
             AND expires_at > to_timestamp($2::double precision / 1000) \
             ORDER BY last_seen_at DESC, created_at DESC, session_id",
        )
        .bind(user_id)
        .bind(now_ms)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("LIST live user sessions for {user_id}"))?;
        Ok(rows.into_iter().map(ProductUserSession::from_pg).collect())
    }

    pub(in crate::store) async fn revoke_user_session_for_user(
        &self,
        user_id: &str,
        session_id: &str,
        reason: &str,
        now_ms: i64,
    ) -> Result<u64> {
        anyhow::ensure!((1..=128).contains(&reason.len()), "invalid revoke reason");
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN session revoke")?;
        let result = sql::query(
            "UPDATE user_sessions SET revoked_at = \
             to_timestamp($4::double precision / 1000), revoke_reason = $3 \
             WHERE user_id = $1 AND session_id = $2 AND revoked_at IS NULL \
             RETURNING session_id",
        )
        .bind(user_id)
        .bind(session_id)
        .bind(reason)
        .bind(now_ms)
        .fetch_optional(&mut *transaction)
        .await
        .with_context(|| format!("REVOKE user session {session_id}"))?;
        if result.is_some() {
            revoke_active_client_session_pg(&mut transaction, session_id, reason, Some(now_ms))
                .await?;
        }
        sql::commit(transaction)
            .await
            .context("COMMIT session revoke")?;
        Ok(u64::from(result.is_some()))
    }

    pub(in crate::store) async fn revoke_user_sessions_for_provider(
        &self,
        user_id: &str,
        provider_id: &str,
        reason: &str,
        now_ms: i64,
    ) -> Result<u64> {
        anyhow::ensure!(
            (1..=128).contains(&provider_id.len()),
            "invalid provider id"
        );
        anyhow::ensure!((1..=128).contains(&reason.len()), "invalid revoke reason");
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN provider logout")?;
        sql::query(
            "UPDATE active_client_leases SET revoked_at = \
             to_timestamp($4::double precision / 1000), revoke_reason = $3 \
             WHERE revoked_at IS NULL AND session_id IN (SELECT session_id FROM user_sessions \
             WHERE user_id = $1 AND auth_provider_id = $2 AND revoked_at IS NULL)",
        )
        .bind(user_id)
        .bind(provider_id)
        .bind(reason)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .context("REVOKE provider active-client leases")?;
        sql::query(
            "DELETE FROM capacity_waiters WHERE session_id IN (SELECT session_id FROM user_sessions \
             WHERE user_id = $1 AND auth_provider_id = $2 AND revoked_at IS NULL)",
        )
        .bind(user_id)
        .bind(provider_id)
        .execute(&mut *transaction)
        .await
        .context("DELETE provider capacity waiters")?;
        let result = sql::query(
            "UPDATE user_sessions SET revoked_at = \
             to_timestamp($4::double precision / 1000), revoke_reason = $3 \
             WHERE user_id = $1 AND auth_provider_id = $2 AND revoked_at IS NULL",
        )
        .bind(user_id)
        .bind(provider_id)
        .bind(reason)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .with_context(|| format!("REVOKE sessions for provider {provider_id}"))?;
        sql::query(
            "INSERT INTO auth_audit_events (occurred_at, event_type, actor_user_id, \
             principal_class, detail) VALUES (to_timestamp($3::double precision / 1000), \
             'provider_sessions_revoked', $1, 'human', jsonb_build_object('provider_id', $2, \
             'revoked_sessions', $4::bigint))",
        )
        .bind(user_id)
        .bind(provider_id)
        .bind(now_ms)
        .bind(i64::try_from(result.rows_affected()).unwrap_or(i64::MAX))
        .execute(&mut *transaction)
        .await
        .context("AUDIT provider logout")?;
        sql::commit(transaction)
            .await
            .context("COMMIT provider logout")?;
        Ok(result.rows_affected())
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)] // one replay-safe PostgreSQL provider logout transaction
    pub(in crate::store) async fn apply_oidc_backchannel_logout(
        &self,
        provider_id: &str,
        issuer: &str,
        subject: Option<&str>,
        provider_session_id: Option<&str>,
        token_id: &str,
        token_expires_at_ms: i64,
        now_ms: i64,
    ) -> Result<OidcBackchannelLogout> {
        anyhow::ensure!(
            (1..=128).contains(&provider_id.len()),
            "invalid provider id"
        );
        anyhow::ensure!((1..=2_048).contains(&issuer.len()), "invalid OIDC issuer");
        anyhow::ensure!(
            subject.is_some() || provider_session_id.is_some(),
            "OIDC logout needs sub or sid"
        );
        anyhow::ensure!(
            (1..=512).contains(&token_id.len()),
            "invalid OIDC logout jti"
        );
        anyhow::ensure!(token_expires_at_ms > now_ms, "expired OIDC logout token");
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN OIDC back-channel logout")?;
        sql::query("DELETE FROM oidc_logout_jtis WHERE expires_at <= to_timestamp($1::double precision / 1000)")
            .bind(now_ms)
            .execute(&mut *transaction)
            .await
            .context("DELETE expired OIDC logout jtis")?;
        let inserted = sql::query(
            "INSERT INTO oidc_logout_jtis (provider_id, jti, expires_at) VALUES \
             ($1, $2, to_timestamp($3::double precision / 1000)) ON CONFLICT DO NOTHING",
        )
        .bind(provider_id)
        .bind(token_id)
        .bind(token_expires_at_ms)
        .execute(&mut *transaction)
        .await
        .context("INSERT OIDC logout jti")?;
        if inserted.rows_affected() == 0 {
            sql::commit(transaction)
                .await
                .context("COMMIT OIDC logout replay")?;
            return Ok(OidcBackchannelLogout::Replay);
        }
        sql::query(
            "UPDATE active_client_leases SET revoked_at = \
             to_timestamp($5::double precision / 1000), revoke_reason = 'oidc_backchannel_logout' \
             WHERE revoked_at IS NULL AND session_id IN (SELECT session_id FROM user_sessions \
             WHERE revoked_at IS NULL AND auth_provider_id = $1 AND auth_issuer = $2 \
             AND ($3::text IS NULL OR auth_subject = $3) \
             AND ($4::text IS NULL OR auth_sid = $4))",
        )
        .bind(provider_id)
        .bind(issuer)
        .bind(subject)
        .bind(provider_session_id)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .context("REVOKE OIDC active-client leases")?;
        sql::query(
            "DELETE FROM capacity_waiters WHERE session_id IN (SELECT session_id FROM user_sessions \
             WHERE revoked_at IS NULL AND auth_provider_id = $1 AND auth_issuer = $2 \
             AND ($3::text IS NULL OR auth_subject = $3) \
             AND ($4::text IS NULL OR auth_sid = $4))",
        )
        .bind(provider_id)
        .bind(issuer)
        .bind(subject)
        .bind(provider_session_id)
        .execute(&mut *transaction)
        .await
        .context("DELETE OIDC capacity waiters")?;
        let result = sql::query(
            "UPDATE user_sessions SET revoked_at = to_timestamp($5::double precision / 1000), \
             revoke_reason = 'oidc_backchannel_logout' WHERE revoked_at IS NULL \
             AND auth_provider_id = $1 AND auth_issuer = $2 \
             AND ($3::text IS NULL OR auth_subject = $3) \
             AND ($4::text IS NULL OR auth_sid = $4)",
        )
        .bind(provider_id)
        .bind(issuer)
        .bind(subject)
        .bind(provider_session_id)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .context("REVOKE OIDC sessions")?;
        sql::query(
            "INSERT INTO auth_audit_events (occurred_at, event_type, principal_class, detail) \
             VALUES (to_timestamp($3::double precision / 1000), 'oidc_backchannel_logout', \
             'system', jsonb_build_object('provider_id', $1, 'revoked_sessions', $2::bigint))",
        )
        .bind(provider_id)
        .bind(i64::try_from(result.rows_affected()).unwrap_or(i64::MAX))
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .context("AUDIT OIDC back-channel logout")?;
        sql::commit(transaction)
            .await
            .context("COMMIT OIDC back-channel logout")?;
        Ok(OidcBackchannelLogout::Applied {
            revoked_sessions: result.rows_affected(),
        })
    }

    pub(in crate::store) async fn replace_user_session(
        &self,
        previous_token_hash: &str,
        session: &ProductUserSession,
    ) -> Result<()> {
        validate_product_user_session(session)?;
        let user_agent = truncate_user_agent(session.user_agent.as_deref());
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN user session replacement")?;
        let replaced = sql::query(
            "UPDATE user_sessions SET token_hash = $3, created_at = \
             to_timestamp($4::double precision / 1000), expires_at = \
             to_timestamp($5::double precision / 1000), last_seen_at = \
             to_timestamp($6::double precision / 1000), user_agent = $7, \
             passkey_verified_at = to_timestamp($8::double precision / 1000), \
             primary_authenticated_at = to_timestamp($9::double precision / 1000), \
             primary_auth_method = $10, client_kind = $11, principal_class = $12, \
             auth_provider_id = $13, auth_issuer = $14, auth_subject = $15, auth_sid = $16, \
             id_token_ciphertext = $17, revoked_at = NULL, revoke_reason = NULL \
             WHERE token_hash = $1 AND user_id = $2 AND session_id = $18 \
             AND revoked_at IS NULL",
        )
        .bind(previous_token_hash)
        .bind(&session.user_id)
        .bind(&session.token_hash)
        .bind(session.created_at_ms)
        .bind(session.expires_at_ms)
        .bind(session.last_seen_at_ms)
        .bind(user_agent.as_deref())
        .bind(session.passkey_verified_at_ms)
        .bind(session.primary_authenticated_at_ms)
        .bind(session.primary_auth_method.as_deref())
        .bind(&session.client_kind)
        .bind(&session.principal_class)
        .bind(session.auth_provider_id.as_deref())
        .bind(session.auth_issuer.as_deref())
        .bind(session.auth_subject.as_deref())
        .bind(session.auth_sid.as_deref())
        .bind(session.id_token_ciphertext.as_deref())
        .bind(&session.session_id)
        .execute(&mut *transaction)
        .await
        .context("UPDATE user session for primary authentication")?;
        anyhow::ensure!(
            replaced.rows_affected() == 1,
            "previous user session is unavailable"
        );
        sql::commit(transaction)
            .await
            .context("COMMIT user session replacement")?;
        Ok(())
    }

    pub(in crate::store) async fn rotate_user_session(
        &self,
        previous_token_hash: &str,
        session: &ProductUserSession,
    ) -> Result<()> {
        validate_product_user_session(session)?;
        let user_agent = truncate_user_agent(session.user_agent.as_deref());
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN user session rotation")?;
        let refresh_enabled = sql::query_scalar::<_, bool>(
            "SELECT passkey_reauth_enabled FROM users WHERE id = $1 FOR UPDATE",
        )
        .bind(&session.user_id)
        .fetch_optional(&mut *transaction)
        .await
        .context("LOCK user Passkey refresh policy")?;
        anyhow::ensure!(refresh_enabled == Some(true), "Passkey refresh is disabled");
        let rotated = sql::query(
            "UPDATE user_sessions SET token_hash = $3, created_at = \
             to_timestamp($4::double precision / 1000), expires_at = \
             to_timestamp($5::double precision / 1000), last_seen_at = \
             to_timestamp($6::double precision / 1000), user_agent = $7, \
             passkey_verified_at = to_timestamp($8::double precision / 1000), \
             primary_authenticated_at = to_timestamp($9::double precision / 1000), \
             primary_auth_method = $10, client_kind = $11, principal_class = $12, \
             auth_provider_id = $13, auth_issuer = $14, auth_subject = $15, auth_sid = $16, \
             id_token_ciphertext = $17 WHERE token_hash = $1 AND user_id = $2 \
             AND session_id = $18 AND revoked_at IS NULL",
        )
        .bind(previous_token_hash)
        .bind(&session.user_id)
        .bind(&session.token_hash)
        .bind(session.created_at_ms)
        .bind(session.expires_at_ms)
        .bind(session.last_seen_at_ms)
        .bind(user_agent.as_deref())
        .bind(session.passkey_verified_at_ms)
        .bind(session.primary_authenticated_at_ms)
        .bind(session.primary_auth_method.as_deref())
        .bind(&session.client_kind)
        .bind(&session.principal_class)
        .bind(session.auth_provider_id.as_deref())
        .bind(session.auth_issuer.as_deref())
        .bind(session.auth_subject.as_deref())
        .bind(session.auth_sid.as_deref())
        .bind(session.id_token_ciphertext.as_deref())
        .bind(&session.session_id)
        .execute(&mut *transaction)
        .await
        .context("ROTATE user session")?;
        anyhow::ensure!(
            rotated.rows_affected() == 1,
            "previous user session is unavailable"
        );
        sql::commit(transaction)
            .await
            .context("COMMIT user session rotation")?;
        Ok(())
    }

    pub(in crate::store) async fn touch_user_session_activity(
        &self,
        token_hash: &str,
        now_ms: i64,
    ) -> Result<u64> {
        let result = sql::query(
            "UPDATE user_sessions SET last_seen_at = to_timestamp($2::double precision / 1000) \
             WHERE token_hash = $1 AND revoked_at IS NULL \
             AND last_seen_at < to_timestamp(($2::double precision - 60000) / 1000)",
        )
        .bind(token_hash)
        .bind(now_ms)
        .execute(&self.pool)
        .await
        .context("TOUCH user session activity")?;
        Ok(result.rows_affected())
    }

    pub(in crate::store) async fn cap_user_session_expiry(
        &self,
        user_id: &str,
        expires_at_ms: i64,
    ) -> Result<u64> {
        let result = sql::query(
            "UPDATE user_sessions SET expires_at = to_timestamp($2::double precision / 1000) \
             WHERE user_id = $1 AND revoked_at IS NULL \
             AND expires_at > to_timestamp($2::double precision / 1000)",
        )
        .bind(user_id)
        .bind(expires_at_ms)
        .execute(&self.pool)
        .await
        .with_context(|| format!("CAP user sessions for {user_id}"))?;
        Ok(result.rows_affected())
    }
}
