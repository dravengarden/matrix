//! Users and what proves a sign-in: browser sign-ins, connected clients, API
//! tokens, devices and passkeys. All SQL on these rows is here, except in the
//! files that the test below names (`specs/changes/chg-n24pzc-hub-sunset`,
//! "Moving accounts, auth and Machines").

use anyhow::Result;

use super::{
    ActiveClientAdmission, ActiveClientClaim, ActiveClientLease, ActiveClientRelease,
    OidcBackchannelLogout, PasskeySnapshot, ProductApiToken, ProductDevice, ProductDeviceAdmission,
    ProductDeviceRefreshToken, ProductSessionAdmission, ProductUser, ProductUserSession,
    StorageBackend, Store,
};

mod admin;
pub mod drill;
pub mod file;
pub mod place;
pub(super) mod postgres;
pub(super) mod push;
pub(super) mod sqlite;
pub mod switch;

impl Store {
    /// Persist a product user. The username is normalized before insert.
    ///
    /// # Errors
    /// Returns when the id is not 32-hex, the username is taken, or the insert fails.
    pub async fn insert_user(&self, user: &ProductUser) -> Result<()> {
        self.add_user(user).await
    }

    /// Load a product user by id.
    ///
    /// # Errors
    /// Returns when the query fails.
    pub async fn user_by_id(&self, id: &str) -> Result<Option<ProductUser>> {
        dispatch_auth!(self, user_by_id(id))
    }

    /// Load a product user by normalized username.
    ///
    /// # Errors
    /// Returns when the query fails.
    pub async fn user_by_username(&self, username: &str) -> Result<Option<ProductUser>> {
        dispatch_auth!(self, user_by_username(username))
    }

    /// List product users ordered by username.
    ///
    /// # Errors
    /// Returns when the query fails.
    pub async fn list_users(&self) -> Result<Vec<ProductUser>> {
        dispatch_auth!(self, list_users())
    }

    /// Replace the stored password hash and revoke every existing login,
    /// compatibility token, and browser-authorized device in one transaction.
    ///
    /// # Errors
    /// Returns when the user is missing or the update fails.
    pub async fn update_user_password(
        &self,
        id: &str,
        password_algo: &str,
        password_hash: &str,
    ) -> Result<()> {
        let _ended = self.ending_sign_ins().await;
        dispatch_auth!(self, update_user_password(id, password_algo, password_hash))
    }

    /// Set or clear `disabled_at` and bump `updated_at`.
    ///
    /// # Errors
    /// Returns when the user is missing or the update fails.
    pub async fn set_user_disabled_at(&self, id: &str, disabled_at_ms: Option<i64>) -> Result<()> {
        let _ended = self.ending_sign_ins().await;
        dispatch_auth!(self, set_user_disabled_at(id, disabled_at_ms))
    }

    /// Persist a hashed login session.
    ///
    /// # Errors
    /// Returns when the user is missing or the insert fails.
    pub async fn insert_user_session(&self, session: &ProductUserSession) -> Result<()> {
        dispatch_auth!(self, insert_user_session(session))
    }

    /// Atomically admit a new browser/native session under the configured
    /// per-user limit. Existing sessions above a reduced limit drain naturally;
    /// a normal exact-cap admission may replace the least recently active row.
    #[allow(clippy::too_many_lines)] // one backend-neutral admission contract dispatch
    pub async fn admit_user_session(
        &self,
        session: &ProductUserSession,
        limit: u32,
        enforce: bool,
        newest_wins: bool,
    ) -> Result<ProductSessionAdmission> {
        let _ended = self.ending_sign_ins().await;
        dispatch_auth!(
            self,
            admit_user_session(session, limit, enforce, newest_wins)
        )
    }

    /// Delete one login session.
    ///
    /// # Errors
    /// Returns when the delete fails.
    pub async fn delete_user_session(&self, token_hash: &str) -> Result<()> {
        let _ended = self.ending_sign_ins().await;
        dispatch_auth!(self, delete_user_session(token_hash))
    }

