//! Closed inference transport. Requests have no caller-defined headers,
//! forwarding fields, endpoint overrides, or caller-selected wire models.
pub mod embeddings;
use super::{
    SupplyV1,
    descriptor::{Auth, Protocol, Verified},
    destination::{self, Resolver},
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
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
impl Inference<'_> {
    pub fn body(&self) -> Result<Value> {
        ensure!(
            self.descriptor.models().iter().any(|m| m == self.model) && !self.input.is_empty(),
            "invalid inference selection"
        );
        let messages = json!([{"role":"user","content":self.input}]);
        Ok(match self.descriptor.protocol() {
            Protocol::OpenaiChat => json!({"model":self.model,"messages":messages}),
            Protocol::OpenaiResponses => json!({"model":self.model,"input":self.input}),
            Protocol::AnthropicMessages => {
                json!({"model":self.model,"messages":messages,"max_tokens":4096})
            }
            Protocol::EmbeddingsV1 => anyhow::bail!("tool-only protocol"),
        })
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
        issuer.floor(Some(self.descriptor))?.admit(None)?;
        let endpoint = self.descriptor.endpoint(self.account_id)?;
        let body = self.body()?;
        let target = endpoint.clone();
        let client =
            tokio::task::spawn_blocking(move || destination::client(&target, &resolver)).await??;
        let stored = release()?;
        let key = stored.key();
        ensure!(issuer == key.issuer, "wrong credential issuer");
        self.authorize(&key)?;
        let request = client.post(endpoint.clone()).json(&body);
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
