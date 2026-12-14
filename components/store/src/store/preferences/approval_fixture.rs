//! Exercise the real transactional writer with a live test session and a
//! distinct approval for each fixture mutation.
use super::{PreferenceChange, PreferenceResult, Result, Store};
use crate::store::{
    ProductUser, ProductUserSession,
    portolan::{
        BlueprintCommit, Confirmation,
        authorization::{Request, authorized},
    },
};
impl Store {
    pub async fn approved_preferences_for_test(
        &self,
        owner: &str,
        operation: &str,
        change: &PreferenceChange,
    ) -> Result<PreferenceResult> {
        let now = chrono::Utc::now().timestamp_millis();
        let id = uuid::Uuid::new_v4().simple().to_string();
        let store = self;
        if self.user_by_id(owner).await?.is_none() {
            store
                .insert_user(&ProductUser {
                    id: owner.into(),
                    username: id.clone(),
                    password_algo: "none".into(),
                    password_hash: "unavailable".into(),
                    created_at_ms: now,
                    updated_at_ms: now,
                    disabled_at_ms: None,
                })
                .await?;
        }
        let session = ProductUserSession {
            token_hash: crate::digest::hex_sha256(id.as_bytes()),
            session_id: id.clone(),
            user_id: owner.into(),
            client_kind: "browser".into(),
            principal_class: "human".into(),
            created_at_ms: now,
            expires_at_ms: now + 60000,
            last_seen_at_ms: now,
            user_agent: None,
            passkey_verified_at_ms: None,
            primary_authenticated_at_ms: now,
            primary_auth_method: None,
            revoked_at_ms: None,
            revoke_reason: None,
            auth_provider_id: Some("cardea".into()),
            auth_issuer: None,
            auth_subject: None,
            auth_sid: None,
            id_token_ciphertext: None,
        };
        store.insert_user_session(&session).await?;

        let digest = super::approval_digest(owner, &session.session_id, operation, change)?;
        let expires_ms = now + 30_000;
        let request = Request {
            purpose: crate::store::portolan::authorization::Purpose::Preference,
            session: session.clone(),
            digest: digest.clone(),
            proof: Some(id),
            proof_expires_ms: Some(expires_ms),
            registry_revision: None,
            current: Box::new(|| true),
        };
        let commit = BlueprintCommit {
            base: self.portolan_history().await?.len().try_into()?,
            digest: &digest,
            confirmation: Some(Confirmation {
                owner,
                digest: &digest,
                session: &session,
                expires_ms,
            }),
        };
        authorized(
            request,
            self.update_preferences_as(owner, operation, change, None, Some(commit)),
        )
        .await
    }
}
