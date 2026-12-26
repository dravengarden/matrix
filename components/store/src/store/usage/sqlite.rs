//! The usage rows in SQLite.

use sqlx::SqlitePool;

use super::super::observed_sql as sql;
use super::super::sqlite::{SqliteStorage, now_ms};
use super::super::*;
use super::event::{
    provider_usage_metric, validate_provider_usage_activity_filter, validate_provider_usage_event,
};
use super::totals::{LowHitBreakdown, ProviderUsageBreakdown, UsageAggregate};

pub(super) const PROVIDER_USAGE_COLUMNS: &str = "machine_id, producer_id, sequence, occurred_at_ms, \
    received_at_ms, account_fingerprint, provider, agent, model, model_family, resolved_model, \
    model_revision, request_role, status, input_tokens, output_tokens, reasoning_tokens, \
    cache_hit_tokens, cache_miss_tokens, schema_version, operation, protocol, client_protocol, \
    upstream_protocol, translation_mode, thinking_mode, reasoning_effort, session_fingerprint, \
    session_attribution, traffic_source, static_prefix_fingerprint, request_prefix_fingerprint, \
    gateway_build, gateway_boot_id, cache_observation, usage_observed, completed, streaming, \
    duration_ms, request_bytes, input_item_count, tool_count, system_block_count, \
    has_previous_response_id, compatibility_fixes, request_purpose, cache_keepalive_outcome, \
    cache_keepalive_algorithm, cache_keepalive_attempt, cache_keepalive_interval_ms, \
    cache_keepalive_source_age_ms, source_request_prefix_fingerprint, search_requests, \
    fetch_requests";

#[derive(Clone, serde::Serialize, sqlx::FromRow)]
pub(in crate::store) struct ProviderUsageRecord {
    pub machine_id: String,
    pub producer_id: String,
    pub sequence: i64,
    pub occurred_at_ms: i64,
    pub received_at_ms: i64,
    pub account_fingerprint: String,
    pub provider: String,
    pub agent: String,
    pub model: Option<String>,
    pub model_family: String,
    pub resolved_model: Option<String>,
    pub model_revision: Option<String>,
    pub request_role: String,
    pub status: i32,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub reasoning_tokens: Option<i64>,
    pub cache_hit_tokens: Option<i64>,
    pub cache_miss_tokens: Option<i64>,
    pub schema_version: i32,
    pub operation: String,
    pub protocol: String,
    pub client_protocol: String,
    pub upstream_protocol: String,
    pub translation_mode: String,
    pub thinking_mode: String,
    pub reasoning_effort: String,
    pub session_fingerprint: Option<String>,
    pub session_attribution: String,
    pub traffic_source: String,
    pub static_prefix_fingerprint: Option<String>,
    pub request_prefix_fingerprint: Option<String>,
    pub gateway_build: Option<String>,
    pub gateway_boot_id: Option<String>,
    pub cache_observation: String,
    pub usage_observed: Option<bool>,
    pub completed: Option<bool>,
    pub streaming: Option<bool>,
    pub duration_ms: Option<i64>,
    pub request_bytes: Option<i64>,
    pub input_item_count: Option<i64>,
    pub tool_count: Option<i64>,
    pub system_block_count: Option<i64>,
    pub has_previous_response_id: Option<bool>,
    pub compatibility_fixes: Option<i64>,
    pub request_purpose: String,
    pub cache_keepalive_outcome: String,
    pub cache_keepalive_algorithm: Option<String>,
    pub cache_keepalive_attempt: Option<i64>,
    pub cache_keepalive_interval_ms: Option<i64>,
    pub cache_keepalive_source_age_ms: Option<i64>,
    pub source_request_prefix_fingerprint: Option<String>,
    pub search_requests: Option<i64>,
    pub fetch_requests: Option<i64>,
}

impl ProviderUsageRecord {
    pub fn model(&self) -> &str {
        self.model.as_deref().unwrap_or_default()
    }

    pub fn resolved_model(&self) -> &str {
        self.resolved_model.as_deref().unwrap_or_default()
    }

    pub fn billing_model(&self) -> &str {
        self.resolved_model
            .as_deref()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| self.model())
    }

    pub fn model_revision(&self) -> &str {
        self.model_revision.as_deref().unwrap_or_default()
    }

    pub fn gateway_build(&self) -> &str {
        self.gateway_build.as_deref().unwrap_or_default()
    }
}

fn add_optional_metric(target: &mut i64, value: Option<i64>) {
    *target = target.saturating_add(value.unwrap_or_default());
}

