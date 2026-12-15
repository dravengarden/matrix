//! Closed inference transport. Requests have no caller-defined headers,
//! forwarding fields, endpoint overrides, or caller-selected wire models.
pub mod embeddings;
use super::{
    SupplyV1,
    descriptor::{Auth, Discovery, Protocol, Verified},
    destination::{self, Resolver},
};
use anyhow::{Result, ensure};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

#[cfg(feature = "full")]
pub use crate::store::supply::ServingHostPin;

#[cfg(not(feature = "full"))]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServingHostPin {
    #[serde(default)]
    pub pinned_hosts: Vec<String>,
    #[serde(default)]
    pub allow_fallbacks: bool,
    #[serde(default)]
    pub require_zdr: bool,
    #[serde(default)]
    pub data_collection_deny: bool,
}

/// Reject Anthropic BYOK forwarding options in routing/configuration objects.
/// Never scan user prompt text (`messages[].content` or `input`).
pub fn reject_byok_options(raw: &Value) -> Result<()> {
    if let Some(obj) = raw.as_object() {
        for (key, value) in obj {
            let lower = key.to_ascii_lowercase();
            ensure!(
                !lower.contains("byok")
                    && !lower.contains("anthropic_api_key")
                    && !lower.contains("forward_api_key")
                    && !lower.contains("provider_key_forwarding")
                    && !lower.contains("x-anthropic-api-key"),
                "anthropic_byok_forwarding_forbidden"
            );
            reject_byok_options(value)?;
        }
    } else if let Some(arr) = raw.as_array() {
        for item in arr {
            reject_byok_options(item)?;
        }
    } else if let Some(text) = raw.as_str() {
        ensure!(
            !text.contains("sk-ant-") && !text.contains("gateway.ai.cloudflare.com"),
            "anthropic_byok_forwarding_forbidden"
        );
    }
    Ok(())
}

fn valid_remote_model_id(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 128
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@./:_-".contains(&b))
}

fn valid_serving_host(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
        })
}

/// Validate a Serving Host / ZDR pin against the descriptor and pinned Offering
/// metadata, returning the closed `provider` routing object to emit in the request.
pub fn validate_serving_host_pin(
    descriptor: &Verified,
    offering_data_policy: Option<&str>,
    supported_hosts: &[String],
    pin: &ServingHostPin,
) -> Result<Option<Map<String, Value>>> {
    ensure!(
        descriptor.protocol() == Protocol::OpenaiChat
            && (descriptor.supports_serving_host_pin() || descriptor.supports_zdr_pin()),
        "serving_host_pin_unsupported"
    );
    let mut routing = Map::new();
    if !pin.pinned_hosts.is_empty() {
        ensure!(
            descriptor.supports_serving_host_pin(),
            "serving_host_pin_unsupported"
        );
        ensure!(!pin.allow_fallbacks, "serving_host_pin_relaxation_refused");
        let mut dedup = BTreeSet::new();
        for host in &pin.pinned_hosts {
            ensure!(
                valid_serving_host(host)
                    && dedup.insert(host.clone())
                    && supported_hosts.iter().any(|h| h == host),
                "unenforceable_serving_host_pin"
            );
        }
        routing.insert("order".into(), json!(pin.pinned_hosts));
        routing.insert("only".into(), json!(pin.pinned_hosts));
        routing.insert("allow_fallbacks".into(), Value::Bool(false));
    }
    if pin.require_zdr {
        ensure!(
            descriptor.supports_zdr_pin() && offering_data_policy == Some("zdr"),
            "unenforceable_zdr_pin"
        );
        ensure!(!pin.allow_fallbacks, "zdr_pin_relaxation_refused");
        routing.insert("zdr".into(), Value::Bool(true));
        routing.insert("allow_fallbacks".into(), Value::Bool(false));
    }
    if pin.data_collection_deny {
        routing.insert("data_collection".into(), Value::String("deny".into()));
    }
    if routing.is_empty() {
        return Ok(None);
    }
    reject_byok_options(&Value::Object(routing.clone()))?;
    Ok(Some(routing))
}

