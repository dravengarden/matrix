//! The sign-ins of browsers, in SQLite.

use super::revoke_active_client_session_sqlite;
use crate::store::sqlite::{SqliteStorage, now_ms};
use crate::store::*;

#[derive(sqlx::FromRow)]
struct SqliteProductUserSessionRow {
    token_hash: String,
    session_id: String,
    user_id: String,
    client_kind: String,
    principal_class: String,
    created_at_ms: i64,
    expires_at_ms: i64,
    last_seen_at_ms: i64,
    user_agent: Option<String>,
    passkey_verified_at_ms: Option<i64>,
    primary_authenticated_at_ms: Option<i64>,
    primary_auth_method: Option<String>,
    revoked_at_ms: Option<i64>,
    revoke_reason: Option<String>,
    auth_provider_id: Option<String>,
    auth_issuer: Option<String>,
    auth_subject: Option<String>,
    auth_sid: Option<String>,
    id_token_ciphertext: Option<String>,
}

impl From<SqliteProductUserSessionRow> for ProductUserSession {
    fn from(row: SqliteProductUserSessionRow) -> Self {
        Self {
            token_hash: row.token_hash,
            session_id: row.session_id,
            user_id: row.user_id,
            client_kind: row.client_kind,
            principal_class: row.principal_class,
            created_at_ms: row.created_at_ms,
            expires_at_ms: row.expires_at_ms,
            last_seen_at_ms: row.last_seen_at_ms,
            user_agent: row.user_agent,
            passkey_verified_at_ms: row.passkey_verified_at_ms,
            primary_authenticated_at_ms: row
                .primary_authenticated_at_ms
                .unwrap_or(row.created_at_ms),
            primary_auth_method: row.primary_auth_method,
            revoked_at_ms: row.revoked_at_ms,
            revoke_reason: row.revoke_reason,
            auth_provider_id: row.auth_provider_id,
            auth_issuer: row.auth_issuer,
            auth_subject: row.auth_subject,
            auth_sid: row.auth_sid,
            id_token_ciphertext: row.id_token_ciphertext,
        }
    }
}