    /// Delete every login session for a product user.
    ///
    /// # Errors
    /// Returns when the delete fails.
    pub async fn delete_user_sessions_for_user(&self, user_id: &str) -> Result<u64> {
        let _ended = self.ending_sign_ins().await;
        dispatch_auth!(self, delete_user_sessions_for_user(user_id))
    }

    /// List live login sessions for one product user, newest activity first.
    pub async fn list_user_sessions_for_user(
        &self,
        user_id: &str,
        now_ms: i64,
    ) -> Result<Vec<ProductUserSession>> {
        dispatch_auth!(self, list_user_sessions_for_user(user_id, now_ms))
    }

    /// Revoke one stable login-session identity owned by the caller.
    pub async fn revoke_user_session_for_user(
        &self,
        user_id: &str,
        session_id: &str,
        reason: &str,
        now_ms: i64,
    ) -> Result<u64> {
        let _ended = self.ending_sign_ins().await;
        dispatch_auth!(
            self,
            revoke_user_session_for_user(user_id, session_id, reason, now_ms)
        )
    }

    /// Revoke every live Cowboy session for one user and one configured
    /// external identity provider. Password sessions and other providers stay
    /// independent.
    pub async fn revoke_user_sessions_for_provider(
        &self,
        user_id: &str,
        provider_id: &str,
        reason: &str,
        now_ms: i64,
    ) -> Result<u64> {
        let _ended = self.ending_sign_ins().await;
        dispatch_auth!(
            self,
            revoke_user_sessions_for_provider(user_id, provider_id, reason, now_ms)
        )
    }

    /// Atomically consume a provider Logout Token jti and revoke only sessions
    /// bound to that provider identity. Replays never repeat logout effects.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)] // one replay-safe provider logout transaction
    pub async fn apply_oidc_backchannel_logout(
        &self,
        provider_id: &str,
        issuer: &str,
        subject: Option<&str>,
        provider_session_id: Option<&str>,
        token_id: &str,
        token_expires_at_ms: i64,
        now_ms: i64,
    ) -> Result<OidcBackchannelLogout> {
        let _ended = self.ending_sign_ins().await;
        dispatch_auth!(
            self,
            apply_oidc_backchannel_logout(
                provider_id,
                issuer,
                subject,
                provider_session_id,
                token_id,
                token_expires_at_ms,
                now_ms
            )
        )
    }

    /// Atomically replace one cookie session after primary authentication.
    pub async fn replace_user_session(
        &self,
        previous_token_hash: &str,
        session: &ProductUserSession,
    ) -> Result<()> {
        let _ended = self.ending_sign_ins().await;
        dispatch_auth!(self, replace_user_session(previous_token_hash, session))
    }

    /// Replace one cookie session atomically after a successful Passkey assertion.
    pub async fn rotate_user_session(
        &self,
        previous_token_hash: &str,
        session: &ProductUserSession,
    ) -> Result<()> {
        let _ended = self.ending_sign_ins().await;
        dispatch_auth!(self, rotate_user_session(previous_token_hash, session))
    }

    /// Coarsely record real browser activity without writing on every input event.
    pub async fn touch_user_session_activity(&self, token_hash: &str, now_ms: i64) -> Result<u64> {
        dispatch_auth!(self, touch_user_session_activity(token_hash, now_ms))
    }

    /// Shorten any extended sessions when Passkey refresh is disabled or removed.
    pub async fn cap_user_session_expiry(&self, user_id: &str, expires_at_ms: i64) -> Result<u64> {
        let _ended = self.ending_sign_ins().await;
        dispatch_auth!(self, cap_user_session_expiry(user_id, expires_at_ms))
    }

    /// Claim or renew one logical interactive-client lease. Admission is
    /// serialized by the storage backend so every Controller process observes
    /// the same service and per-user limits.
    #[allow(clippy::too_many_lines)] // one serialized fairness, reservation, and lease transaction
    pub async fn claim_active_client(
        &self,
        claim: &ActiveClientClaim,
    ) -> Result<ActiveClientAdmission> {
        dispatch_auth!(self, claim_active_client(claim))
    }

