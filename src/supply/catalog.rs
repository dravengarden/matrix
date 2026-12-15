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
pub struct Admission<'a> {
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
        ensure!(
            self.initiator == Initiator::Person
                || row.agent_initiated_use.as_deref() == Some("allow"),
            "agent_initiated_use_denied"
        );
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
        let signature = service
            .account(&account)?
            .sign_pi_launch(&launch.proof()?)?;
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