impl SqliteStorage {
    pub(in crate::store) async fn insert_user_session(
        &self,
        session: &ProductUserSession,
    ) -> Result<()> {
        validate_product_user_session(session)?;
        let user_agent = truncate_user_agent(session.user_agent.as_deref());
        sql::query(
            "INSERT INTO user_sessions (token_hash, session_id, user_id, client_kind, \
             principal_class, created_at_ms, expires_at_ms, \
             last_seen_at_ms, user_agent, passkey_verified_at_ms, primary_authenticated_at_ms, \
             primary_auth_method, revoked_at_ms, revoke_reason, auth_provider_id, auth_issuer, \
             auth_subject, auth_sid, id_token_ciphertext) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, \
             ?15, ?16, ?17, ?18, ?19)",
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
        .context("INSERT SQLite user session")?;
        Ok(())
    }

    #[allow(clippy::too_many_lines)] // one atomic admission, eviction, fencing, and insert transaction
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
            .context("BEGIN SQLite user session admission")?;
        let locked = sql::query("UPDATE users SET updated_at_ms = updated_at_ms WHERE id = ?1")
            .bind(&session.user_id)
            .execute(&mut *transaction)
            .await
            .context("LOCK SQLite user for session admission")?;
        anyhow::ensure!(locked.rows_affected() == 1, "user is unavailable");
        let expired_session_ids = sql::query_scalar::<_, String>(
            "UPDATE user_sessions SET revoked_at_ms = ?2, revoke_reason = 'expired' \
             WHERE user_id = ?1 AND revoked_at_ms IS NULL AND expires_at_ms <= ?2 \
             RETURNING session_id",
        )
        .bind(&session.user_id)
        .bind(session.created_at_ms)
        .fetch_all(&mut *transaction)
        .await
        .context("REVOKE expired SQLite sessions before admission")?;
        for expired_session_id in expired_session_ids {
            revoke_active_client_session_sqlite(
                &mut transaction,
                &expired_session_id,
                "expired",
                session.created_at_ms,
            )
            .await?;
        }

        let mut revoked_session_ids = Vec::new();
        if newest_wins {
            revoked_session_ids = sql::query_scalar::<_, String>(
                "UPDATE user_sessions SET revoked_at_ms = ?2, \
                 revoke_reason = 'single_session_replaced' WHERE user_id = ?1 \
                 AND revoked_at_ms IS NULL RETURNING session_id",
            )
            .bind(&session.user_id)
            .bind(session.created_at_ms)
            .fetch_all(&mut *transaction)
            .await
            .context("REVOKE SQLite sessions for newest-wins admission")?;
            for revoked_session_id in &revoked_session_ids {
                revoke_active_client_session_sqlite(
                    &mut transaction,
                    revoked_session_id,
                    "single_session_replaced",
                    session.created_at_ms,
                )
                .await?;
            }
        }
        let mut active = sql::query_scalar::<_, i64>(
            "SELECT count(*) FROM user_sessions WHERE user_id = ?1 \
             AND revoked_at_ms IS NULL AND expires_at_ms > ?2",
        )
        .bind(&session.user_id)
        .bind(session.created_at_ms)
        .fetch_one(&mut *transaction)
        .await
        .context("COUNT active SQLite user sessions")?;
        let limit_i64 = i64::from(limit);
        if enforce && active > limit_i64 {
            sql::commit(transaction)
                .await
                .context("COMMIT SQLite over-limit session drain")?;
            return Ok(ProductSessionAdmission::CapacityFull {
                active_sessions: u32::try_from(active).unwrap_or(u32::MAX),
                limit,
            });
        }
        let observed_overflow = active >= limit_i64;
        if enforce && active == limit_i64 {
            let oldest = sql::query_scalar::<_, String>(
                "SELECT session_id FROM user_sessions WHERE user_id = ?1 \
                 AND revoked_at_ms IS NULL AND expires_at_ms > ?2 \
                 ORDER BY last_seen_at_ms ASC, created_at_ms ASC, session_id ASC LIMIT 1",
            )
            .bind(&session.user_id)
            .bind(session.created_at_ms)
            .fetch_optional(&mut *transaction)
            .await
            .context("SELECT least-active SQLite user session")?;
            let Some(oldest) = oldest else {
                anyhow::bail!("session capacity changed during admission");
            };
            sql::query(
                "UPDATE user_sessions SET revoked_at_ms = ?3, \
                 revoke_reason = 'session_capacity_replaced' WHERE user_id = ?1 \
                 AND session_id = ?2 AND revoked_at_ms IS NULL",
            )
            .bind(&session.user_id)
            .bind(&oldest)
            .bind(session.created_at_ms)
            .execute(&mut *transaction)
            .await
            .context("REVOKE least-active SQLite user session")?;
            revoke_active_client_session_sqlite(
                &mut transaction,
                &oldest,
                "session_capacity_replaced",
                session.created_at_ms,
            )
            .await?;
            revoked_session_ids.push(oldest);
            active -= 1;
        }
        sql::query(
            "INSERT INTO user_sessions (token_hash, session_id, user_id, client_kind, \
             principal_class, created_at_ms, expires_at_ms, last_seen_at_ms, user_agent, \
             passkey_verified_at_ms, primary_authenticated_at_ms, primary_auth_method, \
             revoked_at_ms, revoke_reason, auth_provider_id, auth_issuer, auth_subject, auth_sid, \
             id_token_ciphertext) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, \
             ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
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
        .context("INSERT admitted SQLite user session")?;
        active += 1;
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite user session admission")?;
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
        let row = sql::query_as::<_, SqliteProductUserSessionRow>(
            "SELECT token_hash, session_id, user_id, client_kind, principal_class, \
             created_at_ms, expires_at_ms, last_seen_at_ms, user_agent, \
             passkey_verified_at_ms, primary_authenticated_at_ms, primary_auth_method, \
             revoked_at_ms, revoke_reason, auth_provider_id, auth_issuer, auth_subject, \
             auth_sid, id_token_ciphertext FROM user_sessions \
             WHERE token_hash = ?1 AND revoked_at_ms IS NULL",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await
        .context("SELECT SQLite user session")?;
        Ok(row.map(ProductUserSession::from))
    }

    pub(in crate::store) async fn delete_user_session(&self, token_hash: &str) -> Result<()> {
        let revoked_at_ms = now_ms();
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite local logout")?;
        let session_id = sql::query_scalar::<_, String>(
            "UPDATE user_sessions SET revoked_at_ms = ?2, revoke_reason = 'local_logout' \
             WHERE token_hash = ?1 AND revoked_at_ms IS NULL RETURNING session_id",
        )
        .bind(token_hash)
        .bind(revoked_at_ms)
        .fetch_optional(&mut *transaction)
        .await
        .context("DELETE SQLite user session")?;
        if let Some(session_id) = session_id {
            revoke_active_client_session_sqlite(
                &mut transaction,
                &session_id,
                "local_logout",
                revoked_at_ms,
            )
            .await?;
        }
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite local logout")?;
        Ok(())
    }

    pub(in crate::store) async fn delete_user_sessions_for_user(
        &self,
        user_id: &str,
    ) -> Result<u64> {
        let revoked_at_ms = now_ms();
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite all-sessions logout")?;
        sql::query(
            "UPDATE active_client_leases SET revoked_at_ms = ?2, \
             revoke_reason = 'all_sessions_logout' WHERE revoked_at_ms IS NULL AND session_id IN \
             (SELECT session_id FROM user_sessions WHERE user_id = ?1 AND revoked_at_ms IS NULL)",
        )
        .bind(user_id)
        .bind(revoked_at_ms)
        .execute(&mut *transaction)
        .await
        .context("REVOKE all SQLite active-client leases for user")?;
        sql::query(
            "DELETE FROM capacity_waiters WHERE session_id IN \
             (SELECT session_id FROM user_sessions WHERE user_id = ?1 AND revoked_at_ms IS NULL)",
        )
        .bind(user_id)
        .execute(&mut *transaction)
        .await
        .context("DELETE all SQLite capacity waiters for user")?;
        let result = sql::query(
            "UPDATE user_sessions SET revoked_at_ms = ?2, \
             revoke_reason = 'all_sessions_logout' \
             WHERE user_id = ?1 AND revoked_at_ms IS NULL",
        )
        .bind(user_id)
        .bind(revoked_at_ms)
        .execute(&mut *transaction)
        .await
        .with_context(|| format!("DELETE SQLite user sessions for {user_id}"))?;
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite all-sessions logout")?;
        Ok(result.rows_affected())
    }

    pub(in crate::store) async fn list_user_sessions_for_user(
        &self,
        user_id: &str,
        now_ms: i64,
    ) -> Result<Vec<ProductUserSession>> {
        let rows = sql::query_as::<_, SqliteProductUserSessionRow>(
            "SELECT token_hash, session_id, user_id, client_kind, principal_class, \
             created_at_ms, expires_at_ms, last_seen_at_ms, user_agent, \
             passkey_verified_at_ms, primary_authenticated_at_ms, primary_auth_method, \
             revoked_at_ms, revoke_reason, auth_provider_id, auth_issuer, auth_subject, \
             auth_sid, id_token_ciphertext FROM user_sessions WHERE user_id = ?1 \
             AND revoked_at_ms IS NULL AND expires_at_ms > ?2 \
             ORDER BY last_seen_at_ms DESC, created_at_ms DESC, session_id",
        )
        .bind(user_id)
        .bind(now_ms)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("LIST live SQLite user sessions for {user_id}"))?;
        Ok(rows.into_iter().map(ProductUserSession::from).collect())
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
            .context("BEGIN SQLite session revoke")?;
        let result = sql::query_scalar::<_, String>(
            "UPDATE user_sessions SET revoked_at_ms = ?4, revoke_reason = ?3 \
             WHERE user_id = ?1 AND session_id = ?2 AND revoked_at_ms IS NULL \
             RETURNING session_id",
        )
        .bind(user_id)
        .bind(session_id)
        .bind(reason)
        .bind(now_ms)
        .fetch_optional(&mut *transaction)
        .await
        .with_context(|| format!("REVOKE SQLite user session {session_id}"))?;
        if result.is_some() {
            revoke_active_client_session_sqlite(&mut transaction, session_id, reason, now_ms)
                .await?;
        }
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite session revoke")?;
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
            .context("BEGIN SQLite provider logout")?;
        sql::query(
            "UPDATE active_client_leases SET revoked_at_ms = ?4, revoke_reason = ?3 \
             WHERE revoked_at_ms IS NULL AND session_id IN (SELECT session_id FROM user_sessions \
             WHERE user_id = ?1 AND auth_provider_id = ?2 AND revoked_at_ms IS NULL)",
        )
        .bind(user_id)
        .bind(provider_id)
        .bind(reason)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .context("REVOKE SQLite provider active-client leases")?;
        sql::query(
            "DELETE FROM capacity_waiters WHERE session_id IN (SELECT session_id FROM user_sessions \
             WHERE user_id = ?1 AND auth_provider_id = ?2 AND revoked_at_ms IS NULL)",
        )
        .bind(user_id)
        .bind(provider_id)
        .execute(&mut *transaction)
        .await
        .context("DELETE SQLite provider capacity waiters")?;
        let result = sql::query(
            "UPDATE user_sessions SET revoked_at_ms = ?4, revoke_reason = ?3 \
             WHERE user_id = ?1 AND auth_provider_id = ?2 AND revoked_at_ms IS NULL",
        )
        .bind(user_id)
        .bind(provider_id)
        .bind(reason)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .with_context(|| format!("REVOKE SQLite sessions for provider {provider_id}"))?;
        let detail = serde_json::json!({
            "provider_id": provider_id,
            "revoked_sessions": result.rows_affected(),
        })
        .to_string();
        sql::query(
            "INSERT INTO auth_audit_events (occurred_at_ms, event_type, actor_user_id, \
             principal_class, detail_json) VALUES (?2, 'provider_sessions_revoked', ?1, \
             'human', ?3)",
        )
        .bind(user_id)
        .bind(now_ms)
        .bind(detail)
        .execute(&mut *transaction)
        .await
        .context("AUDIT SQLite provider logout")?;
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite provider logout")?;
        Ok(result.rows_affected())
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)] // one replay-safe provider logout transaction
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
            .context("BEGIN SQLite OIDC back-channel logout")?;
        sql::query("DELETE FROM oidc_logout_jtis WHERE expires_at_ms <= ?1")
            .bind(now_ms)
            .execute(&mut *transaction)
            .await
            .context("DELETE expired SQLite OIDC logout jtis")?;
        let inserted = sql::query(
            "INSERT OR IGNORE INTO oidc_logout_jtis (provider_id, jti, expires_at_ms) \
             VALUES (?1, ?2, ?3)",
        )
        .bind(provider_id)
        .bind(token_id)
        .bind(token_expires_at_ms)
        .execute(&mut *transaction)
        .await
        .context("INSERT SQLite OIDC logout jti")?;
        if inserted.rows_affected() == 0 {
            sql::commit(transaction)
                .await
                .context("COMMIT SQLite OIDC logout replay")?;
            return Ok(OidcBackchannelLogout::Replay);
        }
        sql::query(
            "UPDATE active_client_leases SET revoked_at_ms = ?5, \
             revoke_reason = 'oidc_backchannel_logout' WHERE revoked_at_ms IS NULL \
             AND session_id IN (SELECT session_id FROM user_sessions WHERE revoked_at_ms IS NULL \
             AND auth_provider_id = ?1 AND auth_issuer = ?2 \
             AND (?3 IS NULL OR auth_subject = ?3) AND (?4 IS NULL OR auth_sid = ?4))",
        )
        .bind(provider_id)
        .bind(issuer)
        .bind(subject)
        .bind(provider_session_id)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .context("REVOKE SQLite OIDC active-client leases")?;
        sql::query(
            "DELETE FROM capacity_waiters WHERE session_id IN (SELECT session_id FROM user_sessions \
             WHERE revoked_at_ms IS NULL AND auth_provider_id = ?1 AND auth_issuer = ?2 \
             AND (?3 IS NULL OR auth_subject = ?3) AND (?4 IS NULL OR auth_sid = ?4))",
        )
        .bind(provider_id)
        .bind(issuer)
        .bind(subject)
        .bind(provider_session_id)
        .execute(&mut *transaction)
        .await
        .context("DELETE SQLite OIDC capacity waiters")?;
        let result = sql::query(
            "UPDATE user_sessions SET revoked_at_ms = ?5, \
             revoke_reason = 'oidc_backchannel_logout' WHERE revoked_at_ms IS NULL \
             AND auth_provider_id = ?1 AND auth_issuer = ?2 \
             AND (?3 IS NULL OR auth_subject = ?3) AND (?4 IS NULL OR auth_sid = ?4)",
        )
        .bind(provider_id)
        .bind(issuer)
        .bind(subject)
        .bind(provider_session_id)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .context("REVOKE SQLite OIDC sessions")?;
        let detail = serde_json::json!({
            "provider_id": provider_id,
            "revoked_sessions": result.rows_affected(),
        })
        .to_string();
        sql::query(
            "INSERT INTO auth_audit_events (occurred_at_ms, event_type, principal_class, \
             detail_json) VALUES (?1, 'oidc_backchannel_logout', 'system', ?2)",
        )
        .bind(now_ms)
        .bind(detail)
        .execute(&mut *transaction)
        .await
        .context("AUDIT SQLite OIDC back-channel logout")?;
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite OIDC back-channel logout")?;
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
            .context("BEGIN SQLite user session replacement")?;
        let replaced = sql::query(
            "UPDATE user_sessions SET token_hash = ?3, created_at_ms = ?4, expires_at_ms = ?5, \
             last_seen_at_ms = ?6, user_agent = ?7, passkey_verified_at_ms = ?8, \
             primary_authenticated_at_ms = ?9, primary_auth_method = ?10, client_kind = ?11, \
             principal_class = ?12, auth_provider_id = ?13, auth_issuer = ?14, \
             auth_subject = ?15, auth_sid = ?16, id_token_ciphertext = ?17, \
             revoked_at_ms = NULL, revoke_reason = NULL WHERE token_hash = ?1 \
             AND user_id = ?2 AND session_id = ?18 AND revoked_at_ms IS NULL",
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
        .context("UPDATE SQLite user session for primary authentication")?;
        anyhow::ensure!(
            replaced.rows_affected() == 1,
            "previous user session is unavailable"
        );
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite user session replacement")?;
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
            .context("BEGIN SQLite user session rotation")?;
        let refresh_enabled = sql::query(
            "UPDATE users SET updated_at_ms = updated_at_ms \
             WHERE id = ?1 AND passkey_reauth_enabled = 1",
        )
        .bind(&session.user_id)
        .execute(&mut *transaction)
        .await
        .context("LOCK SQLite user Passkey refresh policy")?;
        anyhow::ensure!(
            refresh_enabled.rows_affected() == 1,
            "Passkey refresh is disabled"
        );
        let rotated = sql::query(
            "UPDATE user_sessions SET token_hash = ?3, created_at_ms = ?4, expires_at_ms = ?5, \
             last_seen_at_ms = ?6, user_agent = ?7, passkey_verified_at_ms = ?8, \
             primary_authenticated_at_ms = ?9, primary_auth_method = ?10, client_kind = ?11, \
             principal_class = ?12, auth_provider_id = ?13, auth_issuer = ?14, \
             auth_subject = ?15, auth_sid = ?16, id_token_ciphertext = ?17 \
             WHERE token_hash = ?1 AND user_id = ?2 AND session_id = ?18 \
             AND revoked_at_ms IS NULL",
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
        .context("ROTATE SQLite user session")?;
        anyhow::ensure!(
            rotated.rows_affected() == 1,
            "previous user session is unavailable"
        );
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite user session rotation")?;
        Ok(())
    }

    pub(in crate::store) async fn touch_user_session_activity(
        &self,
        token_hash: &str,
        now_ms: i64,
    ) -> Result<u64> {
        let result = sql::query(
            "UPDATE user_sessions SET last_seen_at_ms = ?2 \
             WHERE token_hash = ?1 AND revoked_at_ms IS NULL \
             AND last_seen_at_ms < ?2 - 60000",
        )
        .bind(token_hash)
        .bind(now_ms)
        .execute(&self.pool)
        .await
        .context("TOUCH SQLite user session activity")?;
        Ok(result.rows_affected())
    }

    pub(in crate::store) async fn cap_user_session_expiry(
        &self,
        user_id: &str,
        expires_at_ms: i64,
    ) -> Result<u64> {
        let result = sql::query(
            "UPDATE user_sessions SET expires_at_ms = ?2 \
             WHERE user_id = ?1 AND revoked_at_ms IS NULL AND expires_at_ms > ?2",
        )
        .bind(user_id)
        .bind(expires_at_ms)
        .execute(&self.pool)
        .await
        .with_context(|| format!("CAP SQLite user sessions for {user_id}"))?;
        Ok(result.rows_affected())
    }
}
