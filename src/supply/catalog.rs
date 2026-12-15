//! Controller selection on exact, owner-visible, immutable catalog edges.
pub mod custom;
pub mod grants;
pub mod openrouter;
use super::{
    custody::{Launch, PinnedLaunch, Projection, SignedLaunch, SignedPinnedLaunch},
    descriptor::Verified,
    pi::{Inference, ServingHostPin},
};
use crate::{
    provider_service::ProviderAuthService,
    store::{
        Store,
        supply::{Card, Evidence, Facet, Lineage, Pin, Selector, Task},
    },
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Initiator {
    Person,
    Agent,
}
pub(crate) mod sealed {
    pub trait Installed {}
}
/// Only the Controller's signed release catalog can supply launch evidence.
pub trait PiCatalog: sealed::Installed {
    fn signed_pi(
        &self,
    ) -> Option<(
        String,
        crate::store::provider_accounts::agent_use::PiManifest,
    )>;
}

pub struct Admission<'a> {
    pub catalog: &'a dyn PiCatalog,
    pub initiator: Initiator,
    pub owner: &'a str,
    pub agent: &'a Pin,
    pub selection: Selector<'a>,
    pub projection: &'a Projection,
    pub descriptor: &'a Verified,
    pub operation_id: &'a str,
    pub machine_key: &'a str,
    pub input: &'a str,
}
impl Admission<'_> {
    fn verify_method(&self, row: &crate::store::reader_floor::AccountMetadata) -> Result<String> {
        use crate::store::provider_accounts::agent_use::{
            AgentInitiatedUse, effective_agent_initiated_use, interactive_only, pi_methods,
            verified_default,
        };
        let (digest, manifest) = self
            .catalog
            .signed_pi()
            .context("missing signed Pi package")?;
        let methods = pi_methods(&manifest, &row.vendor);
        ensure!(
            verified_default(&row.kind, &row.credential_schema, &row.custody, &methods).is_some(),
            "missing signed account method"
        );
        ensure!(
            self.initiator == Initiator::Person
                || (!interactive_only(&manifest.id)
                    && effective_agent_initiated_use(Some(row), &methods)
                        == AgentInitiatedUse::Allow),
            "agent_initiated_use_denied"
        );
        Ok(digest)
    }

    async fn verify_agent_account(
        &self,
        db: &Store,
    ) -> Result<(
        crate::store::reader_floor::AgentRevision,
        crate::store::reader_floor::AccountMetadata,
        crate::store::provider_accounts::Registry,
        String,
    )> {
        let binding = &self.projection.binding;
        ensure!(binding.owner == self.owner, "wrong owner");
        let agent = db
            .agent_revision(self.owner, &self.agent.id, self.agent.revision)
            .await?
            .context("missing agent")?;
        ensure!(
            agent.account_id == binding.account
                && agent.backend_id == binding.backend
                && agent.runtime == "pi",
            "agent supply mismatch"
        );
        let row = db
            .account_metadata(self.owner, &agent.account_id)
            .await?
            .context("missing account")?;
        ensure!(
            row.vendor == binding.supply_v1.provider_key
                && row.credential_schema == binding.supply_v1.credential_schema
                && row.custody == binding.custody
                && row.kind == "api_key"
                && row.credential_lifecycle == "ready",
            "invalid account method"
        );
        let signed_release = self.verify_method(&row)?;
        let registry = db.provider_accounts(self.owner).await?;
        ensure!(
            registry
                .accounts
                .iter()
                .any(|a| a.id.as_str() == binding.account
                    && a.provider_id == "matrix-pi"
                    && a.available()
                    && a.portable_credentials),
            "account unavailable"
        );
        Ok((agent, row, registry, signed_release))
    }

    async fn prepare_launch(
        &self,
        db: &Store,
        serving_host_pin: Option<ServingHostPin>,
    ) -> Result<(
        PinnedLaunch,
        i64,
        String,
        crate::store::reader_floor::AccountMetadata,
    )> {
        let binding = &self.projection.binding;
        let endpoint = self.projection.check(self.descriptor)?;
        let (agent, row, registry, signed_release) = self.verify_agent_account(db).await?;
        let selected = db
            .select_offering(self.owner, self.agent, self.selection)
            .await?;
        if self.initiator == Initiator::Agent
            || agent.override_policy.get("allow_session_override")
                != Some(&serde_json::Value::Bool(true))
        {
            ensure!(
                db.select_offering(self.owner, self.agent, Selector::Default)
                    .await?
                    == selected,
                "override denied"
            );
        }
        let pin = Pin {
            id: selected.offering_id,
            revision: selected.offering_revision,
        };
        let (offering_card, persisted_pin) = db
            .supply_offering_revision_with_pin(self.owner, &pin)
            .await?;
        let (latest_rev, _, latest_pin) = db
            .latest_offering_revision_with_pin(self.owner, &pin.id)
            .await?;
        ensure!(
            latest_rev == pin.revision || latest_pin == persisted_pin,
            "stale_offering_serving_host_pin"
        );
        let Card::Offering {
            provider,
            model,
            task: Task::Agentic,
            protocol,
            pricing_revision,
            remote_id,
            endpoint: target,
            data_policy,
            capabilities,
            serving_hosts,
            ..
        } = offering_card
        else {
            anyhow::bail!("invalid offering")
        };
        let effective_pin = match (persisted_pin, serving_host_pin) {
            (Some(stored), Some(requested)) => {
                ensure!(stored == requested, "serving_host_pin_mismatch");
                Some(stored)
            }
            (Some(stored), None) => Some(stored),
            (None, requested) => requested,
        };
        ensure!(
            target == endpoint.as_str()
                && format!(
                    "pi.{}",
                    serde_json::to_value(protocol)?
                        .as_str()
                        .context("missing protocol")?
                ) == binding.backend
                && capabilities.get("agentic") == Some(&Evidence::Verified),
            "incompatible offering"
        );
        ensure!(
            matches!(
                db.supply_revision(self.owner, Facet::Model, &model).await?,
                Card::Model {
                    lineage: Lineage::Exact,
                    ..
                }
            ),
            "unresolved lineage"
        );
        ensure!(
            matches!(db.supply_revision(self.owner,Facet::Provider,&provider).await?,Card::Provider{provider_key,descriptor_digest,..} if provider_key==self.descriptor.key()&&descriptor_digest==self.descriptor.digest()),
            "descriptor pin mismatch"
        );
        Inference {
            descriptor: self.descriptor,
            account_id: self.projection.account_id.as_deref(),
            model: &remote_id,
            input: self.input,
        }
        .body_with_pin(
            Some((&pin.id, pin.revision)),
            Some(&data_policy),
            &serving_hosts,
            effective_pin.as_ref(),
        )?;
        let choice = crate::store::supply::Choice {
            offering_id: pin.id.clone(),
            offering_revision: pin.revision,
        };
        db.select_offering(self.owner, self.agent, Selector::Exact(&choice))
            .await?;
        ensure!(
            db.provider_accounts(self.owner).await? == registry
                && db
                    .account_metadata(self.owner, &agent.account_id)
                    .await?
                    .as_ref()
                    == Some(&row),
            "account changed during admission"
        );
        let launch = PinnedLaunch {
            launch: Launch {
                projection: self.projection.clone(),
                agent_id: self.agent.id.clone(),
                agent_revision: self.agent.revision,
                offering_id: pin.id,
                offering_revision: pin.revision,
                pricing_revision,
                remote_id,
                machine_key: self.machine_key.into(),
                operation_id: self.operation_id.into(),
                input_digest: format!("{:x}", Sha256::digest(self.input)),
            },
            offering_data_policy: data_policy,
            supported_serving_hosts: serving_hosts,
            serving_host_pin: effective_pin,
        };
        Ok((launch, registry.revision, signed_release, row))
    }

    /// Paid API inference requires already verified capability and an exact
    /// lineage. Manual warnings and unknown-lineage exceptions aren't implied.
    /// Models outside the descriptor's static allowlist (e.g. discovered catalog
    /// offerings) or Serving Host/ZDR pins must use `sign_pinned`.
    pub async fn sign(self, db: &Store, service: &ProviderAuthService) -> Result<SignedLaunch> {
        let (pinned, registry_revision, signed_release, row) =
            self.prepare_launch(db, None).await?;
        ensure!(
            pinned.serving_host_pin.is_none(),
            "offering serving host pin requires sign_pinned"
        );
        let launch = pinned.launch;
        ensure!(
            self.descriptor
                .models()
                .iter()
                .any(|m| m == &launch.remote_id),
            "discovered catalog model requires sign_pinned"
        );
        let account = serde_json::from_value(serde_json::Value::String(
            self.projection.binding.account.clone(),
        ))?;
        ensure!(
            self.verify_method(&row)? == signed_release,
            "signed method changed"
        );
        launch.proof()?;
        let signature = service
            .account(&account)?
            .sign_pi_launch(db, registry_revision, &serde_json::to_vec(&launch)?)
            .await?;
        Ok(SignedLaunch { launch, signature })
    }

    /// Sign a launch carrying pinned Offering serving-host metadata and an
    /// optional Serving Host / ZDR pin into the outbound `PinnedInference` body.
    pub async fn sign_pinned(
        self,
        db: &Store,
        service: &ProviderAuthService,
        serving_host_pin: Option<ServingHostPin>,
    ) -> Result<SignedPinnedLaunch> {
        let (launch, registry_revision, signed_release, row) =
            self.prepare_launch(db, serving_host_pin).await?;
        let account = serde_json::from_value(serde_json::Value::String(
            self.projection.binding.account.clone(),
        ))?;
        ensure!(
            self.verify_method(&row)? == signed_release,
            "signed method changed"
        );
        launch.proof()?;
        let signature = service
            .account(&account)?
            .sign_pi_launch(db, registry_revision, &serde_json::to_vec(&launch)?)
            .await?;
        Ok(SignedPinnedLaunch { launch, signature })
    }
}