    /// Extend a live lease only when its fencing token still matches.
    pub async fn heartbeat_active_client(
        &self,
        client_id: &str,
        fencing_token: i64,
        now_ms: i64,
        lease_ms: i64,
    ) -> Result<bool> {
        dispatch_auth!(
            self,
            heartbeat_active_client(client_id, fencing_token, now_ms, lease_ms)
        )
    }

    /// Release a live lease using fencing, then reserve the freed slot for the
    /// next fair waiter. Returns whether this caller owned the lease.
    pub async fn release_active_client(&self, release: &ActiveClientRelease<'_>) -> Result<bool> {
        dispatch_auth!(self, release_active_client(release))
    }

    /// Release one of this account's live logical clients. The user predicate
    /// and fencing token are checked in the same database update so a stale UI
    /// cannot disconnect a replacement lease or another account's client.
    pub async fn release_active_client_for_user(
        &self,
        user_id: &str,
        release: &ActiveClientRelease<'_>,
    ) -> Result<bool> {
        dispatch_auth!(self, release_active_client_for_user(user_id, release))
    }

    /// List this account's live logical clients for account/security UI.
    pub async fn list_active_clients_for_user(
        &self,
        user_id: &str,
        now_ms: i64,
    ) -> Result<Vec<ActiveClientLease>> {
        dispatch_auth!(self, list_active_clients_for_user(user_id, now_ms))
    }

    /// Revoke every API token for a product user.
    ///
    /// # Errors
    /// Returns when the update fails.
    pub async fn revoke_user_api_tokens_for_user(&self, user_id: &str) -> Result<u64> {
        dispatch_auth!(self, revoke_user_api_tokens_for_user(user_id))
    }

    /// Persist the security audit record for one short-lived, sender-bound
    /// automation credential. No token or public key is written to storage.
    pub async fn record_automation_credential_issued(
        &self,
        user_id: &str,
        credential_id: &str,
        name: &str,
        scopes: &[String],
        expires_at_ms: i64,
        now_ms: i64,
    ) -> Result<()> {
        dispatch_auth!(
            self,
            record_automation_credential_issued(
                user_id,
                credential_id,
                name,
                scopes,
                expires_at_ms,
                now_ms
            )
        )
    }

    /// Persist a hashed personal access token. The plaintext secret is never stored.
    ///
    /// # Errors
    /// Returns when the user is missing, the hash is taken, or the insert fails.
    pub async fn insert_user_api_token(&self, token: &ProductApiToken) -> Result<()> {
        dispatch_auth!(self, insert_user_api_token(token))
    }

    /// Load a personal access token by stored token hash.
    ///
    /// # Errors
    /// Returns when the query fails.
    pub async fn user_api_token_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<ProductApiToken>> {
        dispatch_auth!(self, user_api_token_by_hash(token_hash))
    }

    /// List a user's own unrevoked personal access tokens.
    ///
    /// # Errors
    /// Returns when the query fails.
    pub async fn list_user_api_tokens_for_user(
        &self,
        user_id: &str,
    ) -> Result<Vec<ProductApiToken>> {
        dispatch_auth!(self, list_user_api_tokens_for_user(user_id))
    }

    /// Revoke one of a user's own tokens. Other users' ids are a no-op.
    ///
    /// # Errors
    /// Returns when the update fails.
    pub async fn revoke_user_api_token_for_user(
        &self,
        user_id: &str,
        token_id: &str,
    ) -> Result<u64> {
        dispatch_auth!(self, revoke_user_api_token_for_user(user_id, token_id))
    }

    /// Stamp `last_used_at` at most once per ten minutes.
    ///
    /// # Errors
    /// Returns when the update fails.
    pub async fn touch_user_api_token_last_used(&self, token_id: &str, now_ms: i64) -> Result<u64> {
        dispatch_auth!(self, touch_user_api_token_last_used(token_id, now_ms))
    }

