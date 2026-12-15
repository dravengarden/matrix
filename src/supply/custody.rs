//! P9-only domain. Never parse a failed supply proof as a legacy record.
use super::SupplyV1;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub supply_v1: SupplyV1,
    pub backend: String,
    pub owner: String,
    pub account: String,
    pub custody: String,
    pub generation: u64,
}
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Apply,
    Wipe,
    Launch,
    Projection,
    Renewal,
    Usage,
    Retention,
    Recovery,
}
impl Binding {
    pub fn partition(&self) -> Result<String> {
        ensure!(
            !self.owner.is_empty()
                && !self.account.is_empty()
                && !self.backend.is_empty()
                && !self.supply_v1.runtime.is_empty()
                && !self.supply_v1.provider_key.is_empty()
                && !self.supply_v1.credential_schema.is_empty()
                && matches!(self.custody.as_str(), "portable" | "machine_native")
                && self.generation > 0,
            "missing custody identity"
        );
        Ok(format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&("supply_v1", self))?)
        ))
    }
    pub fn home(&self, root: &Path) -> Result<PathBuf> {
        Ok(root.join("supply_v1").join(self.partition()?))
    }
    pub fn frame(&self, op: Operation, payload: &[u8]) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(&(
            "matrix.supply_v1",
            self.partition()?,
            op,
            format!("{:x}", Sha256::digest(payload)),
        ))?)
    }
    pub fn verify(
        &self,
        op: Operation,
        payload: &[u8],
        signature: &[u8],
        signer: &[u8; 32],
    ) -> Result<()> {
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, signer)
            .verify(&self.frame(op, payload)?, signature)
            .map_err(|error| anyhow::anyhow!("supply proof mismatch: {error}"))
    }
}