#[allow(clippy::too_many_lines)]
fn usage_aggregate_for(record: &ProviderUsageRecord) -> UsageAggregate {
    let mut aggregate = UsageAggregate::default();
    if record.request_purpose == "interactive" {
        aggregate.requests = 1;
        aggregate.errors = i64::from(record.status >= 400);
        aggregate.blocking_errors = i64::from(
            (400..=499).contains(&record.status) && !matches!(record.status, 408 | 425 | 429 | 499),
        );
        aggregate.transient_errors =
            i64::from(matches!(record.status, 408 | 425 | 429 | 499) || record.status >= 500);
        aggregate.completed_requests = i64::from(record.completed == Some(true));
        aggregate.completion_observations = i64::from(record.completed.is_some());
        aggregate.usage_observations = i64::from(record.usage_observed == Some(true));
        add_optional_metric(&mut aggregate.input_tokens, record.input_tokens);
        add_optional_metric(&mut aggregate.output_tokens, record.output_tokens);
        add_optional_metric(&mut aggregate.reasoning_tokens, record.reasoning_tokens);
        let measured_cache = matches!(record.cache_observation.as_str(), "explicit" | "derived");
        if measured_cache {
            add_optional_metric(&mut aggregate.cache_hit_tokens, record.cache_hit_tokens);
            add_optional_metric(&mut aggregate.cache_miss_tokens, record.cache_miss_tokens);
            aggregate.cache_observations =
                i64::from(record.cache_hit_tokens.is_some() && record.cache_miss_tokens.is_some());
            if let Some((hit, miss)) = record.cache_hit_tokens.zip(record.cache_miss_tokens) {
                let total = i128::from(hit) + i128::from(miss);
                aggregate.cold_cache_requests =
                    i64::from(total > 0 && i128::from(hit) * 10 < total);
                aggregate.hot_cache_requests =
                    i64::from(total > 0 && i128::from(hit) * 10 >= 9 * total);
            }
        }
        aggregate.explicit_cache_observations = i64::from(record.cache_observation == "explicit");
        aggregate.derived_cache_observations = i64::from(record.cache_observation == "derived");
        aggregate.absent_cache_observations = i64::from(record.cache_observation == "absent");
        add_optional_metric(&mut aggregate.duration_ms, record.duration_ms);
        aggregate.duration_observations = i64::from(record.duration_ms.is_some());
        add_optional_metric(&mut aggregate.request_bytes, record.request_bytes);
        aggregate.request_shape_observations = i64::from(record.request_bytes.is_some());
        add_optional_metric(&mut aggregate.input_item_count, record.input_item_count);
        add_optional_metric(&mut aggregate.tool_count, record.tool_count);
        add_optional_metric(&mut aggregate.system_block_count, record.system_block_count);
        aggregate.previous_response_requests =
            i64::from(record.has_previous_response_id == Some(true));
        add_optional_metric(
            &mut aggregate.compatibility_fixes,
            record.compatibility_fixes,
        );
        aggregate.streaming_requests = i64::from(record.streaming == Some(true));
        add_optional_metric(&mut aggregate.search_requests, record.search_requests);
        add_optional_metric(&mut aggregate.fetch_requests, record.fetch_requests);
    } else if record.request_purpose == "cache_keepalive" {
        aggregate.cache_keepalive_requests = 1;
        aggregate.cache_keepalive_hits = i64::from(record.cache_keepalive_outcome == "hit");
        aggregate.cache_keepalive_misses = i64::from(record.cache_keepalive_outcome == "miss");
        aggregate.cache_keepalive_partials = i64::from(record.cache_keepalive_outcome == "partial");
        aggregate.cache_keepalive_retryable_errors =
            i64::from(record.cache_keepalive_outcome == "retryable_error");
        aggregate.cache_keepalive_terminal_errors =
            i64::from(record.cache_keepalive_outcome == "terminal_error");
        aggregate.cache_keepalive_preemptions =
            i64::from(record.cache_keepalive_outcome == "preempted");
        aggregate.cache_keepalive_usage_observations =
            i64::from(record.usage_observed == Some(true));
        add_optional_metric(
            &mut aggregate.cache_keepalive_input_tokens,
            record.input_tokens,
        );
        add_optional_metric(
            &mut aggregate.cache_keepalive_output_tokens,
            record.output_tokens,
        );
        add_optional_metric(
            &mut aggregate.cache_keepalive_reasoning_tokens,
            record.reasoning_tokens,
        );
        if matches!(record.cache_observation.as_str(), "explicit" | "derived") {
            add_optional_metric(
                &mut aggregate.cache_keepalive_hit_tokens,
                record.cache_hit_tokens,
            );
            add_optional_metric(
                &mut aggregate.cache_keepalive_miss_tokens,
                record.cache_miss_tokens,
            );
        }
        add_optional_metric(
            &mut aggregate.cache_keepalive_duration_ms,
            record.duration_ms,
        );
        aggregate.cache_keepalive_duration_observations = i64::from(record.duration_ms.is_some());
        add_optional_metric(
            &mut aggregate.cache_keepalive_interval_ms,
            record.cache_keepalive_interval_ms,
        );
        aggregate.cache_keepalive_interval_observations =
            i64::from(record.cache_keepalive_interval_ms.is_some());
        add_optional_metric(
            &mut aggregate.cache_keepalive_source_age_ms,
            record.cache_keepalive_source_age_ms,
        );
        aggregate.cache_keepalive_source_age_observations =
            i64::from(record.cache_keepalive_source_age_ms.is_some());
    }
    aggregate
}