pub struct Credential<'a> {
    pub issuer: &'a SupplyV1,
    pub audience: &'a str,
    pub token: &'a str,
}
pub struct Inference<'a> {
    pub descriptor: &'a Verified,
    pub account_id: Option<&'a str>,
    pub model: &'a str,
    pub input: &'a str,
}
/// Inference bound to a pinned `(offering_id, offering_revision)` and optional
/// Serving Host / ZDR pin, carrying pins directly into the outbound request body.
pub struct PinnedInference<'a> {
    pub inference: Inference<'a>,
    pub offering_id: &'a str,
    pub offering_revision: i64,
    pub offering_data_policy: &'a str,
    pub supported_serving_hosts: &'a [String],
    pub serving_host_pin: Option<&'a ServingHostPin>,
}
impl Inference<'_> {
    pub fn body(&self) -> Result<Value> {
        self.body_with_pin(None, None, &[], None)
    }

    /// Build the closed request payload, authorizing discovered catalog models
    /// for `openai_models` descriptors via an exact pinned `(offering_id,
    /// offering_revision)` while keeping the static `descriptor.models()` allowlist
    /// for `static` discovery, and emitting validated Serving Host / ZDR pins.
    pub fn body_with_pin(
        &self,
        pinned_offering: Option<(&str, i64)>,
        offering_data_policy: Option<&str>,
        supported_serving_hosts: &[String],
        serving_host_pin: Option<&ServingHostPin>,
    ) -> Result<Value> {
        let model_allowed = match self.descriptor.discovery() {
            Discovery::Static => self.descriptor.models().iter().any(|m| m == self.model),
            Discovery::OpenaiModels => {
                if let Some((offering_id, offering_revision)) = pinned_offering {
                    !offering_id.is_empty()
                        && offering_revision > 0
                        && valid_remote_model_id(self.model)
                } else {
                    self.descriptor.models().iter().any(|m| m == self.model)
                }
            }
        };
        ensure!(
            model_allowed && !self.input.is_empty(),
            "invalid inference selection"
        );
        let routing = match serving_host_pin {
            Some(pin) => validate_serving_host_pin(
                self.descriptor,
                offering_data_policy,
                supported_serving_hosts,
                pin,
            )?,
            None => None,
        };
        let messages = json!([{"role":"user","content":self.input}]);
        let mut payload = match self.descriptor.protocol() {
            Protocol::OpenaiChat => json!({"model":self.model,"messages":messages}),
            Protocol::OpenaiResponses => json!({"model":self.model,"input":self.input}),
            Protocol::AnthropicMessages => {
                json!({"model":self.model,"messages":messages,"max_tokens":4096})
            }
            Protocol::EmbeddingsV1 => anyhow::bail!("tool-only protocol"),
        };
        if let Some(provider_routing) = routing {
            let obj = payload
                .as_object_mut()
                .ok_or_else(|| anyhow::anyhow!("invalid inference payload"))?;
            obj.insert("provider".into(), Value::Object(provider_routing));
        }
        Ok(payload)
    }

    pub fn authorize(&self, key: &Credential<'_>) -> Result<url::Url> {
        key.issuer.floor(Some(self.descriptor))?.admit(None)?;
        let endpoint = self.descriptor.endpoint(self.account_id)?;
        key.validate(self.descriptor, &endpoint)?;
        Ok(endpoint)
    }

    /// Resolve before opening the encrypted replica. A new client is
    /// constructed for each request, and consumes the checked address once.
    pub async fn send(
        &self,
        issuer: &SupplyV1,
        resolver: impl Resolver + Send + 'static,
        release: impl FnOnce() -> Result<super::custody::Enrolled>,
    ) -> Result<Value> {
        let body = self.body()?;
        self.send_body(body, issuer, resolver, release).await
    }

    async fn send_body(
        &self,
        body: Value,
        issuer: &SupplyV1,
        resolver: impl Resolver + Send + 'static,
        release: impl FnOnce() -> Result<super::custody::Enrolled>,
    ) -> Result<Value> {
        issuer.floor(Some(self.descriptor))?.admit(None)?;
        let endpoint = self.descriptor.endpoint(self.account_id)?;
        let target = endpoint.clone();
        let client =
            tokio::task::spawn_blocking(move || destination::client(&target, &resolver)).await??;
        self.dispatch_with_client(client, endpoint, body, issuer, release)
            .await
    }

    async fn dispatch_with_client(
        &self,
        client: reqwest::Client,
        endpoint: url::Url,
        body: Value,
        issuer: &SupplyV1,
        release: impl FnOnce() -> Result<super::custody::Enrolled>,
    ) -> Result<Value> {
        let stored = release()?;
        let key = stored.key();
        ensure!(issuer == key.issuer, "wrong credential issuer");
        self.authorize(&key)?;
        let request = client.post(endpoint).json(&body);
        let request = match self.descriptor.auth() {
            Auth::Bearer => request.bearer_auth(key.token),
            Auth::ApiKey => request.header("x-api-key", key.token),
        };
        let request = if self.descriptor.protocol() == Protocol::AnthropicMessages {
            request.header("anthropic-version", "2023-06-01")
        } else {
            request
        };
        let mut response = request.send().await.map_err(reqwest::Error::without_url)?;
        destination::accept(response.status())?;
        let mut data = Vec::new();
        while let Some(bytes) = response.chunk().await? {
            ensure!(
                data.len() + bytes.len() <= 8 * 1024 * 1024,
                "oversized provider response"
            );
            data.extend_from_slice(&bytes);
        }
        Ok(serde_json::from_slice(&data)?)
    }

    #[cfg(feature = "test-support")]
    pub async fn send_to_test_endpoint(
        &self,
        endpoint: url::Url,
        issuer: &SupplyV1,
        release: impl FnOnce() -> Result<super::custody::Enrolled>,
    ) -> Result<Value> {
        let body = self.body()?;
        self.dispatch_to_test_endpoint(endpoint, body, issuer, release)
            .await
    }

    #[cfg(feature = "test-support")]
    async fn dispatch_to_test_endpoint(
        &self,
        endpoint: url::Url,
        body: Value,
        issuer: &SupplyV1,
        release: impl FnOnce() -> Result<super::custody::Enrolled>,
    ) -> Result<Value> {
        issuer.floor(Some(self.descriptor))?.admit(None)?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(5))
            .build()?;
        self.dispatch_with_client(client, endpoint, body, issuer, release)
            .await
    }
}

