//! Record a fresh local Passkey step-up assertion on a live cookie session
//! without extending its primary-login deadline or requiring periodic rotation.

use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result};

use super::{StorageBackend, Store};

impl Store {
    pub async fn touch_user_session_passkey_verified(
        &self,
        token_hash: &str,
        now_ms: i64,
    ) -> Result<u64> {
        match self.auth_rows()? {
            StorageBackend::Postgres(db) => {
                let result = sql::query(
                    "UPDATE user_sessions \
                     SET passkey_verified_at = to_timestamp($2::double precision / 1000) \
                     WHERE token_hash = $1 AND revoked_at IS NULL",
                )
                .bind(token_hash)
                .bind(now_ms)
                .execute(&db.pool)
                .await
                .context("TOUCH user session Passkey verification")?;
                Ok(result.rows_affected())
            }
            StorageBackend::Sqlite(db) => {
                let result = sql::query(
                    "UPDATE user_sessions \
                     SET passkey_verified_at_ms = ?2 \
                     WHERE token_hash = ?1 AND revoked_at_ms IS NULL",
                )
                .bind(token_hash)
                .bind(now_ms)
                .execute(&db.pool)
                .await
                .context("TOUCH SQLite user session Passkey verification")?;
                Ok(result.rows_affected())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{ProductUser, ProductUserSession};

    #[tokio::test]
    async fn touch_user_session_passkey_verified_updates_proof_without_changing_expiry() {
        let root = std::env::temp_dir().join(format!(
            "cowboy-passkey-step-up-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let url = format!("sqlite://{}", root.join("store.sqlite").display());
        let store = Store::connect(&url, root.join("artifacts")).await.unwrap();
        store.migrate().await.unwrap();

        let now = 1_700_000_000_000_i64;
        let user = ProductUser {
            id: "a".repeat(32),
            username: "owner".to_owned(),
            password_algo: crate::product_auth::PASSWORD_ALGO_ARGON2ID.to_owned(),
            password_hash: crate::product_auth::hash_password("Correct-horse-bat1").unwrap(),
            created_at_ms: now,
            updated_at_ms: now,
            disabled_at_ms: None,
        };
        store.insert_user(&user).await.unwrap();

        let token_hash = "aa".repeat(32);
        let session = ProductUserSession {
            token_hash: token_hash.clone(),
            session_id: "step-up-session-0000000000000002".to_owned(),
            user_id: user.id.clone(),
            client_kind: "browser".to_owned(),
            principal_class: "human".to_owned(),
            created_at_ms: now,
            expires_at_ms: now + 86_400_000,
            last_seen_at_ms: now,
            user_agent: None,
            passkey_verified_at_ms: None,
            primary_authenticated_at_ms: now - 600_000,
            primary_auth_method: Some("better-auth".to_owned()),
            revoked_at_ms: None,
            revoke_reason: None,
            auth_provider_id: Some("better-auth".to_owned()),
            auth_issuer: Some("https://auth.example.com/api/auth".to_owned()),
            auth_subject: Some("ba_user_01".to_owned()),
            auth_sid: Some("sid-1".to_owned()),
            id_token_ciphertext: None,
        };
        store.insert_user_session(&session).await.unwrap();

        // Even with periodic Passkey reauth disabled (default), recording step-up succeeds
        // and preserves expires_at_ms and primary_authenticated_at_ms.
        let updated = store
            .touch_user_session_passkey_verified(&token_hash, now + 5_000)
            .await
            .unwrap();
        assert_eq!(updated, 1);
        let loaded = store
            .user_session_by_token_hash(&token_hash)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(loaded.passkey_verified_at_ms, Some(now + 5_000));
        assert_eq!(loaded.expires_at_ms, session.expires_at_ms);
        assert_eq!(
            loaded.primary_authenticated_at_ms,
            session.primary_authenticated_at_ms
        );

        let _ = std::fs::remove_dir_all(root);
    }
}