    /// Atomically persist a browser-approved device and its first refresh token.
    pub async fn insert_user_device(
        &self,
        device: &ProductDevice,
        refresh: &ProductDeviceRefreshToken,
    ) -> Result<()> {
        dispatch_auth!(self, insert_user_device(device, refresh))
    }

    /// Atomically admit a new authorized CLI/ACP client. Existing clients are
    /// never evicted implicitly: when a configured limit is reached the user
    /// must revoke a client they recognize before enrolling another one.
    pub async fn admit_user_device(
        &self,
        device: &ProductDevice,
        refresh: &ProductDeviceRefreshToken,
        limit: u32,
        enforce: bool,
    ) -> Result<ProductDeviceAdmission> {
        dispatch_auth!(self, admit_user_device(device, refresh, limit, enforce))
    }

    /// List a user's active device sessions without returning credential hashes.
    pub async fn list_user_devices_for_user(&self, user_id: &str) -> Result<Vec<ProductDevice>> {
        dispatch_auth!(self, list_user_devices_for_user(user_id))
    }

    /// Resolve a refresh token to its device and rotation record.
    pub async fn user_device_refresh_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<(ProductDevice, ProductDeviceRefreshToken)>> {
        dispatch_auth!(self, user_device_refresh_by_hash(token_hash))
    }

    /// Consume one refresh token and insert its replacement in one transaction.
    pub async fn rotate_user_device_refresh(
        &self,
        previous_token_hash: &str,
        refresh: &ProductDeviceRefreshToken,
        now_ms: i64,
    ) -> Result<bool> {
        dispatch_auth!(
            self,
            rotate_user_device_refresh(previous_token_hash, refresh, now_ms)
        )
    }

    /// Revoke one device owned by a product user.
    pub async fn revoke_user_device_for_user(
        &self,
        user_id: &str,
        device_id: &str,
        now_ms: i64,
    ) -> Result<u64> {
        dispatch_auth!(
            self,
            revoke_user_device_for_user(user_id, device_id, now_ms)
        )
    }

    /// Revoke a device after refresh-token replay is detected.
    pub async fn revoke_user_device(&self, device_id: &str, now_ms: i64) -> Result<u64> {
        dispatch_auth!(self, revoke_user_device(device_id, now_ms))
    }

    /// Revoke every device session for a disabled product user.
    pub async fn revoke_user_devices_for_user(&self, user_id: &str, now_ms: i64) -> Result<u64> {
        dispatch_auth!(self, revoke_user_devices_for_user(user_id, now_ms))
    }

    /// Coarsely update device activity without writing on every API request.
    pub async fn touch_user_device_last_used(&self, device_id: &str, now_ms: i64) -> Result<u64> {
        dispatch_auth!(self, touch_user_device_last_used(device_id, now_ms))
    }

    pub async fn list_user_passkeys(
        &self,
        user_id: &str,
    ) -> Result<Vec<crate::passkey::UserPasskey>> {
        if let Some(namespace) = self.passkey_storage.get() {
            return crate::core_passkeys::list_user(namespace, user_id).await;
        }
        dispatch_auth!(self, list_user_passkeys(user_id))
    }

    pub async fn insert_user_passkey(&self, passkey: &crate::passkey::UserPasskey) -> Result<()> {
        if let Some(namespace) = self.passkey_storage.get() {
            return crate::core_passkeys::insert_user(namespace, passkey).await;
        }
        dispatch_auth!(self, insert_user_passkey(passkey))
    }

    pub async fn delete_user_passkey(&self, user_id: &str, passkey_id: &str) -> Result<u64> {
        if let Some(namespace) = self.passkey_storage.get() {
            let affected =
                crate::core_passkeys::delete_user(namespace, user_id, passkey_id).await?;
            if affected == 1 && crate::core_passkeys::count_user(namespace, user_id).await? == 0 {
                dispatch_auth!(self, clear_user_passkey_reauth(user_id))?;
            }
            return Ok(affected);
        }
        dispatch_auth!(self, delete_user_passkey(user_id, passkey_id))
    }

