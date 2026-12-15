//! A review commits to the exact install, including local authorization.
//! Only a matching live operator can hand a receipt to the signed consumer.
use super::super::product_continuation::ProductContinuation;
use super::*;
use crate::oidc::cardea_v4::{Action, Approval, Profile};
use anyhow::ensure;
use serde_json::{Value, json};

pub(super) fn registration(provider: &crate::oidc::OidcProvider) -> AuthResult<Value> {
    match provider.v4() {
        Some(p) => Ok(p.registration()),
        None => provider.cardea_device_configuration().map_err(unavailable),
    }
}

pub struct Review<'a> {
    auth: ProductRequestAuth<'a>,
    profile: &'a Profile,
    store: &'a Store,
    user: &'a crate::store::ProductUser,
    service: &'a str,
    operation: &'a str,
    credential: ProductContinuation,
    freeze: Arc<crate::machine_convergence::ConvergenceFreeze>,
    permissions: crate::core::ProductPermissionObservation,
}

impl<'a> Review<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn capture(
        auth: ProductRequestAuth<'a>,
        service: &'a str,
        operation: &'a str,
        user: &'a crate::store::ProductUser,
        verified: &AuthenticatedProductRequest,
        headers: &HeaderMap,
        freeze: Arc<crate::machine_convergence::ConvergenceFreeze>,
    ) -> Result<Self> {
        let provider = auth
            .product_authentication
            .provider("cardea")
            .context("missing provider")?;
        let profile = provider.v4().context("not v4")?;
        let session = verified
            .cookie_session
            .as_ref()
            .context("browser session required")?;
        ensure!(
            auth.product_auth_enabled
                && verified.is_person()
                && verified.device_identity.is_none()
                && verified.principal.user_id == user.id
                && verified
                    .principal
                    .role
                    .at_least(crate::admin::AdminRole::Operator)
                && provider.account() == user.username
                && session.auth_provider_id.as_deref() == Some("cardea")
                && session.auth_issuer.as_deref() == Some(provider.issuer())
                && session.auth_subject.as_deref() == Some(profile.subject()),
            "operator required"
        );
        let credential = ProductContinuation::capture(auth, Some(verified), headers)
            .map_err(|status| anyhow::anyhow!("session unavailable ({status})"))?;
        let permissions = verified
            .permissions
            .clone()
            .context("permissions unavailable")?;
        Ok(Self {
            auth,
            profile,
            store: auth.store.context("missing store")?,
            user,
            service,
            operation,
            credential,
            freeze,
            permissions,
        })
    }

    async fn action(&self, input: &Input) -> Result<(Action, String)> {
        let principal = self
            .credential
            .current(self.auth)
            .await
            .context("operator unavailable")?;
        ensure!(
            !self.freeze.is_frozen()
                && principal.user_id == self.user.id
                && principal.role.at_least(crate::admin::AdminRole::Operator),
            "installation disabled"
        );
        let provider = self
            .auth
            .product_authentication
            .provider("cardea")
            .context("provider unavailable")?;
        let policy = revision(self.auth.hub, self.user, provider).context("policy unavailable")?;
        let revision = crate::admin::hex_sha256(&serde_json::to_vec(
            input.target.as_ref().context("missing target")?,
        )?);
        let envelope = input
            .envelope_digest
            .as_deref()
            .context("missing envelope")?;
        let scope = format!(
            "artifact={} envelope={envelope} target={revision} policy={policy}",
            input.digest
        );
        let resource = serde_json::to_string(&("plugin.install", self.service, &input.plugin))?;
        let target = serde_json::to_string(&(&input.plugin, &input.version))?;
        Ok((
            self.profile
                .action(self.operation, &resource, &target, &scope, &input.machine)?,
            policy,
        ))
    }

    pub async fn submit(&self, input: &Input) -> Result<String> {
        let (action, _) = self.action(input).await?;
        self.profile
            .submit(self.store, self.operation, &action)
            .await
    }

    pub async fn consume(self, input: &Input, approval: &Approval) -> Result<Consumed<'a>> {
        let (action, _) = self.action(input).await?;
        let admission = self
            .profile
            .consume(self.store, self.operation, &action, approval)
            .await?;
        Ok(Consumed {
            review: self,
            deadline: admission.deadline,
            binding: action.binding().into(),
        })
    }
}

