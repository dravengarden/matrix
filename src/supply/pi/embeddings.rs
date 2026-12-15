//! Strict tool-only embeddings_v1 client and response validator (req-v2p906).
//! Never an Agent Backend, never falls back to chat, and retains uncertain
//! cost holds on any invalid reply or post-dispatch error.
use super::super::{
    SupplyV1,
    descriptor::{Auth, EmbedProfile, Protocol, ToolTask, Verified},
    destination::{self, Resolver},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

pub struct EmbeddingsRequest<'a> {
    pub descriptor: &'a Verified,
    pub account_id: Option<&'a str>,
    pub model: &'a str,
    pub inputs: &'a [String],
    pub price_usd_micros_per_mtok: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ValidatedEmbeddings {
    pub model: String,
    pub vectors: Vec<Vec<f64>>,
    pub prompt_tokens: u64,
    pub billed_usd_micros: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawResponse {
    #[serde(default)]
    object: Option<String>,
    model: String,
    data: Vec<RawEntry>,
    usage: RawUsage,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEntry {
    #[serde(default)]
    object: Option<String>,
    index: usize,
    embedding: Vec<f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawUsage {
    prompt_tokens: u64,
    #[serde(default)]
    total_tokens: Option<u64>,
}

/// Conservatively estimate worst-case token count (1 byte = 1 token ceiling,
/// guaranteed upper bound for UTF-8 text) and convert to USD micros at pinned price.
pub fn worst_case_usd_micros(inputs: &[String], price_usd_micros_per_mtok: i64) -> Result<i64> {
    ensure!(
        !inputs.is_empty() && price_usd_micros_per_mtok > 0,
        "unknown embedding pricing or empty input"
    );
    let total_bytes: u128 = inputs.iter().map(|s| s.len() as u128).sum();
    ensure!(total_bytes > 0, "empty embedding input");
    bill_tokens_usd_micros(u64::try_from(total_bytes)?, price_usd_micros_per_mtok)
}

/// Bill input tokens at pinned price per million tokens (ceiling to USD micros
/// so non-zero usage is never under-billed).
pub fn bill_tokens_usd_micros(prompt_tokens: u64, price_usd_micros_per_mtok: i64) -> Result<i64> {
    ensure!(price_usd_micros_per_mtok > 0, "invalid pinned token price");
    let numerator = u128::from(prompt_tokens)
        .checked_mul(u128::try_from(price_usd_micros_per_mtok)?)
        .context("billing overflow")?;
    let micros = numerator.div_ceil(1_000_000);
    i64::try_from(micros).context("billing overflow")
}

/// Validate an HTTP 200 `embeddings_v1` JSON body strictly against the requested
/// model, input count, verified dimension, exact `0..N-1` unique indices, finite
/// vector values, nonnegative integer `prompt_tokens`, and `deny_unknown_fields`.
pub fn validate_embeddings_reply(
    status: u16,
    raw_bytes: &[u8],
    expected_model: &str,
    expected_count: usize,
    profile: &EmbedProfile,
    price_usd_micros_per_mtok: i64,
) -> Result<ValidatedEmbeddings> {
    ensure!(status == 200, "embeddings_v1 requires exact HTTP 200");
    ensure!(
        !raw_bytes.is_empty() && raw_bytes.len() <= 16 * 1024 * 1024,
        "invalid embeddings_v1 payload size"
    );
    let parsed: RawResponse = serde_json::from_slice(raw_bytes)?;
    if let Some(object) = &parsed.object {
        ensure!(object == "list", "invalid embeddings root object");
    }
    ensure!(parsed.model == expected_model, "embeddings model mismatch");
    ensure!(
        parsed.data.len() == expected_count,
        "embeddings entry count mismatch"
    );
    if let Some(total) = parsed.usage.total_tokens {
        ensure!(
            total == parsed.usage.prompt_tokens,
            "embeddings usage total_tokens mismatch"
        );
    }
    let dim = usize::try_from(profile.dimensions)?;
    let mut ordered: Vec<Option<Vec<f64>>> = vec![None; expected_count];
    for entry in parsed.data {
        if let Some(object) = &entry.object {
            ensure!(object == "embedding", "invalid embeddings item object");
        }
        ensure!(
            entry.index < expected_count,
            "embeddings index out of range"
        );
        ensure!(ordered[entry.index].is_none(), "duplicate embeddings index");
        ensure!(
            entry.embedding.len() == dim,
            "embeddings vector dimension mismatch"
        );
        ensure!(
            entry.embedding.iter().all(|v| v.is_finite()),
            "non-finite embedding value"
        );
        ordered[entry.index] = Some(entry.embedding);
    }
    let vectors: Vec<Vec<f64>> = ordered
        .into_iter()
        .map(|slot| slot.context("missing embeddings index"))
        .collect::<Result<_>>()?;
    let billed_usd_micros =
        bill_tokens_usd_micros(parsed.usage.prompt_tokens, price_usd_micros_per_mtok)?;
    Ok(ValidatedEmbeddings {
        model: parsed.model,
        vectors,
        prompt_tokens: parsed.usage.prompt_tokens,
        billed_usd_micros,
    })
}

impl EmbeddingsRequest<'_> {
    pub fn verified_profile(&self) -> Result<(url::Url, EmbedProfile)> {
        let (url, endpoint) = self
            .descriptor
            .tool_endpoint(ToolTask::Embed, self.account_id)?;
        ensure!(
            endpoint.protocol == Protocol::EmbeddingsV1
                && endpoint.models.iter().any(|m| m == self.model),
            "invalid embeddings_v1 tool endpoint"
        );
        let profile = endpoint
            .embed_profile
            .context("missing verified embed profile")?;
        Ok((url, profile))
    }

    pub fn body(&self) -> Result<(Value, EmbedProfile)> {
        let (_, profile) = self.verified_profile()?;
        ensure!(
            !self.inputs.is_empty() && self.inputs.len() <= usize::from(profile.max_batch),
            "embeddings batch size out of verified bounds"
        );
        let mut total_bytes: usize = 0;
        for item in self.inputs {
            ensure!(
                !item.is_empty() && item.len() <= profile.max_input_bytes as usize,
                "embedding input empty or exceeds verified per-item byte bound"
            );
            total_bytes = total_bytes
                .checked_add(item.len())
                .context("embedding byte count overflow")?;
        }
        ensure!(
            total_bytes <= profile.max_bytes as usize,
            "embeddings payload exceeds verified total byte bound"
        );
        Ok((
            json!({
                "model": self.model,
                "input": self.inputs,
                "encoding_format": "float",
            }),
            profile,
        ))
    }

    pub fn worst_case_cost_usd_micros(&self) -> Result<i64> {
        let _ = self.body()?;
        worst_case_usd_micros(self.inputs, self.price_usd_micros_per_mtok)
    }

    /// Execute the tool-only `embeddings_v1` POST against the pinned socket address
    /// without chat fallback. Validates issuer and same-origin audience before use.
    pub async fn send(
        &self,
        issuer: &SupplyV1,
        resolver: impl Resolver + Send + 'static,
        release: impl FnOnce() -> Result<super::super::custody::Enrolled>,
    ) -> Result<ValidatedEmbeddings> {
        issuer.floor(Some(self.descriptor))?.admit(None)?;
        let (endpoint, profile) = self.verified_profile()?;
        let (body, _) = self.body()?;
        let target = endpoint.clone();
        let client =
            tokio::task::spawn_blocking(move || destination::client(&target, &resolver)).await??;
        let stored = release()?;
        let key = stored.key();
        ensure!(issuer == key.issuer, "wrong credential issuer");
        let primary_endpoint = self.descriptor.endpoint(self.account_id)?;
        ensure!(
            (key.audience == endpoint.as_str() || key.audience == primary_endpoint.as_str())
                && endpoint.origin() == primary_endpoint.origin()
                && !key.token.is_empty()
                && key.token.len() <= 8192
                && key.token.bytes().all(|b| b.is_ascii_graphic())
                && !key.token.starts_with("sk-ant-")
                && !key.token.starts_with("ya29."),
            "embeddings credential audience mismatch"
        );
        let request = client.post(endpoint).json(&body);
        let request = match self.descriptor.auth() {
            Auth::Bearer => request.bearer_auth(key.token),
            Auth::ApiKey => request.header("x-api-key", key.token),
        };
        let mut response = request.send().await.map_err(reqwest::Error::without_url)?;
        let status = response.status().as_u16();
        let mut data = Vec::new();
        while let Some(bytes) = response.chunk().await? {
            ensure!(
                data.len() + bytes.len() <= 16 * 1024 * 1024,
                "oversized embeddings response"
            );
            data.extend_from_slice(&bytes);
        }
        validate_embeddings_reply(
            status,
            &data,
            self.model,
            self.inputs.len(),
            &profile,
            self.price_usd_micros_per_mtok,
        )
    }
}