    pub async fn update_user_passkey(
        &self,
        user_id: &str,
        passkey_id: &str,
        passkey_json: &str,
        now_ms: i64,
    ) -> Result<()> {
        if let Some(namespace) = self.passkey_storage.get() {
            return crate::core_passkeys::update_user(
                namespace,
                user_id,
                passkey_id,
                passkey_json,
                now_ms,
            )
            .await;
        }
        dispatch_auth!(
            self,
            update_user_passkey(user_id, passkey_id, passkey_json, now_ms)
        )
    }

    pub async fn user_passkey_policy(
        &self,
        user_id: &str,
    ) -> Result<Option<crate::passkey::PasskeyPolicy>> {
        let mut policy = dispatch_auth!(self, user_passkey_policy(user_id))?;
        if let (Some(namespace), Some(policy)) = (self.passkey_storage.get(), policy.as_mut()) {
            policy.passkey_count = crate::core_passkeys::count_user(namespace, user_id).await?;
        }
        Ok(policy)
    }

    pub async fn set_user_passkey_reauth(
        &self,
        user_id: &str,
        enabled: bool,
        reauth_after_ms: i64,
    ) -> Result<()> {
        if let Some(namespace) = self.passkey_storage.get() {
            anyhow::ensure!(
                crate::passkey::valid_reauth_interval(reauth_after_ms),
                "Passkey refresh interval is unsupported"
            );
            if enabled {
                anyhow::ensure!(
                    crate::core_passkeys::count_user(namespace, user_id).await? > 0,
                    "user not found or no Passkey is registered"
                );
            }
            return dispatch_auth!(
                self,
                set_user_passkey_reauth_flags(user_id, enabled, reauth_after_ms)
            );
        }
        dispatch_auth!(
            self,
            set_user_passkey_reauth(user_id, enabled, reauth_after_ms)
        )
    }

    pub async fn upsert_external_passkey_ceremony(
        &self,
        ceremony: &crate::passkey::ExternalPasskeyCeremonyRecord,
    ) -> Result<()> {
        if let Some(namespace) = self.passkey_storage.get() {
            return crate::core_passkeys::upsert_ceremony(namespace, ceremony).await;
        }
        dispatch_auth!(self, upsert_external_passkey_ceremony(ceremony))
    }

    pub async fn external_passkey_ceremony(
        &self,
        transaction_hash: &str,
        now_ms: i64,
    ) -> Result<Option<crate::passkey::ExternalPasskeyCeremonyRecord>> {
        if let Some(namespace) = self.passkey_storage.get() {
            return crate::core_passkeys::ceremony(namespace, transaction_hash, now_ms).await;
        }
        dispatch_auth!(self, external_passkey_ceremony(transaction_hash, now_ms))
    }

    pub async fn touch_user_last_step_up(&self, user_id: &str, now_ms: i64) -> Result<()> {
        dispatch_auth!(self, touch_user_last_step_up(user_id, now_ms))
    }

    pub async fn list_admin_passkeys(
        &self,
        account: &str,
    ) -> Result<Vec<crate::passkey::UserPasskey>> {
        if let Some(namespace) = self.passkey_storage.get() {
            return crate::core_passkeys::list_admin(namespace, account).await;
        }
        dispatch_auth!(self, list_admin_passkeys(account))
    }

    pub async fn insert_admin_passkey(&self, passkey: &crate::passkey::UserPasskey) -> Result<()> {
        if let Some(namespace) = self.passkey_storage.get() {
            return crate::core_passkeys::insert_admin(namespace, passkey).await;
        }
        dispatch_auth!(self, insert_admin_passkey(passkey))
    }

    pub async fn delete_admin_passkey(&self, account: &str, passkey_id: &str) -> Result<u64> {
        if let Some(namespace) = self.passkey_storage.get() {
            return crate::core_passkeys::delete_admin(namespace, account, passkey_id).await;
        }
        dispatch_auth!(self, delete_admin_passkey(account, passkey_id))
    }

