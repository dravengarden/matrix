//! Core continuation of one freshly authenticated confirmation. Durable Actor
//! data cannot construct this type. No credential secret, proof nonce, or grant
//! is copied into a journal, Machine command, or diagnostic response.

use super::*;
use crate::admin::{AdminRole, hex_sha256};
use crate::operation_budget::{OperationBudget, TimeSample};
use crate::plugin_operation::{Actor, UninstallIntent};
use anyhow::{Result, ensure};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

enum Credential {
    Agent {
        parent: Box<crate::core::SessionMeta>,
        permissions: crate::core::ProductPermissionObservation,
    },
    Cardea(Box<super::cardea_grant::Grant>),
    Product(super::product_continuation::ProductContinuation),
    #[cfg(unix)]
    Host(Arc<crate::local_operator::Grant>),
    Admin {
        token_hash: String,
    },
}

// Intentionally no Clone, Debug, Serialize, or Deserialize on either authority.
pub struct OperatorApproval {
    installation_requires_review: bool,
    service: String,
    actor: Actor,
    credential: Credential,
    received: TimeSample,
}

fn installation_requires_review(auth: ProductRequestAuth<'_>) -> bool {
    auth.product_authentication
        .provider("cardea")
        .is_some_and(|p| p.v4().is_some())
}

impl OperatorApproval {
    /// A native session's live product authority, never a host delegation or
    /// a synthetic browser cookie. Captured only after gateway admission.
    pub fn capture_agent(
        auth: ProductRequestAuth<'_>,
        service: &str,
        parent: &crate::core::SessionMeta,
        authenticated: &AuthenticatedProductRequest,
    ) -> Result<Self, StatusCode> {
        let permissions = authenticated
            .permissions
            .clone()
            .ok_or(StatusCode::FORBIDDEN)?;
        if parent.system
            || parent.closing
            || parent.owner_user_id.as_deref() != Some(&authenticated.principal.user_id)
            || !authenticated.principal.role.at_least(AdminRole::Operator)
        {
            return Err(StatusCode::FORBIDDEN);
        }
        Ok(Self {
            installation_requires_review: installation_requires_review(auth),
            service: service.to_owned(),
            actor: Actor::Product {
                user_id: authenticated.principal.user_id.clone(),
            },
            credential: Credential::Agent {
                parent: Box::new(parent.clone()),
                permissions,
            },
            received: TimeSample::now(),
        })
    }
    fn require_general_purpose(&self) -> Result<()> {
        ensure!(
            !matches!(self.credential, Credential::Cardea(_)),
            "Cardea installation approval has a closed purpose"
        );
        Ok(())
    }
    pub fn capture_cardea(service: &str, grant: super::cardea_grant::Grant) -> Self {
        Self {
            installation_requires_review: false,
            service: service.to_owned(),
            actor: grant.actor(),
            credential: Credential::Cardea(Box::new(grant)),
            received: TimeSample::now(),
        }
    }

    fn cardea_installation_matches(
        &self,
        machine: &str,
        desired: &crate::machine_protocol::DesiredPlugin,
        operation: &str,
        target: &crate::machine_protocol::plugin_install::InstallTarget,
    ) -> bool {
        match &self.credential {
            Credential::Cardea(grant) => {
                grant.matches_service(&self.service)
                    && grant.matches(machine, desired, operation, target)
            }
            _ => true,
        }
    }

    fn cardea_dispatch_current(&self) -> bool {
        match &self.credential {
            Credential::Cardea(grant) => grant.dispatch_current(),
            _ => true,
        }
    }

    fn installation_expiry(&self) -> i64 {
        let default = self.received.deadline_ms(Duration::from_mins(5));
        match &self.credential {
            Credential::Cardea(grant) => default.min(grant.expires_at_ms()),
            _ => default,
        }
    }
    fn cardea_auth_sync_current(&self, before_install: bool) -> bool {
        match &self.credential {
            Credential::Cardea(grant) if before_install => grant.dispatch_current(),
            Credential::Cardea(grant) => grant.continuation_current(),
            _ => true,
        }
    }
    #[cfg(unix)]
    pub fn capture_host(
        service: &str,
        grant: Arc<crate::local_operator::Grant>,
    ) -> Result<Self, StatusCode> {
        if !grant.current() {
            return Err(StatusCode::FORBIDDEN);
        }
        Ok(Self {
            installation_requires_review: false,
            service: service.to_owned(),
            actor: grant.actor(),
            credential: Credential::Host(grant),
            received: TimeSample::now(),
        })
    }

