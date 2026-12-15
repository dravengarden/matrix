//! Closed Tier-2 format. Verify original bytes, including duplicate fields,
//! before parsing. A signer owns exactly one configured namespace.
pub mod destination;
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use url::Url;

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    OpenaiChat,
    OpenaiResponses,
    AnthropicMessages,
    EmbeddingsV1,
}
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub enum Auth {
    Bearer,
    ApiKey,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Discovery {
    Static,
    OpenaiModels,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Usage {
    ReportedTokens,
    None,
}
#[derive(Deserialize)]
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
}
pub struct Verified {
    data: Data,
    digest: String,
}
const CF: &str = "cloudflare-workers-ai";
pub struct Trust<'a> {
    pub namespace: &'a str,
    pub signer: &'a [u8; 32],
    pub head: u64,
}
/// Tier 1 direct API profiles are compiled with the host. The descriptor
/// installer cannot create these keys, select their schemas or alter origins.
pub fn builtin(key: &str) -> Result<Verified> {
    let bytes = match key {
        CF => return cloudflare(),
        "openai" => include_str!("openai.json"),
        "deepseek" => include_str!("deepseek.json"),
        _ => anyhow::bail!("missing installed descriptor"),
    };
    let data: Data = serde_json::from_str(bytes)?;
    ensure!(data.provider_key == key, "invalid built-in provider");
    Ok(Verified {
        data,
        digest: format!("{:x}", Sha256::digest(bytes)),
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
    pub fn endpoint(&self, account: Option<&str>) -> Result<Url> {
        let prefix = match (self.data.account_id, account) {
            (true, Some(id)) if id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit()) => {
                format!("/client/v4/accounts/{id}")
            }
            (false, None) => String::new(),
            _ => anyhow::bail!("invalid Account ID"),
        };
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
    let key = data.provider_key.as_str();
    ensure!(
        data.schema == 1
            && data.revision > trust.head
            && key == trust.namespace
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
            && !data.label.chars().any(char::is_control)
            && !data.models.is_empty()
            && data.models.len() <= 256
            && data.models.iter().all(|m| !m.is_empty()
                && m.len() <= 128
                && m.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"@./:_-".contains(&b))),
        "invalid catalog"
    );
    let origin = destination::parse(&data.origin)?;
    ensure!(
        origin.path() == "/"
            && !data.origin.ends_with('/')
            && data.path.starts_with('/')
            && !data.path.starts_with("//")
            && data.account_id == builtin,
        "invalid descriptor path"
    );
    let endpoint = destination::parse(&format!("{}{}", data.origin, data.path))?;
    ensure!(
        endpoint.origin() == origin.origin()
            && endpoint.host_str().context("missing host")?
                == origin.host_str().context("missing origin")?,
        "origin changed"
    );
    Ok(Verified {
        data,
        digest: digest.into(),
    })
}

pub fn ordinary_namespace(key: &str) -> bool {
    !crate::first_party_sources::PROVIDER_SOURCES
        .iter()
        .any(|(id, _)| *id == key)
        && !key.starts_with("matrix-pi-")
        && !matches!(
            key,
            CF | "anthropic"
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
