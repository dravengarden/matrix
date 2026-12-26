//! Sums over usage events, as the usage views show them.

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct UsageAggregate {
    pub(super) requests: i64,
    pub(super) errors: i64,
    pub(super) blocking_errors: i64,
    pub(super) transient_errors: i64,
    pub(super) completed_requests: i64,
    pub(super) completion_observations: i64,
    pub(super) usage_observations: i64,
    pub(super) input_tokens: i64,
    pub(super) output_tokens: i64,
    pub(super) reasoning_tokens: i64,
    pub(super) cache_hit_tokens: i64,
    pub(super) cache_miss_tokens: i64,
    pub(super) cache_observations: i64,
    pub(super) explicit_cache_observations: i64,
    pub(super) derived_cache_observations: i64,
    pub(super) absent_cache_observations: i64,
    pub(super) cold_cache_requests: i64,
    pub(super) hot_cache_requests: i64,
    pub(super) duration_ms: i64,
    pub(super) duration_observations: i64,
    pub(super) request_bytes: i64,
    pub(super) request_shape_observations: i64,
    pub(super) input_item_count: i64,
    pub(super) tool_count: i64,
    pub(super) system_block_count: i64,
    pub(super) previous_response_requests: i64,
    pub(super) compatibility_fixes: i64,
    pub(super) streaming_requests: i64,
    pub(super) cache_keepalive_requests: i64,
    pub(super) cache_keepalive_hits: i64,
    pub(super) cache_keepalive_misses: i64,
    pub(super) cache_keepalive_partials: i64,
    pub(super) cache_keepalive_retryable_errors: i64,
    pub(super) cache_keepalive_terminal_errors: i64,
    pub(super) cache_keepalive_preemptions: i64,
    pub(super) cache_keepalive_usage_observations: i64,
    pub(super) cache_keepalive_input_tokens: i64,
    pub(super) cache_keepalive_output_tokens: i64,
    pub(super) cache_keepalive_reasoning_tokens: i64,
    pub(super) cache_keepalive_hit_tokens: i64,
    pub(super) cache_keepalive_miss_tokens: i64,
    pub(super) cache_keepalive_duration_ms: i64,
    pub(super) cache_keepalive_duration_observations: i64,
    pub(super) cache_keepalive_interval_ms: i64,
    pub(super) cache_keepalive_interval_observations: i64,
    pub(super) cache_keepalive_source_age_ms: i64,
    pub(super) cache_keepalive_source_age_observations: i64,
    /// Billable server-side Search and Fetch calls of interactive requests.
    pub(super) search_requests: i64,
    pub(super) fetch_requests: i64,
}

impl UsageAggregate {
    pub(super) fn add(&mut self, other: &Self) {
        self.requests = self.requests.saturating_add(other.requests);
        self.errors = self.errors.saturating_add(other.errors);
        self.blocking_errors = self.blocking_errors.saturating_add(other.blocking_errors);
        self.transient_errors = self.transient_errors.saturating_add(other.transient_errors);
        self.completed_requests = self
            .completed_requests
            .saturating_add(other.completed_requests);
        self.completion_observations = self
            .completion_observations
            .saturating_add(other.completion_observations);
        self.usage_observations = self
            .usage_observations
            .saturating_add(other.usage_observations);
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(other.reasoning_tokens);
        self.cache_hit_tokens = self.cache_hit_tokens.saturating_add(other.cache_hit_tokens);
        self.cache_miss_tokens = self
            .cache_miss_tokens
            .saturating_add(other.cache_miss_tokens);
        self.cache_observations = self
            .cache_observations
            .saturating_add(other.cache_observations);
        self.explicit_cache_observations = self
            .explicit_cache_observations
            .saturating_add(other.explicit_cache_observations);
        self.derived_cache_observations = self
            .derived_cache_observations
            .saturating_add(other.derived_cache_observations);
        self.absent_cache_observations = self
            .absent_cache_observations
            .saturating_add(other.absent_cache_observations);
        self.cold_cache_requests = self
            .cold_cache_requests
            .saturating_add(other.cold_cache_requests);
        self.hot_cache_requests = self
            .hot_cache_requests
            .saturating_add(other.hot_cache_requests);
        self.duration_ms = self.duration_ms.saturating_add(other.duration_ms);
        self.duration_observations = self
            .duration_observations
            .saturating_add(other.duration_observations);
        self.request_bytes = self.request_bytes.saturating_add(other.request_bytes);
        self.request_shape_observations = self
            .request_shape_observations
            .saturating_add(other.request_shape_observations);
        self.input_item_count = self.input_item_count.saturating_add(other.input_item_count);
        self.tool_count = self.tool_count.saturating_add(other.tool_count);
        self.system_block_count = self
            .system_block_count
            .saturating_add(other.system_block_count);
        self.previous_response_requests = self
            .previous_response_requests
            .saturating_add(other.previous_response_requests);
        self.compatibility_fixes = self
            .compatibility_fixes
            .saturating_add(other.compatibility_fixes);
        self.streaming_requests = self
            .streaming_requests
            .saturating_add(other.streaming_requests);
        self.add_cache_keepalive(other);
    }