    pub fn capture(
        auth: ProductRequestAuth<'_>,
        service: &str,
        authenticated: Option<&AuthenticatedProductRequest>,
        headers: &HeaderMap,
    ) -> Result<Self, StatusCode> {
        let received = TimeSample::now();
        // Preserve middleware precedence once; later checks never switch to a
        // second cookie, a new login, another actor, or local-auth fallback.
        let (actor, credential) =
            if let Ok(principal) = require_admin_role(auth.hub, headers, AdminRole::Operator) {
                let token = crate::admin::cookie_token(headers).ok_or(StatusCode::UNAUTHORIZED)?;
                (
                    Actor::Admin {
                        account: principal.account,
                    },
                    Credential::Admin {
                        token_hash: hex_sha256(token.as_bytes()),
                    },
                )
            } else {
                let mut approval = Self::capture_product(auth, service, authenticated, headers)?;
                approval.received = received;
                return Ok(approval);
            };
        Ok(Self {
            installation_requires_review: installation_requires_review(auth),
            service: service.to_owned(),
            actor,
            credential,
            received,
        })
    }

    /// Product-only continuations must not inherit the separate admin-cookie
    /// precedence used by Plugin administration.
    pub fn capture_product(
        auth: ProductRequestAuth<'_>,
        service: &str,
        authenticated: Option<&AuthenticatedProductRequest>,
        headers: &HeaderMap,
    ) -> Result<Self, StatusCode> {
        let received = TimeSample::now();
        let verified = authenticated.ok_or(StatusCode::UNAUTHORIZED)?;
        if !verified.principal.role.at_least(AdminRole::Operator) {
            return Err(StatusCode::FORBIDDEN);
        }
        // Automation read scopes must never become Plugin mutation authority.
        if verified
            .device_identity
            .as_ref()
            .is_some_and(|identity| identity.is_automation())
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let credential =
            Credential::Product(super::product_continuation::ProductContinuation::capture(
                auth,
                authenticated,
                headers,
            )?);
        Ok(Self {
            installation_requires_review: installation_requires_review(auth),
            service: service.to_owned(),
            actor: Actor::Product {
                user_id: verified.principal.user_id.clone(),
            },
            credential,
            received,
        })
    }

    pub fn actor(&self) -> &Actor {
        &self.actor
    }

    /// A fresh confirmation of one CLOSED local recovery action, not renewal of
    /// the original uninstall or a capability to reactivate anything. Consuming
    /// self also consumes failures: later login/role repair cannot revive it.
    pub async fn authorize_resolution(
        self,
        auth: ProductRequestAuth<'_>,
        service: &str,
        intent: crate::plugin_operation::resolution::ResolutionIntent,
    ) -> Result<crate::plugin_operation::resolution::ResolutionPermit> {
        use crate::plugin_operation::resolution::ResolutionPermit;
        self.require_general_purpose()?;
        intent.validate()?;
        let budget =
            OperationBudget::new(intent.expires_at_ms, Duration::from_mins(1), self.received);
        ensure!(
            self.service == service && intent.service_id == service && self.actor == intent.actor,
            "resolution confirmation owner changed"
        );
        ensure!(
            !budget.expired()
                && self.current_operator(auth).await.as_ref() == Some(&self.actor)
                && !budget.expired(),
            "resolution confirmation is no longer authorized"
        );
        Ok(ResolutionPermit::new(intent, budget))
    }

    pub fn bind(self, intent: &UninstallIntent) -> Result<UninstallAuthority> {
        self.require_general_purpose()?;
        ensure!(
            self.actor == intent.actor && self.service == intent.service_id,
            "Plugin confirmation owner changed"
        );
        Ok(UninstallAuthority {
            request_digest: intent.machine_step()?.request_digest()?,
            budget: OperationBudget::new(
                intent.expires_at_ms,
                Duration::from_mins(5),
                self.received,
            ),
            approval: self,
            revoked: AtomicBool::new(false),
        })
    }

    // A separate closed operation kind; an uninstall/resolution grant cannot
    // be converted into a telemetry binding or used to restore old credentials.
    pub fn bind_telemetry(
        self,
        intent: &crate::telemetry_binding::Intent,
    ) -> Result<TelemetryBindingAuthority> {
        self.require_general_purpose()?;
        ensure!(
            self.actor == intent.actor && self.service == intent.service_id,
            "binding confirmation owner changed"
        );
        Ok(TelemetryBindingAuthority {
            request_digest: intent.machine_step()?.request_digest()?,
            budget: OperationBudget::new(
                intent.expires_at_ms,
                Duration::from_mins(1),
                self.received,
            ),
            approval: self,
            revoked: AtomicBool::new(false),
        })
    }

