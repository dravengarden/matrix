//! Closed Tier-2 format. Verify original bytes, including duplicate fields,
//! before parsing. A signer owns exactly one configured namespace.
pub mod destination;
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    OpenaiChat,
    OpenaiResponses,
    AnthropicMessages,
    EmbeddingsV1,
}
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Auth {
    Bearer,
    ApiKey,
}
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Discovery {
    Static,
    OpenaiModels,
}
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Usage {
    ReportedTokens,
    None,
}
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolTask {
    Apply,
    Embed,
}
#[derive(Debug, Deserialize, Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EmbedProfile {
    pub dimensions: u32,
    pub max_batch: u16,
    pub max_bytes: u32,
    pub max_input_bytes: u32,
}
#[derive(Debug, Deserialize, Serialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ToolEndpoint {
    pub task: ToolTask,
    pub path: String,
    pub protocol: Protocol,
    pub models: Vec<String>,
    #[serde(default)]
    pub embed_profile: Option<EmbedProfile>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Data {
    schema: u8,
    provider_key: String,
    revision: u64,
    label: String,
    origin: String,
    path: String,
    account_id: bool,
    protocol: Protocol,
    auth: Auth,
    discovery: Discovery,
    usage: Usage,
    models: Vec<String>,
    #[serde(default)]
    supports_serving_host_pin: bool,
    #[serde(default)]
    supports_zdr_pin: bool,
    #[serde(default)]
    tool_endpoints: Vec<ToolEndpoint>,
}
pub struct Verified {
    data: Data,
    digest: String,
    custom: bool,
}
const CF: &str = "cloudflare-workers-ai";
const OPENROUTER: &str = "openrouter";
const RELACE: &str = "relace";
pub struct Trust<'a> {
    pub namespace: &'a str,
    pub signer: &'a [u8; 32],
    pub head: u64,
}
/// Tier 3 owner-scoped Custom Endpoint specification. Rejects Floor overrides,
/// arbitrary headers, scripts, templates, and BYOK options via deny_unknown_fields.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CustomEndpointSpec {
    pub provider_key: String,
    pub revision: u64,
    pub label: String,
    pub base_url: String,
    pub protocol: Protocol,
    pub auth: Auth,
    pub models: Vec<String>,
}
/// Tier 1 direct API profiles and bundled Tier 2 signed descriptors. The
/// descriptor installer cannot create these keys, select schemas or alter origins.
pub fn builtin(key: &str) -> Result<Verified> {
    let bytes = match key {
        CF => return cloudflare(),
        OPENROUTER => return openrouter(),
        RELACE => return relace(),
        "openai" => include_str!("openai.json"),
        "deepseek" => include_str!("deepseek.json"),
        _ => anyhow::bail!("missing installed descriptor"),
    };
    let data: Data = serde_json::from_str(bytes)?;
    ensure!(data.provider_key == key, "invalid built-in provider");
    Ok(Verified {
        data,
        digest: format!("{:x}", Sha256::digest(bytes)),
        custom: false,
    })
}