impl PinnedInference<'_> {
    pub fn body(&self) -> Result<Value> {
        self.inference.body_with_pin(
            Some((self.offering_id, self.offering_revision)),
            Some(self.offering_data_policy),
            self.supported_serving_hosts,
            self.serving_host_pin,
        )
    }

    pub async fn send(
        &self,
        issuer: &SupplyV1,
        resolver: impl Resolver + Send + 'static,
        release: impl FnOnce() -> Result<super::custody::Enrolled>,
    ) -> Result<Value> {
        let body = self.body()?;
        self.inference
            .send_body(body, issuer, resolver, release)
            .await
    }

    #[cfg(feature = "test-support")]
    pub async fn send_to_test_endpoint(
        &self,
        endpoint: url::Url,
        issuer: &SupplyV1,
        release: impl FnOnce() -> Result<super::custody::Enrolled>,
    ) -> Result<Value> {
        let body = self.body()?;
        self.inference
            .dispatch_to_test_endpoint(endpoint, body, issuer, release)
            .await
    }
}

impl Credential<'_> {
    pub(super) fn validate(&self, d: &Verified, endpoint: &url::Url) -> Result<()> {
        self.issuer.floor(Some(d))?.admit(None)?;
        ensure!(
            self.audience == endpoint.as_str()
                && !self.token.is_empty()
                && self.token.len() <= 8192
                && self.token.bytes().all(|b| b.is_ascii_graphic())
                && !self.token.starts_with("sk-ant-")
                && !self.token.starts_with("ya29."),
            "credential issuer or audience mismatch"
        );
        Ok(())
    }
}
