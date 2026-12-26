//! Sums over usage events, as the usage views show them.

use super::super::*;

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
    pub(super) fn from_row(row: &sqlx::postgres::PgRow) -> Self {
        Self {
            requests: row.get("requests"),
            errors: row.get("errors"),
            blocking_errors: row.get("blocking_errors"),
            transient_errors: row.get("transient_errors"),
            completed_requests: row.get("completed_requests"),
            completion_observations: row.get("completion_observations"),
            usage_observations: row.get("usage_observations"),
            input_tokens: row.get("input_tokens"),
            output_tokens: row.get("output_tokens"),
            reasoning_tokens: row.get("reasoning_tokens"),
            cache_hit_tokens: row.get("cache_hit_tokens"),
            cache_miss_tokens: row.get("cache_miss_tokens"),
            cache_observations: row.get("cache_observations"),
            explicit_cache_observations: row.get("explicit_cache_observations"),
            derived_cache_observations: row.get("derived_cache_observations"),
            absent_cache_observations: row.get("absent_cache_observations"),
            cold_cache_requests: row.get("cold_cache_requests"),
            hot_cache_requests: row.get("hot_cache_requests"),
            duration_ms: row.get("duration_ms"),
            duration_observations: row.get("duration_observations"),
            request_bytes: row.get("request_bytes"),
            request_shape_observations: row.get("request_shape_observations"),
            input_item_count: row.get("input_item_count"),
            tool_count: row.get("tool_count"),
            system_block_count: row.get("system_block_count"),
            previous_response_requests: row.get("previous_response_requests"),
            compatibility_fixes: row.get("compatibility_fixes"),
            streaming_requests: row.get("streaming_requests"),
            cache_keepalive_requests: row.get("cache_keepalive_requests"),
            cache_keepalive_hits: row.get("cache_keepalive_hits"),
            cache_keepalive_misses: row.get("cache_keepalive_misses"),
            cache_keepalive_partials: row.get("cache_keepalive_partials"),
            cache_keepalive_retryable_errors: row.get("cache_keepalive_retryable_errors"),
            cache_keepalive_terminal_errors: row.get("cache_keepalive_terminal_errors"),
            cache_keepalive_preemptions: row.get("cache_keepalive_preemptions"),
            cache_keepalive_usage_observations: row.get("cache_keepalive_usage_observations"),
            cache_keepalive_input_tokens: row.get("cache_keepalive_input_tokens"),
            cache_keepalive_output_tokens: row.get("cache_keepalive_output_tokens"),
            cache_keepalive_reasoning_tokens: row.get("cache_keepalive_reasoning_tokens"),
            cache_keepalive_hit_tokens: row.get("cache_keepalive_hit_tokens"),
            cache_keepalive_miss_tokens: row.get("cache_keepalive_miss_tokens"),
            cache_keepalive_duration_ms: row.get("cache_keepalive_duration_ms"),
            cache_keepalive_duration_observations: row.get("cache_keepalive_duration_observations"),
            cache_keepalive_interval_ms: row.get("cache_keepalive_interval_ms"),
            cache_keepalive_interval_observations: row.get("cache_keepalive_interval_observations"),
            cache_keepalive_source_age_ms: row.get("cache_keepalive_source_age_ms"),
            cache_keepalive_source_age_observations: row
                .get("cache_keepalive_source_age_observations"),
            search_requests: row.get("search_requests"),
            fetch_requests: row.get("fetch_requests"),
        }
    }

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

impl ProviderUsageBreakdown {
    pub(super) fn add_row(&mut self, row: &sqlx::postgres::PgRow) {
        let aggregate = UsageAggregate::from_row(row);
        let agent = row.get::<String, _>("agent");
        let model = row.get::<String, _>("model");
        let resolved_model = row.get::<String, _>("resolved_model");
        let billing_model = if resolved_model.is_empty() {
            model.clone()
        } else {
            resolved_model.clone()
        };
        let model_family = row.get::<String, _>("model_family");
        let request_role = row.get::<String, _>("request_role");
        let operation = row.get::<String, _>("operation");
        self.summary.add(&aggregate);
        for (map, key) in [
            (&mut self.by_agent, agent.clone()),
            (&mut self.by_machine, row.get("machine_id")),
            (&mut self.by_operation, operation.clone()),
            (&mut self.by_model, model.clone()),
            (&mut self.by_resolved_model, resolved_model),
            (&mut self.by_billing_model, billing_model.clone()),
            (&mut self.by_model_revision, row.get("model_revision")),
            (&mut self.by_model_family, model_family.clone()),
            (&mut self.by_request_role, request_role.clone()),
            (&mut self.by_protocol, row.get("protocol")),
            (&mut self.by_client_protocol, row.get("client_protocol")),
            (&mut self.by_upstream_protocol, row.get("upstream_protocol")),
            (&mut self.by_translation_mode, row.get("translation_mode")),
            (&mut self.by_thinking_mode, row.get("thinking_mode")),
            (&mut self.by_reasoning_effort, row.get("reasoning_effort")),
            (
                &mut self.by_session_attribution,
                row.get("session_attribution"),
            ),
            (&mut self.by_traffic_source, row.get("traffic_source")),
            (&mut self.by_gateway_build, row.get("gateway_build")),
            (
                &mut self.by_schema_version,
                row.get::<i32, _>("schema_version").to_string(),
            ),
        ] {
            map.entry(key).or_default().add(&aggregate);
        }
        self.by_agent_model
            .entry(agent.clone())
            .or_default()
            .entry(model)
            .or_default()
            .add(&aggregate);
        self.by_agent_billing_model
            .entry(agent.clone())
            .or_default()
            .entry(billing_model)
            .or_default()
            .add(&aggregate);
        self.by_agent_model_family
            .entry(agent.clone())
            .or_default()
            .entry(model_family)
            .or_default()
            .add(&aggregate);
        self.by_agent_request_role
            .entry(agent.clone())
            .or_default()
            .entry(request_role)
            .or_default()
            .add(&aggregate);
        self.by_agent_operation
            .entry(agent)
            .or_default()
            .entry(operation)
            .or_default()
            .add(&aggregate);
    }
}

#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LowHitBreakdown {
    pub(super) summary: UsageAggregate,
    pub(super) by_cause: std::collections::BTreeMap<String, UsageAggregate>,
    pub(super) by_cause_model:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, UsageAggregate>>,
}