fn add_usage_record(breakdown: &mut ProviderUsageBreakdown, record: &ProviderUsageRecord) {
    let aggregate = usage_aggregate_for(record);
    breakdown.summary.add(&aggregate);
    for (map, key) in [
        (&mut breakdown.by_agent, record.agent.clone()),
        (&mut breakdown.by_machine, record.machine_id.clone()),
        (&mut breakdown.by_operation, record.operation.clone()),
        (&mut breakdown.by_model, record.model().to_owned()),
        (
            &mut breakdown.by_resolved_model,
            record.resolved_model().to_owned(),
        ),
        (
            &mut breakdown.by_billing_model,
            record.billing_model().to_owned(),
        ),
        (
            &mut breakdown.by_model_revision,
            record.model_revision().to_owned(),
        ),
        (&mut breakdown.by_model_family, record.model_family.clone()),
        (&mut breakdown.by_request_role, record.request_role.clone()),
        (&mut breakdown.by_protocol, record.protocol.clone()),
        (
            &mut breakdown.by_client_protocol,
            record.client_protocol.clone(),
        ),
        (
            &mut breakdown.by_upstream_protocol,
            record.upstream_protocol.clone(),
        ),
        (
            &mut breakdown.by_translation_mode,
            record.translation_mode.clone(),
        ),
        (
            &mut breakdown.by_thinking_mode,
            record.thinking_mode.clone(),
        ),
        (
            &mut breakdown.by_reasoning_effort,
            record.reasoning_effort.clone(),
        ),
        (
            &mut breakdown.by_session_attribution,
            record.session_attribution.clone(),
        ),
        (
            &mut breakdown.by_traffic_source,
            record.traffic_source.clone(),
        ),
        (
            &mut breakdown.by_gateway_build,
            record.gateway_build().to_owned(),
        ),
        (
            &mut breakdown.by_schema_version,
            record.schema_version.to_string(),
        ),
    ] {
        map.entry(key).or_default().add(&aggregate);
    }
    for (map, outer, inner) in [
        (
            &mut breakdown.by_agent_model,
            record.agent.clone(),
            record.model().to_owned(),
        ),
        (
            &mut breakdown.by_agent_billing_model,
            record.agent.clone(),
            record.billing_model().to_owned(),
        ),
        (
            &mut breakdown.by_agent_model_family,
            record.agent.clone(),
            record.model_family.clone(),
        ),
        (
            &mut breakdown.by_agent_request_role,
            record.agent.clone(),
            record.request_role.clone(),
        ),
        (
            &mut breakdown.by_agent_operation,
            record.agent.clone(),
            record.operation.clone(),
        ),
    ] {
        map.entry(outer)
            .or_default()
            .entry(inner)
            .or_default()
            .add(&aggregate);
    }
}

async fn insert_provider_usage_event(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    machine_id: &str,
    producer_id: &str,
    event: &crate::machine_protocol::ProviderUsageEvent,
) -> Result<()> {
    sql::query(
        "INSERT INTO provider_usage_events (machine_id, producer_id, sequence, occurred_at_ms, \
         account_fingerprint, provider, agent, model, model_family, resolved_model, \
         model_revision, request_role, status, input_tokens, output_tokens, reasoning_tokens, \
         cache_hit_tokens, cache_miss_tokens, schema_version, operation, protocol, \
         client_protocol, upstream_protocol, translation_mode, thinking_mode, reasoning_effort, \
         session_fingerprint, session_attribution, traffic_source, static_prefix_fingerprint, \
         request_prefix_fingerprint, gateway_build, gateway_boot_id, cache_observation, \
         usage_observed, completed, streaming, duration_ms, request_bytes, input_item_count, \
         tool_count, system_block_count, has_previous_response_id, compatibility_fixes, \
         request_purpose, cache_keepalive_outcome, cache_keepalive_algorithm, \
         cache_keepalive_attempt, cache_keepalive_interval_ms, cache_keepalive_source_age_ms, \
         source_request_prefix_fingerprint, search_requests, fetch_requests) VALUES ( \
         ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, \
         ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT DO NOTHING",
    )
    .bind(machine_id)
    .bind(producer_id)
    .bind(i64::try_from(event.sequence).context("usage sequence overflow")?)
    .bind(event.occurred_at_ms)
    .bind(&event.account_fingerprint)
    .bind(&event.provider)
    .bind(&event.agent)
    .bind(&event.model)
    .bind(&event.model_family)
    .bind(&event.resolved_model)
    .bind(&event.model_revision)
    .bind(&event.request_role)
    .bind(i32::from(event.status))
    .bind(provider_usage_metric(event.input_tokens)?)
    .bind(provider_usage_metric(event.output_tokens)?)
    .bind(provider_usage_metric(event.reasoning_tokens)?)
    .bind(provider_usage_metric(event.cache_hit_tokens)?)
    .bind(provider_usage_metric(event.cache_miss_tokens)?)
    .bind(i32::from(event.schema_version))
    .bind(&event.operation)
    .bind(&event.protocol)
    .bind(&event.client_protocol)
    .bind(&event.upstream_protocol)
    .bind(&event.translation_mode)
    .bind(&event.thinking_mode)
    .bind(&event.reasoning_effort)
    .bind(&event.session_fingerprint)
    .bind(&event.session_attribution)
    .bind(&event.traffic_source)
    .bind(&event.static_prefix_fingerprint)
    .bind(&event.request_prefix_fingerprint)
    .bind(&event.gateway_build)
    .bind(&event.gateway_boot_id)
    .bind(&event.cache_observation)
    .bind(event.usage_observed)
    .bind(event.completed)
    .bind(event.streaming)
    .bind(provider_usage_metric(event.duration_ms)?)
    .bind(provider_usage_metric(event.request_bytes)?)
    .bind(provider_usage_metric(event.input_item_count)?)
    .bind(provider_usage_metric(event.tool_count)?)
    .bind(provider_usage_metric(event.system_block_count)?)
    .bind(event.has_previous_response_id)
    .bind(provider_usage_metric(event.compatibility_fixes)?)
    .bind(&event.request_purpose)
    .bind(&event.cache_keepalive_outcome)
    .bind(&event.cache_keepalive_algorithm)
    .bind(provider_usage_metric(event.cache_keepalive_attempt)?)
    .bind(provider_usage_metric(event.cache_keepalive_interval_ms)?)
    .bind(provider_usage_metric(event.cache_keepalive_source_age_ms)?)
    .bind(&event.source_request_prefix_fingerprint)
    .bind(provider_usage_metric(event.search_requests)?)
    .bind(provider_usage_metric(event.fetch_requests)?)
    .execute(&mut **transaction)
    .await
    .context("insert SQLite provider usage event")?;
    Ok(())
}