    pub async fn current_operator(&self, auth: ProductRequestAuth<'_>) -> Option<Actor> {
        if let Credential::Cardea(grant) = &self.credential {
            return grant.current(auth).await;
        }
        #[cfg(unix)]
        if let Credential::Host(grant) = &self.credential {
            return grant.current().then(|| grant.actor());
        }
        if let Credential::Admin { token_hash } = &self.credential {
            return admin_identities(auth.hub)
                .principal_by_token_hash(token_hash, auth_now_ms())
                .filter(|p| p.role.at_least(AdminRole::Operator))
                .map(|p| Actor::Admin { account: p.account });
        }
        self.current_product_operator(auth)
            .await
            .map(|principal| Actor::Product {
                user_id: principal.user_id,
            })
    }

    pub async fn current_product_operator(
        &self,
        auth: ProductRequestAuth<'_>,
    ) -> Option<ProductPrincipal> {
        let principal = match &self.credential {
            Credential::Product(continuation) => continuation.current(auth).await?,
            Credential::Agent {
                parent,
                permissions,
            } => {
                let owner = parent.owner_user_id.as_deref()?;
                let user = auth.store?.user_by_id(owner).await.ok()??;
                let current = auth.hub.session_info(&parent.id)?.meta;
                if user.disabled_at_ms.is_some()
                    || !permissions.current(auth.hub, &user.username)
                    || current.system
                    || current.closing
                    || current.owner_user_id != parent.owner_user_id
                    || current.provider_generation_digest != parent.provider_generation_digest
                    || current.provider != parent.provider
                    || current.provider_version != parent.provider_version
                    || current.cwd != parent.cwd
                    || current.provider_auth_generation != parent.provider_auth_generation
                    || current.machine_id != parent.machine_id
                    || current.execution_binding != parent.execution_binding
                    || current.agent_session_id != parent.agent_session_id
                {
                    return None;
                }
                super::product_principal(auth.hub, &user)
            }
            _ => return None,
        };
        (principal.role.at_least(AdminRole::Operator)
            && self.actor
                == (Actor::Product {
                    user_id: principal.user_id.clone(),
                }))
        .then_some(principal)
    }
}

mod installation;
pub use installation::{InstallationAuthority, InstallationReconciliationAuthority};
mod telemetry_export;
pub use telemetry_export::TelemetryExportAuthority;
mod telemetry_resolution;
pub use telemetry_resolution::TelemetryResolutionAuthority;
pub mod telemetry_recovery;
pub use telemetry_recovery::TelemetryRecoveryAuthority;

pub struct UninstallAuthority {
    approval: OperatorApproval,
    request_digest: String,
    budget: OperationBudget,
    revoked: AtomicBool,
}

impl UninstallAuthority {
    pub async fn check(
        &self,
        auth: ProductRequestAuth<'_>,
        service: &str,
        intent: &UninstallIntent,
    ) -> bool {
        let valid = self.within_budget()
            && self.approval.service == service
            && intent
                .machine_step()
                .and_then(|step| step.request_digest())
                .is_ok_and(|digest| digest == self.request_digest)
            && self.approval.current_operator(auth).await.as_ref() == Some(&self.approval.actor)
            && self.within_budget();
        if !valid {
            self.revoke();
        }
        valid
    }

    pub fn revoke(&self) {
        self.revoked.store(true, Ordering::Release);
    }

    pub fn within_budget(&self) -> bool {
        !self.revoked.load(Ordering::Acquire) && !self.budget.expired()
    }
}

// Reader release: the authority is exercised in hermetic tests, not exposed by
// a production mutation endpoint. Intentionally no Clone/serde/Debug.
pub struct TelemetryBindingAuthority {
    approval: OperatorApproval,
    request_digest: crate::machine_protocol::telemetry_binding::BindingDigest,
    budget: OperationBudget,
    revoked: AtomicBool,
}

impl TelemetryBindingAuthority {
    pub fn constrain_to_preview(mut self, preview: OperationBudget) -> Self {
        self.budget = self.budget.intersect(preview);
        self
    }

    pub fn revoke(&self) {
        self.revoked.store(true, Ordering::Release);
    }
    pub async fn check(
        &self,
        auth: ProductRequestAuth<'_>,
        service: &str,
        intent: &crate::telemetry_binding::Intent,
    ) -> bool {
        let valid = self.within_budget()
            && self.approval.service == service
            && intent
                .machine_step()
                .and_then(|s| s.request_digest())
                .is_ok_and(|d| d == self.request_digest)
            && self.approval.current_operator(auth).await.as_ref() == Some(&self.approval.actor)
            && self.within_budget();
        if !valid {
            self.revoke();
        }
        valid
    }

    pub fn within_budget(&self) -> bool {
        !self.revoked.load(Ordering::Acquire) && !self.budget.expired()
    }
}

#[cfg(test)]
mod tests;