    pub async fn update_admin_passkey(
        &self,
        account: &str,
        passkey_id: &str,
        passkey_json: &str,
        now_ms: i64,
    ) -> Result<()> {
        if let Some(namespace) = self.passkey_storage.get() {
            return crate::core_passkeys::update_admin(
                namespace,
                account,
                passkey_id,
                passkey_json,
                now_ms,
            )
            .await;
        }
        dispatch_auth!(
            self,
            update_admin_passkey(account, passkey_id, passkey_json, now_ms)
        )
    }

    pub async fn count_admin_passkeys(&self, account: &str) -> Result<u32> {
        if let Some(namespace) = self.passkey_storage.get() {
            return crate::core_passkeys::count_admin(namespace, account).await;
        }
        dispatch_auth!(self, count_admin_passkeys(account))
    }

    pub async fn export_passkey_snapshot(&self) -> Result<PasskeySnapshot> {
        dispatch_auth!(self, export_passkey_snapshot())
    }
}

#[cfg(test)]
mod tests {
    const ALLOWED: [&str; 29] = [
        // Core passkeys, their own source.
        "components/store/src/core_passkeys.rs",
        // The move into a file of its own.
        "components/store/src/store/auth/file.rs",
        "components/store/src/store/auth/place.rs",
        "components/store/src/store/auth/postgres/clients.rs",
        "components/store/src/store/auth/postgres/devices.rs",
        "components/store/src/store/auth/postgres/passkeys.rs",
        "components/store/src/store/auth/postgres/sessions.rs",
        "components/store/src/store/auth/postgres/tokens.rs",
        "components/store/src/store/auth/postgres/users.rs",
        "components/store/src/store/auth/sqlite/clients.rs",
        "components/store/src/store/auth/sqlite/devices.rs",
        "components/store/src/store/auth/sqlite/passkeys.rs",
        "components/store/src/store/auth/sqlite/sessions.rs",
        "components/store/src/store/auth/sqlite/tokens.rs",
        "components/store/src/store/auth/sqlite/users.rs",
        // Which pushes of an automation a browser takes, joined with its rows.
        "components/store/src/store/automations/push.rs",
        // Each the only source of its own tables.
        "components/store/src/store/browser_devices.rs",
        "components/store/src/store/cardea_operations.rs",
        "components/store/src/store/cardea_v4.rs",
        // The copy from PostgreSQL to SQLite.
        "components/store/src/store/copy.rs",
        "components/store/src/store/core_security.rs",
        // A passkey proof raises the sign-in in one transaction.
        "components/store/src/store/passkey_step_up.rs",
        // A confirmation reads the sign-in, and the mirror reads the browsers,
        // each in its own transaction.
        "components/store/src/store/portolan.rs",
        "components/store/src/store/push_subscriptions.rs",
        // Join a session with the name of its owner.
        "components/store/src/store/restore.rs",
        // Names of the tables only. The move of a session leaves them alone.
        "components/store/src/store/session_export.rs",
        "components/store/src/store/sqlite/startup/index_reads.rs",
        // Tests of the migrations.
        "src/migration_policy.rs",
        // Names of the tables only.
        "src/portolan/registry.rs",
    ];

    /// A statement elsewhere would use the rows a move leaves behind.
    #[test]
    fn only_these_files_name_the_auth_tables() {
        let tables = [
            "users",
            "user_sessions",
            "user_api_tokens",
            "user_passkeys",
            "admin_passkeys",
            "user_devices",
            "user_device_refresh_tokens",
            "active_client_leases",
            "capacity_waiters",
            "oidc_logout_jtis",
            "auth_audit_events",
            "external_passkey_ceremonies",
            "core_security_authority",
            "browser_device_bindings",
            "cardea_operations",
            "cardea_operation_capacity",
            "cardea_v4_logins",
            "cardea_v4_proofs",
            "cardea_v4_intents",
            "web_push_subscriptions",
            "web_push_subscription_capabilities",
        ];
        assert_eq!(
            crate::store::test_table_files::files_naming(&tables),
            ALLOWED
        );
    }
}