async fn load_provider_usage_records(
    pool: &SqlitePool,
    provider: &str,
    from_ms: i64,
    to_ms: i64,
    agent: Option<&str>,
    model_family: Option<&str>,
) -> Result<Vec<ProviderUsageRecord>> {
    let query = format!(
        "SELECT {PROVIDER_USAGE_COLUMNS} FROM provider_usage_events \
         WHERE provider = ?1 AND occurred_at_ms >= ?2 AND occurred_at_ms <= ?3 \
         AND (?4 IS NULL OR agent = ?4) AND (?5 IS NULL OR model_family = ?5) \
         ORDER BY occurred_at_ms, sequence"
    );
    sql::query_as(&query)
        .bind(provider)
        .bind(from_ms)
        .bind(to_ms)
        .bind(agent)
        .bind(model_family)
        .fetch_all(pool)
        .await
        .context("load SQLite provider usage records")
}

pub(in crate::store) async fn load_diagnostic_provider_usage_records(
    pool: &SqlitePool,
    from_ms: i64,
    to_ms: i64,
) -> Result<Vec<ProviderUsageRecord>> {
    let query = format!(
        "SELECT {PROVIDER_USAGE_COLUMNS} FROM provider_usage_events \
         WHERE occurred_at_ms >= ?1 AND occurred_at_ms <= ?2 \
         ORDER BY occurred_at_ms, sequence"
    );
    sql::query_as(&query)
        .bind(from_ms)
        .bind(to_ms)
        .fetch_all(pool)
        .await
        .context("load SQLite diagnostic provider usage records")
}

fn usage_breakdown(records: &[ProviderUsageRecord]) -> ProviderUsageBreakdown {
    let mut breakdown = ProviderUsageBreakdown::default();
    for record in records {
        add_usage_record(&mut breakdown, record);
    }
    breakdown
}

fn usage_day(timestamp_ms: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(timestamp_ms).map_or_else(
        || "1970-01-01".to_owned(),
        |value| value.format("%F").to_string(),
    )
}

fn daily_usage(records: &[ProviderUsageRecord]) -> Vec<serde_json::Value> {
    let mut days = std::collections::BTreeMap::<String, UsageAggregate>::new();
    for record in records {
        days.entry(usage_day(record.occurred_at_ms))
            .or_default()
            .add(&usage_aggregate_for(record));
    }
    days.into_iter()
        .map(|(day, totals)| serde_json::json!({ "day": day, "totals": totals }))
        .collect()
}

fn timeline_usage(records: &[ProviderUsageRecord], bucket: &str) -> Result<Vec<serde_json::Value>> {
    let bucket_ms = match bucket {
        "hour" => 3_600_000,
        "day" => 86_400_000,
        _ => anyhow::bail!("invalid provider usage timeline bucket"),
    };
    let mut buckets = std::collections::BTreeMap::<i64, UsageAggregate>::new();
    for record in records {
        let start_ms = record.occurred_at_ms.div_euclid(bucket_ms) * bucket_ms;
        buckets
            .entry(start_ms)
            .or_default()
            .add(&usage_aggregate_for(record));
    }
    Ok(buckets
        .into_iter()
        .map(|(start_ms, totals)| serde_json::json!({ "startMs": start_ms, "totals": totals }))
        .collect())
}