impl Verified {
    pub fn backend(&self) -> Result<&'static str> {
        Ok(match self.protocol() {
            Protocol::OpenaiChat => "pi.openai_chat",
            Protocol::OpenaiResponses => "pi.openai_responses",
            Protocol::AnthropicMessages => "pi.anthropic_messages",
            Protocol::EmbeddingsV1 => anyhow::bail!("tool-only protocol"),
        })
    }
    pub fn schema(&self) -> &'static str {
        match self.key() {
            "openai" => "openai-api-key-v1",
            "deepseek" => "deepseek-api-key-v1",
            _ => "ordinary-api-key-v1",
        }
    }
    #[cfg(any(feature = "full", test))]
    pub fn origin_url(&self) -> Result<Url> {
        match self.key() {
            "openai" | "deepseek" => Ok(Url::parse(self.origin())?),
            _ => destination::parse(self.origin()),
        }
    }
    pub fn origin(&self) -> &str {
        &self.data.origin
    }
    pub fn path(&self) -> &str {
        &self.data.path
    }
    pub fn key(&self) -> &str {
        &self.data.provider_key
    }
    pub fn revision(&self) -> u64 {
        self.data.revision
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn label(&self) -> &str {
        &self.data.label
    }
    pub fn models(&self) -> &[String] {
        &self.data.models
    }
    pub fn protocol(&self) -> Protocol {
        self.data.protocol
    }
    pub fn auth(&self) -> Auth {
        self.data.auth
    }
    pub fn discovery(&self) -> &Discovery {
        &self.data.discovery
    }
    pub fn usage(&self) -> &Usage {
        &self.data.usage
    }
    pub fn is_custom(&self) -> bool {
        self.custom
    }
    pub fn supports_serving_host_pin(&self) -> bool {
        self.data.supports_serving_host_pin
    }
    pub fn supports_zdr_pin(&self) -> bool {
        self.data.supports_zdr_pin
    }
    pub fn tool_endpoints(&self) -> &[ToolEndpoint] {
        &self.data.tool_endpoints
    }
    pub fn tool_endpoint(
        &self,
        task: ToolTask,
        account: Option<&str>,
    ) -> Result<(Url, &ToolEndpoint)> {
        let entry = self
            .data
            .tool_endpoints
            .iter()
            .find(|endpoint| endpoint.task == task)
            .context("missing specialized tool endpoint")?;
        let prefix = self.account_prefix(account)?;
        let url = destination::parse(&format!("{}{}{}", self.data.origin, prefix, entry.path))?;
        ensure!(
            url.origin() == destination::parse(&self.data.origin)?.origin(),
            "tool endpoint origin mismatch"
        );
        Ok((url, entry))
    }
    fn account_prefix(&self, account: Option<&str>) -> Result<String> {
        match (self.data.account_id, account) {
            (true, Some(id)) if id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit()) => {
                Ok(format!("/client/v4/accounts/{id}"))
            }
            (false, None) => Ok(String::new()),
            _ => anyhow::bail!("invalid Account ID"),
        }
    }
    pub fn endpoint(&self, account: Option<&str>) -> Result<Url> {
        let prefix = self.account_prefix(account)?;
        match self.key() {
            "openai" => Ok(Url::parse("https://api.openai.com/v1/responses")?),
            "deepseek" => Ok(Url::parse("https://api.deepseek.com/chat/completions")?),
            _ => destination::parse(&format!("{}{}{}", self.data.origin, prefix, self.data.path)),
        }
    }
}
pub fn cloudflare() -> Result<Verified> {
    let signer = STANDARD.decode(include_str!("cloudflare.pub"))?;
    let bytes = include_bytes!("cloudflare.json");
    verify(
        Trust {
            namespace: CF,
            signer: signer.as_slice().try_into()?,
            head: 0,
        },
        bytes,
        &STANDARD.decode(include_str!("cloudflare.sig"))?,
        "0d006b1364e2b3ec9432181ee3814c0b5071ecbe078380bac3b5635556eca1f0",
        true,
    )
}
pub fn openrouter() -> Result<Verified> {
    let signer = STANDARD.decode(include_str!("openrouter.pub"))?;
    let bytes = include_bytes!("openrouter.json");
    verify(
        Trust {
            namespace: OPENROUTER,
            signer: signer.as_slice().try_into()?,
            head: 0,
        },
        bytes,
        &STANDARD.decode(include_str!("openrouter.sig"))?,
        "ccf01ab5ae78a10825fff62f1395d6b5ac2d645dadc247d0eec00d858b9d54a6",
        true,
    )
}
pub fn relace() -> Result<Verified> {
    let signer = STANDARD.decode(include_str!("relace.pub"))?;
    let bytes = include_bytes!("relace.json");
    verify(
        Trust {
            namespace: RELACE,
            signer: signer.as_slice().try_into()?,
            head: 0,
        },
        bytes,
        &STANDARD.decode(include_str!("relace.sig"))?,
        "88762b679b85c989c6dffc426cb1196dfa62a21173cbcc4b85823694a7cb492c",
        true,
    )
}
pub fn install(
    trust: Trust<'_>,
    bytes: &[u8],
    signature: &[u8],
    digest: &str,
    resolver: &impl destination::Resolver,
) -> Result<Verified> {
    let d = verify(trust, bytes, signature, digest, false)?;
    destination::pin(&destination::parse(&d.data.origin)?, resolver)?;
    Ok(d)
}
/// Validate a Tier 3 owner-scoped Custom Endpoint through the exact same
/// req-v2p904 destination and SSRF guards as signed descriptors.
pub fn custom(
    spec: &CustomEndpointSpec,
    resolver: &impl destination::Resolver,
) -> Result<Verified> {
    ensure!(spec.revision > 0, "invalid custom endpoint revision");
    ensure!(
        spec.protocol != Protocol::EmbeddingsV1,
        "custom endpoint requires a Pi inference protocol"
    );
    let parsed = destination::parse(&spec.base_url)?;
    destination::pin(&parsed, resolver)?;
    let origin = parsed.origin().ascii_serialization();
    let path = parsed.path().to_owned();
    let data = Data {
        schema: 1,
        provider_key: spec.provider_key.clone(),
        revision: spec.revision,
        label: spec.label.clone(),
        origin,
        path,
        account_id: false,
        protocol: spec.protocol,
        auth: spec.auth,
        discovery: Discovery::Static,
        usage: Usage::ReportedTokens,
        models: spec.models.clone(),
        supports_serving_host_pin: false,
        supports_zdr_pin: false,
        tool_endpoints: Vec::new(),
    };
    validate_data(&data, false)?;
    let canonical_bytes = serde_json::to_vec(&data)?;
    Ok(Verified {
        data,
        digest: format!("{:x}", Sha256::digest(&canonical_bytes)),
        custom: true,
    })
}
pub fn custom_from_json(raw: &[u8], resolver: &impl destination::Resolver) -> Result<Verified> {
    ensure!(raw.len() <= 65536, "oversized custom endpoint spec");
    let spec: CustomEndpointSpec = serde_json::from_slice(raw)?;
    custom(&spec, resolver)
}
fn validate_model_list(models: &[String]) -> Result<()> {
    ensure!(
        !models.is_empty()
            && models.len() <= 256
            && models.iter().all(|m| !m.is_empty()
                && m.len() <= 128
                && m.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"@./:_-".contains(&b))),
        "invalid catalog"
    );
    Ok(())
}
fn validate_tool_endpoints(data: &Data, origin: &Url) -> Result<()> {
    let mut seen_tasks = Vec::new();
    ensure!(data.tool_endpoints.len() <= 4, "too many tool endpoints");
    for endpoint in &data.tool_endpoints {
        ensure!(
            !seen_tasks.contains(&endpoint.task),
            "duplicate tool endpoint task"
        );
        seen_tasks.push(endpoint.task);
        ensure!(
            endpoint.path.starts_with('/') && !endpoint.path.starts_with("//"),
            "invalid tool endpoint path"
        );
        let url = destination::parse(&format!("{}{}", data.origin, endpoint.path))?;
        ensure!(
            url.origin() == origin.origin()
                && url.host_str().context("missing host")?
                    == origin.host_str().context("missing origin")?,
            "tool endpoint origin changed"
        );
        validate_model_list(&endpoint.models)?;
        match endpoint.task {
            ToolTask::Embed => {
                ensure!(
                    endpoint.protocol == Protocol::EmbeddingsV1,
                    "embed task requires embeddings_v1"
                );
                let profile = endpoint
                    .embed_profile
                    .context("embed task requires verified embed_profile")?;
                ensure!(
                    profile.dimensions > 0
                        && profile.dimensions <= 16_384
                        && profile.max_batch > 0
                        && profile.max_batch <= 1024
                        && profile.max_bytes > 0
                        && profile.max_bytes <= 8 * 1024 * 1024
                        && profile.max_input_bytes > 0
                        && profile.max_input_bytes <= profile.max_bytes,
                    "invalid embed profile bounds"
                );
            }
            ToolTask::Apply => {
                ensure!(
                    endpoint.protocol == Protocol::OpenaiChat && endpoint.embed_profile.is_none(),
                    "apply task requires openai_chat without embed profile"
                );
            }
        }
    }
    Ok(())
}
fn validate_data(data: &Data, builtin: bool) -> Result<()> {
    let key = data.provider_key.as_str();
    ensure!(
        data.schema == 1
            && key.len() <= 64
            && key.split('-').all(|s| !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())),
        "invalid namespace or revision"
    );
    ensure!(builtin || ordinary_namespace(key), "reserved namespace");
    ensure!(
        !data.label.is_empty()
            && data.label.len() <= 80
            && !data.label.chars().any(char::is_control),
        "invalid catalog"
    );
    validate_model_list(&data.models)?;
    let origin = destination::parse(&data.origin)?;
    ensure!(
        origin.path() == "/"
            && !data.origin.ends_with('/')
            && data.path.starts_with('/')
            && !data.path.starts_with("//")
            && (!data.account_id || (builtin && key == CF)),
        "invalid descriptor path"
    );
    let endpoint = destination::parse(&format!("{}{}", data.origin, data.path))?;
    ensure!(
        endpoint.origin() == origin.origin()
            && endpoint.host_str().context("missing host")?
                == origin.host_str().context("missing origin")?,
        "origin changed"
    );
    validate_tool_endpoints(data, &origin)?;
    Ok(())
}
fn verify(
    trust: Trust<'_>,
    bytes: &[u8],
    signature: &[u8],
    digest: &str,
    builtin: bool,
) -> Result<Verified> {
    ensure!(
        bytes.len() <= 65536 && format!("{:x}", Sha256::digest(bytes)) == digest,
        "invalid descriptor digest"
    );
    #[cfg(not(feature = "full"))]
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, trust.signer)
        .verify(bytes, signature)
        .map_err(|error| anyhow::anyhow!("untrusted descriptor: {error}"))?;
    #[cfg(feature = "full")]
    ed25519_dalek::VerifyingKey::from_bytes(trust.signer)?
        .verify_strict(bytes, &ed25519_dalek::Signature::from_slice(signature)?)
        .map_err(|error| anyhow::anyhow!("untrusted descriptor: {error}"))?;
    let data: Data = serde_json::from_slice(bytes)?;
    ensure!(
        data.revision > trust.head && data.provider_key == trust.namespace,
        "invalid namespace or revision"
    );
    validate_data(&data, builtin)?;
    Ok(Verified {
        data,
        digest: digest.into(),
        custom: false,
    })
}

pub fn ordinary_namespace(key: &str) -> bool {
    !crate::first_party_sources::PROVIDER_SOURCES
        .iter()
        .any(|(id, _)| *id == key)
        && !key.starts_with("matrix-pi-")
        && !matches!(
            key,
            CF | OPENROUTER
                | RELACE
                | "anthropic"
                | "google"
                | "openai"
                | "deepseek"
                | "xai"
                | "antigravity"
                | "claude-code"
                | "codex"
                | "pi"
                | "matrix-pi"
        )
}
