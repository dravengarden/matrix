//! Controller selection on exact, owner-visible, immutable catalog edges.
use super::{
    custody::{Launch, Projection, SignedLaunch},
    descriptor::Verified,
    pi::Inference,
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
    fn signed_pi(&self) -> Option<(String, cowboy_provider_sdk::ProviderManifest)>;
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

    /// Paid API inference requires already verified capability and an exact
    /// lineage. Manual warnings and unknown-lineage exceptions aren't implied.
    pub async fn sign(self, db: &Store, service: &ProviderAuthService) -> Result<SignedLaunch> {
        let binding = &self.projection.binding;
        let endpoint = self.projection.check(self.descriptor)?;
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
        let Card::Offering {
            provider,
            model,
            task: Task::Agentic,
            protocol,
            pricing_revision,
            remote_id,
            endpoint: target,
            capabilities,
            ..
        } = db
            .supply_revision(self.owner, Facet::Offering, &pin)
            .await?
        else {
            anyhow::bail!("invalid offering")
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
        .body()?;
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
        let launch = Launch {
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
        };
        let account = serde_json::from_value(serde_json::Value::String(binding.account.clone()))?;
        ensure!(
            self.verify_method(&row)? == signed_release,
            "signed method changed"
        );
        let signature = service.account(&account)?.sign_pi_launch(
            binding.generation,
            &serde_json::to_string(self.projection)?,
            &launch.proof()?,
        )?;
        Ok(SignedLaunch { launch, signature })
    }
}

impl Verified {
    /// Advance the provider head in lockstep with the signed revision.
    /// A raced import loses the insert CAS, including first registration.
    pub async fn register(
        &self,
        db: &Store,
        owner: &str,
        head: Option<&Pin>,
        resolver: &impl super::destination::Resolver,
    ) -> Result<Pin> {
        let revision = i64::try_from(self.revision())?;
        ensure!(
            head.map_or(0, |p| p.revision).checked_add(1) == Some(revision),
            "descriptor revision conflict"
        );
        let origin = self.origin_url()?;
        super::destination::pin(&origin, resolver)?;
        db.append_supply(
            owner,
            head,
            &Card::Provider {
                provider_key: self.key().into(),
                descriptor_digest: self.digest().into(),
                label: self.label().into(),
                endpoint: origin.to_string(),
            },
        )
        .await
    }
}