    pub(super) fn add_cache_keepalive(&mut self, other: &Self) {
        self.cache_keepalive_requests = self
            .cache_keepalive_requests
            .saturating_add(other.cache_keepalive_requests);
        self.cache_keepalive_hits = self
            .cache_keepalive_hits
            .saturating_add(other.cache_keepalive_hits);
        self.cache_keepalive_misses = self
            .cache_keepalive_misses
            .saturating_add(other.cache_keepalive_misses);
        self.cache_keepalive_partials = self
            .cache_keepalive_partials
            .saturating_add(other.cache_keepalive_partials);
        self.cache_keepalive_retryable_errors = self
            .cache_keepalive_retryable_errors
            .saturating_add(other.cache_keepalive_retryable_errors);
        self.cache_keepalive_terminal_errors = self
            .cache_keepalive_terminal_errors
            .saturating_add(other.cache_keepalive_terminal_errors);
        self.cache_keepalive_preemptions = self
            .cache_keepalive_preemptions
            .saturating_add(other.cache_keepalive_preemptions);
        self.cache_keepalive_usage_observations = self
            .cache_keepalive_usage_observations
            .saturating_add(other.cache_keepalive_usage_observations);
        self.cache_keepalive_input_tokens = self
            .cache_keepalive_input_tokens
            .saturating_add(other.cache_keepalive_input_tokens);
        self.cache_keepalive_output_tokens = self
            .cache_keepalive_output_tokens
            .saturating_add(other.cache_keepalive_output_tokens);
        self.cache_keepalive_reasoning_tokens = self
            .cache_keepalive_reasoning_tokens
            .saturating_add(other.cache_keepalive_reasoning_tokens);
        self.cache_keepalive_hit_tokens = self
            .cache_keepalive_hit_tokens
            .saturating_add(other.cache_keepalive_hit_tokens);
        self.cache_keepalive_miss_tokens = self
            .cache_keepalive_miss_tokens
            .saturating_add(other.cache_keepalive_miss_tokens);
        self.cache_keepalive_duration_ms = self
            .cache_keepalive_duration_ms
            .saturating_add(other.cache_keepalive_duration_ms);
        self.cache_keepalive_duration_observations = self
            .cache_keepalive_duration_observations
            .saturating_add(other.cache_keepalive_duration_observations);
        self.cache_keepalive_interval_ms = self
            .cache_keepalive_interval_ms
            .saturating_add(other.cache_keepalive_interval_ms);
        self.cache_keepalive_interval_observations = self
            .cache_keepalive_interval_observations
            .saturating_add(other.cache_keepalive_interval_observations);
        self.cache_keepalive_source_age_ms = self
            .cache_keepalive_source_age_ms
            .saturating_add(other.cache_keepalive_source_age_ms);
        self.cache_keepalive_source_age_observations = self
            .cache_keepalive_source_age_observations
            .saturating_add(other.cache_keepalive_source_age_observations);
        self.search_requests = self.search_requests.saturating_add(other.search_requests);
        self.fetch_requests = self.fetch_requests.saturating_add(other.fetch_requests);
    }
}

#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProviderUsageBreakdown {
    pub(super) summary: UsageAggregate,
    pub(super) by_agent: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_agent_model:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, UsageAggregate>>,
    pub(super) by_agent_model_family:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, UsageAggregate>>,
    pub(super) by_agent_request_role:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, UsageAggregate>>,
    pub(super) by_machine: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_operation: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_model: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_resolved_model: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_billing_model: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_model_revision: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_model_family: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_request_role: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_protocol: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_client_protocol: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_upstream_protocol: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_translation_mode: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_thinking_mode: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_reasoning_effort: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_session_attribution: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_traffic_source: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_gateway_build: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_schema_version: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_agent_operation:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, UsageAggregate>>,
    pub(super) by_agent_billing_model:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, UsageAggregate>>,
}

#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LowHitBreakdown {
    pub(super) summary: UsageAggregate,
    pub(super) by_cause: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_cause_model:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, UsageAggregate>>,
}
