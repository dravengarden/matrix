//! The usage rows in PostgreSQL.

use super::super::observed_sql as sql;
use super::super::*;
use super::event::{provider_usage_metric, validate_provider_usage_activity_filter};
use super::totals::{LowHitBreakdown, ProviderUsageBreakdown, UsageAggregate};

pub(super) async fn insert_provider_usage_event(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    machine_id: &str,
    producer_id: &str,
    event: &crate::machine_protocol::ProviderUsageEvent,
) -> Result<()> {
    sql::query(
        "INSERT INTO provider_usage_events (machine_id, producer_id, sequence, occurred_at, \
         account_fingerprint, provider, agent, model, model_family, resolved_model, \
         model_revision, request_role, status, input_tokens, output_tokens, reasoning_tokens, \
         cache_hit_tokens, cache_miss_tokens, schema_version, operation, protocol, \
         client_protocol, upstream_protocol, translation_mode, thinking_mode, \
         reasoning_effort, session_fingerprint, session_attribution, traffic_source, \
         static_prefix_fingerprint, request_prefix_fingerprint, gateway_build, \
         gateway_boot_id, cache_observation, usage_observed, completed, streaming, \
         duration_ms, request_bytes, input_item_count, tool_count, system_block_count, \
         has_previous_response_id, compatibility_fixes, request_purpose, \
         cache_keepalive_outcome, cache_keepalive_algorithm, cache_keepalive_attempt, \
         cache_keepalive_interval_ms, cache_keepalive_source_age_ms, \
         source_request_prefix_fingerprint, search_requests, fetch_requests) VALUES ( \
         $1, $2, $3, to_timestamp($4::double precision / 1000), $5, $6, $7, $8, $9, \
         $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23, \
         $24, $25, $26, $27, $28, $29, $30, $31, $32, $33, $34, $35, $36, $37, \
         $38, $39, $40, $41, $42, $43, $44, $45, $46, $47, $48, $49, $50, \
         $51, $52, $53) ON CONFLICT DO NOTHING",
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
    .context("insert provider usage event")?;
    Ok(())
}

const PROVIDER_USAGE_AGGREGATE_COLUMNS: &str = "count(*) FILTER (WHERE request_purpose = 'interactive')::bigint AS requests, \
     count(*) FILTER (WHERE request_purpose = 'interactive' AND status >= 400)::bigint AS errors, \
     count(*) FILTER (WHERE request_purpose = 'interactive' AND status BETWEEN 400 AND 499 AND status NOT IN (408, 425, 429, 499))::bigint AS blocking_errors, \
     count(*) FILTER (WHERE request_purpose = 'interactive' AND (status IN (408, 425, 429, 499) OR status >= 500))::bigint AS transient_errors, \
     count(*) FILTER (WHERE request_purpose = 'interactive' AND completed IS TRUE)::bigint AS completed_requests, \
     count(completed) FILTER (WHERE request_purpose = 'interactive')::bigint AS completion_observations, \
     count(*) FILTER (WHERE request_purpose = 'interactive' AND usage_observed IS TRUE)::bigint AS usage_observations, \
     least(coalesce(sum(input_tokens::numeric) FILTER (WHERE request_purpose = 'interactive'), 0), 9223372036854775807)::bigint AS input_tokens, \
     least(coalesce(sum(output_tokens::numeric) FILTER (WHERE request_purpose = 'interactive'), 0), 9223372036854775807)::bigint AS output_tokens, \
     least(coalesce(sum(reasoning_tokens::numeric) FILTER (WHERE request_purpose = 'interactive'), 0), 9223372036854775807)::bigint AS reasoning_tokens, \
     least(coalesce(sum(cache_hit_tokens::numeric) FILTER (WHERE request_purpose = 'interactive' AND cache_observation IN ('explicit', 'derived')), 0), 9223372036854775807)::bigint AS cache_hit_tokens, \
     least(coalesce(sum(cache_miss_tokens::numeric) FILTER (WHERE request_purpose = 'interactive' AND cache_observation IN ('explicit', 'derived')), 0), 9223372036854775807)::bigint AS cache_miss_tokens, \
     count(*) FILTER (WHERE request_purpose = 'interactive' AND cache_observation IN ('explicit', 'derived') AND cache_hit_tokens IS NOT NULL AND cache_miss_tokens IS NOT NULL)::bigint AS cache_observations, \
     count(*) FILTER (WHERE request_purpose = 'interactive' AND cache_observation = 'explicit')::bigint AS explicit_cache_observations, \
     count(*) FILTER (WHERE request_purpose = 'interactive' AND cache_observation = 'derived')::bigint AS derived_cache_observations, \
     count(*) FILTER (WHERE request_purpose = 'interactive' AND cache_observation = 'absent')::bigint AS absent_cache_observations, \
     count(*) FILTER (WHERE request_purpose = 'interactive' AND cache_observation IN ('explicit', 'derived') AND cache_hit_tokens::numeric + cache_miss_tokens::numeric > 0 AND cache_hit_tokens::numeric * 10 < cache_hit_tokens::numeric + cache_miss_tokens::numeric)::bigint AS cold_cache_requests, \
     count(*) FILTER (WHERE request_purpose = 'interactive' AND cache_observation IN ('explicit', 'derived') AND cache_hit_tokens::numeric + cache_miss_tokens::numeric > 0 AND cache_hit_tokens::numeric * 10 >= 9 * (cache_hit_tokens::numeric + cache_miss_tokens::numeric))::bigint AS hot_cache_requests, \
     least(coalesce(sum(duration_ms::numeric) FILTER (WHERE request_purpose = 'interactive'), 0), 9223372036854775807)::bigint AS duration_ms, \
     count(duration_ms) FILTER (WHERE request_purpose = 'interactive')::bigint AS duration_observations, \
     least(coalesce(sum(request_bytes::numeric) FILTER (WHERE request_purpose = 'interactive'), 0), 9223372036854775807)::bigint AS request_bytes, \
     count(request_bytes) FILTER (WHERE request_purpose = 'interactive')::bigint AS request_shape_observations, \
     least(coalesce(sum(input_item_count::numeric) FILTER (WHERE request_purpose = 'interactive'), 0), 9223372036854775807)::bigint AS input_item_count, \
     least(coalesce(sum(tool_count::numeric) FILTER (WHERE request_purpose = 'interactive'), 0), 9223372036854775807)::bigint AS tool_count, \
     least(coalesce(sum(system_block_count::numeric) FILTER (WHERE request_purpose = 'interactive'), 0), 9223372036854775807)::bigint AS system_block_count, \
     count(*) FILTER (WHERE request_purpose = 'interactive' AND has_previous_response_id IS TRUE)::bigint AS previous_response_requests, \
     least(coalesce(sum(compatibility_fixes::numeric) FILTER (WHERE request_purpose = 'interactive'), 0), 9223372036854775807)::bigint AS compatibility_fixes, \
     count(*) FILTER (WHERE request_purpose = 'interactive' AND streaming IS TRUE)::bigint AS streaming_requests, \
     least(coalesce(sum(search_requests::numeric) FILTER (WHERE request_purpose = 'interactive'), 0), 9223372036854775807)::bigint AS search_requests, \
     least(coalesce(sum(fetch_requests::numeric) FILTER (WHERE request_purpose = 'interactive'), 0), 9223372036854775807)::bigint AS fetch_requests, \
     count(*) FILTER (WHERE request_purpose = 'cache_keepalive')::bigint AS cache_keepalive_requests, \
     count(*) FILTER (WHERE request_purpose = 'cache_keepalive' AND cache_keepalive_outcome = 'hit')::bigint AS cache_keepalive_hits, \
     count(*) FILTER (WHERE request_purpose = 'cache_keepalive' AND cache_keepalive_outcome = 'miss')::bigint AS cache_keepalive_misses, \
     count(*) FILTER (WHERE request_purpose = 'cache_keepalive' AND cache_keepalive_outcome = 'partial')::bigint AS cache_keepalive_partials, \
     count(*) FILTER (WHERE request_purpose = 'cache_keepalive' AND cache_keepalive_outcome = 'retryable_error')::bigint AS cache_keepalive_retryable_errors, \
     count(*) FILTER (WHERE request_purpose = 'cache_keepalive' AND cache_keepalive_outcome = 'terminal_error')::bigint AS cache_keepalive_terminal_errors, \
     count(*) FILTER (WHERE request_purpose = 'cache_keepalive' AND cache_keepalive_outcome = 'preempted')::bigint AS cache_keepalive_preemptions, \
     count(*) FILTER (WHERE request_purpose = 'cache_keepalive' AND usage_observed IS TRUE)::bigint AS cache_keepalive_usage_observations, \
     least(coalesce(sum(input_tokens::numeric) FILTER (WHERE request_purpose = 'cache_keepalive'), 0), 9223372036854775807)::bigint AS cache_keepalive_input_tokens, \
     least(coalesce(sum(output_tokens::numeric) FILTER (WHERE request_purpose = 'cache_keepalive'), 0), 9223372036854775807)::bigint AS cache_keepalive_output_tokens, \
     least(coalesce(sum(reasoning_tokens::numeric) FILTER (WHERE request_purpose = 'cache_keepalive'), 0), 9223372036854775807)::bigint AS cache_keepalive_reasoning_tokens, \
     least(coalesce(sum(cache_hit_tokens::numeric) FILTER (WHERE request_purpose = 'cache_keepalive' AND cache_observation IN ('explicit', 'derived')), 0), 9223372036854775807)::bigint AS cache_keepalive_hit_tokens, \
     least(coalesce(sum(cache_miss_tokens::numeric) FILTER (WHERE request_purpose = 'cache_keepalive' AND cache_observation IN ('explicit', 'derived')), 0), 9223372036854775807)::bigint AS cache_keepalive_miss_tokens, \
     least(coalesce(sum(duration_ms::numeric) FILTER (WHERE request_purpose = 'cache_keepalive'), 0), 9223372036854775807)::bigint AS cache_keepalive_duration_ms, \
     count(duration_ms) FILTER (WHERE request_purpose = 'cache_keepalive')::bigint AS cache_keepalive_duration_observations, \
     least(coalesce(sum(cache_keepalive_interval_ms::numeric) FILTER (WHERE request_purpose = 'cache_keepalive'), 0), 9223372036854775807)::bigint AS cache_keepalive_interval_ms, \
     count(cache_keepalive_interval_ms) FILTER (WHERE request_purpose = 'cache_keepalive')::bigint AS cache_keepalive_interval_observations, \
     least(coalesce(sum(cache_keepalive_source_age_ms::numeric) FILTER (WHERE request_purpose = 'cache_keepalive'), 0), 9223372036854775807)::bigint AS cache_keepalive_source_age_ms, \
     count(cache_keepalive_source_age_ms) FILTER (WHERE request_purpose = 'cache_keepalive')::bigint AS cache_keepalive_source_age_observations";

async fn load_provider_usage_breakdown(
    pool: &PgPool,
    provider: &str,
    days: i32,
) -> Result<ProviderUsageBreakdown> {
    let query = format!(
        "SELECT agent, machine_id, coalesce(model, '') AS model, \
         coalesce(resolved_model, '') AS resolved_model, coalesce(model_revision, '') AS model_revision, \
         coalesce(gateway_build, '') AS gateway_build, model_family, request_role, \
         operation, protocol, client_protocol, upstream_protocol, translation_mode, \
         thinking_mode, reasoning_effort, session_attribution, traffic_source, schema_version, \
         {PROVIDER_USAGE_AGGREGATE_COLUMNS} FROM provider_usage_events WHERE provider = $1 \
         AND occurred_at >= now() - make_interval(days => $2::int) \
         GROUP BY agent, machine_id, model, resolved_model, model_revision, gateway_build, \
         model_family, request_role, operation, protocol, \
         client_protocol, upstream_protocol, translation_mode, thinking_mode, reasoning_effort, \
         session_attribution, traffic_source, schema_version"
    );
    let rows = sql::query(&query)
        .bind(provider)
        .bind(days)
        .fetch_all(pool)
        .await
        .context("aggregate provider usage")?;
    let mut breakdown = ProviderUsageBreakdown::default();
    for row in &rows {
        breakdown.add_row(row);
    }
    Ok(breakdown)
}

async fn load_provider_usage_breakdown_hours(
    pool: &PgPool,
    provider: &str,
    hours: i32,
) -> Result<ProviderUsageBreakdown> {
    let query = format!(
        "SELECT agent, machine_id, coalesce(model, '') AS model, \
         coalesce(resolved_model, '') AS resolved_model, coalesce(model_revision, '') AS model_revision, \
         coalesce(gateway_build, '') AS gateway_build, model_family, request_role, \
         operation, protocol, client_protocol, upstream_protocol, translation_mode, \
         thinking_mode, reasoning_effort, session_attribution, traffic_source, schema_version, \
         {PROVIDER_USAGE_AGGREGATE_COLUMNS} FROM provider_usage_events WHERE provider = $1 \
         AND occurred_at >= now() - make_interval(hours => $2::int) \
         GROUP BY agent, machine_id, model, resolved_model, model_revision, gateway_build, \
         model_family, request_role, operation, protocol, \
         client_protocol, upstream_protocol, translation_mode, thinking_mode, reasoning_effort, \
         session_attribution, traffic_source, schema_version"
    );
    let rows = sql::query(&query)
        .bind(provider)
        .bind(hours)
        .fetch_all(pool)
        .await
        .context("aggregate rolling provider usage")?;
    let mut breakdown = ProviderUsageBreakdown::default();
    for row in &rows {
        breakdown.add_row(row);
    }
    Ok(breakdown)
}

async fn load_daily_provider_usage(
    pool: &PgPool,
    provider: &str,
    days: i32,
) -> Result<Vec<serde_json::Value>> {
    let query = format!(
        "SELECT to_char(date_trunc('day', occurred_at), 'YYYY-MM-DD') AS day, \
         {PROVIDER_USAGE_AGGREGATE_COLUMNS} FROM provider_usage_events WHERE provider = $1 \
         AND occurred_at >= now() - make_interval(days => $2::int) \
         GROUP BY date_trunc('day', occurred_at) ORDER BY date_trunc('day', occurred_at)"
    );
    Ok(sql::query(&query)
        .bind(provider)
        .bind(days)
        .fetch_all(pool)
        .await
        .context("aggregate daily provider usage")?
        .into_iter()
        .map(|row| {
            serde_json::json!({
                "day": row.get::<String, _>("day"),
                "totals": UsageAggregate::from_row(&row),
            })
        })
        .collect())
}

async fn load_provider_usage_coverage(
    pool: &PgPool,
    provider: &str,
    days: i32,
) -> Result<Vec<serde_json::Value>> {
    Ok(sql::query(
        "SELECT machine_id, agent, last_sequence, \
         (extract(epoch FROM last_received_at) * 1000)::bigint AS last_received_at_ms \
         FROM provider_usage_producers WHERE provider = $1 AND last_received_at >= \
         now() - make_interval(days => $2::int) ORDER BY machine_id, agent",
    )
    .bind(provider)
    .bind(days)
    .fetch_all(pool)
    .await
    .context("load provider usage coverage")?
    .into_iter()
    .map(|row| {
        serde_json::json!({
            "machine": row.get::<String, _>("machine_id"),
            "agent": row.get::<String, _>("agent"),
            "lastSequence": row.get::<i64, _>("last_sequence"),
            "lastReceivedAtMs": row.get::<i64, _>("last_received_at_ms"),
        })
    })
    .collect())
}

async fn load_provider_usage_available_agents(
    pool: &PgPool,
    provider: &str,
    days: i32,
) -> Result<Vec<String>> {
    sql::query_scalar(
        "SELECT DISTINCT agent FROM provider_usage_events WHERE provider = $1 AND occurred_at >= \
         now() - make_interval(days => $2::int) ORDER BY agent",
    )
    .bind(provider)
    .bind(days)
    .fetch_all(pool)
    .await
    .context("load provider usage available agents")
}

async fn load_filtered_provider_usage_breakdown(
    pool: &PgPool,
    provider: &str,
    from_ms: i64,
    to_ms: i64,
    agent: Option<&str>,
    model_family: Option<&str>,
) -> Result<ProviderUsageBreakdown> {
    let query = format!(
        "SELECT agent, machine_id, coalesce(model, '') AS model, \
         coalesce(resolved_model, '') AS resolved_model, coalesce(model_revision, '') AS model_revision, \
         coalesce(gateway_build, '') AS gateway_build, model_family, request_role, \
         operation, protocol, client_protocol, upstream_protocol, translation_mode, \
         thinking_mode, reasoning_effort, session_attribution, traffic_source, schema_version, \
         {PROVIDER_USAGE_AGGREGATE_COLUMNS} FROM provider_usage_events WHERE provider = $1 \
         AND occurred_at >= to_timestamp($2::double precision / 1000) \
         AND occurred_at <= to_timestamp($3::double precision / 1000) \
         AND ($4::text IS NULL OR agent = $4) AND ($5::text IS NULL OR model_family = $5) \
         GROUP BY agent, machine_id, model, resolved_model, model_revision, gateway_build, \
         model_family, request_role, operation, protocol, \
         client_protocol, upstream_protocol, translation_mode, thinking_mode, reasoning_effort, \
         session_attribution, traffic_source, schema_version"
    );
    let rows = sql::query(&query)
        .bind(provider)
        .bind(from_ms)
        .bind(to_ms)
        .bind(agent)
        .bind(model_family)
        .fetch_all(pool)
        .await
        .context("aggregate filtered provider usage")?;
    let mut breakdown = ProviderUsageBreakdown::default();
    for row in &rows {
        breakdown.add_row(row);
    }
    Ok(breakdown)
}

async fn load_provider_usage_timeline(
    pool: &PgPool,
    provider: &str,
    from_ms: i64,
    to_ms: i64,
    bucket: &str,
    agent: Option<&str>,
    model_family: Option<&str>,
) -> Result<Vec<serde_json::Value>> {
    let truncation = match bucket {
        "hour" => "hour",
        "day" => "day",
        _ => anyhow::bail!("invalid provider usage timeline bucket"),
    };
    let query = format!(
        "SELECT (extract(epoch FROM date_trunc('{truncation}', occurred_at)) * 1000)::bigint \
         AS start_ms, {PROVIDER_USAGE_AGGREGATE_COLUMNS} FROM provider_usage_events \
         WHERE provider = $1 AND occurred_at >= to_timestamp($2::double precision / 1000) \
         AND occurred_at <= to_timestamp($3::double precision / 1000) \
         AND ($4::text IS NULL OR agent = $4) AND ($5::text IS NULL OR model_family = $5) \
         GROUP BY date_trunc('{truncation}', occurred_at) ORDER BY date_trunc('{truncation}', occurred_at)"
    );
    Ok(sql::query(&query)
        .bind(provider)
        .bind(from_ms)
        .bind(to_ms)
        .bind(agent)
        .bind(model_family)
        .fetch_all(pool)
        .await
        .context("aggregate provider usage timeline")?
        .into_iter()
        .map(|row| {
            serde_json::json!({
                "startMs": row.get::<i64, _>("start_ms"),
                "totals": UsageAggregate::from_row(&row),
            })
        })
        .collect())
}

#[allow(clippy::too_many_lines)] // SQL lineage classification is clearest as one bounded query
async fn load_provider_usage_low_hit(
    pool: &PgPool,
    provider: &str,
    from_ms: i64,
    to_ms: i64,
    agent: Option<&str>,
    model_family: Option<&str>,
) -> Result<LowHitBreakdown> {
    let query = format!(
        "WITH lineage AS ( \
           SELECT events.*, \
             lag(model_family) OVER session_window AS previous_model_family, \
             lag(model_revision) OVER session_window AS previous_model_revision, \
             lag(request_role) OVER session_window AS previous_request_role, \
             lag(upstream_protocol) OVER session_window AS previous_upstream_protocol, \
             lag(translation_mode) OVER session_window AS previous_translation_mode, \
             lag(thinking_mode) OVER session_window AS previous_thinking_mode, \
             lag(reasoning_effort) OVER session_window AS previous_reasoning_effort, \
             lag(static_prefix_fingerprint) OVER session_window AS previous_static_prefix, \
             lag(request_prefix_fingerprint) OVER session_window AS previous_request_prefix, \
             lag(input_item_count) OVER session_window AS previous_input_item_count, \
             lag(gateway_build) OVER session_window AS previous_gateway_build, \
             lag(gateway_boot_id) OVER session_window AS previous_gateway_boot_id, \
             lag(cache_hit_tokens) OVER session_window AS previous_cache_hit_tokens, \
             lag(cache_miss_tokens) OVER session_window AS previous_cache_miss_tokens, \
             lag(occurred_at) OVER session_window AS previous_occurred_at \
           FROM provider_usage_events events \
           WHERE provider = $1 AND occurred_at >= \
             to_timestamp($2::double precision / 1000) - interval '6 hours' \
             AND occurred_at <= to_timestamp($3::double precision / 1000) \
             AND request_purpose = 'interactive' \
             AND ($4::text IS NULL OR agent = $4) \
           WINDOW session_window AS ( \
             PARTITION BY machine_id, producer_id, account_fingerprint, agent, \
               coalesce(session_fingerprint, producer_id || ':' || sequence::text) \
             ORDER BY occurred_at, sequence \
           ) \
         ), classified AS ( \
           SELECT lineage.*, CASE \
             WHEN schema_version < 3 THEN 'legacy_unattributed' \
             WHEN session_fingerprint IS NULL AND has_previous_response_id IS TRUE \
               THEN 'session_lineage_unavailable' \
             WHEN session_fingerprint IS NULL THEN 'unattributed' \
             WHEN session_attribution = 'prefix_root' THEN 'prefix_lineage_ambiguous' \
             WHEN previous_occurred_at IS NULL THEN 'first_session_observation' \
             WHEN operation = 'compact' THEN 'client_compaction' \
             WHEN occurred_at - previous_occurred_at >= interval '6 hours' \
               AND previous_cache_hit_tokens * 10 >= \
                 9 * (previous_cache_hit_tokens + previous_cache_miss_tokens) \
               THEN 'probable_cache_eviction' \
             WHEN gateway_build IS DISTINCT FROM previous_gateway_build THEN 'gateway_build_changed' \
             WHEN gateway_boot_id IS DISTINCT FROM previous_gateway_boot_id THEN 'post_gateway_restart' \
             WHEN model_family IS DISTINCT FROM previous_model_family THEN 'model_changed' \
             WHEN model_revision IS DISTINCT FROM previous_model_revision THEN 'model_revision_changed' \
             WHEN request_role IS DISTINCT FROM previous_request_role THEN 'request_role_changed' \
             WHEN upstream_protocol IS DISTINCT FROM previous_upstream_protocol THEN 'protocol_changed' \
             WHEN translation_mode IS DISTINCT FROM previous_translation_mode THEN 'translation_changed' \
             WHEN thinking_mode IS DISTINCT FROM previous_thinking_mode \
               OR reasoning_effort IS DISTINCT FROM previous_reasoning_effort \
               THEN 'reasoning_configuration_changed' \
             WHEN compatibility_fixes > 0 THEN 'compatibility_rewrite' \
             WHEN static_prefix_fingerprint IS DISTINCT FROM previous_static_prefix THEN 'static_prefix_changed' \
             WHEN has_previous_response_id IS NOT TRUE \
               AND input_item_count < previous_input_item_count THEN 'history_rewrite' \
             WHEN request_prefix_fingerprint = previous_request_prefix \
               AND previous_cache_hit_tokens * 10 >= \
                 9 * (previous_cache_hit_tokens + previous_cache_miss_tokens) \
               THEN 'unexpected_exact_prefix_miss' \
             ELSE 'unexplained_low_hit' END AS cause \
           FROM lineage WHERE occurred_at >= to_timestamp($2::double precision / 1000) \
             AND occurred_at <= to_timestamp($3::double precision / 1000) \
             AND ($5::text IS NULL OR model_family = $5) \
             AND cache_observation IN ('explicit', 'derived') \
             AND coalesce(input_tokens, 0) >= 8000 \
             AND cache_hit_tokens + cache_miss_tokens > 0 \
             AND cache_hit_tokens * 10 < cache_hit_tokens + cache_miss_tokens \
         ) \
         SELECT cause, coalesce(resolved_model, model, '') AS model, {PROVIDER_USAGE_AGGREGATE_COLUMNS} \
         FROM classified GROUP BY cause, coalesce(resolved_model, model, '') \
         ORDER BY cause, coalesce(resolved_model, model, '')"
    );
    let rows = sql::query(&query)
        .bind(provider)
        .bind(from_ms)
        .bind(to_ms)
        .bind(agent)
        .bind(model_family)
        .fetch_all(pool)
        .await
        .context("classify low-hit provider usage")?;
    let mut result = LowHitBreakdown::default();
    for row in rows {
        let cause = row.get::<String, _>("cause");
        let model = row.get::<String, _>("model");
        let aggregate = UsageAggregate::from_row(&row);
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
    Ok(result)
}

async fn load_filtered_provider_usage_coverage(
    pool: &PgPool,
    provider: &str,
    from_ms: i64,
    to_ms: i64,
    agent: Option<&str>,
    model_family: Option<&str>,
) -> Result<Vec<serde_json::Value>> {
    Ok(sql::query(
        "SELECT producers.machine_id, producers.agent, producers.last_sequence, \
         (extract(epoch FROM producers.last_received_at) * 1000)::bigint AS last_received_at_ms \
         FROM provider_usage_producers producers WHERE producers.provider = $1 \
         AND ($4::text IS NULL OR producers.agent = $4) AND EXISTS ( \
           SELECT 1 FROM provider_usage_events events \
           WHERE events.machine_id = producers.machine_id \
             AND events.producer_id = producers.producer_id AND events.provider = $1 \
             AND events.occurred_at >= to_timestamp($2::double precision / 1000) \
             AND events.occurred_at <= to_timestamp($3::double precision / 1000) \
             AND ($5::text IS NULL OR events.model_family = $5) \
         ) ORDER BY producers.machine_id, producers.agent",
    )
    .bind(provider)
    .bind(from_ms)
    .bind(to_ms)
    .bind(agent)
    .bind(model_family)
    .fetch_all(pool)
    .await
    .context("load filtered provider usage coverage")?
    .into_iter()
    .map(|row| {
        serde_json::json!({
            "machine": row.get::<String, _>("machine_id"),
            "agent": row.get::<String, _>("agent"),
            "lastSequence": row.get::<i64, _>("last_sequence"),
            "lastReceivedAtMs": row.get::<i64, _>("last_received_at_ms"),
        })
    })
    .collect())
}

impl PostgresStorage {
    /// Aggregate gateway-measured usage separately from provider-owned account facts.
    pub async fn provider_usage_summary(
        &self,
        provider: &str,
        days: i32,
        retention_days: i32,
    ) -> Result<serde_json::Value> {
        let breakdown = load_provider_usage_breakdown(&self.pool, provider, days).await?;
        let last_24_hours = load_provider_usage_breakdown_hours(&self.pool, provider, 24).await?;
        let daily = load_daily_provider_usage(&self.pool, provider, days).await?;
        let producers = load_provider_usage_coverage(&self.pool, provider, days).await?;
        let available_agents =
            load_provider_usage_available_agents(&self.pool, provider, retention_days).await?;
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

    /// Query one bounded, provider-owned telemetry view without refreshing
    /// account balance facts. The HTTP boundary checks each filter against the
    /// signed Plugin declaration; persistence repeats generic slug, cardinality,
    /// uniqueness, and time bounds for long-lived diagnostic data.
    pub async fn provider_usage_activity(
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
        let (breakdown, timeline, low_hit, producers) = tokio::try_join!(
            load_filtered_provider_usage_breakdown(
                &self.pool,
                provider,
                from_ms,
                to_ms,
                agent,
                model_family,
            ),
            load_provider_usage_timeline(
                &self.pool,
                provider,
                from_ms,
                to_ms,
                bucket,
                agent,
                model_family,
            ),
            load_provider_usage_low_hit(&self.pool, provider, from_ms, to_ms, agent, model_family,),
            load_filtered_provider_usage_coverage(
                &self.pool,
                provider,
                from_ms,
                to_ms,
                agent,
                model_family,
            ),
        )?;
        Ok(serde_json::json!({
            "source": "cowboy", "windowField": "occurred_at", "retentionDays": 30,
            "windowSeconds": window_seconds, "fromMs": from_ms, "toMs": to_ms, "bucket": bucket,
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

    /// Bound the internal ledger independently from the shorter UI window.
    pub async fn purge_provider_usage(&self, retention_days: i32) -> Result<u64> {
        let result = sql::query(
            "DELETE FROM provider_usage_events WHERE received_at < \
             now() - make_interval(days => $1::int)",
        )
        .bind(retention_days)
        .execute(&self.pool)
        .await
        .context("purge provider usage ledger")?;
        Ok(result.rows_affected())
    }
}
