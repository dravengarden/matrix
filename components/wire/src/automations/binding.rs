//! Versioned snapshot reader. All nullable fields are required on input.
use super::{
    ResolvedPlacementV1,
    spec::{AgentSpec, ExecutionProfile, ReadConfinement, SessionMode},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest as _, Sha256};

fn nullable<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Option::deserialize(d)
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationBindingV1 {
    pub schema: u16,
    pub owner_user_id: String,
    pub automation_id: String,
    pub revision_id: String,
    pub agent_id: String,
    pub agent_revision: i64,
    pub runtime: String,
    pub backend_id: String,
    pub account_id: String,
    pub placement: Placement,
    #[serde(deserialize_with = "nullable")]
    pub model: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub effort: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub preset: Option<String>,
    pub tools: Vec<String>,
    pub mcp_bindings: Vec<String>,
    pub skills: Vec<String>,
    pub constraints: Constraints,
    pub execution_profile: ExecutionProfile,
    pub read_confinement: ReadConfinement,
    pub session_mode: SessionMode,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Constraints {}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    execution_machine_id: String,
    execution_machine_fingerprint: String,
    runtime_machine_id: String,
    runtime_machine_fingerprint: String,
    workspace_id: String,
    workspace_canonical_path: String,
    provider_id: String,
    #[serde(deserialize_with = "nullable")]
    provider_account_id: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pinned_runtime_id: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pinned_exec_sha256: Option<String>,
}

fn framed(hash: &mut Sha256, value: &[u8]) {
    hash.update((value.len() as u64).to_be_bytes());
    hash.update(value);
}

impl AutomationBindingV1 {
    pub fn parse(raw: &str) -> Result<Self> {
        let s: Self = serde_json::from_str(raw)?;
        ensure!(
            s.schema == 1 && (1..=9_007_199_254_740_991).contains(&s.agent_revision),
            "unsupported binding revision"
        );
        for id in [
            &s.owner_user_id,
            &s.automation_id,
            &s.revision_id,
            &s.agent_id,
            &s.runtime,
            &s.backend_id,
            &s.account_id,
            &s.placement.execution_machine_id,
            &s.placement.runtime_machine_id,
            &s.placement.execution_machine_fingerprint,
            &s.placement.runtime_machine_fingerprint,
            &s.placement.workspace_id,
            &s.placement.workspace_canonical_path,
        ] {
            ensure!(
                !id.is_empty() && id.trim() == id && !id.chars().any(char::is_control),
                "invalid binding identifier"
            );
        }
        ensure!(
            s.account_id != "default"
                && s.placement.provider_account_id.as_ref() == Some(&s.account_id)
                && cowboy_provider_sdk::backend::legacy_backend(&s.placement.provider_id)
                    == Some(s.backend_id.as_str())
                && cowboy_provider_sdk::backend::backend_parts(&s.backend_id)
                    .is_some_and(|(runtime, _)| runtime == s.runtime),
            "binding requires a concrete legacy placement"
        );
        ensure!(
            s.model.is_none()
                && s.effort.is_none()
                && s.preset.is_none()
                && s.tools.is_empty()
                && s.mcp_bindings.is_empty()
                && s.skills.is_empty(),
            "unsupported binding constraint"
        );
        Ok(s)
    }

    pub fn check_launch(&self, placement: &ResolvedPlacementV1, agent: &AgentSpec) -> Result<()> {
        ensure!(
            serde_json::to_value(&self.placement)? == serde_json::to_value(placement)?
                && agent.provider == placement.provider_id
                && agent.account.as_ref() == Some(&self.account_id)
                && agent.preset.is_none()
                && agent.skills.is_empty()
                && agent.cowboy_read_scopes.is_empty()
                && !agent.allow_calls
                && agent.execution_profile == self.execution_profile
                && agent.read_confinement == self.read_confinement
                && agent.session_mode == self.session_mode,
            "unenforceable automation binding"
        );
        Ok(())
    }

    pub fn digests(&self, legacy: &str) -> Result<(String, String)> {
        // All object keys are closed ASCII, values are strings, booleans,
        // nulls and safe integers. Sorted compact JSON is JCS for this subset.
        let mut canonical = serde_json::to_value(self)?;
        canonical.sort_all_objects();
        let json = serde_json::to_vec(&canonical)?;
        let mut hash = Sha256::new();
        hash.update(b"cowboy.automation.binding.v1\0");
        framed(&mut hash, &json);
        let snapshot = hash.finalize();
        let mut hash = Sha256::new();
        hash.update(b"cowboy.automation.rev.v2\0");
        framed(&mut hash, legacy.as_bytes());
        framed(&mut hash, &snapshot);
        Ok((
            format!("sha256:{snapshot:x}"),
            format!("v2:sha256:{:x}", hash.finalize()),
        ))
    }
}