pub(in crate::store) fn cache_is_high(record: &ProviderUsageRecord) -> bool {
    record
        .cache_hit_tokens
        .zip(record.cache_miss_tokens)
        .is_some_and(|(hit, miss)| {
            let total = i128::from(hit) + i128::from(miss);
            total > 0 && i128::from(hit) * 10 >= 9 * total
        })
}

pub(in crate::store) fn cache_is_low(record: &ProviderUsageRecord) -> bool {
    record
        .cache_hit_tokens
        .zip(record.cache_miss_tokens)
        .is_some_and(|(hit, miss)| {
            let total = i128::from(hit) + i128::from(miss);
            total > 0 && i128::from(hit) * 10 < total
        })
}

fn low_hit_cause(
    current: &ProviderUsageRecord,
    previous: Option<&ProviderUsageRecord>,
) -> &'static str {
    if current.schema_version < 3 {
        return "legacy_unattributed";
    }
    if current.session_fingerprint.is_none() && current.has_previous_response_id == Some(true) {
        return "session_lineage_unavailable";
    }
    if current.session_fingerprint.is_none() {
        return "unattributed";
    }
    if current.session_attribution == "prefix_root" {
        return "prefix_lineage_ambiguous";
    }
    let Some(previous) = previous else {
        return "first_session_observation";
    };
    if current.operation == "compact" {
        "client_compaction"
    } else if current
        .occurred_at_ms
        .saturating_sub(previous.occurred_at_ms)
        >= 21_600_000
        && cache_is_high(previous)
    {
        "probable_cache_eviction"
    } else if current.gateway_build != previous.gateway_build {
        "gateway_build_changed"
    } else if current.gateway_boot_id != previous.gateway_boot_id {
        "post_gateway_restart"
    } else if current.model_family != previous.model_family {
        "model_changed"
    } else if current.model_revision != previous.model_revision {
        "model_revision_changed"
    } else if current.request_role != previous.request_role {
        "request_role_changed"
    } else if current.upstream_protocol != previous.upstream_protocol {
        "protocol_changed"
    } else if current.translation_mode != previous.translation_mode {
        "translation_changed"
    } else if current.thinking_mode != previous.thinking_mode
        || current.reasoning_effort != previous.reasoning_effort
    {
        "reasoning_configuration_changed"
    } else if current.compatibility_fixes.is_some_and(|value| value > 0) {
        "compatibility_rewrite"
    } else if current.static_prefix_fingerprint != previous.static_prefix_fingerprint {
        "static_prefix_changed"
    } else if current.has_previous_response_id != Some(true)
        && current
            .input_item_count
            .zip(previous.input_item_count)
            .is_some_and(|(current, previous)| current < previous)
    {
        "history_rewrite"
    } else if current.request_prefix_fingerprint.is_some()
        && current.request_prefix_fingerprint == previous.request_prefix_fingerprint
        && cache_is_high(previous)
    {
        "unexpected_exact_prefix_miss"
    } else {
        "unexplained_low_hit"
    }
}

fn low_hit_breakdown(
    records: &[ProviderUsageRecord],
    from_ms: i64,
    model_family: Option<&str>,
) -> LowHitBreakdown {
    type SessionKey = (String, String, String, String, String);
    let mut previous = std::collections::HashMap::<SessionKey, ProviderUsageRecord>::new();
    let mut result = LowHitBreakdown::default();
    for record in records {
        let lineage = record
            .session_fingerprint
            .clone()
            .unwrap_or_else(|| format!("{}:{}", record.producer_id, record.sequence));
        let key = (
            record.machine_id.clone(),
            record.producer_id.clone(),
            record.account_fingerprint.clone(),
            record.agent.clone(),
            lineage,
        );
        let prior = previous.get(&key);
        let eligible = record.occurred_at_ms >= from_ms
            && model_family.is_none_or(|value| record.model_family == value)
            && matches!(record.cache_observation.as_str(), "explicit" | "derived")
            && record.input_tokens.is_some_and(|value| value >= 8_000)
            && cache_is_low(record);
        if eligible {
            let cause = low_hit_cause(record, prior).to_owned();
            let model = record.billing_model().to_owned();
            let aggregate = usage_aggregate_for(record);
            result.summary.add(&aggregate);
            result
                .by_cause
                .entry(cause.clone())
                .or_default()
                .add(&aggregate);
            result
                .by_cause_model
                .entry(cause)
                .or_default()
                .entry(model)
                .or_default()
                .add(&aggregate);
        }
        previous.insert(key, record.clone());
    }
    result
}

#[derive(sqlx::FromRow)]
struct ProviderCoverageRow {
    machine_id: String,
    producer_id: String,
    agent: String,
    last_sequence: i64,
    last_received_at_ms: i64,
}

