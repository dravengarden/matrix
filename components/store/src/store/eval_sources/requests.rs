use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::store::cache_events::{Attempt, CacheObservation};
use crate::store::usage::history::GatewayRequest;

use super::super::super::{EvalEnvelope, EvalFact, EvalLane, Family};
use super::super::{measure, set_dim};
use super::prices;

/// Stable tiebreakers for a page of time-ordered source rows. Empty fields
/// are used for sources that have fewer components in their primary key.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalTimeKey {
    pub at_ms: i64,
    pub id: String,
    pub sub_id: String,
    pub kind: String,
}

impl EvalTimeKey {
    #[must_use]
    pub fn parts(&self) -> (i64, &str, &str, &str) {
        (self.at_ms, &self.id, &self.sub_id, &self.kind)
    }
}

impl Default for EvalTimeKey {
    fn default() -> Self {
        Self {
            at_ms: i64::MIN,
            id: String::new(),
            sub_id: String::new(),
            kind: String::new(),
        }
    }
}

#[derive(
    Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize, sqlx::FromRow,
)]
pub struct EvalProducer {
    pub machine_id: String,
    pub producer_id: String,
}

impl CacheObservation {
    pub fn key(&self) -> EvalTimeKey {
        EvalTimeKey {
            at_ms: self.at_ms,
            id: self.session_id.clone(),
            sub_id: self.event_id.clone(),
            kind: self.kind.clone(),
        }
    }

    pub fn is_claude_request(&self) -> bool {
        self.provider == "claude-code" && !self.event_id.starts_with("turn:")
    }

    pub fn cache_fact(&self, mut envelope: EvalEnvelope) -> Result<EvalFact> {
        let mut fact = EvalFact::new(
            Family::CacheEvent,
            EvalLane::Projector,
            self.at_ms,
            &(&self.session_id, &self.event_id, &self.kind),
        )?;
        self.apply_binding(&mut envelope);
        fact.envelope = envelope;
        let payload: Value = serde_json::from_str(&self.payload)?;
        let outcome = payload["class"]
            .as_str()
            .or(payload["reason"].as_str())
            .or_else(|| {
                payload["would_send"]
                    .as_bool()
                    .map(|yes| if yes { "would_send" } else { "would_skip" })
            })
            .unwrap_or("other");
        set_dim(&mut fact, "kind", &self.kind);
        set_dim(&mut fact, "outcome", outcome);
        measure(&mut fact, "tokens", payload["context_tokens"].as_i64());
        measure(&mut fact, "idle_ms", payload["gap_ms"].as_i64());
        Ok(fact)
    }

    pub fn claude_facts(&self, mut envelope: EvalEnvelope) -> Result<[EvalFact; 2]> {
        // The collector also persists whole-turn fallback rows with this kind.
        // The runtime filters those before calling this request mapper.
        let request: Attempt = serde_json::from_str(&self.payload)?;
        let mut fact = EvalFact::new(
            Family::LlmRequest,
            EvalLane::Projector,
            self.at_ms,
            &(&self.session_id, &self.event_id),
        )?;
        self.apply_binding(&mut envelope);
        envelope.model = request.model;
        envelope.effort = request.effort.or(envelope.effort);
        fact.envelope = envelope;
        let retention = match (request.write_5m, request.write_1h) {
            (Some(1..), Some(0)) => "5m",
            (Some(0), Some(1..)) => "1h",
            _ => "unknown",
        };
        request_dims(&mut fact, "claude_otlp", "exclusive", retention);
        let inclusive = request
            .input
            .zip(request.read)
            .zip(request.write)
            .and_then(|((input, read), write)| input.checked_add(read)?.checked_add(write));
        for (name, value) in [
            ("input", inclusive),
            ("uncached_input", request.input),
            ("cache_read", request.read),
            ("cache_write", request.write),
            ("cache_write_5m", request.write_5m),
            ("cache_write_1h", request.write_1h),
            ("output", request.output),
        ] {
            measure(
                &mut fact,
                name,
                value.and_then(|value| i64::try_from(value).ok()),
            );
        }
        measure(
            &mut fact,
            "duration_ms",
            Some(request.end_ms.saturating_sub(request.start_ms)),
        );
        let cost = prices::cost(&fact)?;
        Ok([fact, cost])
    }

    fn apply_binding(&self, envelope: &mut EvalEnvelope) {
        envelope.owner_user_id = Some(self.owner_user_id.clone());
        envelope.session_id = Some(self.session_id.clone());
        envelope.agent_no = self.agent_no.or(envelope.agent_no);
        envelope.provider = Some(self.provider.clone());
        envelope.account_id = Some(self.account_id.clone());
    }
}

impl GatewayRequest {
    pub fn facts(&self, source: &EvalProducer) -> Result<[EvalFact; 2]> {
        let mut fact = EvalFact::new(
            Family::LlmRequest,
            EvalLane::Projector,
            self.at_ms,
            &(&source.machine_id, &source.producer_id, self.sequence),
        )?;
        fact.envelope = EvalEnvelope {
            machine_id: Some(source.machine_id.clone()),
            account_id: Some(self.account_fingerprint.clone()),
            provider: Some(self.provider.clone()),
            model: self.model.as_ref().map(|model| model.to_ascii_lowercase()),
            effort: (self.reasoning_effort != "unknown").then(|| self.reasoning_effort.clone()),
            ..Default::default()
        };
        request_dims(&mut fact, "deepseek_gateway", "inclusive", "unknown");
        let fresh = self
            .cache_miss_tokens
            .or_else(|| self.input_tokens?.checked_sub(self.cache_hit_tokens?));
        for (name, value) in [
            ("input", self.input_tokens),
            ("uncached_input", fresh),
            ("cache_read", self.cache_hit_tokens),
            ("output", self.output_tokens),
            ("reasoning", self.reasoning_tokens),
            ("duration_ms", self.duration_ms),
            ("request_bytes", self.request_bytes),
        ] {
            measure(&mut fact, name, value);
        }
        let cost = prices::cost(&fact)?;
        Ok([fact, cost])
    }
}

fn request_dims(fact: &mut EvalFact, source: &str, semantics: &str, retention: &str) {
    fact.dims.extend([
        ("source".into(), json!(source)),
        ("semantics".into(), json!(semantics)),
        ("retention".into(), json!(retention)),
    ]);
}
