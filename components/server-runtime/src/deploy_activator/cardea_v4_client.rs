//! Bridge the host's durable deployment gate to Cardea's signed actions.
use super::*;
use crate::{
    oidc::{
        OidcProvider,
        cardea_v4::{DeployConsumption, Profile},
    },
    store::Store,
};
use cardea_authorization::{Error, Result as AuthorizationResult};

/// The host-specific receipt type lives downstream of the OIDC client.
pub trait DeployReceiptProfile {
    fn receipt_profile(&self, policy_revision: &str) -> ReceiptProfile;
}

impl DeployReceiptProfile for Profile {
    fn receipt_profile(&self, policy_revision: &str) -> ReceiptProfile {
        let pins = self.receipt_pins();
        ReceiptProfile {
            application_id: pins.application_id.into(),
            audience: pins.audience.into(),
            subject: pins.subject.into(),
            environment: pins.environment,
            policy_revision: policy_revision.into(),
            key_generation: pins.key_generation,
            capability_generation: pins.capability_generation,
            account_epoch: pins.account_epoch,
            kid: pins.public_key.key_id(),
            public_key: pins.public_key.clone(),
        }
    }
}

pub struct CardeaV4DeployConsumeClient {
    provider: Arc<OidcProvider>,
    store: Store,
}

impl CardeaV4DeployConsumeClient {
    pub fn new(provider: Arc<OidcProvider>, store: Store) -> Result<Self> {
        ensure!(provider.v4().is_some(), "deployment requires Cardea v4");
        Ok(Self { provider, store })
    }

    fn execute(
        &self,
        c: &Consumption,
        step: ConsumeStep,
    ) -> AuthorizationResult<ConsumptionConfirmation> {
        let profile = self.provider.v4().ok_or(Error::InvalidContract)?;
        let request = DeployConsumption {
            request_id: &c.request_id,
            intent_id: &c.intent_id,
            receipt_jti: &c.receipt_id,
            approved_digest: &c.approved_digest,
            expected_revision: u64::try_from(c.expected_revision).map_err(|error| {
                tracing::debug!(%error, "invalid deployment approval revision");
                Error::InvalidContract
            })?,
            receipt_exp: c.expires_at,
        };
        // DeployActivator runs State::activate inside spawn_blocking. Handle::block_on
        // panics if called from an async task, so never invoke this on a worker.
        let reply = tokio::runtime::Handle::current().block_on(async {
            match step {
                ConsumeStep::Consume => profile.consume_deploy(&self.store, &request).await,
                ConsumeStep::Reconcile => profile.reconcile_deploy(&self.store, &request).await,
            }
        })?;
        let confirmed_at_ms = chrono::Utc::now().timestamp_millis();
        if confirmed_at_ms / 1000 >= reply.deadline {
            return Err(Error::Expired);
        }
        Ok(ConsumptionConfirmation {
            // Cardea binds this ID in the signed URL, not the response body.
            request_id: c.request_id.clone(),
            intent_id: reply.intent_id,
            receipt_jti: reply.receipt_jti,
            approved_digest: reply.approved_digest,
            revision: i64::try_from(reply.revision).map_err(|error| {
                tracing::debug!(%error, "invalid deployment confirmation revision");
                Error::OutcomeUnknown
            })?,
            consume_until: reply.deadline,
            confirmed_at_ms,
        })
    }
}

impl DeployConsumeClient for CardeaV4DeployConsumeClient {
    fn preflight_consume(&self) -> Result<(), DeployApprovalError> {
        let profile = self
            .provider
            .v4()
            .ok_or(DeployApprovalError::InvalidRequest)?;
        tokio::runtime::Handle::current()
            .block_on(profile.preflight_deploy())
            .map_err(|error| {
                // The error chain can include details from the remote response.
                let reason = if error.is::<reqwest::Error>() {
                    "jwks_transport_failed"
                } else {
                    "jwks_check_failed"
                };
                tracing::warn!(reason, "Cardea deployment preflight failed");
                DeployApprovalError::PersistenceFailed
            })
    }

    fn consume(&self, c: &Consumption) -> AuthorizationResult<ConsumptionConfirmation> {
        self.execute(c, ConsumeStep::Consume)
    }

    fn reconcile(&self, c: &Consumption) -> AuthorizationResult<ConsumptionConfirmation> {
        self.execute(c, ConsumeStep::Reconcile)
    }
}