async fn provider_usage_coverage(
    pool: &SqlitePool,
    provider: &str,
    records: &[ProviderUsageRecord],
    agent: Option<&str>,
) -> Result<Vec<serde_json::Value>> {
    let covered = records
        .iter()
        .map(|record| (record.machine_id.as_str(), record.producer_id.as_str()))
        .collect::<std::collections::HashSet<_>>();
    let rows: Vec<ProviderCoverageRow> = sql::query_as(
        "SELECT machine_id, producer_id, agent, last_sequence, last_received_at_ms \
         FROM provider_usage_producers WHERE provider = ?1 AND (?2 IS NULL OR agent = ?2) \
         ORDER BY machine_id, agent",
    )
    .bind(provider)
    .bind(agent)
    .fetch_all(pool)
    .await
    .context("load SQLite provider usage coverage")?;
    Ok(rows
        .into_iter()
        .filter(|row| covered.contains(&(row.machine_id.as_str(), row.producer_id.as_str())))
        .map(|row| {
            serde_json::json!({
                "machine": row.machine_id,
                "agent": row.agent,
                "lastSequence": row.last_sequence,
                "lastReceivedAtMs": row.last_received_at_ms,
            })
        })
        .collect())
}

async fn recent_provider_usage_coverage(
    pool: &SqlitePool,
    provider: &str,
    since_ms: i64,
) -> Result<Vec<serde_json::Value>> {
    let rows: Vec<ProviderCoverageRow> = sql::query_as(
        "SELECT machine_id, producer_id, agent, last_sequence, last_received_at_ms \
         FROM provider_usage_producers WHERE provider = ?1 AND last_received_at_ms >= ?2 \
         ORDER BY machine_id, agent",
    )
    .bind(provider)
    .bind(since_ms)
    .fetch_all(pool)
    .await
    .context("load recent SQLite provider usage coverage")?;
    Ok(rows
        .into_iter()
        .map(|row| {
            serde_json::json!({
                "machine": row.machine_id,
                "agent": row.agent,
                "lastSequence": row.last_sequence,
                "lastReceivedAtMs": row.last_received_at_ms,
            })
        })
        .collect())
}

/// One event by its key.
pub(in crate::store) async fn load_event(
    pool: &SqlitePool,
    (machine_id, producer_id, sequence): (&str, &str, i64),
) -> Result<Option<ProviderUsageRecord>> {
    let query = format!(
        "SELECT {PROVIDER_USAGE_COLUMNS} FROM provider_usage_events \
         WHERE machine_id = ?1 AND producer_id = ?2 AND sequence = ?3"
    );
    sql::query_as(&query)
        .bind(machine_id)
        .bind(producer_id)
        .bind(sequence)
        .fetch_optional(pool)
        .await
        .context("load SQLite provider diagnostic detail")
}

/// The event before `record` in its session that says something about the
/// cache.
pub(in crate::store) async fn load_previous_event(
    pool: &SqlitePool,
    record: &ProviderUsageRecord,
) -> Result<Option<ProviderUsageRecord>> {
    let query = format!(
        "SELECT {PROVIDER_USAGE_COLUMNS} FROM provider_usage_events \
         WHERE machine_id = ?1 AND producer_id = ?2 AND account_fingerprint = ?3 \
         AND agent = ?4 AND session_fingerprint IS ?5 AND schema_version >= 3 \
         AND request_purpose = 'interactive' AND session_attribution <> 'prefix_root' \
         AND status < 400 AND cache_observation IN ('explicit', 'derived') \
         AND COALESCE(input_tokens, 0) >= 8000 \
         AND cache_hit_tokens + cache_miss_tokens > 0 \
         AND static_prefix_fingerprint IS NOT NULL \
         AND (occurred_at_ms < ?6 OR (occurred_at_ms = ?6 AND sequence < ?7)) \
         ORDER BY occurred_at_ms DESC, sequence DESC LIMIT 1"
    );
    sql::query_as(&query)
        .bind(&record.machine_id)
        .bind(&record.producer_id)
        .bind(&record.account_fingerprint)
        .bind(&record.agent)
        .bind(&record.session_fingerprint)
        .bind(record.occurred_at_ms)
        .bind(record.sequence)
        .fetch_optional(pool)
        .await
        .context("load previous SQLite provider diagnostic event")
}

pub(in crate::store) async fn count_errors_between(
    pool: &SqlitePool,
    previous: &ProviderUsageRecord,
    record: &ProviderUsageRecord,
) -> Result<i64> {
    sql::query_scalar::<_, i64>(
        "SELECT count(*) FROM provider_usage_events WHERE machine_id = ?1 \
         AND producer_id = ?2 AND account_fingerprint = ?3 AND agent = ?4 \
         AND session_fingerprint IS ?5 AND request_purpose = 'interactive' \
         AND occurred_at_ms > ?6 AND occurred_at_ms < ?7 AND status >= 400",
    )
    .bind(&record.machine_id)
    .bind(&record.producer_id)
    .bind(&record.account_fingerprint)
    .bind(&record.agent)
    .bind(&record.session_fingerprint)
    .bind(previous.occurred_at_ms)
    .bind(record.occurred_at_ms)
    .fetch_one(pool)
    .await
    .context("count intervening SQLite provider errors")
}