/// Public metadata carried inside the signed projection field. The API
/// token remains in the encrypted payload, never in launch metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Projection {
    pub binding: Binding,
    pub descriptor_digest: String,
    pub account_id: Option<String>,
}
impl Projection {
    pub fn check(&self, d: &super::descriptor::Verified) -> Result<url::Url> {
        use super::descriptor::Protocol;
        self.binding.partition()?;
        self.binding.supply_v1.floor(Some(d))?.admit(None)?;
        let backend = match d.protocol() {
            Protocol::OpenaiChat => "pi.openai_chat",
            Protocol::OpenaiResponses => "pi.openai_responses",
            Protocol::AnthropicMessages => "pi.anthropic_messages",
            Protocol::EmbeddingsV1 => anyhow::bail!("tool-only protocol"),
        };
        ensure!(
            self.binding.custody == "portable"
                && self.binding.backend == backend
                && self.descriptor_digest == d.digest(),
            "incompatible supply projection"
        );
        d.endpoint(self.account_id.as_deref())
    }
    #[cfg(feature = "full")]
    fn lineage(&self) -> Result<String> {
        let mut lineage = self.clone();
        lineage.binding.generation = 0;
        Ok(serde_json::to_string(&lineage)?)
    }
    /// Enrollment is the sole raw-secret boundary. Bind the authenticated
    /// descriptor, owner, account and endpoint before the first projection.
    #[cfg(feature = "full")]
    pub fn enroll(
        &self,
        service: &crate::provider_service::ProviderAuthService,
        d: &super::descriptor::Verified,
        token: &str,
    ) -> Result<()> {
        let audience = self.check(d)?;
        let credential = Enrolled {
            issuer: SupplyV1 {
                runtime: "pi".into(),
                provider_key: d.key().into(),
                credential_schema: d.schema().into(),
            },
            audience: audience.to_string(),
            account: self.binding.account.clone(),
            owner: self.binding.owner.clone(),
            token: token.into(),
        };
        credential.validate(self, d)?;
        let id = serde_json::from_value(serde_json::Value::String(credential.account.clone()))?;
        service.account(&id)?.enroll_pi(
            self.binding.generation,
            self.lineage()?,
            serde_json::to_string(self)?,
            serde_json::to_vec(&credential)?,
        )
    }
    #[cfg(feature = "full")]
    pub fn seal(
        &self,
        service: &crate::provider_service::ProviderAuthService,
        d: &super::descriptor::Verified,
        machine: &str,
        wipe: bool,
    ) -> Result<crate::machine_protocol::SealedProviderAuth> {
        self.check(d)?;
        let id = serde_json::from_value(serde_json::Value::String(self.binding.account.clone()))?;
        service.account(&id)?.seal_pi_supply(
            machine,
            self.binding.generation,
            &serde_json::to_string(self)?,
            wipe,
        )
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Launch {
    pub projection: Projection,
    pub agent_id: String,
    pub agent_revision: i64,
    pub offering_id: String,
    pub offering_revision: i64,
    pub pricing_revision: i64,
    pub remote_id: String,
    pub machine_key: String,
    pub operation_id: String,
    pub input_digest: String,
}
impl Launch {
    pub fn proof(&self) -> Result<Vec<u8>> {
        ensure!(
            self.agent_revision > 0
                && self.offering_revision > 0
                && self.pricing_revision > 0
                && !self.operation_id.is_empty()
                && !self.agent_id.is_empty()
                && !self.offering_id.is_empty()
                && !self.machine_key.is_empty(),
            "missing launch evidence"
        );
        self.projection
            .binding
            .frame(Operation::Launch, &serde_json::to_vec(self)?)
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedLaunch {
    pub launch: Launch,
    pub signature: String,
}

/// Maintenance reads do not authorize dispatch. The caller must have a
/// separate signed request for each purpose and each retained generation.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lookup {
    pub projection: Projection,
    pub machine_key: String,
    pub signature: String,
}

impl Lookup {
    pub fn proof(&self, purpose: Operation) -> Result<Vec<u8>> {
        ensure!(
            matches!(
                purpose,
                Operation::Retention | Operation::Renewal | Operation::Recovery | Operation::Usage
            ) && !self.machine_key.is_empty(),
            "invalid lookup purpose"
        );
        self.projection.binding.frame(
            purpose,
            &serde_json::to_vec(&(&self.machine_key, &self.projection))?,
        )
    }
    #[cfg(feature = "full")]
    pub fn sign(
        projection: &Projection,
        descriptor: &super::descriptor::Verified,
        machine: &str,
        purpose: Operation,
        service: &crate::provider_service::ProviderAuthService,
    ) -> Result<Self> {
        projection.check(descriptor)?;
        let id = serde_json::from_value(serde_json::Value::String(
            projection.binding.account.clone(),
        ))?;
        let mut lookup = Self {
            projection: projection.clone(),
            machine_key: machine.into(),
            signature: String::new(),
        };
        lookup.signature = service.account(&id)?.sign_pi_lookup(
            projection.binding.generation,
            &projection.lineage()?,
            matches!(purpose, Operation::Recovery),
            &lookup.proof(purpose)?,
        )?;
        Ok(lookup)
    }
}

/// Kept encrypted at rest and in transit. Never derive this proof from
/// a launch request or a destination selected by the caller.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enrolled {
    issuer: SupplyV1,
    account: String,
    owner: String,
    audience: String,
    token: String,
}
impl Enrolled {
    pub fn validate(&self, expected: &Projection, d: &super::descriptor::Verified) -> Result<()> {
        ensure!(
            self.account == expected.binding.account
                && self.owner == expected.binding.owner
                && self.issuer == expected.binding.supply_v1,
            "credential provenance mismatch"
        );
        self.key().validate(d, &expected.check(d)?)
    }
    pub(super) fn key(&self) -> super::pi::Credential<'_> {
        super::pi::Credential {
            issuer: &self.issuer,
            audience: &self.audience,
            token: &self.token,
        }
    }
}