pub struct Consumed<'a> {
    review: Review<'a>,
    deadline: i64,
    binding: String,
}
impl Consumed<'_> {
    /// Caller must observe release trust and the Machine revision again after
    /// online admission. The installer enforces the same target through CAS.
    pub async fn start(self, input: Input) -> Result<Grant> {
        let review = self.review;
        let (action, policy) = review.action(&input).await?;
        ensure!(action.binding() == self.binding, "reviewed facts changed");
        let received = TimeSample::now();
        let expiry_ms = self
            .deadline
            .checked_mul(1000)
            .context("invalid deadline")?;
        let grant = Grant {
            input,
            operation: review.operation.to_owned(),
            service_scope: version(&json!(review.service)),
            actor: Actor::Product {
                user_id: review.user.id.clone(),
            },
            policy,
            subject: review.profile.subject().into(),
            account: review.user.username.clone(),
            credential: Source::V4(review.credential),
            provider_config: review.profile.registration(),
            hub: review.auth.hub.clone(),
            permissions: review.permissions,
            expiry_ms,
            budget: OperationBudget::new(expiry_ms, std::time::Duration::from_secs(60), received),
            start: OperationBudget::new(expiry_ms, std::time::Duration::from_secs(30), received),
            freeze: review.freeze,
        };
        ensure!(
            grant.dispatch_current()
                && grant.current(review.auth).await.is_some()
                && review
                    .store
                    .start_v4_install(review.operation, &self.binding, auth_now_ms() / 1000)
                    .await?
                && grant.dispatch_current(),
            "installation unavailable"
        );
        Ok(grant)
    }
}

#[cfg(test)]
impl<'a> Review<'a> {
    // The protocol tests exercise real verification and consumption. Start
    // the installer contract at the committed admission boundary.
    pub(crate) async fn admitted_fixture(self, input: &Input) -> Result<Consumed<'a>> {
        let (action, _) = self.action(input).await?;
        let binding = action.binding();
        let id = self.operation;
        let store = self.store;
        store.reserve_v4_intent(id, binding).await?;
        store.bind_v4_request(id, binding, "request").await?;
        let deadline = auth_now_ms() / 1000 + 60;
        if store
            .prepare_v4_consume(id, binding, "request", "receipt", 2)
            .await?
        {
            store
                .confirm_v4_consume(id, binding, "receipt", deadline)
                .await?;
        }
        Ok(Consumed {
            review: self,
            deadline,
            binding: binding.into(),
        })
    }
}

#[cfg(test)]
pub(crate) fn cardea_v4_provider(root: &std::path::Path) -> Arc<crate::oidc::OidcProvider> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;
    let _ = rustls::crypto::ring::default_provider().install_default();
    let issuer = crate::oidc::cardea_v4::ISSUER;
    let public = |n| {
        B64.encode(
            ed25519_dalek::SigningKey::from_bytes(&[n; 32])
                .verifying_key()
                .as_bytes(),
        )
    };
    let pin = |n, suffix: &str| json!({"uri":format!("{issuer}/jwks{suffix}"),"kid":format!("key-{n}"),"x":public(n)});
    let key = root.join("key");
    let config = root.join("config");
    std::fs::write(
        &key,
        json!({"kty":"OKP","crv":"Ed25519","x":public(1),"d":B64.encode([1;32])}).to_string(),
    )
    .unwrap();
    std::fs::write(&config,json!({"protocol":"v4","origin":"https://cardea.stormbird.xyz","issuer":issuer,
        "client_id":B64.encode([1;16]),"kid":B64.encode(Sha256::digest(B64.decode(public(1)).unwrap())),"client_private_key_file":key,"account_epoch":1,
        "key_generation":1,"capability_generation":1,"redirect_uri":"https://matrix.stormbird.xyz/api/auth/providers/cardea/callback",
        "subject":"owner","account":"operator","environment":"test","identity_audience":"app.test","action_audience":"app.test",
        "id_jwks":pin(2,""),"access_jwks":pin(3,"/at"),"receipt_jwks":pin(4,"/receipt")}).to_string()).unwrap();
    for path in [&key, &config] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    Arc::new(crate::oidc::OidcProvider::load(&config).unwrap())
}