impl SqliteStorage {
    pub(in crate::store) async fn ingest_provider_usage(
        &self,
        machine_id: &str,
        connection_epoch: Option<&str>,
        producer_id: &str,
        events: &[crate::machine_protocol::ProviderUsageEvent],
    ) -> Result<Option<u64>> {
        if !valid_machine_id(machine_id)
            || producer_id.is_empty()
            || producer_id.len() > 128
            || events.is_empty()
            || events.len() > 200
        {
            anyhow::bail!("invalid provider usage batch");
        }
        if let Some(ledger) = self.usage_writer()? {
            return super::home::access::ingest(
                ledger,
                machine_id,
                connection_epoch,
                producer_id,
                events,
            )
            .await;
        }
        let mut connection = sql::acquire(&self.pool)
            .await
            .context("acquire SQLite provider usage connection")?;
        let mut transaction =
            sql::immediate_conn(&mut connection, "machines::ingest_provider_usage")
                .await
                .context("begin SQLite provider usage batch")?;
        if let Some(epoch) = connection_epoch {
            let current: bool = sql::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM machines WHERE id = ?1 AND connection_epoch = ?2 AND revoked_at_ms IS NULL)",
            ).bind(machine_id).bind(epoch).fetch_one(&mut *transaction).await.context("check SQLite provider usage epoch")?;
            if !current {
                return Ok(None);
            }
        }
        for event in events {
            validate_provider_usage_event(producer_id, event)?;
            insert_provider_usage_event(&mut transaction, machine_id, producer_id, event).await?;
        }
        let last = events.iter().map(|event| event.sequence).max().unwrap_or(0);
        let newest = events
            .iter()
            .max_by_key(|event| event.occurred_at_ms)
            .context("empty provider usage batch")?;
        sql::query(
            "INSERT INTO provider_usage_producers (machine_id, producer_id, provider, \
             account_fingerprint, agent, last_sequence, last_occurred_at_ms, last_received_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
             ON CONFLICT (machine_id, producer_id) DO UPDATE SET \
             provider = excluded.provider, account_fingerprint = excluded.account_fingerprint, \
             agent = excluded.agent, last_sequence = max(provider_usage_producers.last_sequence, \
             excluded.last_sequence), last_occurred_at_ms = max( \
             provider_usage_producers.last_occurred_at_ms, excluded.last_occurred_at_ms), \
             last_received_at_ms = excluded.last_received_at_ms",
        )
        .bind(machine_id)
        .bind(producer_id)
        .bind(&newest.provider)
        .bind(&newest.account_fingerprint)
        .bind(&newest.agent)
        .bind(i64::try_from(last).context("usage watermark overflow")?)
        .bind(newest.occurred_at_ms)
        .bind(now_ms())
        .execute(&mut *transaction)
        .await
        .context("upsert SQLite provider usage producer")?;
        sql::commit(transaction)
            .await
            .context("commit SQLite provider usage batch")?;
        Ok(Some(last))
    }

    pub(in crate::store) async fn provider_usage_summary(
        &self,
        provider: &str,
        days: i32,
        retention_days: i32,
    ) -> Result<serde_json::Value> {
        let timestamp = now_ms();
        let from_ms = timestamp.saturating_sub(i64::from(days).saturating_mul(86_400_000));
        let records = load_provider_usage_records(
            &self.usage_pool()?,
            provider,
            from_ms,
            timestamp,
            None,
            None,
        )
        .await?;
        let breakdown = usage_breakdown(&records);
        let last_day_records = load_provider_usage_records(
            &self.usage_pool()?,
            provider,
            timestamp.saturating_sub(86_400_000),
            timestamp,
            None,
            None,
        )
        .await?;
        let last_24_hours = usage_breakdown(&last_day_records);
        let daily = daily_usage(&records);
        let producers =
            recent_provider_usage_coverage(&self.usage_pool()?, provider, from_ms).await?;
        let retention_from =
            timestamp.saturating_sub(i64::from(retention_days).saturating_mul(86_400_000));
        let available_agents = load_provider_usage_records(
            &self.usage_pool()?,
            provider,
            retention_from,
            timestamp,
            None,
            None,
        )
        .await?
        .into_iter()
        .map(|record| record.agent)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
        Ok(serde_json::json!({
            "source": "cowboy", "windowField": "occurred_at", "windowDays": days,
            "retentionDays": retention_days, "availableAgents": available_agents,
            "summary": breakdown.summary, "byAgent": breakdown.by_agent,
            "byAgentModel": breakdown.by_agent_model,
            "byAgentBillingModel": breakdown.by_agent_billing_model,
            "byAgentModelFamily": breakdown.by_agent_model_family,
            "byAgentRequestRole": breakdown.by_agent_request_role,
            "byMachine": breakdown.by_machine, "byOperation": breakdown.by_operation,
            "byModel": breakdown.by_model, "byResolvedModel": breakdown.by_resolved_model,
            "byBillingModel": breakdown.by_billing_model,
            "byModelRevision": breakdown.by_model_revision,
            "byModelFamily": breakdown.by_model_family,
            "byRequestRole": breakdown.by_request_role, "byProtocol": breakdown.by_protocol,
            "byClientProtocol": breakdown.by_client_protocol,
            "byUpstreamProtocol": breakdown.by_upstream_protocol,
            "byTranslationMode": breakdown.by_translation_mode,
            "byThinkingMode": breakdown.by_thinking_mode,
            "byReasoningEffort": breakdown.by_reasoning_effort,
            "bySessionAttribution": breakdown.by_session_attribution,
            "byTrafficSource": breakdown.by_traffic_source,
            "byGatewayBuild": breakdown.by_gateway_build,
            "bySchemaVersion": breakdown.by_schema_version,
            "byAgentOperation": breakdown.by_agent_operation, "daily": daily,
            "last24Hours": {
                "summary": last_24_hours.summary,
                "byModel": last_24_hours.by_model,
                "byAgentModel": last_24_hours.by_agent_model,
                "byBillingModel": last_24_hours.by_billing_model,
                "byAgentBillingModel": last_24_hours.by_agent_billing_model,
                "byModelFamily": last_24_hours.by_model_family,
                "byAgentModelFamily": last_24_hours.by_agent_model_family,
            },
            "coverage": { "producers": producers },
        }))
    }

    pub(in crate::store) async fn provider_usage_activity(
        &self,
        provider: &str,
        from_ms: i64,
        to_ms: i64,
        agents: &[String],
        model_families: &[String],
    ) -> Result<serde_json::Value> {
        let window_ms = validate_provider_usage_activity_filter(
            provider,
            from_ms,
            to_ms,
            agents,
            model_families,
        )?;
        let agent = (agents.len() == 1).then(|| agents[0].as_str());
        let model_family = (model_families.len() == 1).then(|| model_families[0].as_str());
        let window_seconds = window_ms / 1_000;
        let bucket = if window_seconds <= 86_400 {
            "hour"
        } else {
            "day"
        };
        let records = load_provider_usage_records(
            &self.usage_pool()?,
            provider,
            from_ms,
            to_ms,
            agent,
            model_family,
        )
        .await?;
        let breakdown = usage_breakdown(&records);
        let timeline = timeline_usage(&records, bucket)?;
        let lineage_records = load_provider_usage_records(
            &self.usage_pool()?,
            provider,
            from_ms.saturating_sub(21_600_000),
            to_ms,
            agent,
            None,
        )
        .await?
        .into_iter()
        .filter(|record| record.request_purpose == "interactive")
        .collect::<Vec<_>>();
        let low_hit = low_hit_breakdown(&lineage_records, from_ms, model_family);
        let producers =
            provider_usage_coverage(&self.usage_pool()?, provider, &records, agent).await?;
        Ok(serde_json::json!({
            "source": "cowboy", "windowField": "occurred_at", "retentionDays": 30,
            "windowSeconds": window_seconds, "fromMs": from_ms, "toMs": to_ms,
            "bucket": bucket,
            "filters": { "agents": agents, "modelFamilies": model_families },
            "summary": breakdown.summary, "byAgent": breakdown.by_agent,
            "byAgentModel": breakdown.by_agent_model,
            "byAgentBillingModel": breakdown.by_agent_billing_model,
            "byAgentModelFamily": breakdown.by_agent_model_family,
            "byAgentRequestRole": breakdown.by_agent_request_role,
            "byMachine": breakdown.by_machine, "byOperation": breakdown.by_operation,
            "byModel": breakdown.by_model, "byResolvedModel": breakdown.by_resolved_model,
            "byBillingModel": breakdown.by_billing_model,
            "byModelRevision": breakdown.by_model_revision,
            "byModelFamily": breakdown.by_model_family,
            "byRequestRole": breakdown.by_request_role, "byProtocol": breakdown.by_protocol,
            "byClientProtocol": breakdown.by_client_protocol,
            "byUpstreamProtocol": breakdown.by_upstream_protocol,
            "byTranslationMode": breakdown.by_translation_mode,
            "byThinkingMode": breakdown.by_thinking_mode,
            "byReasoningEffort": breakdown.by_reasoning_effort,
            "bySessionAttribution": breakdown.by_session_attribution,
            "byTrafficSource": breakdown.by_traffic_source,
            "byGatewayBuild": breakdown.by_gateway_build,
            "bySchemaVersion": breakdown.by_schema_version,
            "byAgentOperation": breakdown.by_agent_operation,
            "timeline": timeline,
            "lowHit": {
                "definition": { "minimumInputTokens": 8000, "maximumHitRatePercent": 10 },
                "summary": low_hit.summary,
                "byCause": low_hit.by_cause,
                "byCauseModel": low_hit.by_cause_model,
            },
            "coverage": { "producers": producers },
        }))
    }

    pub(in crate::store) async fn purge_provider_usage(&self, retention_days: i32) -> Result<u64> {
        let cutoff = now_ms().saturating_sub(i64::from(retention_days) * 86_400_000);
        if let Some(ledger) = self.usage_writer()? {
            return super::home::access::purge(ledger, cutoff).await;
        }
        let result = sql::query("DELETE FROM provider_usage_events WHERE received_at_ms < ?1")
            .bind(cutoff)
            .execute(&self.pool)
            .await
            .context("purge SQLite provider usage ledger")?;
        Ok(result.rows_affected())
    }
}
