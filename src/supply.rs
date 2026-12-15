//! Supply admission shared by Controller and resident Machine. The compiled
//! table is closed. Enrollment and process proofs come from each local guard.
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
#[cfg(feature = "full")]
pub mod catalog;
pub mod custody;
pub use crate::supply_descriptor as descriptor;
pub mod destination;
pub mod pi;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SupplyV1 {
    pub runtime: String,
    pub provider_key: String,
    pub credential_schema: String,
}
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Floor {
    None,
    AnthropicApi,
    ClaudeNative,
    Antigravity,
    Ultra,
}
pub const FORBIDDEN_SCHEMA_RUNTIME: &str = "FORBIDDEN_SCHEMA_RUNTIME";
impl SupplyV1 {
    pub fn floor(&self, registered: Option<&descriptor::Verified>) -> Result<Floor> {
        let provider = self.provider_key.as_str();
        let tuple = (
            provider,
            self.runtime.as_str(),
            self.credential_schema.as_str(),
        );
        if let Some(d) = registered {
            ensure!(
                tuple == (d.key(), "pi", d.schema()),
                "{FORBIDDEN_SCHEMA_RUNTIME}"
            );
            return match d.key() {
                "openai" | "deepseek" => self.floor(None),
                _ => Ok(Floor::None),
            };
        }
        Ok(match tuple {
            ("anthropic", "pi", "anthropic-api-key-v1") => Floor::AnthropicApi,
            ("anthropic", "claude-code", "claude-code-auth-v1") => Floor::ClaudeNative,
            ("google", "antigravity", "antigravity-auth-v1") => Floor::Antigravity,
            ("google", "pi", "pi-google-ai-ultra-v1") => Floor::Ultra,
            ("openai", "pi", "openai-api-key-v1") | ("deepseek", "pi", "deepseek-api-key-v1") => {
                Floor::None
            }
            // No signed Claude variant currently attests denial of auxiliary traffic.
            _ => bail!(FORBIDDEN_SCHEMA_RUNTIME),
        })
    }
}
/// Each side constructs this from its own enrolled policy and fresh
/// observations. Never deserialize host authority from a launch frame.
pub struct HostProof<'a> {
    pub host: &'a str,
    pub enrollment: &'a str,
    pub pinned_enrollment: &'a str,
    pub policy_bytes: &'a [u8],
    pub floor_file_digest: &'a str,
    pub facts_fresh: bool,
    pub static_ipv4: bool,
    pub ipv4_only_v1: bool,
    pub antigravity_runtime: bool,
    pub sealed_single_browser: bool,
    pub ultra_policy: bool,
    pub machine_native: bool,
    pub environment_scrubbed: bool,
}
impl Floor {
    pub fn admit(self, proof: Option<&HostProof<'_>>) -> Result<()> {
        use sha2::{Digest, Sha256};
        if self == Self::None {
            return Ok(());
        }
        let Some(p) = proof else {
            bail!("missing host proof")
        };
        ensure!(
            p.enrollment.len() == 64
                && p.enrollment.bytes().all(|b| b.is_ascii_hexdigit())
                && p.enrollment == p.pinned_enrollment
                && !p.policy_bytes.is_empty()
                && format!("{:x}", Sha256::digest(p.policy_bytes)) == p.floor_file_digest
                && p.facts_fresh
                && p.ipv4_only_v1,
            "invalid confinement evidence"
        );
        match self {
            Self::AnthropicApi | Self::ClaudeNative => {
                ensure!(p.host == "ovh" && p.static_ipv4, "Anthropic host refused");
                ensure!(
                    self != Self::ClaudeNative || (p.machine_native && p.environment_scrubbed),
                    "Claude custody refused"
                );
            }
            Self::Antigravity | Self::Ultra => {
                ensure!(
                    matches!(p.host, "ovh" | "hawk" | "falcon") && p.antigravity_runtime,
                    "Google host refused"
                );
                ensure!(
                    if self == Self::Ultra {
                        p.ultra_policy
                    } else {
                        p.sealed_single_browser
                    },
                    "missing runtime isolation"
                );
            }
            Self::None => unreachable!(),
        }
        Ok(())
    }
}
/// One instance per Ultra Account. A throttling response latches the stop
/// until a new owner authorization, even after the rate interval elapses.
#[derive(Default)]
pub struct UltraWarmup {
    interval: Option<std::time::Duration>,
    last: Option<std::time::Instant>,
    stopped: bool,
}
impl UltraWarmup {
    pub fn opt_in(interval: std::time::Duration) -> Result<Self> {
        ensure!(!interval.is_zero(), "missing rate limit");
        Ok(Self {
            interval: Some(interval),
            ..Self::default()
        })
    }
    pub fn reserve(&mut self, now: std::time::Instant) -> Result<()> {
        ensure!(
            !self.stopped
                && self.interval.is_some_and(|d| self
                    .last
                    .is_none_or(|t| now.saturating_duration_since(t) >= d)),
            "warmup disabled or limited"
        );
        self.last = Some(now);
        Ok(())
    }
    pub fn observe(&mut self, status: u16, exhausted: bool) {
        self.stopped |= status == 429 || exhausted;
    }
}

/// Closed legacy mappings are used only to validate signed packages. They
/// never migrate or infer the authority of a shared Pi backend.
pub fn signed_package(provider: &str, schema: &str) -> Result<Option<Floor>> {
    let (runtime, key) = match provider {
        "matrix-pi-anthropic" => ("pi", "anthropic"),
        "matrix-pi-openai" => ("pi", "openai"),
        "matrix-pi-deepseek" => ("pi", "deepseek"),
        "matrix-pi-gemini" => ("pi", "google"),
        "claude-code" => ("claude-code", "anthropic"),
        "antigravity" => ("antigravity", "google"),
        "matrix-pi" | "pi" => bail!("missing signed supply_v1"),
        _ => return Ok(None),
    };
    SupplyV1 {
        runtime: runtime.into(),
        provider_key: key.into(),
        credential_schema: schema.into(),
    }
    .floor(None)
    .map(Some)
}

/// The older admission path cannot express a verified Claude variant,
/// a distinct Ultra host policy, or a supply-qualified shared runtime.
pub fn requires_supply_evidence(provider: &str) -> bool {
    matches!(
        provider,
        "claude-deepseek"
            | "claude-code.deepseek"
            | "matrix-pi-gemini"
            | "matrix-pi.google"
            | "matrix-pi"
            | "pi"
    ) || provider.starts_with("pi.")
        || (provider.starts_with("claude-code.")
            && !matches!(
                provider,
                "claude-code.anthropic" | "claude-code.anthropic.subscription"
            ))
        || (provider.starts_with("matrix-pi.")
            && !matches!(
                provider,
                "matrix-pi.anthropic" | "matrix-pi.openai" | "matrix-pi.deepseek"
            ))
}

#[cfg(test)]
mod tests;
