//! Observation layout from components/wire/src/machine_protocol.rs at
//! 68e580ad7ad79c634f211474a3e522253b27a265.
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderUsageEvent {
    #[serde(default = "default_provider_usage_schema_version")]
    pub schema_version: u16,
    pub producer_id: String,
    pub sequence: u64,
    pub occurred_at_ms: i64,
    pub account_fingerprint: String,
    pub provider: String,
    pub agent: String,
    pub model: String,
    #[serde(default = "unknown_provider_usage_dimension")]
    pub model_family: String,
    #[serde(default)]
    pub resolved_model: Option<String>,
    #[serde(default)]
    pub model_revision: Option<String>,
    #[serde(default = "unknown_provider_usage_dimension")]
    pub request_role: String,
    pub status: u16,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub cache_hit_tokens: Option<u64>,
    pub cache_miss_tokens: Option<u64>,
    #[serde(default = "legacy_provider_usage_dimension")]
    pub operation: String,
    #[serde(default = "legacy_provider_usage_dimension")]
    pub protocol: String,
    #[serde(default = "legacy_provider_usage_dimension")]
    pub client_protocol: String,
    #[serde(default = "legacy_provider_usage_dimension")]
    pub upstream_protocol: String,
    #[serde(default = "legacy_provider_usage_dimension")]
    pub translation_mode: String,
    #[serde(default = "unknown_provider_usage_dimension")]
    pub thinking_mode: String,
    #[serde(default = "unknown_provider_usage_dimension")]
    pub reasoning_effort: String,
    #[serde(default)]
    pub session_fingerprint: Option<String>,
    #[serde(default = "unattributed_provider_usage_dimension")]
    pub session_attribution: String,
    #[serde(default = "unattributed_provider_usage_dimension")]
    pub traffic_source: String,
    #[serde(default)]
    pub static_prefix_fingerprint: Option<String>,
    #[serde(default)]
    pub request_prefix_fingerprint: Option<String>,
    #[serde(default)]
    pub gateway_build: Option<String>,
    #[serde(default)]
    pub gateway_boot_id: Option<String>,
    #[serde(default = "legacy_provider_usage_dimension")]
    pub cache_observation: String,
    #[serde(default)]
    pub usage_observed: Option<bool>,
    #[serde(default)]
    pub completed: Option<bool>,
    #[serde(default)]
    pub streaming: Option<bool>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub request_bytes: Option<u64>,
    #[serde(default)]
    pub input_item_count: Option<u64>,
    #[serde(default)]
    pub tool_count: Option<u64>,
    #[serde(default)]
    pub system_block_count: Option<u64>,
    #[serde(default)]
    pub has_previous_response_id: Option<bool>,
    #[serde(default)]
    pub compatibility_fixes: Option<u64>,
    #[serde(default = "interactive_provider_usage_dimension")]
    pub request_purpose: String,
    #[serde(default = "not_applicable_provider_usage_dimension")]
    pub cache_keepalive_outcome: String,
    #[serde(default)]
    pub cache_keepalive_algorithm: Option<String>,
    #[serde(default)]
    pub cache_keepalive_attempt: Option<u64>,
    #[serde(default)]
    pub cache_keepalive_interval_ms: Option<u64>,
    #[serde(default)]
    pub cache_keepalive_source_age_ms: Option<u64>,
    #[serde(default)]
    pub source_request_prefix_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_requests: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch_requests: Option<u64>,
}

const fn default_provider_usage_schema_version() -> u16 {
    1
}

fn legacy_provider_usage_dimension() -> String {
    "legacy".to_owned()
}

fn unknown_provider_usage_dimension() -> String {
    "unknown".to_owned()
}

fn unattributed_provider_usage_dimension() -> String {
    "unattributed".to_owned()
}

fn interactive_provider_usage_dimension() -> String {
    "interactive".to_owned()
}

fn not_applicable_provider_usage_dimension() -> String {
    "not_applicable".to_owned()
}
