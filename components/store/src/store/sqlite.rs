//! `SQLite` implementation of the stable [`super::Store`] API.

pub(super) mod durability;
mod machine_status;
mod session_metadata;
mod startup;
use crate::store::observed_sql as sql;
use std::str::FromStr as _;
use std::time::Duration;

use anyhow::Result;
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};

use super::*;

const SQLITE_MIGRATIONS: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations/sqlite");

#[derive(Clone)]
pub(super) struct SqliteStorage {
    pub(super) runtime_policy: super::automations::RuntimePolicy,
    pub(super) pool: SqlitePool,
    pub(super) reservations: Option<std::sync::Arc<super::read_reservations::ReadReservations>>,
    pub(super) artifacts: crate::artifacts::ArtifactStore,
    pub(super) database_path: Option<std::path::PathBuf>,
    pub(super) _observe_lifeline: Option<std::sync::Arc<()>>,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

async fn insert_sqlite_device_refresh(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    refresh: &ProductDeviceRefreshToken,
) -> Result<()> {
    sql::query(
        "INSERT INTO user_device_refresh_tokens (token_hash, device_id, family_id, \
         created_at_ms, expires_at_ms, used_at_ms, revoked_at_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )
    .bind(&refresh.token_hash)
    .bind(&refresh.device_id)
    .bind(&refresh.family_id)
    .bind(refresh.created_at_ms)
    .bind(refresh.expires_at_ms)
    .bind(refresh.used_at_ms)
    .bind(refresh.revoked_at_ms)
    .execute(&mut **transaction)
    .await
    .context("INSERT SQLite user device refresh token")?;
    Ok(())
}

async fn revoke_active_client_session_sqlite(
    transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: &str,
    reason: &str,
    revoked_at_ms: i64,
) -> Result<()> {
    sql::query(
        "UPDATE active_client_leases SET revoked_at_ms = ?3, revoke_reason = ?2 \
         WHERE session_id = ?1 AND revoked_at_ms IS NULL",
    )
    .bind(session_id)
    .bind(reason)
    .bind(revoked_at_ms)
    .execute(&mut **transaction)
    .await
    .context("REVOKE SQLite active-client leases for session")?;
    sql::query("DELETE FROM capacity_waiters WHERE session_id = ?1")
        .bind(session_id)
        .execute(&mut **transaction)
        .await
        .context("DELETE SQLite capacity waiter for session")?;
    Ok(())
}

fn merge_jsonb_values(
    existing: Option<serde_json::Value>,
    update: serde_json::Value,
) -> serde_json::Value {
    match (existing, update) {
        (None, update) => update,
        (Some(serde_json::Value::Object(mut existing)), serde_json::Value::Object(update)) => {
            existing.extend(update);
            serde_json::Value::Object(existing)
        }
        (Some(serde_json::Value::Array(mut existing)), serde_json::Value::Array(update)) => {
            existing.extend(update);
            serde_json::Value::Array(existing)
        }
        (Some(serde_json::Value::Array(mut existing)), update) => {
            existing.push(update);
            serde_json::Value::Array(existing)
        }
        (Some(existing), serde_json::Value::Array(mut update)) => {
            update.insert(0, existing);
            serde_json::Value::Array(update)
        }
        (Some(existing), update) => serde_json::Value::Array(vec![existing, update]),
    }
}

#[derive(sqlx::FromRow)]
struct SqliteMachineRow {
    id: String,
    display_name: String,
    connection_mode: String,
    platform: String,
    architecture: String,
    status: String,
    inventory: serde_json::Value,
    last_seen_at_ms: Option<i64>,
    revoked_at_ms: Option<i64>,
    public_key: Option<String>,
}

#[derive(sqlx::FromRow)]
struct SqliteProductUserRow {
    id: String,
    username: String,
    password_algo: String,
    password_hash: String,
    created_at_ms: i64,
    updated_at_ms: i64,
    disabled_at_ms: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct SqliteProductUserSessionRow {
    token_hash: String,
    session_id: String,
    user_id: String,
    client_kind: String,
    principal_class: String,
    created_at_ms: i64,
    expires_at_ms: i64,
    last_seen_at_ms: i64,
    user_agent: Option<String>,
    passkey_verified_at_ms: Option<i64>,
    primary_authenticated_at_ms: Option<i64>,
    primary_auth_method: Option<String>,
    revoked_at_ms: Option<i64>,
    revoke_reason: Option<String>,
    auth_provider_id: Option<String>,
    auth_issuer: Option<String>,
    auth_subject: Option<String>,
    auth_sid: Option<String>,
    id_token_ciphertext: Option<String>,
}

#[derive(sqlx::FromRow)]
struct SqliteActiveClientLeaseRow {
    client_id: String,
    user_id: Option<String>,
    principal_class: String,
    session_id: Option<String>,
    client_kind: String,
    fencing_token: i64,
    acquired_at_ms: i64,
    heartbeat_at_ms: i64,
    expires_at_ms: i64,
}

impl SqliteActiveClientLeaseRow {
    fn into_lease(self) -> ActiveClientLease {
        ActiveClientLease {
            client_id: self.client_id,
            user_id: self.user_id,
            principal_class: self.principal_class,
            session_id: self.session_id,
            client_kind: self.client_kind,
            fencing_token: self.fencing_token,
            acquired_at_ms: self.acquired_at_ms,
            heartbeat_at_ms: self.heartbeat_at_ms,
            expires_at_ms: self.expires_at_ms,
        }
    }
}

#[derive(sqlx::FromRow)]
struct SqliteProductApiTokenRow {
    id: String,
    user_id: String,
    name: String,
    token_prefix: String,
    token_hash: String,
    created_at_ms: i64,
    expires_at_ms: Option<i64>,
    last_used_at_ms: Option<i64>,
    revoked_at_ms: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct SqliteProductDeviceRow {
    id: String,
    user_id: String,
    name: String,
    public_key: String,
    created_at_ms: i64,
    last_used_at_ms: Option<i64>,
    revoked_at_ms: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct SqliteProductDeviceRefreshTokenRow {
    token_hash: String,
    device_id: String,
    family_id: String,
    created_at_ms: i64,
    expires_at_ms: i64,
    used_at_ms: Option<i64>,
    revoked_at_ms: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct SqliteUserPasskeyRow {
    id: String,
    user_id: String,
    credential_id: String,
    nickname: String,
    passkey_json: String,
    created_at_ms: i64,
    last_used_at_ms: Option<i64>,
}

impl SqliteUserPasskeyRow {
    fn into_passkey(self) -> crate::passkey::UserPasskey {
        crate::passkey::UserPasskey {
            id: self.id,
            user_id: self.user_id,
            credential_id: self.credential_id,
            nickname: self.nickname,
            passkey_json: self.passkey_json,
            created_at_ms: self.created_at_ms,
            last_used_at_ms: self.last_used_at_ms,
        }
    }
}

#[derive(sqlx::FromRow)]
struct SqlitePasskeyPolicyRow {
    passkey_reauth_enabled: i64,
    passkey_reauth_interval_ms: i64,
    last_step_up_at_ms: Option<i64>,
    passkey_count: i64,
}

impl SqlitePasskeyPolicyRow {
    fn into_policy(self) -> crate::passkey::PasskeyPolicy {
        crate::passkey::PasskeyPolicy {
            enabled: self.passkey_reauth_enabled != 0,
            reauth_after_ms: self.passkey_reauth_interval_ms,
            last_step_up_at_ms: self.last_step_up_at_ms,
            passkey_count: u32::try_from(self.passkey_count.max(0)).unwrap_or(0),
        }
    }
}

impl From<SqliteProductUserRow> for ProductUser {
    fn from(row: SqliteProductUserRow) -> Self {
        Self {
            id: row.id,
            username: row.username,
            password_algo: row.password_algo,
            password_hash: row.password_hash,
            created_at_ms: row.created_at_ms,
            updated_at_ms: row.updated_at_ms,
            disabled_at_ms: row.disabled_at_ms,
        }
    }
}

impl From<SqliteProductUserSessionRow> for ProductUserSession {
    fn from(row: SqliteProductUserSessionRow) -> Self {
        Self {
            token_hash: row.token_hash,
            session_id: row.session_id,
            user_id: row.user_id,
            client_kind: row.client_kind,
            principal_class: row.principal_class,
            created_at_ms: row.created_at_ms,
            expires_at_ms: row.expires_at_ms,
            last_seen_at_ms: row.last_seen_at_ms,
            user_agent: row.user_agent,
            passkey_verified_at_ms: row.passkey_verified_at_ms,
            primary_authenticated_at_ms: row
                .primary_authenticated_at_ms
                .unwrap_or(row.created_at_ms),
            primary_auth_method: row.primary_auth_method,
            revoked_at_ms: row.revoked_at_ms,
            revoke_reason: row.revoke_reason,
            auth_provider_id: row.auth_provider_id,
            auth_issuer: row.auth_issuer,
            auth_subject: row.auth_subject,
            auth_sid: row.auth_sid,
            id_token_ciphertext: row.id_token_ciphertext,
        }
    }
}

impl From<SqliteProductApiTokenRow> for ProductApiToken {
    fn from(row: SqliteProductApiTokenRow) -> Self {
        Self {
            id: row.id,
            user_id: row.user_id,
            name: row.name,
            token_prefix: row.token_prefix,
            token_hash: row.token_hash,
            created_at_ms: row.created_at_ms,
            expires_at_ms: row.expires_at_ms,
            last_used_at_ms: row.last_used_at_ms,
            revoked_at_ms: row.revoked_at_ms,
        }
    }
}

impl From<SqliteProductDeviceRow> for ProductDevice {
    fn from(row: SqliteProductDeviceRow) -> Self {
        Self {
            id: row.id,
            user_id: row.user_id,
            name: row.name,
            public_key: row.public_key,
            created_at_ms: row.created_at_ms,
            last_used_at_ms: row.last_used_at_ms,
            revoked_at_ms: row.revoked_at_ms,
        }
    }
}

impl From<SqliteProductDeviceRefreshTokenRow> for ProductDeviceRefreshToken {
    fn from(row: SqliteProductDeviceRefreshTokenRow) -> Self {
        Self {
            token_hash: row.token_hash,
            device_id: row.device_id,
            family_id: row.family_id,
            created_at_ms: row.created_at_ms,
            expires_at_ms: row.expires_at_ms,
            used_at_ms: row.used_at_ms,
            revoked_at_ms: row.revoked_at_ms,
        }
    }
}

const PROVIDER_USAGE_COLUMNS: &str = "machine_id, producer_id, sequence, occurred_at_ms, \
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
struct ProviderUsageRecord {
    machine_id: String,
    producer_id: String,
    sequence: i64,
    occurred_at_ms: i64,
    received_at_ms: i64,
    account_fingerprint: String,
    provider: String,
    agent: String,
    model: Option<String>,
    model_family: String,
    resolved_model: Option<String>,
    model_revision: Option<String>,
    request_role: String,
    status: i32,
    input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    reasoning_tokens: Option<i64>,
    cache_hit_tokens: Option<i64>,
    cache_miss_tokens: Option<i64>,
    schema_version: i32,
    operation: String,
    protocol: String,
    client_protocol: String,
    upstream_protocol: String,
    translation_mode: String,
    thinking_mode: String,
    reasoning_effort: String,
    session_fingerprint: Option<String>,
    session_attribution: String,
    traffic_source: String,
    static_prefix_fingerprint: Option<String>,
    request_prefix_fingerprint: Option<String>,
    gateway_build: Option<String>,
    gateway_boot_id: Option<String>,
    cache_observation: String,
    usage_observed: Option<bool>,
    completed: Option<bool>,
    streaming: Option<bool>,
    duration_ms: Option<i64>,
    request_bytes: Option<i64>,
    input_item_count: Option<i64>,
    tool_count: Option<i64>,
    system_block_count: Option<i64>,
    has_previous_response_id: Option<bool>,
    compatibility_fixes: Option<i64>,
    request_purpose: String,
    cache_keepalive_outcome: String,
    cache_keepalive_algorithm: Option<String>,
    cache_keepalive_attempt: Option<i64>,
    cache_keepalive_interval_ms: Option<i64>,
    cache_keepalive_source_age_ms: Option<i64>,
    source_request_prefix_fingerprint: Option<String>,
    search_requests: Option<i64>,
    fetch_requests: Option<i64>,
}

impl ProviderUsageRecord {
    fn model(&self) -> &str {
        self.model.as_deref().unwrap_or_default()
    }

    fn resolved_model(&self) -> &str {
        self.resolved_model.as_deref().unwrap_or_default()
    }

    fn billing_model(&self) -> &str {
        self.resolved_model
            .as_deref()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| self.model())
    }

    fn model_revision(&self) -> &str {
        self.model_revision.as_deref().unwrap_or_default()
    }

    fn gateway_build(&self) -> &str {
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

async fn load_diagnostic_provider_usage_records(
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

fn cache_is_high(record: &ProviderUsageRecord) -> bool {
    record
        .cache_hit_tokens
        .zip(record.cache_miss_tokens)
        .is_some_and(|(hit, miss)| {
            let total = i128::from(hit) + i128::from(miss);
            total > 0 && i128::from(hit) * 10 >= 9 * total
        })
}

fn cache_is_low(record: &ProviderUsageRecord) -> bool {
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

#[derive(sqlx::FromRow)]
struct RuntimeIncidentWithProvider {
    id: String,
    occurred_at_ms: i64,
    updated_at_ms: i64,
    source: String,
    classification: String,
    severity: String,
    state: String,
    summary: String,
    fingerprint: String,
    session_id: Option<String>,
    client_id: Option<String>,
    machine_id: Option<String>,
    trace_id: Option<String>,
    build: Option<String>,
    evidence_start_ms: i64,
    evidence_end_ms: i64,
    detail: serde_json::Value,
    recovered_at_ms: Option<i64>,
    recovery_outcome: Option<String>,
    provider: Option<String>,
}

impl RuntimeIncidentWithProvider {
    fn into_parts(self) -> (RuntimeIncident, Option<String>) {
        (
            RuntimeIncident {
                id: self.id,
                occurred_at_ms: self.occurred_at_ms,
                updated_at_ms: self.updated_at_ms,
                source: self.source,
                classification: self.classification,
                severity: self.severity,
                state: self.state,
                summary: self.summary,
                fingerprint: self.fingerprint,
                session_id: self.session_id,
                client_id: self.client_id,
                machine_id: self.machine_id,
                trace_id: self.trace_id,
                build: self.build,
                evidence_start_ms: self.evidence_start_ms,
                evidence_end_ms: self.evidence_end_ms,
                detail: self.detail,
                recovered_at_ms: self.recovered_at_ms,
                recovery_outcome: self.recovery_outcome,
            },
            self.provider,
        )
    }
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

fn provider_record_json(record: &ProviderUsageRecord) -> serde_json::Value {
    serde_json::to_value(record).unwrap_or_else(|_| serde_json::json!({}))
}

fn provider_record_session_key(record: &ProviderUsageRecord) -> Option<(&str, &str, &str, &str)> {
    Some((
        record.machine_id.as_str(),
        record.producer_id.as_str(),
        record.account_fingerprint.as_str(),
        record.session_fingerprint.as_deref()?,
    ))
}

fn diagnostic_lineage_eligible(record: &ProviderUsageRecord) -> bool {
    record.schema_version >= 3
        && record.request_purpose == "interactive"
        && record.session_attribution != "prefix_root"
        && record.status < 400
        && record.session_fingerprint.is_some()
        && record.static_prefix_fingerprint.is_some()
        && matches!(record.cache_observation.as_str(), "explicit" | "derived")
        && record.input_tokens.is_some_and(|tokens| tokens >= 8_000)
        && record
            .cache_hit_tokens
            .zip(record.cache_miss_tokens)
            .is_some_and(|(hit, miss)| hit.saturating_add(miss) > 0)
}

fn diagnostic_cache_transition(
    current: &ProviderUsageRecord,
    previous: &ProviderUsageRecord,
) -> bool {
    diagnostic_lineage_eligible(current)
        && diagnostic_lineage_eligible(previous)
        && current.occurred_at_ms >= previous.occurred_at_ms
        && current.occurred_at_ms - previous.occurred_at_ms <= 30 * 60 * 1_000
        && cache_is_low(current)
        && cache_is_high(previous)
}

fn diagnostic_cache_cause(
    current: &ProviderUsageRecord,
    previous: &ProviderUsageRecord,
    intervening_provider_error: bool,
) -> &'static str {
    let current_json = provider_record_json(current);
    let previous_json = provider_record_json(previous);
    cache_transition_cause(&current_json, &previous_json, intervening_provider_error)
}

fn diagnostic_cache_summary(
    current: &ProviderUsageRecord,
    previous: &ProviderUsageRecord,
) -> String {
    let current_json = provider_record_json(current);
    let previous_json = provider_record_json(previous);
    match (
        cache_rate_label(&previous_json),
        cache_rate_label(&current_json),
    ) {
        (Some(previous), Some(current)) => {
            format!("Cache hit rate fell from {previous}% to {current}% within 30 minutes")
        }
        _ => "Active-session cache hit rate fell below 10%".to_owned(),
    }
}

fn provider_error_summary(record: &ProviderUsageRecord) -> String {
    if provider_status_impact(i64::from(record.status)).1 {
        format!(
            "{} request was blocked with HTTP status {}",
            diagnostic_title(&record.agent),
            record.status
        )
    } else {
        format!(
            "{} request attempt received retryable HTTP status {}",
            diagnostic_title(&record.agent),
            record.status
        )
    }
}

fn provider_error_classification(status: i32) -> &'static str {
    match status {
        401 | 403 => "provider_authentication_failure",
        402 => "provider_balance_exhausted",
        value if (400..=499).contains(&value) && !matches!(value, 408 | 425 | 429 | 499) => {
            "provider_request_blocked"
        }
        _ => "provider_retryable_failure",
    }
}

fn provider_error_severity(status: i32) -> &'static str {
    if matches!(status, 401..=403) {
        "critical"
    } else if (400..=499).contains(&status) && !matches!(status, 408 | 425 | 429 | 499) {
        "error"
    } else {
        "warning"
    }
}

fn keepalive_summary(record: &ProviderUsageRecord) -> String {
    match record.cache_keepalive_outcome.as_str() {
        "hit" => format!(
            "Protected {} cached tokens",
            record.cache_hit_tokens.unwrap_or_default()
        ),
        "miss" => format!(
            "Cache expired after {} ms; protection stopped",
            record.cache_keepalive_source_age_ms.unwrap_or_default()
        ),
        "partial" => format!(
            "Cache hit fell below 90% after {} ms; protection stopped",
            record.cache_keepalive_source_age_ms.unwrap_or_default()
        ),
        "retryable_error" => format!(
            "Retryable HTTP {}; one bounded retry is allowed",
            record.status
        ),
        "terminal_error" => format!(
            "HTTP {} made this snapshot ineligible for further keepalives",
            record.status
        ),
        "preempted" => "A real agent request preempted the background keepalive".to_owned(),
        _ => "Unknown cache-protection outcome".to_owned(),
    }
}

fn keepalive_severity(record: &ProviderUsageRecord) -> &'static str {
    if record.cache_keepalive_outcome == "terminal_error" && matches!(record.status, 401..=403) {
        "critical"
    } else if matches!(
        record.cache_keepalive_outcome.as_str(),
        "miss" | "partial" | "retryable_error" | "terminal_error"
    ) {
        "warning"
    } else {
        "info"
    }
}

fn keepalive_state(outcome: &str) -> &'static str {
    match outcome {
        "hit" => "succeeded",
        "preempted" => "recovered",
        "retryable_error" => "retrying",
        _ => "failed",
    }
}

fn matches_diagnostic_filter(summary: &DiagnosticLogSummary, filter: &DiagnosticLogFilter) -> bool {
    (filter.kinds.is_empty() || filter.kinds.contains(&summary.kind))
        && (filter.severities.is_empty() || filter.severities.contains(&summary.severity))
        && (filter.states.is_empty() || filter.states.contains(&summary.state))
        && (filter.agents.is_empty()
            || summary
                .agent
                .as_ref()
                .is_some_and(|agent| filter.agents.contains(agent)))
        && filter
            .session_ref
            .as_ref()
            .is_none_or(|session| summary.session_ref.as_ref() == Some(session))
        && filter.cursor_ms.is_none_or(|cursor_ms| {
            summary.occurred_at_ms < cursor_ms
                || (summary.occurred_at_ms == cursor_ms
                    && filter
                        .cursor_id
                        .as_ref()
                        .is_none_or(|cursor_id| summary.id < *cursor_id))
        })
}

fn runtime_diagnostic_detail(id: &str, incident: RuntimeIncident) -> DiagnosticLogDetail {
    let mut identity = vec![diagnostic_field("Log ID", id, true)];
    optional_diagnostic_field(
        &mut identity,
        "Session ID",
        incident.session_id.clone(),
        true,
    );
    optional_diagnostic_field(
        &mut identity,
        "Machine ID",
        incident.machine_id.clone(),
        true,
    );
    optional_diagnostic_field(&mut identity, "Client ID", incident.client_id.clone(), true);
    optional_diagnostic_field(&mut identity, "Trace ID", incident.trace_id.clone(), true);
    let mut lifecycle = vec![
        diagnostic_field("Source", incident.source.clone(), false),
        diagnostic_field("Classification", incident.classification.clone(), false),
        diagnostic_field("Severity", incident.severity.clone(), false),
        diagnostic_field("State", incident.state.clone(), false),
        diagnostic_field("Fingerprint", incident.fingerprint.clone(), true),
        diagnostic_field(
            "Evidence start",
            incident.evidence_start_ms.to_string(),
            false,
        ),
        diagnostic_field("Evidence end", incident.evidence_end_ms.to_string(), false),
    ];
    optional_diagnostic_field(&mut lifecycle, "Build", incident.build.clone(), true);
    optional_diagnostic_field(
        &mut lifecycle,
        "Recovered at",
        incident.recovered_at_ms.map(|value| value.to_string()),
        false,
    );
    optional_diagnostic_field(
        &mut lifecycle,
        "Recovery outcome",
        incident.recovery_outcome.clone(),
        false,
    );
    DiagnosticLogDetail {
        id: id.to_owned(),
        kind: "session_error".to_owned(),
        occurred_at_ms: incident.occurred_at_ms,
        title: diagnostic_title(&incident.classification),
        summary: incident.summary,
        sections: vec![
            DiagnosticLogSection {
                title: "Identity".to_owned(),
                fields: identity,
            },
            DiagnosticLogSection {
                title: "Lifecycle".to_owned(),
                fields: lifecycle,
            },
        ],
        evidence: (!incident
            .detail
            .as_object()
            .is_some_and(serde_json::Map::is_empty))
        .then_some(incident.detail),
    }
}

#[allow(clippy::too_many_lines)] // mirrors the existing backend-neutral diagnostic detail shape
fn provider_diagnostic_detail(
    id: &str,
    kind: &str,
    record: &ProviderUsageRecord,
    previous: Option<&ProviderUsageRecord>,
    intervening_provider_errors: i64,
) -> Option<DiagnosticLogDetail> {
    let current = provider_record_json(record);
    let previous_json = previous.map_or_else(|| serde_json::json!({}), provider_record_json);
    let gap_ms = previous.map(|value| record.occurred_at_ms.saturating_sub(value.occurred_at_ms));
    let evidence = serde_json::json!({
        "current": current,
        "previous": previous_json,
        "gap_ms": gap_ms,
        "intervening_provider_errors": intervening_provider_errors,
    });
    if kind != "cache_keepalive"
        && !provider_detail_matches_kind(
            kind,
            evidence.get("current")?,
            evidence.get("previous")?,
            gap_ms,
        )
    {
        return None;
    }
    let mut identity = vec![
        diagnostic_field("Log ID", id, true),
        diagnostic_field("Machine ID", &record.machine_id, true),
        diagnostic_field("Producer ID", &record.producer_id, true),
        diagnostic_field("Sequence", record.sequence.to_string(), true),
    ];
    for (label, key, copyable) in [
        ("Provider", "provider", false),
        ("Agent", "agent", false),
        ("Model", "model", false),
        ("Resolved model", "resolved_model", false),
        ("Model family", "model_family", false),
        ("Model revision", "model_revision", true),
        ("Session fingerprint", "session_fingerprint", true),
        ("Account fingerprint", "account_fingerprint", true),
    ] {
        optional_diagnostic_field(&mut identity, label, json_scalar(&current, key), copyable);
    }
    if kind == "cache_keepalive" {
        if record.request_purpose != "cache_keepalive" {
            return None;
        }
        let mut protection = Vec::new();
        for (label, key, copyable) in [
            ("Outcome", "cache_keepalive_outcome", false),
            ("Algorithm", "cache_keepalive_algorithm", false),
            ("Attempt", "cache_keepalive_attempt", false),
            (
                "Scheduled interval ms",
                "cache_keepalive_interval_ms",
                false,
            ),
            ("Source age ms", "cache_keepalive_source_age_ms", false),
            ("HTTP status", "status", false),
            ("Duration ms", "duration_ms", false),
            ("Input tokens", "input_tokens", false),
            ("Output tokens", "output_tokens", false),
            ("Cache hit tokens", "cache_hit_tokens", false),
            ("Cache miss tokens", "cache_miss_tokens", false),
            (
                "Source request prefix",
                "source_request_prefix_fingerprint",
                true,
            ),
            ("Replay request prefix", "request_prefix_fingerprint", true),
            ("Static prefix", "static_prefix_fingerprint", true),
            ("Gateway build", "gateway_build", true),
            ("Gateway boot", "gateway_boot_id", true),
        ] {
            optional_diagnostic_field(&mut protection, label, json_scalar(&current, key), copyable);
        }
        return Some(DiagnosticLogDetail {
            id: id.to_owned(),
            kind: "cache_anomaly".to_owned(),
            occurred_at_ms: record.occurred_at_ms,
            title: diagnostic_keepalive_title(&record.cache_keepalive_outcome).to_owned(),
            summary: keepalive_summary(record),
            sections: vec![
                DiagnosticLogSection {
                    title: "Identity".to_owned(),
                    fields: identity,
                },
                DiagnosticLogSection {
                    title: "Cache protection".to_owned(),
                    fields: protection,
                },
            ],
            evidence: Some(evidence),
        });
    }
    let cause = (kind == "cache_anomaly")
        .then(|| cache_transition_cause(&current, &previous_json, intervening_provider_errors > 0));
    let title = cause.map_or_else(
        || diagnostic_http_title(record.status),
        |cause| cache_transition_title(cause).to_owned(),
    );
    let summary = if kind == "cache_anomaly" {
        previous.map_or_else(
            || "Active-session cache hit rate fell below 10%".to_owned(),
            |previous| diagnostic_cache_summary(record, previous),
        )
    } else {
        provider_error_summary(record)
    };
    let mut request = Vec::new();
    if let Some(cause) = cause {
        request.push(diagnostic_field("Cache classification", cause, false));
    } else {
        request.push(diagnostic_field(
            "Observed impact",
            provider_status_impact(i64::from(record.status)).0,
            false,
        ));
    }
    for (label, key) in [
        ("HTTP status", "status"),
        ("Operation", "operation"),
        ("Request role", "request_role"),
        ("Client protocol", "client_protocol"),
        ("Upstream protocol", "upstream_protocol"),
        ("Translation mode", "translation_mode"),
        ("Thinking mode", "thinking_mode"),
        ("Reasoning effort", "reasoning_effort"),
        ("Duration ms", "duration_ms"),
        ("Completed", "completed"),
        ("Streaming", "streaming"),
        ("Input tokens", "input_tokens"),
        ("Output tokens", "output_tokens"),
        ("Reasoning tokens", "reasoning_tokens"),
        ("Cache hit tokens", "cache_hit_tokens"),
        ("Cache miss tokens", "cache_miss_tokens"),
        ("Request bytes", "request_bytes"),
        ("Input items", "input_item_count"),
        ("Tools", "tool_count"),
        ("System blocks", "system_block_count"),
        ("Compatibility fixes", "compatibility_fixes"),
    ] {
        optional_diagnostic_field(&mut request, label, json_scalar(&current, key), false);
    }
    let mut cache_identity = Vec::new();
    for (label, key) in [
        ("Static prefix", "static_prefix_fingerprint"),
        ("Request prefix", "request_prefix_fingerprint"),
        ("Gateway build", "gateway_build"),
        ("Gateway boot", "gateway_boot_id"),
    ] {
        optional_diagnostic_field(&mut cache_identity, label, json_scalar(&current, key), true);
        optional_diagnostic_field(
            &mut cache_identity,
            &format!("Previous {label}"),
            json_scalar(&previous_json, key),
            true,
        );
    }
    optional_diagnostic_field(
        &mut cache_identity,
        "Gap ms",
        gap_ms.map(|value| value.to_string()),
        false,
    );
    optional_diagnostic_field(
        &mut cache_identity,
        "Intervening provider errors",
        (intervening_provider_errors > 0).then(|| intervening_provider_errors.to_string()),
        false,
    );
    let mut sections = vec![
        DiagnosticLogSection {
            title: "Identity".to_owned(),
            fields: identity,
        },
        DiagnosticLogSection {
            title: "Request".to_owned(),
            fields: request,
        },
    ];
    if !cache_identity.is_empty() {
        sections.push(DiagnosticLogSection {
            title: "Cache lineage".to_owned(),
            fields: cache_identity,
        });
    }
    Some(DiagnosticLogDetail {
        id: id.to_owned(),
        kind: kind.to_owned(),
        occurred_at_ms: record.occurred_at_ms,
        title,
        summary,
        sections,
        evidence: Some(evidence),
    })
}

fn decode_event_row(row: EventRow, session_id: &str, operation: &str) -> Option<Envelope> {
    let mut payload = row.payload;
    let cmid = crate::persistence::take_persisted_cmid(&mut payload);
    match serde_json::from_value::<Event>(payload) {
        Ok(event) => Some(Envelope {
            session_id: session_id.to_owned(),
            seq: u64::try_from(row.seq).unwrap_or(0),
            event,
            cmid,
        }),
        Err(error) => {
            tracing::warn!(
                %error,
                session = %session_id,
                seq = row.seq,
                operation,
                "skipping undecodable SQLite event",
            );
            None
        }
    }
}

impl SqliteStorage {
    pub(super) async fn execution_binding_matches(
        &self,
        session_id: &str,
        record: &serde_json::Value,
    ) -> Result<bool> {
        Ok(sql::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1 AND execution_binding = ?2)",
        )
        .bind(session_id)
        .bind(record)
        .fetch_one(&self.pool)
        .await?)
    }

    pub(super) async fn commit_execution_binding(
        &self,
        session_id: &str,
        expected: &serde_json::Value,
        prepared: &serde_json::Value,
    ) -> Result<bool> {
        let mut tx = sql::immediate(&self.pool, "sessions::commit_execution_binding").await?;
        let result = sql::query("UPDATE sessions SET execution_binding = ?3, updated_at_ms = ?4 WHERE id = ?1 AND execution_binding = ?2")
            .bind(session_id).bind(expected).bind(prepared).bind(now_ms()).execute(&mut *tx).await?;
        if result.rows_affected() == 1 {
            super::session_agents::mirror_sqlite(&mut tx, session_id).await?;
            sql::commit(tx).await?;
            return Ok(true);
        }
        sql::rollback(tx).await?;
        self.execution_binding_matches(session_id, prepared).await
    }

    pub(super) fn durable_database_path(&self) -> Option<&std::path::Path> {
        self.database_path.as_deref()
    }

    pub(super) async fn connect(url: &str, artifact_dir: std::path::PathBuf) -> Result<Self> {
        let options = SqliteConnectOptions::from_str(url)
            .with_context(|| format!("parsing SQLite URL {url}"))?
            .create_if_missing(true)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            // The same database now journals intent before remote mutations.
            // NORMAL may lose an acknowledged WAL commit on power failure.
            .synchronous(SqliteSynchronous::Full)
            // Keep free pages reclaimable in bounded steps (see
            // `reclaim_free_pages`). A database created without it keeps its
            // mode until an explicit VACUUM rebuilds it.
            .pragma("auto_vacuum", "INCREMENTAL")
            .busy_timeout(Duration::from_secs(15));
        // A file Store partitions the existing twelve slots: ten main,
        // one control and one foreground content. Pending writers can
        // exhaust the main pool but cannot consume either reserve.
        let database_path = super::eval_facts::durable_sqlite_path(url, &options)?;
        let durable = database_path.is_some();
        if durable {
            durability::preflight(&options)
                .await
                .with_context(|| format!("checking SQLite durability for {url}"))?;
        }
        let max_connections = if durable { 10 } else { 1 };
        let namespace = options
            .get_filename()
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let observer = sqlite_observe::Observer::new_main(namespace.clone(), durable);
        let installer = observer.clone();
        let pool = SqlitePoolOptions::new()
            .after_connect(move |conn, _| {
                let observer = installer.clone();
                Box::pin(async move {
                    if durable {
                        durability::verify(conn).await?;
                    }
                    observer.install(conn).await;
                    Ok(())
                })
            })
            .max_connections(max_connections)
            .acquire_timeout(Duration::from_secs(15))
            .connect_with(options)
            .await
            .with_context(|| format!("connecting to SQLite {url}"))?;
        let reservations = match &database_path {
            Some(path) => {
                Some(super::read_reservations::ReadReservations::open(path, &namespace).await?)
            }
            None => None,
        };
        let lifeline = observer.start_sampler(pool.clone(), database_path.clone());
        Ok(Self {
            _observe_lifeline: Some(lifeline),
            reservations,
            pool,
            runtime_policy: crate::store::automations::RuntimePolicy::default(),
            artifacts: crate::artifacts::ArtifactStore::new(artifact_dir)?
                .with_timings(observer.artifact_timings()),
            database_path,
        })
    }

    pub(super) async fn migrate(&self) -> Result<()> {
        let mut migrator = SQLITE_MIGRATIONS;
        // Component rollback restores the previous controller binary but does
        // not roll back SQLite. Match the PostgreSQL backend's additive
        // migration contract while retaining checksum validation for every
        // migration known to this binary.
        migrator.set_ignore_missing(true);
        let has_ledger: bool = sql::query_scalar(
            r"SELECT EXISTS(
                   SELECT 1 FROM sqlite_master
                   WHERE type = 'table' AND name = '_sqlx_migrations'
               )",
        )
        .fetch_one(&self.pool)
        .await
        .context("checking SQLite migration ledger")?;
        if has_ledger {
            let applied = sql::query_as::<_, (i64, bool, Vec<u8>)>(
                "SELECT version, success, checksum FROM _sqlx_migrations ORDER BY version",
            )
            .fetch_all(&self.pool)
            .await
            .context("reading SQLite migration ledger")?;
            if crate::migration_compat::needs_baseline_marker(
                &applied,
                crate::migration_compat::SQLITE_BASELINE_VERSION,
                crate::migration_compat::LEGACY_SQLITE_MIGRATIONS,
            )? {
                let baseline = migrator
                    .iter()
                    .find(|migration| {
                        migration.version == crate::migration_compat::SQLITE_BASELINE_VERSION
                    })
                    .context("embedded SQLite baseline is missing")?;
                sql::query(
                    r"INSERT INTO _sqlx_migrations
                       (version, description, success, checksum, execution_time)
                       VALUES (?1, ?2, TRUE, ?3, 0)
                       ON CONFLICT (version) DO NOTHING",
                )
                .bind(baseline.version)
                .bind(baseline.description.as_ref())
                .bind(baseline.checksum.as_ref())
                .execute(&self.pool)
                .await
                .context("marking consolidated SQLite baseline")?;
            }
        }
        sqlite_observe::ErrorScope::for_store(std::panic::Location::caller())
            .run_chain(migrator.run(&self.pool))
            .await
            .context("running SQLite migrations")
    }

    pub(super) async fn create_machine_enrollment(
        &self,
        machine_id: &str,
        display_name: &str,
        ttl_seconds: i64,
    ) -> Result<String> {
        anyhow::ensure!(
            valid_machine_id(machine_id),
            "machine id must use 1-64 lowercase ASCII letters, digits, or hyphens"
        );
        anyhow::ensure!(machine_id != "local", "the local Machine id is reserved");
        anyhow::ensure!(
            !display_name.trim().is_empty(),
            "display name cannot be empty"
        );
        anyhow::ensure!(
            (60..=3600).contains(&ttl_seconds),
            "enrollment TTL must be 60-3600s"
        );
        let active_key_exists: bool = sql::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM machines \
             WHERE id = ?1 AND public_key IS NOT NULL AND revoked_at_ms IS NULL)",
        )
        .bind(machine_id)
        .fetch_one(&self.pool)
        .await
        .context("checking existing Machine identity")?;
        anyhow::ensure!(
            !active_key_exists,
            "Machine already has an active identity; revoke it before re-enrollment"
        );
        let mut random = [0_u8; 32];
        std::fs::File::open("/dev/urandom")
            .context("opening OS randomness")?
            .read_exact(&mut random)
            .context("reading OS randomness")?;
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random);
        let token_hash = hex_sha256(token.as_bytes());
        let expires_at_ms = now_ms()
            .checked_add(ttl_seconds.saturating_mul(1_000))
            .context("Machine enrollment expiry overflow")?;
        sql::query(
            "INSERT INTO machine_enrollment_tokens \
             (token_hash, machine_id, display_name, expires_at_ms) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (machine_id) DO UPDATE SET token_hash = excluded.token_hash, \
             display_name = excluded.display_name, expires_at_ms = excluded.expires_at_ms, \
             used_at_ms = NULL, created_at_ms = ?5",
        )
        .bind(token_hash)
        .bind(machine_id)
        .bind(display_name.trim())
        .bind(expires_at_ms)
        .bind(now_ms())
        .execute(&self.pool)
        .await
        .context("creating Machine enrollment")?;
        Ok(token)
    }

    pub(super) async fn cancel_machine_enrollment(&self, token: &str) -> Result<()> {
        anyhow::ensure!(!token.trim().is_empty(), "enrollment token is required");
        sql::query(
            "DELETE FROM machine_enrollment_tokens \
             WHERE token_hash = ?1 AND used_at_ms IS NULL",
        )
        .bind(hex_sha256(token.trim().as_bytes()))
        .execute(&self.pool)
        .await
        .context("cancelling Machine enrollment")?;
        Ok(())
    }

    pub(super) async fn machine_public_key(&self, machine_id: &str) -> Result<Option<String>> {
        let value: Option<Option<String>> = sql::query_scalar(
            "SELECT public_key FROM machines WHERE id = ?1 AND revoked_at_ms IS NULL",
        )
        .bind(machine_id)
        .fetch_optional(&self.pool)
        .await
        .context("loading Machine public key")?;
        Ok(value.flatten())
    }

    pub(super) async fn machine_encryption_public_key(
        &self,
        machine_id: &str,
    ) -> Result<Option<String>> {
        let value: Option<Option<String>> = sql::query_scalar(
            "SELECT encryption_public_key FROM machines WHERE id = ?1 AND revoked_at_ms IS NULL",
        )
        .bind(machine_id)
        .fetch_optional(&self.pool)
        .await
        .context("loading SQLite Machine encryption public key")?;
        Ok(value.flatten())
    }

    pub(super) async fn bind_machine_encryption_public_key(
        &self,
        machine_id: &str,
        signing_public_key: &str,
        encryption_public_key: &str,
    ) -> Result<()> {
        validate_encryption_public_key(encryption_public_key)?;
        let result = sql::query(
            "UPDATE machines SET encryption_public_key = ?2, updated_at_ms = ?3 \
             WHERE id = ?1 AND revoked_at_ms IS NULL AND public_key = ?4 \
             AND (encryption_public_key IS NULL OR encryption_public_key = ?2)",
        )
        .bind(machine_id)
        .bind(encryption_public_key)
        .bind(now_ms())
        .bind(signing_public_key)
        .execute(&self.pool)
        .await
        .context("binding Machine encryption public key")?;
        anyhow::ensure!(
            result.rows_affected() == 1,
            "Machine encryption public key changed; revoke and re-enroll the Machine"
        );
        Ok(())
    }

    pub(super) async fn list_machines(&self) -> Result<Vec<MachineRecord>> {
        let rows: Vec<SqliteMachineRow> = sql::query_as(
            "SELECT id, display_name, connection_mode, platform, architecture, status, \
             inventory, last_seen_at_ms, revoked_at_ms, public_key FROM machines \
             ORDER BY id = 'local' DESC, display_name",
        )
        .fetch_all(&self.pool)
        .await
        .context("listing Machines")?;
        Ok(rows
            .into_iter()
            .map(|row| MachineRecord {
                id: row.id,
                display_name: row.display_name,
                connection_mode: row.connection_mode,
                platform: row.platform,
                architecture: row.architecture,
                status: row.status,
                inventory: row.inventory,
                last_seen_at_ms: row.last_seen_at_ms,
                revoked: row.revoked_at_ms.is_some(),
                fingerprint: row
                    .public_key
                    .as_deref()
                    .and_then(|key| crate::machine_auth::fingerprint(key).ok()),
            })
            .collect())
    }

    pub(super) async fn machine_connection_is_current(
        &self,
        machine_id: &str,
        connection_epoch: &str,
    ) -> Result<bool> {
        sql::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM machines WHERE id = ?1 \
             AND connection_epoch = ?2 AND revoked_at_ms IS NULL)",
        )
        .bind(machine_id)
        .bind(connection_epoch)
        .fetch_one(&self.pool)
        .await
        .context("checking Machine connection epoch")
    }

    pub(super) async fn upsert_provider_reset(
        &self,
        provider: &str,
        fire_at_ms: i64,
        idempotency_key: &str,
    ) -> Result<()> {
        sql::query(
            "INSERT INTO scheduled_provider_actions \
             (provider, action, fire_at_ms, idempotency_key) \
             VALUES (?1, 'rate_limit_reset', ?2, ?3) \
             ON CONFLICT (provider) DO UPDATE SET action = excluded.action, \
             fire_at_ms = excluded.fire_at_ms, idempotency_key = excluded.idempotency_key, \
             attempt_count = 0, next_attempt_at_ms = excluded.fire_at_ms",
        )
        .bind(provider)
        .bind(fire_at_ms)
        .bind(idempotency_key)
        .execute(&self.pool)
        .await
        .with_context(|| format!("UPSERT scheduled {provider} reset"))?;
        Ok(())
    }

    pub(super) async fn load_provider_reset(
        &self,
        provider: &str,
    ) -> Result<Option<ScheduledProviderAction>> {
        let row: Option<(i64, String, i32, Option<i64>)> = sql::query_as(
            "SELECT fire_at_ms, idempotency_key, attempt_count, next_attempt_at_ms \
             FROM scheduled_provider_actions \
             WHERE provider = ?1 AND action = 'rate_limit_reset'",
        )
        .bind(provider)
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("SELECT scheduled {provider} reset"))?;
        Ok(row.map(
            |(fire_at_ms, idempotency_key, attempt_count, next_attempt_at_ms)| {
                ScheduledProviderAction {
                    fire_at_ms,
                    idempotency_key,
                    attempt_count,
                    next_attempt_at_ms: next_attempt_at_ms.unwrap_or(fire_at_ms),
                }
            },
        ))
    }

    pub(super) async fn defer_provider_reset(
        &self,
        provider: &str,
        idempotency_key: &str,
        next_attempt_at_ms: i64,
    ) -> Result<()> {
        sql::query(
            "UPDATE scheduled_provider_actions SET attempt_count = attempt_count + 1, \
             next_attempt_at_ms = ?3 WHERE provider = ?1 AND action = 'rate_limit_reset' \
             AND idempotency_key = ?2",
        )
        .bind(provider)
        .bind(idempotency_key)
        .bind(next_attempt_at_ms)
        .execute(&self.pool)
        .await
        .with_context(|| format!("defer scheduled {provider} reset"))?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn append_provider_action_log(
        &self,
        provider: &str,
        trigger: &str,
        status: &str,
        phase: &str,
        message: &str,
        credit_id: Option<&str>,
        idempotency_key: Option<&str>,
        created_at_ms: i64,
    ) -> Result<()> {
        let suffix = idempotency_key.map(|key| {
            key.chars()
                .rev()
                .take(8)
                .collect::<String>()
                .chars()
                .rev()
                .collect::<String>()
        });
        sql::query(
            "INSERT INTO provider_action_logs \
             (provider, action, trigger, status, phase, message, credit_id, idempotency_suffix, created_at_ms) \
             VALUES (?1, 'rate_limit_reset', ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )
        .bind(provider)
        .bind(trigger)
        .bind(status)
        .bind(phase)
        .bind(message)
        .bind(credit_id)
        .bind(suffix)
        .bind(created_at_ms)
        .execute(&self.pool)
        .await
        .context("append provider action log")?;
        Ok(())
    }

    pub(super) async fn provider_action_logs(&self, limit: i64) -> Result<Vec<ProviderActionLog>> {
        let rows = sql::query_as::<
            _,
            (
                i64,
                String,
                String,
                String,
                String,
                String,
                String,
                Option<String>,
                Option<String>,
                i64,
            ),
        >(
            "SELECT id, provider, action, trigger, status, phase, message, credit_id, \
             idempotency_suffix, created_at_ms FROM provider_action_logs \
             ORDER BY created_at_ms DESC, id DESC LIMIT ?1",
        )
        .bind(limit.clamp(1, 200))
        .fetch_all(&self.pool)
        .await
        .context("list provider action logs")?;
        Ok(rows
            .into_iter()
            .map(|row| ProviderActionLog {
                id: row.0,
                provider: row.1,
                action: row.2,
                trigger: row.3,
                status: row.4,
                phase: row.5,
                message: row.6,
                credit_id: row.7,
                idempotency_suffix: row.8,
                created_at_ms: row.9,
            })
            .collect())
    }

    pub(super) async fn delete_provider_reset(&self, provider: &str) -> Result<()> {
        sql::query("DELETE FROM scheduled_provider_actions WHERE provider = ?1")
            .bind(provider)
            .execute(&self.pool)
            .await
            .with_context(|| format!("DELETE scheduled {provider} reset"))?;
        Ok(())
    }

    pub(super) async fn claim_provider_reset(
        &self,
        provider: &str,
        idempotency_key: &str,
    ) -> Result<bool> {
        let result = sql::query(
            "DELETE FROM scheduled_provider_actions \
             WHERE provider = ?1 AND idempotency_key = ?2",
        )
        .bind(provider)
        .bind(idempotency_key)
        .execute(&self.pool)
        .await
        .with_context(|| format!("claim scheduled {provider} reset"))?;
        Ok(result.rows_affected() == 1)
    }
}

impl SqliteStorage {
    pub(super) async fn next_session_number(&self) -> Result<u64> {
        let max: Option<i64> = sql::query_scalar(
            "SELECT max(n) FROM ( \
               SELECT CAST(substr(id, 6) AS INTEGER) AS n FROM sessions \
               WHERE id LIKE 'sess-%' AND substr(id, 6) <> '' \
                 AND substr(id, 6) NOT GLOB '*[^0-9]*' \
               UNION ALL \
               SELECT CAST(substr(destination_session_id, 6) AS INTEGER) AS n \
               FROM session_duplicate_receipts \
               WHERE destination_session_id LIKE 'sess-%' \
                 AND substr(destination_session_id, 6) <> '' \
                 AND substr(destination_session_id, 6) NOT GLOB '*[^0-9]*' \
               UNION ALL \
               SELECT CAST(substr(key, 19) AS INTEGER) AS n FROM settings \
               WHERE key LIKE 'session_fork:sess-%' \
                 AND substr(key, 19) <> '' \
                 AND substr(key, 19) NOT GLOB '*[^0-9]*' \
               UNION ALL \
               SELECT CAST(substr(session_id, 6) AS INTEGER) AS n FROM turn_cache_facts \
               WHERE session_id LIKE 'sess-%' \
                 AND substr(session_id, 6) <> '' \
                 AND substr(session_id, 6) NOT GLOB '*[^0-9]*' \
               UNION ALL \
               SELECT CAST(substr(session_id, 6) AS INTEGER) AS n FROM session_cache_events \
               WHERE session_id LIKE 'sess-%' \
                 AND substr(session_id, 6) <> '' \
                 AND substr(session_id, 6) NOT GLOB '*[^0-9]*' \
             )",
        )
        .fetch_one(&self.pool)
        .await
        .context("SELECT max session id")?;
        Ok(max
            .and_then(|value| u64::try_from(value).ok())
            .map_or(1, |value| value.saturating_add(1)))
    }

    pub(super) async fn history_page(
        &self,
        session_id: &str,
        before_seq: u64,
        page_size: usize,
    ) -> Result<(Vec<Envelope>, Option<u64>, bool)> {
        let before = i64::try_from(before_seq).context("history cursor overflow")?;
        let limit = i64::try_from(page_size).context("history page size overflow")?;
        let rows: Vec<EventRow> = sql::query_as(
            "SELECT seq, payload FROM events \
             WHERE session_id = ?1 AND seq < ?2 ORDER BY seq DESC LIMIT ?3",
        )
        .bind(session_id)
        .bind(before)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite history page for {session_id}"))?;
        let events = bound_history_page(
            rows.into_iter()
                .rev()
                .filter_map(|row| decode_event_row(row, session_id, "history page"))
                .collect(),
        );
        let oldest = events.first().map(|event| event.seq);
        let reached_start = match oldest {
            Some(seq) => {
                let exists: bool = sql::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM events \
                     WHERE session_id = ?1 AND seq < ?2)",
                )
                .bind(session_id)
                .bind(i64::try_from(seq).unwrap_or(i64::MAX))
                .fetch_one(&self.pool)
                .await
                .with_context(|| format!("SELECT SQLite history start for {session_id}"))?;
                !exists
            }
            None => true,
        };
        let next_before_seq = (!reached_start).then_some(oldest.unwrap_or(before_seq));
        Ok((events, next_before_seq, reached_start))
    }

    pub(super) async fn question_page_before(
        &self,
        session_id: &str,
        before_seq: u64,
    ) -> Result<(Vec<Envelope>, Option<u64>, bool)> {
        let before = i64::try_from(before_seq).context("question cursor overflow")?;
        let root: Option<i64> = sql::query_scalar(
            "WITH ordered AS ( \
               SELECT seq, payload, LAG(json_extract(payload, '$.update.sessionUpdate')) \
                 OVER (ORDER BY seq) AS previous_update \
               FROM events WHERE session_id = ?1 AND seq < ?2 \
             ) SELECT MAX(seq) FROM ordered \
             WHERE json_extract(payload, '$.kind') = 'update' \
               AND json_extract(payload, '$.update.sessionUpdate') = 'user_message_chunk' \
               AND COALESCE(json_extract(payload, '$.update.autoResumed'), 0) <> 1 \
               AND COALESCE(json_extract(payload, '$.update.promptOrigin.actor'), 'human') = 'human' \
               AND instr(lower(COALESCE(json_extract(payload, '$.update.content.text'), '')), '<system-reminder') = 0 \
               AND trim(COALESCE(json_extract(payload, '$.update.content.text'), '')) \
                   NOT IN ('/compact', '/compress') \
               AND previous_update IS NOT 'user_message_chunk'",
        )
        .bind(session_id)
        .bind(before)
        .fetch_one(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite previous question root for {session_id}"))?;
        let Some(root) = root else {
            return Ok((Vec::new(), None, true));
        };
        let turn_end: Option<i64> = sql::query_scalar(
            "SELECT MIN(seq) FROM events WHERE session_id = ?1 AND seq >= ?2 AND seq < ?3 \
             AND json_extract(payload, '$.kind') = 'turn_end'",
        )
        .bind(session_id)
        .bind(root)
        .bind(before)
        .fetch_one(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite question turn end for {session_id}"))?;
        let page_end = turn_end
            .and_then(|seq| seq.checked_add(1))
            .unwrap_or(before);
        let rows: Vec<EventRow> = sql::query_as(
            "SELECT seq, payload FROM events \
             WHERE session_id = ?1 AND seq >= ?2 AND seq < ?3 ORDER BY seq",
        )
        .bind(session_id)
        .bind(root)
        .bind(page_end)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite complete question page for {session_id}"))?;
        let events = rows
            .into_iter()
            .filter_map(|row| decode_event_row(row, session_id, "question page"))
            .collect();
        let has_earlier_root: bool = sql::query_scalar(
            "WITH ordered AS ( \
               SELECT seq, payload, LAG(json_extract(payload, '$.update.sessionUpdate')) \
                 OVER (ORDER BY seq) AS previous_update \
               FROM events WHERE session_id = ?1 AND seq < ?2 \
             ) SELECT EXISTS(SELECT 1 FROM ordered \
               WHERE json_extract(payload, '$.kind') = 'update' \
                 AND json_extract(payload, '$.update.sessionUpdate') = 'user_message_chunk' \
                 AND COALESCE(json_extract(payload, '$.update.autoResumed'), 0) <> 1 \
                 AND COALESCE(json_extract(payload, '$.update.promptOrigin.actor'), 'human') = 'human' \
                 AND instr(lower(COALESCE(json_extract(payload, '$.update.content.text'), '')), '<system-reminder') = 0 \
                 AND trim(COALESCE(json_extract(payload, '$.update.content.text'), '')) \
                     NOT IN ('/compact', '/compress') \
                 AND previous_update IS NOT 'user_message_chunk')",
        )
        .bind(session_id)
        .bind(root)
        .fetch_one(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite earlier question root for {session_id}"))?;
        let root = u64::try_from(root).unwrap_or(0);
        Ok((events, has_earlier_root.then_some(root), !has_earlier_root))
    }

    pub(super) async fn question_page_summaries(
        &self,
        session_id: &str,
        before_seq: Option<u64>,
        limit: usize,
    ) -> Result<(Vec<QuestionPageSummary>, Option<u64>, u64)> {
        let before = before_seq
            .map(i64::try_from)
            .transpose()
            .context("question summary cursor overflow")?;
        let rows = sql::query_as::<_, (i64, String, i64, i64)>(
            "WITH ordered AS ( \
               SELECT seq, payload, LAG(json_extract(payload, '$.update.sessionUpdate')) \
                 OVER (ORDER BY seq) AS previous_update \
               FROM events WHERE session_id = ?1 \
             ), roots AS ( \
               SELECT seq, COALESCE(json_extract(payload, '$.update.content.text'), '') AS title \
               FROM ordered WHERE json_extract(payload, '$.kind') = 'update' \
                 AND json_extract(payload, '$.update.sessionUpdate') = 'user_message_chunk' \
                 AND COALESCE(json_extract(payload, '$.update.autoResumed'), 0) <> 1 \
                 AND COALESCE(json_extract(payload, '$.update.promptOrigin.actor'), 'human') = 'human' \
                 AND instr(lower(COALESCE(json_extract(payload, '$.update.content.text'), '')), '<system-reminder') = 0 \
                 AND trim(COALESCE(json_extract(payload, '$.update.content.text'), '')) \
                     NOT IN ('/compact', '/compress') \
                 AND previous_update IS NOT 'user_message_chunk' \
             ), numbered AS ( \
               SELECT seq, title, ROW_NUMBER() OVER (ORDER BY seq) AS ordinal, \
                 COUNT(*) OVER () AS total FROM roots \
             ) SELECT seq, title, ordinal, total FROM numbered \
             WHERE (?2 IS NULL OR seq < ?2) ORDER BY seq DESC LIMIT ?3",
        )
        .bind(session_id)
        .bind(before)
        .bind(i64::try_from(limit).unwrap_or(i64::MAX))
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite question summaries for {session_id}"))?;
        let total = rows
            .first()
            .map_or(0, |row| u64::try_from(row.3).unwrap_or(0));
        let next_before_seq = rows
            .last()
            .and_then(|row| (row.2 > 1).then(|| u64::try_from(row.0).unwrap_or(0)));
        let mut pages = rows
            .into_iter()
            .map(|(seq, title, ordinal, _)| {
                let ordinal = u64::try_from(ordinal).unwrap_or(u64::MAX);
                QuestionPageSummary {
                    id: u64::try_from(seq).unwrap_or(0),
                    title: question_summary_title(&title, ordinal),
                    ordinal,
                }
            })
            .collect::<Vec<_>>();
        pages.reverse();
        Ok((pages, next_before_seq, total))
    }

    pub(super) async fn question_page_at(
        &self,
        session_id: &str,
        root_seq: u64,
    ) -> Result<Option<Vec<Envelope>>> {
        let root = i64::try_from(root_seq).context("question root overflow")?;
        let bounds = sql::query_as::<_, (i64, Option<i64>)>(
            "WITH ordered AS ( \
               SELECT seq, payload, LAG(json_extract(payload, '$.update.sessionUpdate')) \
                 OVER (ORDER BY seq) AS previous_update \
               FROM events WHERE session_id = ?1 \
             ), roots AS ( \
               SELECT seq FROM ordered WHERE json_extract(payload, '$.kind') = 'update' \
                 AND json_extract(payload, '$.update.sessionUpdate') = 'user_message_chunk' \
                 AND COALESCE(json_extract(payload, '$.update.autoResumed'), 0) <> 1 \
                 AND COALESCE(json_extract(payload, '$.update.promptOrigin.actor'), 'human') = 'human' \
                 AND instr(lower(COALESCE(json_extract(payload, '$.update.content.text'), '')), '<system-reminder') = 0 \
                 AND trim(COALESCE(json_extract(payload, '$.update.content.text'), '')) \
                     NOT IN ('/compact', '/compress') \
                 AND previous_update IS NOT 'user_message_chunk' \
             ), bounded AS ( \
               SELECT seq, LEAD(seq) OVER (ORDER BY seq) AS next_seq FROM roots \
             ) SELECT seq, next_seq FROM bounded WHERE seq = ?2",
        )
        .bind(session_id)
        .bind(root)
        .fetch_optional(&self.pool)
        .await
        .with_context(|| {
            format!("SELECT SQLite question page bounds for {session_id}:{root_seq}")
        })?;
        let Some((start, end)) = bounds else {
            return Ok(None);
        };
        let turn_end: Option<i64> = sql::query_scalar(
            "SELECT MIN(seq) FROM events WHERE session_id = ?1 AND seq >= ?2 \
             AND (?3 IS NULL OR seq < ?3) AND json_extract(payload, '$.kind') = 'turn_end'",
        )
        .bind(session_id)
        .bind(start)
        .bind(end)
        .fetch_one(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite question turn end for {session_id}:{root_seq}"))?;
        let end = turn_end.and_then(|seq| seq.checked_add(1)).or(end);
        let rows: Vec<EventRow> = sql::query_as(
            "SELECT seq, payload FROM events \
             WHERE session_id = ?1 AND seq >= ?2 AND (?3 IS NULL OR seq < ?3) ORDER BY seq",
        )
        .bind(session_id)
        .bind(start)
        .bind(end)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite question page at {session_id}:{root_seq}"))?;
        Ok(Some(
            rows.into_iter()
                .filter_map(|row| decode_event_row(row, session_id, "question page at"))
                .collect(),
        ))
    }

    pub(super) async fn insert_session(&self, meta: &SessionMeta) -> Result<()> {
        self.insert_session_idempotent(meta).await
    }

    pub(super) async fn insert_session_with_enrollment(
        &self,
        meta: &SessionMeta,
        enrollment: Option<&crate::store::experiments::SessionEnrollmentInput>,
    ) -> Result<Vec<crate::store::experiments::SessionExperimentAssignmentRecord>> {
        self.insert_session_idempotent_with_enrollment(meta, enrollment)
            .await
    }
}

impl SqliteStorage {
    pub(super) async fn insert_user(&self, user: &ProductUser) -> Result<()> {
        anyhow::ensure!(
            valid_product_user_id(&user.id),
            "user id must be 32 hex characters"
        );
        let username = normalized_product_username(&user.username)?;
        anyhow::ensure!(
            !user.password_hash.is_empty(),
            "password hash cannot be empty"
        );
        sql::query(
            "INSERT INTO users (id, username, password_algo, password_hash, created_at_ms, \
             updated_at_ms, disabled_at_ms, passkey_reauth_enabled, passkey_reauth_interval_ms, \
             passkey_verification_interval_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?8)",
        )
        .bind(&user.id)
        .bind(&username)
        .bind(&user.password_algo)
        .bind(&user.password_hash)
        .bind(user.created_at_ms)
        .bind(user.updated_at_ms)
        .bind(user.disabled_at_ms)
        .bind(crate::passkey::DEFAULT_PASSKEY_REAUTH_AFTER_MS)
        .execute(&self.pool)
        .await
        .map_err(|error| {
            unique_constraint_error(error, "account already exists", "INSERT SQLite user")
        })?;
        Ok(())
    }

    pub(super) async fn user_by_id(&self, id: &str) -> Result<Option<ProductUser>> {
        let row = sql::query_as::<_, SqliteProductUserRow>(
            "SELECT id, username, password_algo, password_hash, created_at_ms, updated_at_ms, \
             disabled_at_ms FROM users WHERE id = ?1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite user {id}"))?;
        Ok(row.map(ProductUser::from))
    }

    pub(super) async fn user_by_username(&self, username: &str) -> Result<Option<ProductUser>> {
        let username = normalized_product_username(username)?;
        let row = sql::query_as::<_, SqliteProductUserRow>(
            "SELECT id, username, password_algo, password_hash, created_at_ms, updated_at_ms, \
             disabled_at_ms FROM users WHERE username = ?1",
        )
        .bind(&username)
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite user by username {username}"))?;
        Ok(row.map(ProductUser::from))
    }

    pub(super) async fn list_users(&self) -> Result<Vec<ProductUser>> {
        let rows = sql::query_as::<_, SqliteProductUserRow>(
            "SELECT id, username, password_algo, password_hash, created_at_ms, updated_at_ms, \
             disabled_at_ms FROM users ORDER BY username",
        )
        .fetch_all(&self.pool)
        .await
        .context("SELECT SQLite users")?;
        Ok(rows.into_iter().map(ProductUser::from).collect())
    }

    pub(super) async fn update_user_password(
        &self,
        id: &str,
        password_algo: &str,
        password_hash: &str,
    ) -> Result<()> {
        anyhow::ensure!(!password_hash.is_empty(), "password hash cannot be empty");
        let changed_at_ms = now_ms();
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite password update")?;
        let result = sql::query(
            "UPDATE users SET password_algo = ?2, password_hash = ?3, updated_at_ms = ?4 \
             WHERE id = ?1",
        )
        .bind(id)
        .bind(password_algo)
        .bind(password_hash)
        .bind(changed_at_ms)
        .execute(&mut *transaction)
        .await
        .with_context(|| format!("UPDATE SQLite user password {id}"))?;
        anyhow::ensure!(result.rows_affected() == 1, "user {id} not found");
        sql::query("DELETE FROM user_sessions WHERE user_id = ?1")
            .bind(id)
            .execute(&mut *transaction)
            .await
            .with_context(|| format!("DELETE SQLite sessions after password update for {id}"))?;
        sql::query(
            "UPDATE user_api_tokens SET revoked_at_ms = ?2 \
             WHERE user_id = ?1 AND revoked_at_ms IS NULL",
        )
        .bind(id)
        .bind(changed_at_ms)
        .execute(&mut *transaction)
        .await
        .with_context(|| format!("REVOKE SQLite API tokens after password update for {id}"))?;
        sql::query(
            "UPDATE user_devices SET revoked_at_ms = ?2 \
             WHERE user_id = ?1 AND revoked_at_ms IS NULL",
        )
        .bind(id)
        .bind(changed_at_ms)
        .execute(&mut *transaction)
        .await
        .with_context(|| format!("REVOKE SQLite devices after password update for {id}"))?;
        sql::query(
            "UPDATE user_device_refresh_tokens SET revoked_at_ms = ?2 \
             WHERE revoked_at_ms IS NULL AND device_id IN \
             (SELECT id FROM user_devices WHERE user_id = ?1)",
        )
        .bind(id)
        .bind(changed_at_ms)
        .execute(&mut *transaction)
        .await
        .with_context(|| format!("REVOKE SQLite device refresh after password update for {id}"))?;
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite password update")?;
        Ok(())
    }

    pub(super) async fn revoke_user_api_tokens_for_user(&self, user_id: &str) -> Result<u64> {
        let result = sql::query(
            "UPDATE user_api_tokens SET revoked_at_ms = ?2 \
             WHERE user_id = ?1 AND revoked_at_ms IS NULL",
        )
        .bind(user_id)
        .bind(now_ms())
        .execute(&self.pool)
        .await
        .with_context(|| format!("REVOKE SQLite user API tokens for {user_id}"))?;
        Ok(result.rows_affected())
    }

    pub(super) async fn set_user_disabled_at(
        &self,
        id: &str,
        disabled_at_ms: Option<i64>,
    ) -> Result<()> {
        let result =
            sql::query("UPDATE users SET disabled_at_ms = ?2, updated_at_ms = ?3 WHERE id = ?1")
                .bind(id)
                .bind(disabled_at_ms)
                .bind(now_ms())
                .execute(&self.pool)
                .await
                .with_context(|| format!("UPDATE SQLite user disabled_at {id}"))?;
        anyhow::ensure!(result.rows_affected() == 1, "user {id} not found");
        Ok(())
    }

    pub(super) async fn delete_user(&self, id: &str) -> Result<()> {
        sql::query("DELETE FROM users WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await
            .with_context(|| format!("DELETE SQLite user {id}"))?;
        Ok(())
    }

    pub(super) async fn insert_user_session(&self, session: &ProductUserSession) -> Result<()> {
        validate_product_user_session(session)?;
        let user_agent = truncate_user_agent(session.user_agent.as_deref());
        sql::query(
            "INSERT INTO user_sessions (token_hash, session_id, user_id, client_kind, \
             principal_class, created_at_ms, expires_at_ms, \
             last_seen_at_ms, user_agent, passkey_verified_at_ms, primary_authenticated_at_ms, \
             primary_auth_method, revoked_at_ms, revoke_reason, auth_provider_id, auth_issuer, \
             auth_subject, auth_sid, id_token_ciphertext) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, \
             ?15, ?16, ?17, ?18, ?19)",
        )
        .bind(&session.token_hash)
        .bind(&session.session_id)
        .bind(&session.user_id)
        .bind(&session.client_kind)
        .bind(&session.principal_class)
        .bind(session.created_at_ms)
        .bind(session.expires_at_ms)
        .bind(session.last_seen_at_ms)
        .bind(user_agent.as_deref())
        .bind(session.passkey_verified_at_ms)
        .bind(session.primary_authenticated_at_ms)
        .bind(session.primary_auth_method.as_deref())
        .bind(session.revoked_at_ms)
        .bind(session.revoke_reason.as_deref())
        .bind(session.auth_provider_id.as_deref())
        .bind(session.auth_issuer.as_deref())
        .bind(session.auth_subject.as_deref())
        .bind(session.auth_sid.as_deref())
        .bind(session.id_token_ciphertext.as_deref())
        .execute(&self.pool)
        .await
        .context("INSERT SQLite user session")?;
        Ok(())
    }

    #[allow(clippy::too_many_lines)] // one atomic admission, eviction, fencing, and insert transaction
    pub(super) async fn admit_user_session(
        &self,
        session: &ProductUserSession,
        limit: u32,
        enforce: bool,
        newest_wins: bool,
    ) -> Result<ProductSessionAdmission> {
        validate_product_user_session(session)?;
        anyhow::ensure!(limit > 0, "signed-in session limit must be positive");
        let user_agent = truncate_user_agent(session.user_agent.as_deref());
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite user session admission")?;
        let locked = sql::query("UPDATE users SET updated_at_ms = updated_at_ms WHERE id = ?1")
            .bind(&session.user_id)
            .execute(&mut *transaction)
            .await
            .context("LOCK SQLite user for session admission")?;
        anyhow::ensure!(locked.rows_affected() == 1, "user is unavailable");
        let expired_session_ids = sql::query_scalar::<_, String>(
            "UPDATE user_sessions SET revoked_at_ms = ?2, revoke_reason = 'expired' \
             WHERE user_id = ?1 AND revoked_at_ms IS NULL AND expires_at_ms <= ?2 \
             RETURNING session_id",
        )
        .bind(&session.user_id)
        .bind(session.created_at_ms)
        .fetch_all(&mut *transaction)
        .await
        .context("REVOKE expired SQLite sessions before admission")?;
        for expired_session_id in expired_session_ids {
            revoke_active_client_session_sqlite(
                &mut transaction,
                &expired_session_id,
                "expired",
                session.created_at_ms,
            )
            .await?;
        }

        let mut revoked_session_ids = Vec::new();
        if newest_wins {
            revoked_session_ids = sql::query_scalar::<_, String>(
                "UPDATE user_sessions SET revoked_at_ms = ?2, \
                 revoke_reason = 'single_session_replaced' WHERE user_id = ?1 \
                 AND revoked_at_ms IS NULL RETURNING session_id",
            )
            .bind(&session.user_id)
            .bind(session.created_at_ms)
            .fetch_all(&mut *transaction)
            .await
            .context("REVOKE SQLite sessions for newest-wins admission")?;
            for revoked_session_id in &revoked_session_ids {
                revoke_active_client_session_sqlite(
                    &mut transaction,
                    revoked_session_id,
                    "single_session_replaced",
                    session.created_at_ms,
                )
                .await?;
            }
        }
        let mut active = sql::query_scalar::<_, i64>(
            "SELECT count(*) FROM user_sessions WHERE user_id = ?1 \
             AND revoked_at_ms IS NULL AND expires_at_ms > ?2",
        )
        .bind(&session.user_id)
        .bind(session.created_at_ms)
        .fetch_one(&mut *transaction)
        .await
        .context("COUNT active SQLite user sessions")?;
        let limit_i64 = i64::from(limit);
        if enforce && active > limit_i64 {
            sql::commit(transaction)
                .await
                .context("COMMIT SQLite over-limit session drain")?;
            return Ok(ProductSessionAdmission::CapacityFull {
                active_sessions: u32::try_from(active).unwrap_or(u32::MAX),
                limit,
            });
        }
        let observed_overflow = active >= limit_i64;
        if enforce && active == limit_i64 {
            let oldest = sql::query_scalar::<_, String>(
                "SELECT session_id FROM user_sessions WHERE user_id = ?1 \
                 AND revoked_at_ms IS NULL AND expires_at_ms > ?2 \
                 ORDER BY last_seen_at_ms ASC, created_at_ms ASC, session_id ASC LIMIT 1",
            )
            .bind(&session.user_id)
            .bind(session.created_at_ms)
            .fetch_optional(&mut *transaction)
            .await
            .context("SELECT least-active SQLite user session")?;
            let Some(oldest) = oldest else {
                anyhow::bail!("session capacity changed during admission");
            };
            sql::query(
                "UPDATE user_sessions SET revoked_at_ms = ?3, \
                 revoke_reason = 'session_capacity_replaced' WHERE user_id = ?1 \
                 AND session_id = ?2 AND revoked_at_ms IS NULL",
            )
            .bind(&session.user_id)
            .bind(&oldest)
            .bind(session.created_at_ms)
            .execute(&mut *transaction)
            .await
            .context("REVOKE least-active SQLite user session")?;
            revoke_active_client_session_sqlite(
                &mut transaction,
                &oldest,
                "session_capacity_replaced",
                session.created_at_ms,
            )
            .await?;
            revoked_session_ids.push(oldest);
            active -= 1;
        }
        sql::query(
            "INSERT INTO user_sessions (token_hash, session_id, user_id, client_kind, \
             principal_class, created_at_ms, expires_at_ms, last_seen_at_ms, user_agent, \
             passkey_verified_at_ms, primary_authenticated_at_ms, primary_auth_method, \
             revoked_at_ms, revoke_reason, auth_provider_id, auth_issuer, auth_subject, auth_sid, \
             id_token_ciphertext) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, \
             ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
        )
        .bind(&session.token_hash)
        .bind(&session.session_id)
        .bind(&session.user_id)
        .bind(&session.client_kind)
        .bind(&session.principal_class)
        .bind(session.created_at_ms)
        .bind(session.expires_at_ms)
        .bind(session.last_seen_at_ms)
        .bind(user_agent.as_deref())
        .bind(session.passkey_verified_at_ms)
        .bind(session.primary_authenticated_at_ms)
        .bind(session.primary_auth_method.as_deref())
        .bind(session.revoked_at_ms)
        .bind(session.revoke_reason.as_deref())
        .bind(session.auth_provider_id.as_deref())
        .bind(session.auth_issuer.as_deref())
        .bind(session.auth_subject.as_deref())
        .bind(session.auth_sid.as_deref())
        .bind(session.id_token_ciphertext.as_deref())
        .execute(&mut *transaction)
        .await
        .context("INSERT admitted SQLite user session")?;
        active += 1;
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite user session admission")?;
        Ok(ProductSessionAdmission::Admitted {
            active_sessions: u32::try_from(active).unwrap_or(u32::MAX),
            limit,
            observed_overflow,
            revoked_session_ids,
        })
    }

    pub(super) async fn user_session_by_token_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<ProductUserSession>> {
        let row = sql::query_as::<_, SqliteProductUserSessionRow>(
            "SELECT token_hash, session_id, user_id, client_kind, principal_class, \
             created_at_ms, expires_at_ms, last_seen_at_ms, user_agent, \
             passkey_verified_at_ms, primary_authenticated_at_ms, primary_auth_method, \
             revoked_at_ms, revoke_reason, auth_provider_id, auth_issuer, auth_subject, \
             auth_sid, id_token_ciphertext FROM user_sessions \
             WHERE token_hash = ?1 AND revoked_at_ms IS NULL",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await
        .context("SELECT SQLite user session")?;
        Ok(row.map(ProductUserSession::from))
    }

    pub(super) async fn delete_user_session(&self, token_hash: &str) -> Result<()> {
        let revoked_at_ms = now_ms();
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite local logout")?;
        let session_id = sql::query_scalar::<_, String>(
            "UPDATE user_sessions SET revoked_at_ms = ?2, revoke_reason = 'local_logout' \
             WHERE token_hash = ?1 AND revoked_at_ms IS NULL RETURNING session_id",
        )
        .bind(token_hash)
        .bind(revoked_at_ms)
        .fetch_optional(&mut *transaction)
        .await
        .context("DELETE SQLite user session")?;
        if let Some(session_id) = session_id {
            revoke_active_client_session_sqlite(
                &mut transaction,
                &session_id,
                "local_logout",
                revoked_at_ms,
            )
            .await?;
        }
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite local logout")?;
        Ok(())
    }

    pub(super) async fn delete_user_sessions_for_user(&self, user_id: &str) -> Result<u64> {
        let revoked_at_ms = now_ms();
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite all-sessions logout")?;
        sql::query(
            "UPDATE active_client_leases SET revoked_at_ms = ?2, \
             revoke_reason = 'all_sessions_logout' WHERE revoked_at_ms IS NULL AND session_id IN \
             (SELECT session_id FROM user_sessions WHERE user_id = ?1 AND revoked_at_ms IS NULL)",
        )
        .bind(user_id)
        .bind(revoked_at_ms)
        .execute(&mut *transaction)
        .await
        .context("REVOKE all SQLite active-client leases for user")?;
        sql::query(
            "DELETE FROM capacity_waiters WHERE session_id IN \
             (SELECT session_id FROM user_sessions WHERE user_id = ?1 AND revoked_at_ms IS NULL)",
        )
        .bind(user_id)
        .execute(&mut *transaction)
        .await
        .context("DELETE all SQLite capacity waiters for user")?;
        let result = sql::query(
            "UPDATE user_sessions SET revoked_at_ms = ?2, \
             revoke_reason = 'all_sessions_logout' \
             WHERE user_id = ?1 AND revoked_at_ms IS NULL",
        )
        .bind(user_id)
        .bind(revoked_at_ms)
        .execute(&mut *transaction)
        .await
        .with_context(|| format!("DELETE SQLite user sessions for {user_id}"))?;
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite all-sessions logout")?;
        Ok(result.rows_affected())
    }

    pub(super) async fn list_user_sessions_for_user(
        &self,
        user_id: &str,
        now_ms: i64,
    ) -> Result<Vec<ProductUserSession>> {
        let rows = sql::query_as::<_, SqliteProductUserSessionRow>(
            "SELECT token_hash, session_id, user_id, client_kind, principal_class, \
             created_at_ms, expires_at_ms, last_seen_at_ms, user_agent, \
             passkey_verified_at_ms, primary_authenticated_at_ms, primary_auth_method, \
             revoked_at_ms, revoke_reason, auth_provider_id, auth_issuer, auth_subject, \
             auth_sid, id_token_ciphertext FROM user_sessions WHERE user_id = ?1 \
             AND revoked_at_ms IS NULL AND expires_at_ms > ?2 \
             ORDER BY last_seen_at_ms DESC, created_at_ms DESC, session_id",
        )
        .bind(user_id)
        .bind(now_ms)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("LIST live SQLite user sessions for {user_id}"))?;
        Ok(rows.into_iter().map(ProductUserSession::from).collect())
    }

    pub(super) async fn revoke_user_session_for_user(
        &self,
        user_id: &str,
        session_id: &str,
        reason: &str,
        now_ms: i64,
    ) -> Result<u64> {
        anyhow::ensure!((1..=128).contains(&reason.len()), "invalid revoke reason");
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite session revoke")?;
        let result = sql::query_scalar::<_, String>(
            "UPDATE user_sessions SET revoked_at_ms = ?4, revoke_reason = ?3 \
             WHERE user_id = ?1 AND session_id = ?2 AND revoked_at_ms IS NULL \
             RETURNING session_id",
        )
        .bind(user_id)
        .bind(session_id)
        .bind(reason)
        .bind(now_ms)
        .fetch_optional(&mut *transaction)
        .await
        .with_context(|| format!("REVOKE SQLite user session {session_id}"))?;
        if result.is_some() {
            revoke_active_client_session_sqlite(&mut transaction, session_id, reason, now_ms)
                .await?;
        }
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite session revoke")?;
        Ok(u64::from(result.is_some()))
    }

    pub(super) async fn revoke_user_sessions_for_provider(
        &self,
        user_id: &str,
        provider_id: &str,
        reason: &str,
        now_ms: i64,
    ) -> Result<u64> {
        anyhow::ensure!(
            (1..=128).contains(&provider_id.len()),
            "invalid provider id"
        );
        anyhow::ensure!((1..=128).contains(&reason.len()), "invalid revoke reason");
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite provider logout")?;
        sql::query(
            "UPDATE active_client_leases SET revoked_at_ms = ?4, revoke_reason = ?3 \
             WHERE revoked_at_ms IS NULL AND session_id IN (SELECT session_id FROM user_sessions \
             WHERE user_id = ?1 AND auth_provider_id = ?2 AND revoked_at_ms IS NULL)",
        )
        .bind(user_id)
        .bind(provider_id)
        .bind(reason)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .context("REVOKE SQLite provider active-client leases")?;
        sql::query(
            "DELETE FROM capacity_waiters WHERE session_id IN (SELECT session_id FROM user_sessions \
             WHERE user_id = ?1 AND auth_provider_id = ?2 AND revoked_at_ms IS NULL)",
        )
        .bind(user_id)
        .bind(provider_id)
        .execute(&mut *transaction)
        .await
        .context("DELETE SQLite provider capacity waiters")?;
        let result = sql::query(
            "UPDATE user_sessions SET revoked_at_ms = ?4, revoke_reason = ?3 \
             WHERE user_id = ?1 AND auth_provider_id = ?2 AND revoked_at_ms IS NULL",
        )
        .bind(user_id)
        .bind(provider_id)
        .bind(reason)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .with_context(|| format!("REVOKE SQLite sessions for provider {provider_id}"))?;
        let detail = serde_json::json!({
            "provider_id": provider_id,
            "revoked_sessions": result.rows_affected(),
        })
        .to_string();
        sql::query(
            "INSERT INTO auth_audit_events (occurred_at_ms, event_type, actor_user_id, \
             principal_class, detail_json) VALUES (?2, 'provider_sessions_revoked', ?1, \
             'human', ?3)",
        )
        .bind(user_id)
        .bind(now_ms)
        .bind(detail)
        .execute(&mut *transaction)
        .await
        .context("AUDIT SQLite provider logout")?;
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite provider logout")?;
        Ok(result.rows_affected())
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)] // one replay-safe provider logout transaction
    pub(super) async fn apply_oidc_backchannel_logout(
        &self,
        provider_id: &str,
        issuer: &str,
        subject: Option<&str>,
        provider_session_id: Option<&str>,
        token_id: &str,
        token_expires_at_ms: i64,
        now_ms: i64,
    ) -> Result<OidcBackchannelLogout> {
        anyhow::ensure!(
            (1..=128).contains(&provider_id.len()),
            "invalid provider id"
        );
        anyhow::ensure!((1..=2_048).contains(&issuer.len()), "invalid OIDC issuer");
        anyhow::ensure!(
            subject.is_some() || provider_session_id.is_some(),
            "OIDC logout needs sub or sid"
        );
        anyhow::ensure!(
            (1..=512).contains(&token_id.len()),
            "invalid OIDC logout jti"
        );
        anyhow::ensure!(token_expires_at_ms > now_ms, "expired OIDC logout token");
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite OIDC back-channel logout")?;
        sql::query("DELETE FROM oidc_logout_jtis WHERE expires_at_ms <= ?1")
            .bind(now_ms)
            .execute(&mut *transaction)
            .await
            .context("DELETE expired SQLite OIDC logout jtis")?;
        let inserted = sql::query(
            "INSERT OR IGNORE INTO oidc_logout_jtis (provider_id, jti, expires_at_ms) \
             VALUES (?1, ?2, ?3)",
        )
        .bind(provider_id)
        .bind(token_id)
        .bind(token_expires_at_ms)
        .execute(&mut *transaction)
        .await
        .context("INSERT SQLite OIDC logout jti")?;
        if inserted.rows_affected() == 0 {
            sql::commit(transaction)
                .await
                .context("COMMIT SQLite OIDC logout replay")?;
            return Ok(OidcBackchannelLogout::Replay);
        }
        sql::query(
            "UPDATE active_client_leases SET revoked_at_ms = ?5, \
             revoke_reason = 'oidc_backchannel_logout' WHERE revoked_at_ms IS NULL \
             AND session_id IN (SELECT session_id FROM user_sessions WHERE revoked_at_ms IS NULL \
             AND auth_provider_id = ?1 AND auth_issuer = ?2 \
             AND (?3 IS NULL OR auth_subject = ?3) AND (?4 IS NULL OR auth_sid = ?4))",
        )
        .bind(provider_id)
        .bind(issuer)
        .bind(subject)
        .bind(provider_session_id)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .context("REVOKE SQLite OIDC active-client leases")?;
        sql::query(
            "DELETE FROM capacity_waiters WHERE session_id IN (SELECT session_id FROM user_sessions \
             WHERE revoked_at_ms IS NULL AND auth_provider_id = ?1 AND auth_issuer = ?2 \
             AND (?3 IS NULL OR auth_subject = ?3) AND (?4 IS NULL OR auth_sid = ?4))",
        )
        .bind(provider_id)
        .bind(issuer)
        .bind(subject)
        .bind(provider_session_id)
        .execute(&mut *transaction)
        .await
        .context("DELETE SQLite OIDC capacity waiters")?;
        let result = sql::query(
            "UPDATE user_sessions SET revoked_at_ms = ?5, \
             revoke_reason = 'oidc_backchannel_logout' WHERE revoked_at_ms IS NULL \
             AND auth_provider_id = ?1 AND auth_issuer = ?2 \
             AND (?3 IS NULL OR auth_subject = ?3) AND (?4 IS NULL OR auth_sid = ?4)",
        )
        .bind(provider_id)
        .bind(issuer)
        .bind(subject)
        .bind(provider_session_id)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .context("REVOKE SQLite OIDC sessions")?;
        let detail = serde_json::json!({
            "provider_id": provider_id,
            "revoked_sessions": result.rows_affected(),
        })
        .to_string();
        sql::query(
            "INSERT INTO auth_audit_events (occurred_at_ms, event_type, principal_class, \
             detail_json) VALUES (?1, 'oidc_backchannel_logout', 'system', ?2)",
        )
        .bind(now_ms)
        .bind(detail)
        .execute(&mut *transaction)
        .await
        .context("AUDIT SQLite OIDC back-channel logout")?;
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite OIDC back-channel logout")?;
        Ok(OidcBackchannelLogout::Applied {
            revoked_sessions: result.rows_affected(),
        })
    }

    pub(super) async fn record_automation_credential_issued(
        &self,
        user_id: &str,
        credential_id: &str,
        name: &str,
        scopes: &[String],
        expires_at_ms: i64,
        now_ms: i64,
    ) -> Result<()> {
        anyhow::ensure!(valid_product_user_id(user_id), "invalid product user id");
        anyhow::ensure!(
            valid_product_user_id(credential_id),
            "invalid credential id"
        );
        anyhow::ensure!(
            (1..=64).contains(&name.chars().count()),
            "invalid credential name"
        );
        anyhow::ensure!(expires_at_ms > now_ms, "expired automation credential");
        anyhow::ensure!(
            !scopes.is_empty()
                && scopes.iter().all(|scope| {
                    matches!(scope.as_str(), "api:read" | "sessions:write" | "websocket")
                }),
            "invalid automation credential scopes"
        );
        let detail = serde_json::json!({
            "credential_id": credential_id,
            "name": name,
            "scopes": scopes,
            "expires_at_ms": expires_at_ms,
        })
        .to_string();
        sql::query(
            "INSERT INTO auth_audit_events (occurred_at_ms, event_type, actor_user_id, \
             principal_class, detail_json) VALUES (?1, 'automation_credential_issued', \
             ?2, 'human', ?3)",
        )
        .bind(now_ms)
        .bind(user_id)
        .bind(detail)
        .execute(&self.pool)
        .await
        .context("AUDIT SQLite automation credential issuance")?;
        Ok(())
    }

    #[allow(clippy::too_many_lines)] // one serialized fairness, reservation, and lease transaction
    pub(super) async fn claim_active_client(
        &self,
        claim: &ActiveClientClaim,
    ) -> Result<ActiveClientAdmission> {
        validate_active_client_claim(claim)?;
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite active-client admission")?;
        // This first write acquires SQLite's database-wide writer lock before
        // any capacity counts are read, giving the same serial admission
        // invariant as PostgreSQL's advisory transaction lock.
        sql::query(
            "UPDATE active_client_leases SET revoked_at_ms = ?1, \
             revoke_reason = 'lease_expired' WHERE revoked_at_ms IS NULL \
             AND expires_at_ms <= ?1",
        )
        .bind(claim.now_ms)
        .execute(&mut *transaction)
        .await
        .context("REVOKE expired SQLite active-client leases")?;
        sql::query(
            "DELETE FROM capacity_waiters WHERE expires_at_ms <= ?1 OR \
             (reserved_until_ms IS NOT NULL AND reserved_until_ms <= ?1)",
        )
        .bind(claim.now_ms)
        .execute(&mut *transaction)
        .await
        .context("DELETE expired SQLite active-client waiters")?;

        let existing = sql::query_as::<_, SqliteActiveClientLeaseRow>(
            "SELECT client_id, user_id, principal_class, session_id, client_kind, \
             fencing_token, acquired_at_ms, heartbeat_at_ms, expires_at_ms \
             FROM active_client_leases WHERE client_id = ?1 AND revoked_at_ms IS NULL \
             AND expires_at_ms > ?2",
        )
        .bind(&claim.client_id)
        .bind(claim.now_ms)
        .fetch_optional(&mut *transaction)
        .await
        .context("SELECT existing SQLite active-client lease")?;
        if let Some(existing) = existing {
            anyhow::ensure!(
                existing.user_id == claim.user_id
                    && existing.principal_class == claim.principal_class
                    && existing.session_id == claim.session_id,
                "active-client identity changed while its lease is live"
            );
            let lease = sql::query_as::<_, SqliteActiveClientLeaseRow>(
                "UPDATE active_client_leases SET heartbeat_at_ms = ?3, \
                 expires_at_ms = ?3 + ?4, client_kind = ?5 WHERE client_id = ?1 \
                 AND fencing_token = ?2 RETURNING client_id, user_id, principal_class, \
                 session_id, client_kind, fencing_token, acquired_at_ms, heartbeat_at_ms, \
                 expires_at_ms",
            )
            .bind(&claim.client_id)
            .bind(existing.fencing_token)
            .bind(claim.now_ms)
            .bind(claim.lease_ms)
            .bind(&claim.client_kind)
            .fetch_one(&mut *transaction)
            .await
            .context("RENEW SQLite active-client lease")?
            .into_lease();
            sql::query("DELETE FROM capacity_waiters WHERE client_id = ?1")
                .bind(&claim.client_id)
                .execute(&mut *transaction)
                .await
                .context("DELETE SQLite waiter for renewed client")?;
            let counts = sql::query_as::<_, (i64, i64, i64)>(
                "SELECT COUNT(CASE WHEN principal_class = 'human' AND user_id IS ?1 \
                 THEN 1 END), COUNT(CASE WHEN principal_class = 'human' THEN 1 END), \
                 COUNT(CASE WHEN principal_class = 'automation' THEN 1 END) \
                 FROM active_client_leases WHERE revoked_at_ms IS NULL AND expires_at_ms > ?2",
            )
            .bind(claim.user_id.as_deref())
            .bind(claim.now_ms)
            .fetch_one(&mut *transaction)
            .await
            .context("COUNT SQLite active clients after renewal")?;
            let capacity = active_client_capacity(counts, claim);
            let observed_overflow = match claim.principal_class.as_str() {
                "human" => {
                    capacity.active_for_user > capacity.per_user_limit
                        || capacity.active_for_service > capacity.service_limit
                }
                "automation" => capacity.active_automation > capacity.automation_limit,
                _ => false,
            };
            sql::commit(transaction)
                .await
                .context("COMMIT SQLite active-client renewal")?;
            return Ok(ActiveClientAdmission::Granted {
                lease,
                capacity,
                observed_overflow,
            });
        }

        let counts = sql::query_as::<_, (i64, i64, i64)>(
            "SELECT COUNT(CASE WHEN principal_class = 'human' AND user_id IS ?1 THEN 1 END), \
             COUNT(CASE WHEN principal_class = 'human' THEN 1 END), \
             COUNT(CASE WHEN principal_class = 'automation' THEN 1 END) \
             FROM active_client_leases WHERE revoked_at_ms IS NULL AND expires_at_ms > ?2",
        )
        .bind(claim.user_id.as_deref())
        .bind(claim.now_ms)
        .fetch_one(&mut *transaction)
        .await
        .context("COUNT SQLite active clients before admission")?;
        let capacity = active_client_capacity(counts, claim);
        let has_capacity = active_client_has_capacity(&capacity, &claim.principal_class);
        let waiter_expires_at_ms = claim
            .now_ms
            .saturating_add(claim.lease_ms.saturating_mul(3).max(300_000));
        if claim.enforce && claim.principal_class != "system" {
            let waiter_id = format!(
                "wait-{}",
                crate::digest::hex_sha256(claim.client_id.as_bytes())
            );
            sql::query(
                "INSERT INTO capacity_waiters (waiter_id, client_id, user_id, principal_class, \
                 session_id, client_kind, requested_at_ms, expires_at_ms, reserved_until_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL) ON CONFLICT(client_id) \
                 DO UPDATE SET user_id = excluded.user_id, principal_class = \
                 excluded.principal_class, session_id = excluded.session_id, client_kind = \
                 excluded.client_kind, expires_at_ms = excluded.expires_at_ms",
            )
            .bind(waiter_id)
            .bind(&claim.client_id)
            .bind(claim.user_id.as_deref())
            .bind(&claim.principal_class)
            .bind(claim.session_id.as_deref())
            .bind(&claim.client_kind)
            .bind(claim.now_ms)
            .bind(waiter_expires_at_ms)
            .execute(&mut *transaction)
            .await
            .context("UPSERT SQLite active-client waiter")?;
            let ordered = sql::query_scalar::<_, String>(
                "SELECT client_id FROM (SELECT client_id, requested_at_ms, waiter_id, \
                 ROW_NUMBER() OVER (PARTITION BY COALESCE(user_id, client_id) \
                 ORDER BY requested_at_ms, waiter_id) AS lane_position FROM capacity_waiters \
                 WHERE principal_class = ?1 AND expires_at_ms > ?2) ranked \
                 ORDER BY lane_position, requested_at_ms, waiter_id",
            )
            .bind(&claim.principal_class)
            .bind(claim.now_ms)
            .fetch_all(&mut *transaction)
            .await
            .context("ORDER SQLite active-client waiters")?;
            let first_eligible = sql::query_scalar::<_, String>(
                "SELECT client_id FROM (SELECT waiters.client_id, waiters.requested_at_ms, \
                 waiters.waiter_id, ROW_NUMBER() OVER (PARTITION BY \
                 COALESCE(waiters.user_id, waiters.client_id) ORDER BY waiters.requested_at_ms, \
                 waiters.waiter_id) AS lane_position FROM capacity_waiters AS waiters WHERE \
                 waiters.principal_class = ?1 AND waiters.expires_at_ms > ?2 AND \
                 (?1 <> 'human' OR (SELECT COUNT(*) FROM active_client_leases AS leases WHERE \
                 leases.principal_class = 'human' AND leases.user_id IS waiters.user_id AND \
                 leases.revoked_at_ms IS NULL AND leases.expires_at_ms > ?2) < ?3)) ranked \
                 ORDER BY lane_position, requested_at_ms, waiter_id LIMIT 1",
            )
            .bind(&claim.principal_class)
            .bind(claim.now_ms)
            .bind(i64::from(claim.per_user_limit))
            .fetch_optional(&mut *transaction)
            .await
            .context("SELECT first eligible SQLite active-client waiter")?;
            let position = ordered
                .iter()
                .position(|client_id| client_id == &claim.client_id)
                .map_or(u32::MAX, |position| {
                    u32::try_from(position + 1).unwrap_or(u32::MAX)
                });
            if !has_capacity || first_eligible.as_deref() != Some(claim.client_id.as_str()) {
                sql::commit(transaction)
                    .await
                    .context("COMMIT SQLite active-client waiter")?;
                return Ok(ActiveClientAdmission::Waiting {
                    position,
                    retry_after_ms: claim.reservation_ms,
                    capacity,
                });
            }
        }

        sql::query("DELETE FROM capacity_waiters WHERE client_id = ?1")
            .bind(&claim.client_id)
            .execute(&mut *transaction)
            .await
            .context("DELETE admitted SQLite active-client waiter")?;
        let lease = sql::query_as::<_, SqliteActiveClientLeaseRow>(
            "INSERT INTO active_client_leases (client_id, user_id, principal_class, session_id, \
             client_kind, fencing_token, acquired_at_ms, heartbeat_at_ms, expires_at_ms, \
             revoked_at_ms, revoke_reason) VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6, ?6, \
             ?6 + ?7, NULL, NULL) ON CONFLICT(client_id) DO UPDATE SET user_id = \
             excluded.user_id, principal_class = excluded.principal_class, session_id = \
             excluded.session_id, client_kind = excluded.client_kind, fencing_token = \
             active_client_leases.fencing_token + 1, acquired_at_ms = excluded.acquired_at_ms, \
             heartbeat_at_ms = excluded.heartbeat_at_ms, expires_at_ms = excluded.expires_at_ms, \
             revoked_at_ms = NULL, revoke_reason = NULL RETURNING client_id, user_id, \
             principal_class, session_id, client_kind, fencing_token, acquired_at_ms, \
             heartbeat_at_ms, expires_at_ms",
        )
        .bind(&claim.client_id)
        .bind(claim.user_id.as_deref())
        .bind(&claim.principal_class)
        .bind(claim.session_id.as_deref())
        .bind(&claim.client_kind)
        .bind(claim.now_ms)
        .bind(claim.lease_ms)
        .fetch_one(&mut *transaction)
        .await
        .context("UPSERT admitted SQLite active-client lease")?
        .into_lease();
        let final_counts = sql::query_as::<_, (i64, i64, i64)>(
            "SELECT COUNT(CASE WHEN principal_class = 'human' AND user_id IS ?1 THEN 1 END), \
             COUNT(CASE WHEN principal_class = 'human' THEN 1 END), \
             COUNT(CASE WHEN principal_class = 'automation' THEN 1 END) \
             FROM active_client_leases WHERE revoked_at_ms IS NULL AND expires_at_ms > ?2",
        )
        .bind(claim.user_id.as_deref())
        .bind(claim.now_ms)
        .fetch_one(&mut *transaction)
        .await
        .context("COUNT SQLite active clients after admission")?;
        let final_capacity = active_client_capacity(final_counts, claim);
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite active-client admission")?;
        Ok(ActiveClientAdmission::Granted {
            lease,
            capacity: final_capacity,
            observed_overflow: !has_capacity,
        })
    }

    pub(super) async fn heartbeat_active_client(
        &self,
        client_id: &str,
        fencing_token: i64,
        now_ms: i64,
        lease_ms: i64,
    ) -> Result<bool> {
        let result = sql::query(
            "UPDATE active_client_leases SET heartbeat_at_ms = ?3, expires_at_ms = ?3 + ?4 \
             WHERE client_id = ?1 AND fencing_token = ?2 AND revoked_at_ms IS NULL \
             AND expires_at_ms > ?3",
        )
        .bind(client_id)
        .bind(fencing_token)
        .bind(now_ms)
        .bind(lease_ms)
        .execute(&self.pool)
        .await
        .context("HEARTBEAT SQLite active-client lease")?;
        Ok(result.rows_affected() == 1)
    }

    pub(super) async fn release_active_client(
        &self,
        release: &ActiveClientRelease<'_>,
    ) -> Result<bool> {
        let ActiveClientRelease {
            client_id,
            fencing_token,
            reason,
            now_ms,
            reservation_ms,
            per_user_limit,
        } = *release;
        anyhow::ensure!(
            (1..=128).contains(&reason.len()),
            "invalid lease release reason"
        );
        anyhow::ensure!(per_user_limit > 0, "invalid per-user active-client limit");
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite active-client release")?;
        // Acquire the writer lock before selecting the next waiter.
        let released_class = sql::query_scalar::<_, String>(
            "UPDATE active_client_leases SET revoked_at_ms = ?4, revoke_reason = ?3 \
             WHERE client_id = ?1 AND fencing_token = ?2 AND revoked_at_ms IS NULL \
             RETURNING principal_class",
        )
        .bind(client_id)
        .bind(fencing_token)
        .bind(reason)
        .bind(now_ms)
        .fetch_optional(&mut *transaction)
        .await
        .context("RELEASE SQLite active-client lease")?;
        if let Some(released_class) = released_class.as_deref() {
            let next = sql::query_scalar::<_, String>(
                "SELECT client_id FROM (SELECT waiters.client_id, waiters.requested_at_ms, \
                 waiters.waiter_id, ROW_NUMBER() OVER (PARTITION BY \
                 COALESCE(waiters.user_id, waiters.client_id) ORDER BY waiters.requested_at_ms, \
                 waiters.waiter_id) AS lane_position FROM capacity_waiters AS waiters WHERE \
                 waiters.expires_at_ms > ?1 AND waiters.principal_class = ?2 AND \
                 (?2 <> 'human' OR (SELECT COUNT(*) FROM active_client_leases AS leases WHERE \
                 leases.principal_class = 'human' AND leases.user_id IS waiters.user_id AND \
                 leases.revoked_at_ms IS NULL AND leases.expires_at_ms > ?1) < ?3)) ranked \
                 ORDER BY lane_position, requested_at_ms, \
                 waiter_id LIMIT 1",
            )
            .bind(now_ms)
            .bind(released_class)
            .bind(i64::from(per_user_limit))
            .fetch_optional(&mut *transaction)
            .await
            .context("SELECT next SQLite active-client waiter")?;
            if let Some(next) = next {
                sql::query(
                    "UPDATE capacity_waiters SET reserved_until_ms = ?2 + ?3 \
                     WHERE client_id = ?1",
                )
                .bind(next)
                .bind(now_ms)
                .bind(reservation_ms)
                .execute(&mut *transaction)
                .await
                .context("RESERVE released SQLite active-client slot")?;
            }
        }
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite active-client release")?;
        Ok(released_class.is_some())
    }

    pub(super) async fn release_active_client_for_user(
        &self,
        user_id: &str,
        release: &ActiveClientRelease<'_>,
    ) -> Result<bool> {
        let ActiveClientRelease {
            client_id,
            fencing_token,
            reason,
            now_ms,
            reservation_ms,
            per_user_limit,
        } = *release;
        anyhow::ensure!(!user_id.is_empty(), "invalid active-client owner");
        anyhow::ensure!(
            (1..=128).contains(&reason.len()),
            "invalid lease release reason"
        );
        anyhow::ensure!(per_user_limit > 0, "invalid per-user active-client limit");
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite user active-client release")?;
        let released_class = sql::query_scalar::<_, String>(
            "UPDATE active_client_leases SET revoked_at_ms = ?4, revoke_reason = ?3 \
             WHERE client_id = ?1 AND fencing_token = ?2 AND user_id = ?5 \
             AND revoked_at_ms IS NULL RETURNING principal_class",
        )
        .bind(client_id)
        .bind(fencing_token)
        .bind(reason)
        .bind(now_ms)
        .bind(user_id)
        .fetch_optional(&mut *transaction)
        .await
        .context("RELEASE SQLite user active-client lease")?;
        if let Some(released_class) = released_class.as_deref() {
            let next = sql::query_scalar::<_, String>(
                "SELECT client_id FROM (SELECT waiters.client_id, waiters.requested_at_ms, \
                 waiters.waiter_id, ROW_NUMBER() OVER (PARTITION BY \
                 COALESCE(waiters.user_id, waiters.client_id) ORDER BY waiters.requested_at_ms, \
                 waiters.waiter_id) AS lane_position FROM capacity_waiters AS waiters WHERE \
                 waiters.expires_at_ms > ?1 AND waiters.principal_class = ?2 AND \
                 (?2 <> 'human' OR (SELECT COUNT(*) FROM active_client_leases AS leases WHERE \
                 leases.principal_class = 'human' AND leases.user_id IS waiters.user_id AND \
                 leases.revoked_at_ms IS NULL AND leases.expires_at_ms > ?1) < ?3)) ranked \
                 ORDER BY lane_position, requested_at_ms, waiter_id LIMIT 1",
            )
            .bind(now_ms)
            .bind(released_class)
            .bind(i64::from(per_user_limit))
            .fetch_optional(&mut *transaction)
            .await
            .context("SELECT next SQLite waiter after user release")?;
            if let Some(next) = next {
                sql::query(
                    "UPDATE capacity_waiters SET reserved_until_ms = ?2 + ?3 \
                     WHERE client_id = ?1",
                )
                .bind(next)
                .bind(now_ms)
                .bind(reservation_ms)
                .execute(&mut *transaction)
                .await
                .context("RESERVE SQLite slot after user active-client release")?;
            }
            sql::query(
                "INSERT INTO auth_audit_events (occurred_at_ms, event_type, actor_user_id, \
                 principal_class, detail_json) VALUES (?3, 'active_client_reclaimed', ?1, \
                 'human', json_object('client_id', ?2))",
            )
            .bind(user_id)
            .bind(client_id)
            .bind(now_ms)
            .execute(&mut *transaction)
            .await
            .context("AUDIT SQLite user active-client release")?;
        }
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite user active-client release")?;
        Ok(released_class.is_some())
    }

    pub(super) async fn list_active_clients_for_user(
        &self,
        user_id: &str,
        now_ms: i64,
    ) -> Result<Vec<ActiveClientLease>> {
        let rows = sql::query_as::<_, SqliteActiveClientLeaseRow>(
            "SELECT client_id, user_id, principal_class, session_id, client_kind, \
             fencing_token, acquired_at_ms, heartbeat_at_ms, expires_at_ms \
             FROM active_client_leases WHERE user_id = ?1 AND revoked_at_ms IS NULL \
             AND expires_at_ms > ?2 ORDER BY heartbeat_at_ms DESC, client_id",
        )
        .bind(user_id)
        .bind(now_ms)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("LIST SQLite active clients for {user_id}"))?;
        Ok(rows
            .into_iter()
            .map(SqliteActiveClientLeaseRow::into_lease)
            .collect())
    }

    pub(super) async fn replace_user_session(
        &self,
        previous_token_hash: &str,
        session: &ProductUserSession,
    ) -> Result<()> {
        validate_product_user_session(session)?;
        let user_agent = truncate_user_agent(session.user_agent.as_deref());
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite user session replacement")?;
        let replaced = sql::query(
            "UPDATE user_sessions SET token_hash = ?3, created_at_ms = ?4, expires_at_ms = ?5, \
             last_seen_at_ms = ?6, user_agent = ?7, passkey_verified_at_ms = ?8, \
             primary_authenticated_at_ms = ?9, primary_auth_method = ?10, client_kind = ?11, \
             principal_class = ?12, auth_provider_id = ?13, auth_issuer = ?14, \
             auth_subject = ?15, auth_sid = ?16, id_token_ciphertext = ?17, \
             revoked_at_ms = NULL, revoke_reason = NULL WHERE token_hash = ?1 \
             AND user_id = ?2 AND session_id = ?18 AND revoked_at_ms IS NULL",
        )
        .bind(previous_token_hash)
        .bind(&session.user_id)
        .bind(&session.token_hash)
        .bind(session.created_at_ms)
        .bind(session.expires_at_ms)
        .bind(session.last_seen_at_ms)
        .bind(user_agent.as_deref())
        .bind(session.passkey_verified_at_ms)
        .bind(session.primary_authenticated_at_ms)
        .bind(session.primary_auth_method.as_deref())
        .bind(&session.client_kind)
        .bind(&session.principal_class)
        .bind(session.auth_provider_id.as_deref())
        .bind(session.auth_issuer.as_deref())
        .bind(session.auth_subject.as_deref())
        .bind(session.auth_sid.as_deref())
        .bind(session.id_token_ciphertext.as_deref())
        .bind(&session.session_id)
        .execute(&mut *transaction)
        .await
        .context("UPDATE SQLite user session for primary authentication")?;
        anyhow::ensure!(
            replaced.rows_affected() == 1,
            "previous user session is unavailable"
        );
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite user session replacement")?;
        Ok(())
    }

    pub(super) async fn rotate_user_session(
        &self,
        previous_token_hash: &str,
        session: &ProductUserSession,
    ) -> Result<()> {
        validate_product_user_session(session)?;
        let user_agent = truncate_user_agent(session.user_agent.as_deref());
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite user session rotation")?;
        let refresh_enabled = sql::query(
            "UPDATE users SET updated_at_ms = updated_at_ms \
             WHERE id = ?1 AND passkey_reauth_enabled = 1",
        )
        .bind(&session.user_id)
        .execute(&mut *transaction)
        .await
        .context("LOCK SQLite user Passkey refresh policy")?;
        anyhow::ensure!(
            refresh_enabled.rows_affected() == 1,
            "Passkey refresh is disabled"
        );
        let rotated = sql::query(
            "UPDATE user_sessions SET token_hash = ?3, created_at_ms = ?4, expires_at_ms = ?5, \
             last_seen_at_ms = ?6, user_agent = ?7, passkey_verified_at_ms = ?8, \
             primary_authenticated_at_ms = ?9, primary_auth_method = ?10, client_kind = ?11, \
             principal_class = ?12, auth_provider_id = ?13, auth_issuer = ?14, \
             auth_subject = ?15, auth_sid = ?16, id_token_ciphertext = ?17 \
             WHERE token_hash = ?1 AND user_id = ?2 AND session_id = ?18 \
             AND revoked_at_ms IS NULL",
        )
        .bind(previous_token_hash)
        .bind(&session.user_id)
        .bind(&session.token_hash)
        .bind(session.created_at_ms)
        .bind(session.expires_at_ms)
        .bind(session.last_seen_at_ms)
        .bind(user_agent.as_deref())
        .bind(session.passkey_verified_at_ms)
        .bind(session.primary_authenticated_at_ms)
        .bind(session.primary_auth_method.as_deref())
        .bind(&session.client_kind)
        .bind(&session.principal_class)
        .bind(session.auth_provider_id.as_deref())
        .bind(session.auth_issuer.as_deref())
        .bind(session.auth_subject.as_deref())
        .bind(session.auth_sid.as_deref())
        .bind(session.id_token_ciphertext.as_deref())
        .bind(&session.session_id)
        .execute(&mut *transaction)
        .await
        .context("ROTATE SQLite user session")?;
        anyhow::ensure!(
            rotated.rows_affected() == 1,
            "previous user session is unavailable"
        );
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite user session rotation")?;
        Ok(())
    }

    pub(super) async fn touch_user_session_activity(
        &self,
        token_hash: &str,
        now_ms: i64,
    ) -> Result<u64> {
        let result = sql::query(
            "UPDATE user_sessions SET last_seen_at_ms = ?2 \
             WHERE token_hash = ?1 AND revoked_at_ms IS NULL \
             AND last_seen_at_ms < ?2 - 60000",
        )
        .bind(token_hash)
        .bind(now_ms)
        .execute(&self.pool)
        .await
        .context("TOUCH SQLite user session activity")?;
        Ok(result.rows_affected())
    }

    pub(super) async fn cap_user_session_expiry(
        &self,
        user_id: &str,
        expires_at_ms: i64,
    ) -> Result<u64> {
        let result = sql::query(
            "UPDATE user_sessions SET expires_at_ms = ?2 \
             WHERE user_id = ?1 AND revoked_at_ms IS NULL AND expires_at_ms > ?2",
        )
        .bind(user_id)
        .bind(expires_at_ms)
        .execute(&self.pool)
        .await
        .with_context(|| format!("CAP SQLite user sessions for {user_id}"))?;
        Ok(result.rows_affected())
    }

    pub(super) async fn insert_user_api_token(&self, token: &ProductApiToken) -> Result<()> {
        anyhow::ensure!(
            valid_product_user_id(&token.id),
            "token id must be 32 hex characters"
        );
        anyhow::ensure!(!token.token_hash.is_empty(), "token hash cannot be empty");
        sql::query(
            "INSERT INTO user_api_tokens (id, user_id, name, token_prefix, token_hash, \
             created_at_ms, expires_at_ms, last_used_at_ms, revoked_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )
        .bind(&token.id)
        .bind(&token.user_id)
        .bind(&token.name)
        .bind(&token.token_prefix)
        .bind(&token.token_hash)
        .bind(token.created_at_ms)
        .bind(token.expires_at_ms)
        .bind(token.last_used_at_ms)
        .bind(token.revoked_at_ms)
        .execute(&self.pool)
        .await
        .map_err(|error| {
            unique_constraint_error(
                error,
                "token hash already exists",
                "INSERT SQLite user API token",
            )
        })?;
        Ok(())
    }

    pub(super) async fn user_api_token_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<ProductApiToken>> {
        let row = sql::query_as::<_, SqliteProductApiTokenRow>(
            "SELECT id, user_id, name, token_prefix, token_hash, created_at_ms, expires_at_ms, \
             last_used_at_ms, revoked_at_ms FROM user_api_tokens WHERE token_hash = ?1",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await
        .context("SELECT SQLite user API token")?;
        Ok(row.map(ProductApiToken::from))
    }

    pub(super) async fn list_user_api_tokens_for_user(
        &self,
        user_id: &str,
    ) -> Result<Vec<ProductApiToken>> {
        let rows = sql::query_as::<_, SqliteProductApiTokenRow>(
            "SELECT id, user_id, name, token_prefix, token_hash, created_at_ms, expires_at_ms, \
             last_used_at_ms, revoked_at_ms FROM user_api_tokens \
             WHERE user_id = ?1 AND revoked_at_ms IS NULL ORDER BY created_at_ms DESC",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite user API tokens for {user_id}"))?;
        Ok(rows.into_iter().map(ProductApiToken::from).collect())
    }

    pub(super) async fn revoke_user_api_token_for_user(
        &self,
        user_id: &str,
        token_id: &str,
    ) -> Result<u64> {
        let result = sql::query(
            "UPDATE user_api_tokens SET revoked_at_ms = ?3 \
             WHERE id = ?1 AND user_id = ?2 AND revoked_at_ms IS NULL",
        )
        .bind(token_id)
        .bind(user_id)
        .bind(now_ms())
        .execute(&self.pool)
        .await
        .with_context(|| format!("REVOKE SQLite user API token {token_id}"))?;
        Ok(result.rows_affected())
    }

    pub(super) async fn touch_user_api_token_last_used(
        &self,
        token_id: &str,
        now_ms: i64,
    ) -> Result<u64> {
        let result = sql::query(
            "UPDATE user_api_tokens SET last_used_at_ms = ?2 \
             WHERE id = ?1 AND revoked_at_ms IS NULL \
             AND (last_used_at_ms IS NULL OR last_used_at_ms <= ?2 - ?3)",
        )
        .bind(token_id)
        .bind(now_ms)
        .bind(crate::product_auth::API_TOKEN_LAST_USED_TOUCH_MS)
        .execute(&self.pool)
        .await
        .with_context(|| format!("TOUCH SQLite user API token {token_id}"))?;
        Ok(result.rows_affected())
    }

    pub(super) async fn insert_user_device(
        &self,
        device: &ProductDevice,
        refresh: &ProductDeviceRefreshToken,
    ) -> Result<()> {
        validate_user_device(device, refresh)?;
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite user device insert")?;
        sql::query(
            "INSERT INTO user_devices (id, user_id, name, public_key, created_at_ms, \
             last_used_at_ms, revoked_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind(&device.id)
        .bind(&device.user_id)
        .bind(&device.name)
        .bind(&device.public_key)
        .bind(device.created_at_ms)
        .bind(device.last_used_at_ms)
        .bind(device.revoked_at_ms)
        .execute(&mut *transaction)
        .await
        .context("INSERT SQLite user device")?;
        insert_sqlite_device_refresh(&mut transaction, refresh).await?;
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite user device insert")?;
        Ok(())
    }

    pub(super) async fn admit_user_device(
        &self,
        device: &ProductDevice,
        refresh: &ProductDeviceRefreshToken,
        limit: u32,
        enforce: bool,
    ) -> Result<ProductDeviceAdmission> {
        validate_user_device(device, refresh)?;
        anyhow::ensure!(limit > 0, "authorized client limit must be positive");
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite user device admission")?;
        // SQLite has no row-level lock. This no-op write obtains the single
        // writer lock before the count, so concurrent enrollments cannot both
        // observe the same remaining slot.
        let locked = sql::query("UPDATE users SET updated_at_ms = updated_at_ms WHERE id = ?1")
            .bind(&device.user_id)
            .execute(&mut *transaction)
            .await
            .context("LOCK SQLite user for device admission")?;
        anyhow::ensure!(locked.rows_affected() == 1, "user is unavailable");
        let active = sql::query_scalar::<_, i64>(
            "SELECT count(*) FROM user_devices WHERE user_id = ?1 AND revoked_at_ms IS NULL",
        )
        .bind(&device.user_id)
        .fetch_one(&mut *transaction)
        .await
        .context("COUNT active SQLite user devices")?;
        let limit_i64 = i64::from(limit);
        if enforce && active >= limit_i64 {
            sql::commit(transaction)
                .await
                .context("COMMIT full SQLite device admission")?;
            return Ok(ProductDeviceAdmission::CapacityFull {
                active_clients: u32::try_from(active).unwrap_or(u32::MAX),
                limit,
            });
        }
        sql::query(
            "INSERT INTO user_devices (id, user_id, name, public_key, created_at_ms, \
             last_used_at_ms, revoked_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind(&device.id)
        .bind(&device.user_id)
        .bind(&device.name)
        .bind(&device.public_key)
        .bind(device.created_at_ms)
        .bind(device.last_used_at_ms)
        .bind(device.revoked_at_ms)
        .execute(&mut *transaction)
        .await
        .context("INSERT admitted SQLite user device")?;
        insert_sqlite_device_refresh(&mut transaction, refresh).await?;
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite user device admission")?;
        Ok(ProductDeviceAdmission::Admitted {
            active_clients: u32::try_from(active.saturating_add(1)).unwrap_or(u32::MAX),
            limit,
            observed_overflow: active >= limit_i64,
        })
    }

    pub(super) async fn list_user_devices_for_user(
        &self,
        user_id: &str,
    ) -> Result<Vec<ProductDevice>> {
        let rows = sql::query_as::<_, SqliteProductDeviceRow>(
            "SELECT id, user_id, name, public_key, created_at_ms, last_used_at_ms, revoked_at_ms \
             FROM user_devices WHERE user_id = ?1 AND revoked_at_ms IS NULL \
             ORDER BY created_at_ms DESC",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite user devices for {user_id}"))?;
        Ok(rows.into_iter().map(ProductDevice::from).collect())
    }

    pub(super) async fn user_device_refresh_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<(ProductDevice, ProductDeviceRefreshToken)>> {
        let refresh = sql::query_as::<_, SqliteProductDeviceRefreshTokenRow>(
            "SELECT token_hash, device_id, family_id, created_at_ms, expires_at_ms, \
             used_at_ms, revoked_at_ms FROM user_device_refresh_tokens WHERE token_hash = ?1",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await
        .context("SELECT SQLite user device refresh token")?;
        let Some(refresh) = refresh else {
            return Ok(None);
        };
        let device = sql::query_as::<_, SqliteProductDeviceRow>(
            "SELECT id, user_id, name, public_key, created_at_ms, last_used_at_ms, revoked_at_ms \
             FROM user_devices WHERE id = ?1",
        )
        .bind(&refresh.device_id)
        .fetch_optional(&self.pool)
        .await
        .context("SELECT SQLite user device for refresh token")?;
        Ok(device.map(|device| {
            (
                ProductDevice::from(device),
                ProductDeviceRefreshToken::from(refresh),
            )
        }))
    }

    pub(super) async fn rotate_user_device_refresh(
        &self,
        previous_token_hash: &str,
        refresh: &ProductDeviceRefreshToken,
        now_ms: i64,
    ) -> Result<bool> {
        validate_device_refresh(refresh)?;
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite device refresh rotation")?;
        let consumed = sql::query(
            "UPDATE user_device_refresh_tokens SET used_at_ms = ?4 \
             WHERE token_hash = ?1 AND device_id = ?2 AND family_id = ?3 \
             AND used_at_ms IS NULL AND revoked_at_ms IS NULL AND expires_at_ms > ?4",
        )
        .bind(previous_token_hash)
        .bind(&refresh.device_id)
        .bind(&refresh.family_id)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .context("CONSUME SQLite user device refresh token")?;
        if consumed.rows_affected() != 1 {
            sql::rollback(transaction)
                .await
                .context("ROLLBACK unavailable SQLite device refresh")?;
            return Ok(false);
        }
        insert_sqlite_device_refresh(&mut transaction, refresh).await?;
        sql::query(
            "UPDATE user_devices SET last_used_at_ms = ?2 WHERE id = ?1 AND revoked_at_ms IS NULL",
        )
        .bind(&refresh.device_id)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .context("TOUCH refreshed SQLite user device")?;
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite device refresh rotation")?;
        Ok(true)
    }

    pub(super) async fn revoke_user_device_for_user(
        &self,
        user_id: &str,
        device_id: &str,
        now_ms: i64,
    ) -> Result<u64> {
        self.revoke_user_device_scoped(Some(user_id), device_id, now_ms)
            .await
    }

    pub(super) async fn revoke_user_device(&self, device_id: &str, now_ms: i64) -> Result<u64> {
        self.revoke_user_device_scoped(None, device_id, now_ms)
            .await
    }

    async fn revoke_user_device_scoped(
        &self,
        user_id: Option<&str>,
        device_id: &str,
        now_ms: i64,
    ) -> Result<u64> {
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite user device revoke")?;
        let result = match user_id {
            Some(user_id) => {
                sql::query(
                    "UPDATE user_devices SET revoked_at_ms = ?3 \
                 WHERE id = ?1 AND user_id = ?2 AND revoked_at_ms IS NULL",
                )
                .bind(device_id)
                .bind(user_id)
                .bind(now_ms)
                .execute(&mut *transaction)
                .await
            }
            None => {
                sql::query(
                    "UPDATE user_devices SET revoked_at_ms = ?2 \
                 WHERE id = ?1 AND revoked_at_ms IS NULL",
                )
                .bind(device_id)
                .bind(now_ms)
                .execute(&mut *transaction)
                .await
            }
        }
        .context("REVOKE SQLite user device")?;
        if result.rows_affected() == 1 {
            sql::query(
                "UPDATE user_device_refresh_tokens SET revoked_at_ms = ?2 \
                 WHERE device_id = ?1 AND revoked_at_ms IS NULL",
            )
            .bind(device_id)
            .bind(now_ms)
            .execute(&mut *transaction)
            .await
            .context("REVOKE SQLite user device refresh tokens")?;
        }
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite user device revoke")?;
        Ok(result.rows_affected())
    }

    pub(super) async fn revoke_user_devices_for_user(
        &self,
        user_id: &str,
        now_ms: i64,
    ) -> Result<u64> {
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite user devices revoke")?;
        let result = sql::query(
            "UPDATE user_devices SET revoked_at_ms = ?2 \
             WHERE user_id = ?1 AND revoked_at_ms IS NULL",
        )
        .bind(user_id)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .context("REVOKE all SQLite user devices")?;
        sql::query(
            "UPDATE user_device_refresh_tokens SET revoked_at_ms = ?2 \
             WHERE revoked_at_ms IS NULL AND device_id IN \
             (SELECT id FROM user_devices WHERE user_id = ?1)",
        )
        .bind(user_id)
        .bind(now_ms)
        .execute(&mut *transaction)
        .await
        .context("REVOKE all SQLite user device refresh tokens")?;
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite user devices revoke")?;
        Ok(result.rows_affected())
    }

    pub(super) async fn touch_user_device_last_used(
        &self,
        device_id: &str,
        now_ms: i64,
    ) -> Result<u64> {
        let result = sql::query(
            "UPDATE user_devices SET last_used_at_ms = ?2 WHERE id = ?1 \
             AND revoked_at_ms IS NULL AND (last_used_at_ms IS NULL OR last_used_at_ms <= ?2 - ?3)",
        )
        .bind(device_id)
        .bind(now_ms)
        .bind(crate::client_auth::DEVICE_LAST_USED_TOUCH_MS)
        .execute(&self.pool)
        .await
        .with_context(|| format!("TOUCH SQLite user device {device_id}"))?;
        Ok(result.rows_affected())
    }

    pub(super) async fn list_user_passkeys(
        &self,
        user_id: &str,
    ) -> Result<Vec<crate::passkey::UserPasskey>> {
        let rows = sql::query_as::<_, SqliteUserPasskeyRow>(
            "SELECT id, user_id, credential_id, nickname, passkey_json, created_at_ms, \
             last_used_at_ms FROM user_passkeys WHERE user_id = ?1 ORDER BY created_at_ms",
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite user passkeys for {user_id}"))?;
        Ok(rows
            .into_iter()
            .map(SqliteUserPasskeyRow::into_passkey)
            .collect())
    }

    pub(super) async fn insert_user_passkey(
        &self,
        passkey: &crate::passkey::UserPasskey,
    ) -> Result<()> {
        sql::query(
            "INSERT INTO user_passkeys (id, user_id, credential_id, nickname, passkey_json, \
             created_at_ms, last_used_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind(&passkey.id)
        .bind(&passkey.user_id)
        .bind(&passkey.credential_id)
        .bind(&passkey.nickname)
        .bind(&passkey.passkey_json)
        .bind(passkey.created_at_ms)
        .bind(passkey.last_used_at_ms)
        .execute(&self.pool)
        .await
        .context("INSERT SQLite user passkey")?;
        Ok(())
    }

    pub(super) async fn delete_user_passkey(&self, user_id: &str, passkey_id: &str) -> Result<u64> {
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite user passkey deletion")?;
        let result = sql::query("DELETE FROM user_passkeys WHERE id = ?1 AND user_id = ?2")
            .bind(passkey_id)
            .bind(user_id)
            .execute(&mut *transaction)
            .await
            .with_context(|| format!("DELETE SQLite user passkey {passkey_id}"))?;
        if result.rows_affected() == 1 {
            let remaining = sql::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM user_passkeys WHERE user_id = ?1",
            )
            .bind(user_id)
            .fetch_one(&mut *transaction)
            .await
            .context("COUNT remaining SQLite user passkeys")?;
            if remaining == 0 {
                sql::query(
                    "UPDATE users SET passkey_reauth_enabled = 0, updated_at_ms = ?2 \
                     WHERE id = ?1",
                )
                .bind(user_id)
                .bind(now_ms())
                .execute(&mut *transaction)
                .await
                .context("DISABLE SQLite Passkey refresh after final passkey deletion")?;
            }
        }
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite user passkey deletion")?;
        Ok(result.rows_affected())
    }

    pub(super) async fn update_user_passkey(
        &self,
        user_id: &str,
        passkey_id: &str,
        passkey_json: &str,
        now_ms: i64,
    ) -> Result<()> {
        let result = sql::query(
            "UPDATE user_passkeys SET passkey_json = ?3, last_used_at_ms = ?4 \
             WHERE id = ?1 AND user_id = ?2",
        )
        .bind(passkey_id)
        .bind(user_id)
        .bind(passkey_json)
        .bind(now_ms)
        .execute(&self.pool)
        .await
        .with_context(|| format!("UPDATE SQLite user passkey {passkey_id}"))?;
        anyhow::ensure!(result.rows_affected() == 1, "passkey not found");
        Ok(())
    }

    pub(super) async fn user_passkey_policy(
        &self,
        user_id: &str,
    ) -> Result<Option<crate::passkey::PasskeyPolicy>> {
        let row = sql::query_as::<_, SqlitePasskeyPolicyRow>(
            "SELECT passkey_reauth_enabled, \
             passkey_verification_interval_ms AS passkey_reauth_interval_ms, last_step_up_at_ms, \
             (SELECT COUNT(*) FROM user_passkeys WHERE user_id = ?1) AS passkey_count \
             FROM users WHERE id = ?1",
        )
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite passkey policy {user_id}"))?;
        Ok(row.map(SqlitePasskeyPolicyRow::into_policy))
    }

    pub(super) async fn set_user_passkey_reauth(
        &self,
        user_id: &str,
        enabled: bool,
        reauth_after_ms: i64,
    ) -> Result<()> {
        anyhow::ensure!(
            crate::passkey::valid_reauth_interval(reauth_after_ms),
            "Passkey refresh interval is unsupported"
        );
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite Passkey refresh update")?;
        let result = sql::query(
            "UPDATE users SET passkey_reauth_enabled = ?2, \
             passkey_verification_interval_ms = ?3, \
             passkey_reauth_interval_ms = CASE \
             WHEN ?3 IN (3600000, 7200000, 10800000, 14400000, 21600000) THEN 14400000 \
             WHEN ?3 = 43200000 THEN 43200000 \
             WHEN ?3 IN (86400000, 172800000) THEN 86400000 \
             ELSE 259200000 END, \
             passkey_refresh_interval_ms = 86400000, \
             updated_at_ms = ?4 WHERE id = ?1 AND (?2 = 0 OR EXISTS ( \
             SELECT 1 FROM user_passkeys WHERE user_id = ?1))",
        )
        .bind(user_id)
        .bind(i64::from(enabled))
        .bind(reauth_after_ms)
        .bind(now_ms())
        .execute(&mut *transaction)
        .await
        .with_context(|| format!("UPDATE SQLite passkey reauth {user_id}"))?;
        anyhow::ensure!(
            result.rows_affected() == 1,
            "user not found or no Passkey is registered"
        );
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite Passkey refresh update")?;
        Ok(())
    }

    pub(super) async fn upsert_external_passkey_ceremony(
        &self,
        ceremony: &crate::passkey::ExternalPasskeyCeremonyRecord,
    ) -> Result<()> {
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("BEGIN SQLite external Passkey ceremony upsert")?;
        sql::query("DELETE FROM external_passkey_ceremonies WHERE expires_at_ms <= ?1")
            .bind(now_ms())
            .execute(&mut *transaction)
            .await
            .context("PURGE SQLite external Passkey ceremonies")?;
        sql::query(
            "INSERT INTO external_passkey_ceremonies \
             (transaction_hash, ceremony_json, expires_at_ms, created_at_ms) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (transaction_hash) DO UPDATE SET \
             ceremony_json = excluded.ceremony_json, expires_at_ms = excluded.expires_at_ms",
        )
        .bind(&ceremony.transaction_hash)
        .bind(&ceremony.ceremony_json)
        .bind(ceremony.expires_at_ms)
        .bind(ceremony.created_at_ms)
        .execute(&mut *transaction)
        .await
        .context("UPSERT SQLite external Passkey ceremony")?;
        sql::commit(transaction)
            .await
            .context("COMMIT SQLite external Passkey ceremony upsert")?;
        Ok(())
    }

    pub(super) async fn external_passkey_ceremony(
        &self,
        transaction_hash: &str,
        now_ms: i64,
    ) -> Result<Option<crate::passkey::ExternalPasskeyCeremonyRecord>> {
        let row = sql::query_as::<_, (String, String, i64, i64)>(
            "SELECT transaction_hash, ceremony_json, expires_at_ms, created_at_ms \
             FROM external_passkey_ceremonies \
             WHERE transaction_hash = ?1 AND expires_at_ms > ?2",
        )
        .bind(transaction_hash)
        .bind(now_ms)
        .fetch_optional(&self.pool)
        .await
        .context("SELECT SQLite external Passkey ceremony")?;
        Ok(row.map(
            |(transaction_hash, ceremony_json, expires_at_ms, created_at_ms)| {
                crate::passkey::ExternalPasskeyCeremonyRecord {
                    transaction_hash,
                    ceremony_json,
                    expires_at_ms,
                    created_at_ms,
                }
            },
        ))
    }

    pub(super) async fn touch_user_last_step_up(&self, user_id: &str, now_ms: i64) -> Result<()> {
        sql::query("UPDATE users SET last_step_up_at_ms = ?2 WHERE id = ?1")
            .bind(user_id)
            .bind(now_ms)
            .execute(&self.pool)
            .await
            .with_context(|| format!("TOUCH SQLite last step-up {user_id}"))?;
        Ok(())
    }

    pub(super) async fn list_admin_passkeys(
        &self,
        account: &str,
    ) -> Result<Vec<crate::passkey::UserPasskey>> {
        let rows = sql::query_as::<_, SqliteUserPasskeyRow>(
            "SELECT id, account AS user_id, credential_id, nickname, passkey_json, created_at_ms, \
             last_used_at_ms FROM admin_passkeys WHERE account = ?1 ORDER BY created_at_ms",
        )
        .bind(account)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite admin passkeys for {account}"))?;
        Ok(rows
            .into_iter()
            .map(SqliteUserPasskeyRow::into_passkey)
            .collect())
    }

    pub(super) async fn insert_admin_passkey(
        &self,
        passkey: &crate::passkey::UserPasskey,
    ) -> Result<()> {
        sql::query(
            "INSERT INTO admin_passkeys (id, account, credential_id, nickname, passkey_json, \
             created_at_ms, last_used_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind(&passkey.id)
        .bind(&passkey.user_id)
        .bind(&passkey.credential_id)
        .bind(&passkey.nickname)
        .bind(&passkey.passkey_json)
        .bind(passkey.created_at_ms)
        .bind(passkey.last_used_at_ms)
        .execute(&self.pool)
        .await
        .context("INSERT SQLite admin passkey")?;
        Ok(())
    }

    pub(super) async fn delete_admin_passkey(
        &self,
        account: &str,
        passkey_id: &str,
    ) -> Result<u64> {
        let result = sql::query("DELETE FROM admin_passkeys WHERE id = ?1 AND account = ?2")
            .bind(passkey_id)
            .bind(account)
            .execute(&self.pool)
            .await
            .with_context(|| format!("DELETE SQLite admin passkey {passkey_id}"))?;
        Ok(result.rows_affected())
    }

    pub(super) async fn update_admin_passkey(
        &self,
        account: &str,
        passkey_id: &str,
        passkey_json: &str,
        now_ms: i64,
    ) -> Result<()> {
        let result = sql::query(
            "UPDATE admin_passkeys SET passkey_json = ?3, last_used_at_ms = ?4 \
             WHERE id = ?1 AND account = ?2",
        )
        .bind(passkey_id)
        .bind(account)
        .bind(passkey_json)
        .bind(now_ms)
        .execute(&self.pool)
        .await
        .with_context(|| format!("UPDATE SQLite admin passkey {passkey_id}"))?;
        anyhow::ensure!(result.rows_affected() == 1, "passkey not found");
        Ok(())
    }

    pub(super) async fn count_admin_passkeys(&self, account: &str) -> Result<u32> {
        let count: (i64,) = sql::query_as("SELECT COUNT(*) FROM admin_passkeys WHERE account = ?1")
            .bind(account)
            .fetch_one(&self.pool)
            .await
            .with_context(|| format!("COUNT SQLite admin passkeys {account}"))?;
        Ok(u32::try_from(count.0.max(0)).unwrap_or(0))
    }

    pub(super) async fn clear_user_passkey_reauth(&self, user_id: &str) -> Result<()> {
        sql::query("UPDATE users SET passkey_reauth_enabled = 0, updated_at_ms = ?2 WHERE id = ?1")
            .bind(user_id)
            .bind(now_ms())
            .execute(&self.pool)
            .await
            .context("CLEAR SQLite user Passkey reauth")?;
        Ok(())
    }

    pub(super) async fn set_user_passkey_reauth_flags(
        &self,
        user_id: &str,
        enabled: bool,
        reauth_after_ms: i64,
    ) -> Result<()> {
        let result = sql::query(
            "UPDATE users SET passkey_reauth_enabled = ?2, \
             passkey_verification_interval_ms = ?3, \
             passkey_reauth_interval_ms = CASE \
             WHEN ?3 IN (3600000, 7200000, 10800000, 14400000, 21600000) THEN 14400000 \
             WHEN ?3 = 43200000 THEN 43200000 \
             WHEN ?3 IN (86400000, 172800000) THEN 86400000 \
             ELSE 259200000 END, \
             passkey_refresh_interval_ms = 86400000, \
             updated_at_ms = ?4 WHERE id = ?1",
        )
        .bind(user_id)
        .bind(i64::from(enabled))
        .bind(reauth_after_ms)
        .bind(now_ms())
        .execute(&self.pool)
        .await
        .with_context(|| format!("UPDATE SQLite passkey reauth flags {user_id}"))?;
        anyhow::ensure!(result.rows_affected() == 1, "user not found");
        Ok(())
    }

    pub(super) async fn export_passkey_snapshot(&self) -> Result<PasskeySnapshot> {
        let user_rows = sql::query_as::<_, SqliteUserPasskeyRow>(
            "SELECT id, user_id, credential_id, nickname, passkey_json, created_at_ms, \
             last_used_at_ms FROM user_passkeys",
        )
        .fetch_all(&self.pool)
        .await
        .context("EXPORT SQLite user passkeys")?;
        let admin_rows = sql::query_as::<_, SqliteUserPasskeyRow>(
            "SELECT id, account AS user_id, credential_id, nickname, passkey_json, \
             created_at_ms, last_used_at_ms FROM admin_passkeys",
        )
        .fetch_all(&self.pool)
        .await
        .context("EXPORT SQLite admin passkeys")?;
        let ceremonies = sql::query_as::<_, (String, String, i64, i64)>(
            "SELECT transaction_hash, ceremony_json, expires_at_ms, created_at_ms \
             FROM external_passkey_ceremonies",
        )
        .fetch_all(&self.pool)
        .await
        .context("EXPORT SQLite external Passkey ceremonies")?;
        Ok(PasskeySnapshot {
            user: user_rows
                .into_iter()
                .map(SqliteUserPasskeyRow::into_passkey)
                .collect(),
            admin: admin_rows
                .into_iter()
                .map(SqliteUserPasskeyRow::into_passkey)
                .collect(),
            ceremonies: ceremonies
                .into_iter()
                .map(
                    |(transaction_hash, ceremony_json, expires_at_ms, created_at_ms)| {
                        crate::passkey::ExternalPasskeyCeremonyRecord {
                            transaction_hash,
                            ceremony_json,
                            expires_at_ms,
                            created_at_ms,
                        }
                    },
                )
                .collect(),
        })
    }
}

impl SqliteStorage {
    pub(super) async fn load_settings(&self) -> Result<Vec<(String, serde_json::Value)>> {
        let rows: Vec<(String, serde_json::Value)> =
            sql::query_as("SELECT key, value FROM settings")
                .fetch_all(&self.pool)
                .await
                .context("SELECT SQLite Hub settings")?;
        Ok(rows
            .into_iter()
            .filter(|(key, _)| crate::model::settings_keys::is_persisted_setting_key(key))
            .collect())
    }

    pub(super) async fn put_setting(&self, key: &str, value: &serde_json::Value) -> Result<()> {
        if !crate::model::settings_keys::is_persisted_setting_key(key) {
            return Err(anyhow::Error::new(UnsupportedSettingKeyError(
                key.to_owned(),
            )));
        }
        let mut value = value.clone();
        strip_nul(&mut value);
        if key.starts_with(crate::model::settings_keys::SESSION_FORK_PREFIX) {
            return super::native_conversation_purges::writers::put_fork_setting_sqlite(
                &self.pool,
                key,
                &value,
                now_ms(),
            )
            .await;
        }
        sql::query(
            "INSERT INTO settings(key, value, updated_at_ms) VALUES (?1, ?2, ?3) \
             ON CONFLICT (key) DO UPDATE SET revision = settings.revision + 1, value = excluded.value, \
             updated_at_ms = excluded.updated_at_ms",
        )
        .bind(key)
        .bind(&value)
        .bind(now_ms())
        .execute(&self.pool)
        .await
        .with_context(|| format!("UPSERT SQLite Hub setting {key}"))?;
        Ok(())
    }

    pub(super) async fn compare_and_put_setting(
        &self,
        key: &str,
        expected: Option<&serde_json::Value>,
        value: &serde_json::Value,
    ) -> Result<bool> {
        if !crate::model::settings_keys::is_persisted_setting_key(key) {
            return Err(anyhow::Error::new(UnsupportedSettingKeyError(
                key.to_owned(),
            )));
        }
        if key.starts_with(crate::model::settings_keys::SESSION_FORK_PREFIX) {
            return super::native_conversation_purges::writers::compare_and_put_fork_setting_sqlite(
                &self.pool, key, expected, value, now_ms(),
            )
            .await;
        }
        let result = sql::query(
            "INSERT INTO settings(key, value, updated_at_ms) \
             SELECT ?1, ?2, ?3 WHERE ?4 IS NULL OR EXISTS (SELECT 1 FROM settings WHERE key = ?1) \
             ON CONFLICT (key) DO UPDATE SET revision = settings.revision + 1, value = excluded.value, updated_at_ms = excluded.updated_at_ms \
             WHERE settings.value = ?4",
        )
        .bind(key)
        .bind(value)
        .bind(now_ms())
        .bind(expected)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    pub(super) async fn update_status(&self, session_id: &str, status: Status) -> Result<()> {
        sql::query("UPDATE sessions SET status = ?1, updated_at_ms = ?2 WHERE id = ?3")
            .bind(status_to_str(status))
            .bind(now_ms())
            .bind(session_id)
            .execute(&self.pool)
            .await
            .with_context(|| format!("UPDATE SQLite session status {session_id}"))?;
        Ok(())
    }

    pub(super) async fn update_agent_session_id(
        &self,
        session_id: &str,
        agent_session_id: Option<&str>,
    ) -> Result<()> {
        let now = now_ms();
        let mut tx = sql::immediate(&self.pool, "sessions::update_agent_session_id").await?;
        super::native_conversation_purges::writers::track_agent_session_id_change_sqlite(
            &mut tx,
            session_id,
            agent_session_id,
            now,
        )
        .await?;
        sql::query("UPDATE sessions SET agent_session_id = ?1, updated_at_ms = ?2 WHERE id = ?3")
            .bind(agent_session_id)
            .bind(now)
            .bind(session_id)
            .execute(&mut *tx)
            .await
            .with_context(|| format!("UPDATE SQLite session agent_session_id {session_id}"))?;
        super::session_agents::mirror_sqlite(&mut tx, session_id).await?;
        sql::commit(tx).await?;
        Ok(())
    }

    pub(super) async fn update_config_preferences(
        &self,
        session_id: &str,
        preferences: &serde_json::Value,
    ) -> Result<()> {
        let mut preferences = preferences.clone();
        strip_nul(&mut preferences);
        let mut tx = sql::immediate(&self.pool, "sessions::update_config_preferences").await?;
        sql::query("UPDATE sessions SET config_preferences = ?1, updated_at_ms = ?2 WHERE id = ?3")
            .bind(preferences)
            .bind(now_ms())
            .bind(session_id)
            .execute(&mut *tx)
            .await
            .with_context(|| format!("UPDATE SQLite session config_preferences {session_id}"))?;
        super::session_agents::mirror_sqlite(&mut tx, session_id).await?;
        sql::commit(tx).await?;
        Ok(())
    }

    pub(super) async fn update_title(&self, session_id: &str, title: &str) -> Result<()> {
        sql::query("UPDATE sessions SET title = ?1, updated_at_ms = ?2 WHERE id = ?3")
            .bind(strip_nul_str(title))
            .bind(now_ms())
            .bind(session_id)
            .execute(&self.pool)
            .await
            .with_context(|| format!("UPDATE SQLite session title {session_id}"))?;
        Ok(())
    }

    pub(super) async fn update_cwd(
        &self,
        session_id: &str,
        cwd: &str,
        title: Option<&str>,
    ) -> Result<()> {
        sql::query(
            "UPDATE sessions SET cwd = ?1, title = COALESCE(?2, title), \
             updated_at_ms = ?3 WHERE id = ?4",
        )
        .bind(cwd)
        .bind(title.map(strip_nul_str))
        .bind(now_ms())
        .bind(session_id)
        .execute(&self.pool)
        .await
        .with_context(|| format!("UPDATE SQLite session cwd {session_id}"))?;
        Ok(())
    }

    pub(super) async fn update_mobile_review_state(
        &self,
        session_id: &str,
        value: &serde_json::Value,
    ) -> Result<()> {
        let mut value = value.clone();
        strip_nul(&mut value);
        sql::query(
            "UPDATE sessions SET mobile_review_state = ?1, updated_at_ms = ?2 WHERE id = ?3",
        )
        .bind(&value)
        .bind(now_ms())
        .bind(session_id)
        .execute(&self.pool)
        .await
        .with_context(|| format!("UPDATE SQLite mobile review state {session_id}"))?;
        Ok(())
    }

    async fn prepare_event_images(
        &self,
        rows: &mut [(&Envelope, i64, serde_json::Value)],
        children: &std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
    ) -> Result<crate::artifacts::EventPins> {
        use super::native_conversation_purges::writers::guard_session_child_uuids_sqlite;
        use crate::artifacts::ArtifactStore;

        // Installation is serialized by the artifact locks. Bound queued
        // blocking work too, even if the submitting future is cancelled.
        static STAGING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        if !rows
            .iter()
            .any(|(_, _, value)| ArtifactStore::contains_image(value))
        {
            return Ok(crate::artifacts::EventPins::default());
        }
        let permit = STAGING.acquire().await?;
        let mut read = sql::begin(&self.pool).await?;
        guard_session_child_uuids_sqlite(&mut read, children).await?;
        let mut checked = std::collections::HashSet::new();
        let mut missing = None;
        for (env, seq, payload) in rows.iter() {
            if checked.insert(&env.session_id)
                && sql::query("SELECT id FROM sessions WHERE id = ?1")
                    .bind(&env.session_id)
                    .fetch_optional(&mut *read)
                    .await?
                    .is_none()
            {
                missing = Some((*env, *seq, payload));
                break;
            }
        }
        sql::rollback(read).await?;
        if let Some((env, seq, payload)) = missing {
            // Probe under BEGIN IMMEDIATE after releasing the read snapshot so
            // writer contention waits on busy_timeout and surfaces the real FK
            // error instead of upgrading a deferred read into SQLITE_BUSY/517.
            let mut probe = sql::immediate(&self.pool, "sessions::upsert_event_batch").await?;
            let result =
                super::turn_cache_facts::upsert_event_row_sqlite(&mut probe, env, seq, payload)
                    .await;
            sql::rollback(probe).await?;
            result?;
            anyhow::bail!("missing SQLite event session {}", env.session_id);
        }

        let store = self.artifacts.clone();
        let mut values = rows
            .iter_mut()
            .map(|(_, _, value)| value.take())
            .collect::<Vec<_>>();
        let (values, pins) = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let pins = store.prepare_event_images(&mut values)?;
            Ok::<_, anyhow::Error>((values, pins))
        })
        .await
        .context("stage SQLite event images")??;
        for ((_, _, payload), value) in rows.iter_mut().zip(values) {
            *payload = value;
        }
        Ok(pins)
    }

    async fn write_event_rows(
        transaction: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        mut rows: &[(&Envelope, i64, serde_json::Value)],
    ) -> Result<std::collections::HashSet<(String, u64)>> {
        let mut inserted = std::collections::HashSet::new();
        // Preserve conflict order even across repeated keys and TurnEnds.
        // At most 384 parameters, below even SQLite's legacy limit of 999.
        while let Some((env, seq, payload)) = rows.first() {
            if matches!(env.event, Event::TurnEnd { .. }) {
                if super::turn_cache_facts::upsert_event_row_sqlite(transaction, env, *seq, payload)
                    .await?
                {
                    inserted.insert((env.session_id.clone(), env.seq));
                }
                rows = &rows[1..];
                continue;
            }
            let count = rows
                .iter()
                .take(128)
                .take_while(|(event, _, _)| !matches!(event.event, Event::TurnEnd { .. }))
                .count();
            let (batch, rest) = rows.split_at(count);
            let statement = format!(
                "INSERT INTO events(session_id, seq, payload) VALUES {}(?, ?, ?) \
                 ON CONFLICT(session_id, seq) DO UPDATE SET payload = excluded.payload",
                "(?, ?, ?), ".repeat(count - 1)
            );
            let mut query = sql::query(&statement);
            for (event, sequence, value) in batch {
                query = query.bind(&event.session_id).bind(*sequence).bind(value);
            }
            query
                .execute(&mut **transaction)
                .await
                .context("UPSERT SQLite event rows")?;
            rows = rest;
        }
        Ok(inserted)
    }

    pub(super) async fn upsert_event_batch(
        &self,
        events: &[Envelope],
        highwaters: &HashMap<String, u64>,
        anchors: &[crate::transcript_anchors::AnchorWrite],
        occurrences: &[crate::task_notifications::Occurrence],
    ) -> Result<()> {
        let mut prepared = Vec::with_capacity(events.len());
        for envelope in events {
            let mut payload = crate::persistence::persisted_event_payload(envelope)
                .context("serialize SQLite event")?;
            strip_nul(&mut payload);
            let sequence = i64::try_from(envelope.seq).context("seq i64 overflow")?;
            prepared.push((envelope, sequence, payload));
        }
        let batch_children =
            super::native_conversation_purges::writers::extract_persisted_batch_child_uuids(
                &prepared, anchors,
            );
        // Repeat the purge fence under the writer after the read snapshot
        // used for staging. Keep pins across commit and all rollback paths.
        let _pins = self
            .prepare_event_images(&mut prepared, &batch_children)
            .await?;
        let mut transaction = sql::immediate(&self.pool, "sessions::upsert_event_batch")
            .await
            .context("begin SQLite event batch")?;
        super::native_conversation_purges::writers::guard_session_child_uuids_sqlite(
            &mut transaction,
            &batch_children,
        )
        .await?;
        let newly_inserted_turn_ends = Self::write_event_rows(&mut transaction, &prepared).await?;
        drop(prepared);
        let timestamp = now_ms();
        for (session_id, next_seq) in highwaters {
            let next_seq = i64::try_from(*next_seq).context("next_seq i64 overflow")?;
            sql::query(
                "UPDATE sessions SET next_seq = max(next_seq, ?1), updated_at_ms = ?2 WHERE id = ?3",
            )
            .bind(next_seq)
            .bind(timestamp)
            .bind(session_id)
            .execute(&mut *transaction)
            .await
            .with_context(|| format!("UPDATE SQLite next_seq for {session_id}"))?;
        }
        for anchor in anchors {
            let sql = if anchor.rebase {
                "INSERT INTO transcript_anchors(session_id, anchor_key, seq, created_at_ms, agent_no) \
                 VALUES (?1, ?2, ?3, ?4, COALESCE((SELECT agent_no FROM session_agents WHERE session_id=?1 AND state='active'),1)) ON CONFLICT(session_id, anchor_key) DO UPDATE SET \
                 seq = max(transcript_anchors.seq, excluded.seq), created_at_ms = excluded.created_at_ms"
            } else {
                "INSERT INTO transcript_anchors(session_id, anchor_key, seq, created_at_ms, agent_no) \
                 VALUES (?1, ?2, ?3, ?4, COALESCE((SELECT agent_no FROM session_agents WHERE session_id=?1 AND state='active'),1)) ON CONFLICT(session_id, anchor_key) DO NOTHING"
            };
            sql::query(sql)
                .bind(&anchor.session_id)
                .bind(&anchor.key)
                .bind(i64::try_from(anchor.seq).context("anchor seq i64 overflow")?)
                .bind(timestamp)
                .execute(&mut *transaction)
                .await
                .with_context(|| {
                    format!("INSERT SQLite anchor {}/{}", anchor.session_id, anchor.key)
                })?;
        }
        for occurrence in occurrences {
            sql::query(super::task_notifications::INSERT_INTENT)
                .bind(&occurrence.dedupe_key)
                .bind(occurrence.category.code())
                .bind(&occurrence.destination)
                .bind(&occurrence.marker)
                .bind(timestamp.saturating_add(occurrence.category.delay_ms()))
                .bind(timestamp.saturating_add(occurrence.category.ttl_ms()))
                .bind(timestamp)
                .bind(&occurrence.session_id)
                .execute(&mut *transaction)
                .await
                .context("INSERT SQLite notification intent")?;
        }
        super::managed_calls::project_events_sqlite(&mut transaction, events, now_ms()).await?;
        super::turn_cache_facts::project_events_sqlite(
            &mut transaction,
            events,
            &newly_inserted_turn_ends,
            timestamp,
        )
        .await?;
        sql::commit(transaction)
            .await
            .context("commit SQLite event batch")?;
        Ok(())
    }

    pub(super) fn artifact_path(&self, name: &str) -> Option<std::path::PathBuf> {
        self.artifacts.path(name)
    }

    pub(super) async fn update_pending(
        &self,
        session_id: &str,
        queue: &[QueuedMessage],
        drafts: &[QueuedMessage],
    ) -> Result<()> {
        let mut queue_json = serde_json::to_value(queue).context("serialize SQLite queue")?;
        let mut drafts_json = serde_json::to_value(drafts).context("serialize SQLite drafts")?;
        strip_nul(&mut queue_json);
        strip_nul(&mut drafts_json);
        sql::query("UPDATE sessions SET queue = ?1, drafts = ?2, updated_at_ms = ?3 WHERE id = ?4")
            .bind(&queue_json)
            .bind(&drafts_json)
            .bind(now_ms())
            .bind(session_id)
            .execute(&self.pool)
            .await
            .with_context(|| format!("UPDATE SQLite session pending {session_id}"))?;
        Ok(())
    }

    pub(super) async fn delete_wakeup(&self, session_id: &str) -> Result<()> {
        sql::query("DELETE FROM scheduled_wakeups WHERE session_id = ?1")
            .bind(session_id)
            .execute(&self.pool)
            .await
            .with_context(|| format!("DELETE SQLite wakeup {session_id}"))?;
        Ok(())
    }

    pub(super) async fn load_wakeups(&self) -> Result<Vec<(String, i64, String)>> {
        sql::query_as("SELECT session_id, fire_at_ms, prompt FROM scheduled_wakeups")
            .fetch_all(&self.pool)
            .await
            .context("SELECT SQLite scheduled_wakeups")
    }

    pub(super) async fn update_session_order(&self, order: &[String]) -> Result<()> {
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("begin SQLite session-order transaction")?;
        let timestamp = now_ms();
        for (index, id) in order.iter().enumerate() {
            let position = i64::try_from(index).unwrap_or(i64::MAX);
            sqlite_observe::query_origin("sessions::update_session_order", sql::query(
                "UPDATE sessions SET position = ?1, updated_at_ms = ?2                  WHERE id = ?3 AND (position IS NULL OR position != ?1)",
            )
                .bind(position)
                .bind(timestamp)
                .bind(id)
                .execute(&mut *transaction))
                .await
                .with_context(|| format!("UPDATE SQLite position for {id}"))?;
        }
        sql::commit(transaction)
            .await
            .context("commit SQLite session order")?;
        Ok(())
    }

    pub(super) async fn load_session_folders(&self) -> Result<Vec<SessionFolder>> {
        let rows: Vec<SessionFolderRow> = sql::query_as(
            "SELECT id, owner_user_id, name, parent_id, project, position, defaults_json, trashed_at_ms \
             FROM session_folders ORDER BY position ASC, created_at_ms ASC, id ASC",
        )
        .fetch_all(&self.pool)
        .await
        .context("SELECT SQLite session_folders")?;
        rows.into_iter()
            .map(SessionFolderRow::into_folder)
            .collect()
    }

    pub(super) async fn replace_session_folders(
        &self,
        owner_user_id: Option<&str>,
        folders: &[SessionFolder],
    ) -> Result<()> {
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("begin SQLite session-folders transaction")?;
        // Obtain SQLite's write reservation before reading the folder snapshot.
        sqlite_observe::query_origin(
            "sessions::replace_session_folders",
            sql::query("UPDATE draft_document_owners SET revision=revision WHERE 0")
                .execute(&mut *transaction),
        )
        .await?;
        super::workspace_documents::reparent_workspace_documents!(
            transaction,
            owner_user_id,
            folders
        );
        let timestamp = now_ms();
        // `IS` compares NULL owners as equal, unlike `=`.
        let existing: std::collections::HashMap<String, String> =
            sql::query_as::<_, (String, String)>(
                "SELECT id, defaults_json FROM session_folders WHERE owner_user_id IS ?1",
            )
            .bind(owner_user_id)
            .fetch_all(&mut *transaction)
            .await
            .context("SELECT SQLite session_folders ids")?
            .into_iter()
            .collect();
        for stale in existing
            .keys()
            .filter(|id| !folders.iter().any(|folder| &folder.id == *id))
        {
            sql::query("DELETE FROM session_folders WHERE id = ?1")
                .bind(stale)
                .execute(&mut *transaction)
                .await
                .with_context(|| format!("DELETE SQLite session_folder {stale}"))?;
        }
        for folder in folders {
            sql::query(
                "INSERT INTO session_folders \
                 (id, owner_user_id, name, parent_id, project, position, created_at_ms, updated_at_ms, defaults_json, trashed_at_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?9) \
                 ON CONFLICT (id) DO UPDATE SET owner_user_id = excluded.owner_user_id, \
                 name = excluded.name, parent_id = excluded.parent_id, \
                 project = excluded.project, position = excluded.position, \
                 defaults_json = excluded.defaults_json, trashed_at_ms = excluded.trashed_at_ms, \
                 updated_at_ms = excluded.updated_at_ms",
            )
            .bind(&folder.id)
            .bind(folder.owner_user_id.as_deref())
            .bind(&folder.name)
            .bind(folder.parent.as_deref())
            .bind(folder.project.as_deref())
            .bind(folder.position)
            .bind(timestamp)
            .bind(crate::session_folders::defaults::stored_json(&folder.defaults, existing.get(&folder.id).map(String::as_str))?)
            .bind(folder.trashed_at_ms)
            .execute(&mut *transaction)
            .await
            .with_context(|| format!("UPSERT SQLite session_folder {}", folder.id))?;
        }
        sql::commit(transaction)
            .await
            .context("commit SQLite session folders")?;
        Ok(())
    }

    pub(super) async fn update_session_placement(
        &self,
        placements: &[(String, Option<String>)],
    ) -> Result<()> {
        let mut transaction = sql::begin(&self.pool)
            .await
            .context("begin SQLite session-placement transaction")?;
        let timestamp = now_ms();
        for (session_id, folder_id) in placements {
            sqlite_observe::query_origin(
                "sessions::update_session_placement",
                sql::query("UPDATE sessions SET folder_id = ?1, updated_at_ms = ?2 WHERE id = ?3")
                    .bind(folder_id.as_deref())
                    .bind(timestamp)
                    .bind(session_id)
                    .execute(&mut *transaction),
            )
            .await
            .with_context(|| format!("UPDATE SQLite folder_id for {session_id}"))?;
        }
        sql::commit(transaction)
            .await
            .context("commit SQLite session placement")?;
        Ok(())
    }

    pub(super) async fn delete_session(&self, session_id: &str) -> Result<()> {
        let now = now_ms();
        let mut tx = sql::immediate(&self.pool, "sessions::delete_session").await?;
        super::session_lineage::seal_lineage_on_delete_sqlite(&mut tx, session_id, now).await?;
        super::preferences::session_supervisor::remove_session_opt_in_sqlite(&mut tx, session_id)
            .await?;
        sql::query(
            "UPDATE sessions SET deleted_at_ms = ?2 WHERE id = ?1 AND deleted_at_ms IS NULL",
        )
        .bind(session_id)
        .bind(now)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("soft-delete SQLite session {session_id}"))?;
        sql::commit(tx).await?;
        Ok(())
    }

    pub(super) async fn unfinished_plugin_uninstalls(&self) -> Result<Vec<(String, String)>> {
        sql::query_as(
            "SELECT DISTINCT machine_id, plugin_id FROM plugin_uninstall_operations \
             WHERE phase NOT IN ('completed', 'compensated', 'aborted')",
        )
        .fetch_all(&self.pool)
        .await
        .context("list unfinished SQLite Plugin uninstalls")
    }

    pub(super) async fn deleted_session_generations(
        &self,
    ) -> Result<Vec<(String, String, String)>> {
        sql::query_as(
            "SELECT DISTINCT machine_id, provider, provider_generation_digest FROM sessions \
             WHERE provider_generation_digest <> '' \
             UNION SELECT s.machine_id, a.provider, a.provider_generation_digest \
             FROM session_agents a JOIN sessions s ON s.id=a.session_id \
             WHERE a.provider_generation_digest <> ''",
        )
        .fetch_all(&self.pool)
        .await
        .context("list unpurged SQLite session agent generations")
    }

    /// Releases named accounts signed in under. A compatible later release uses
    /// them for verification, so the Catalog must keep their signed manifests.
    pub(super) async fn native_login_generation_digests(&self) -> Result<Vec<String>> {
        sql::query_scalar(
            "SELECT DISTINCT json_extract(value, '$.native_completion.profile.generation_digest') \
             FROM provider_login_operations \
             WHERE json_extract(value, '$.native_completion.profile.generation_digest') IS NOT NULL",
        )
        .fetch_all(&self.pool)
        .await
        .context("list SQLite native login generations")
    }

    pub(super) async fn plugin_install_generation_digests(&self) -> Result<Vec<String>> {
        sql::query_scalar(
            "SELECT DISTINCT json_extract(intent, '$.generation_digest') \
             FROM plugin_install_operations AS operation \
             WHERE json_extract(intent, '$.generation_digest') IS NOT NULL \
             AND (operation.phase NOT IN ('completed', 'aborted') \
                  OR operation.created_at_ms = ( \
                      SELECT max(latest.created_at_ms) FROM plugin_install_operations AS latest \
                      WHERE latest.machine_id = operation.machine_id \
                      AND latest.plugin_id = operation.plugin_id))",
        )
        .fetch_all(&self.pool)
        .await
        .context("list targeted SQLite Plugin generations")
    }

    /// Return free pages to the filesystem in bounded steps. Each step is its
    /// own write transaction, so Hub writers interleave with it instead of
    /// waiting behind one long VACUUM. Reports the bytes handed back; a
    /// database still in the default vacuum mode reports zero.
    pub(super) async fn reclaim_free_pages(&self) -> Result<u64> {
        // 8 MiB per step at the default page size, at most 512 MiB per sweep,
        // and enough free pages kept for the next inserts.
        const STEP_PAGES: i64 = 2048;
        const MAX_STEPS: usize = 64;
        const KEEP_FREE_PAGES: i64 = 1024;
        let mode: i64 = sql::query_scalar("PRAGMA auto_vacuum")
            .fetch_one(&self.pool)
            .await
            .context("read SQLite auto_vacuum mode")?;
        if mode != 2 {
            return Ok(0);
        }
        let page_size: i64 = sql::query_scalar("PRAGMA page_size")
            .fetch_one(&self.pool)
            .await
            .context("read SQLite page size")?;
        let mut reclaimed_pages = 0_i64;
        for _ in 0..MAX_STEPS {
            let free: i64 = sql::query_scalar("PRAGMA freelist_count")
                .fetch_one(&self.pool)
                .await
                .context("read SQLite freelist")?;
            if free <= KEEP_FREE_PAGES {
                break;
            }
            let step = (free - KEEP_FREE_PAGES).min(STEP_PAGES);
            sql::query(&format!("PRAGMA incremental_vacuum({step})"))
                .execute(&self.pool)
                .await
                .context("SQLite incremental vacuum")?;
            let after: i64 = sql::query_scalar("PRAGMA freelist_count")
                .fetch_one(&self.pool)
                .await
                .context("read SQLite freelist")?;
            if after >= free {
                break;
            }
            reclaimed_pages = reclaimed_pages.saturating_add(free - after);
        }
        Ok(u64::try_from(reclaimed_pages.saturating_mul(page_size)).unwrap_or(0))
    }

    pub(super) async fn upsert_runtime_incident(
        &self,
        incident: &RuntimeIncidentWrite,
    ) -> Result<()> {
        let mut detail = incident.detail.clone();
        strip_nul(&mut detail);
        let id = strip_nul_str(&incident.id);
        let mut connection = sql::acquire(&self.pool)
            .await
            .context("acquire SQLite incident connection")?;
        let mut transaction = sql::immediate_conn(&mut connection, "runtime_incidents::upsert")
            .await
            .context("begin SQLite incident transaction")?;
        let existing = sql::query_scalar::<_, serde_json::Value>(
            "SELECT detail FROM runtime_incidents WHERE id = ?1",
        )
        .bind(id.as_ref())
        .fetch_optional(&mut *transaction)
        .await
        .context("load existing SQLite incident detail")?;
        let detail = merge_jsonb_values(existing, detail);
        let timestamp = now_ms();
        sql::query(
            "INSERT INTO runtime_incidents (id, occurred_at_ms, source, classification, severity, \
             state, summary, fingerprint, session_id, client_id, machine_id, trace_id, build, \
             evidence_start_ms, evidence_end_ms, detail) VALUES ( \
             ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, \
             COALESCE(?11, (SELECT machine_id FROM sessions WHERE id = ?9)), \
             ?12, ?13, ?14, ?15, ?16) \
             ON CONFLICT (id) DO UPDATE SET updated_at_ms = ?17, \
             evidence_end_ms = max(runtime_incidents.evidence_end_ms, excluded.evidence_end_ms), \
             detail = excluded.detail",
        )
        .bind(id.as_ref())
        .bind(incident.occurred_at_ms)
        .bind(strip_nul_str(&incident.source).as_ref())
        .bind(strip_nul_str(&incident.classification).as_ref())
        .bind(strip_nul_str(&incident.severity).as_ref())
        .bind(strip_nul_str(&incident.state).as_ref())
        .bind(strip_nul_str(&incident.summary).as_ref())
        .bind(strip_nul_str(&incident.fingerprint).as_ref())
        .bind(incident.session_id.as_deref())
        .bind(incident.client_id.as_deref())
        .bind(incident.machine_id.as_deref())
        .bind(incident.trace_id.as_deref())
        .bind(incident.build.as_deref())
        .bind(incident.evidence_start_ms)
        .bind(incident.evidence_end_ms)
        .bind(detail)
        .bind(timestamp)
        .execute(&mut *transaction)
        .await
        .context("UPSERT SQLite runtime incident")?;
        sql::commit(transaction)
            .await
            .context("commit SQLite runtime incident")?;
        Ok(())
    }

    pub(super) async fn recover_runtime_incident(
        &self,
        session_id: &str,
        recovered_at_ms: i64,
        outcome: &str,
    ) -> Result<u64> {
        let result = sql::query(
            "UPDATE runtime_incidents SET state = 'recovered', recovered_at_ms = ?2, \
             recovery_outcome = ?3, updated_at_ms = ?4 WHERE session_id = ?1 \
             AND source = 'controller' AND state = 'active'",
        )
        .bind(session_id)
        .bind(recovered_at_ms)
        .bind(outcome)
        .bind(now_ms())
        .execute(&self.pool)
        .await
        .with_context(|| format!("recover SQLite runtime incident for {session_id}"))?;
        Ok(result.rows_affected())
    }

    pub(super) async fn runtime_incidents(&self, limit: i64) -> Result<Vec<RuntimeIncident>> {
        sql::query_as(
            "SELECT id, occurred_at_ms, updated_at_ms, source, classification, severity, state, \
             summary, fingerprint, session_id, client_id, machine_id, trace_id, build, \
             evidence_start_ms, evidence_end_ms, detail, recovered_at_ms, recovery_outcome \
             FROM runtime_incidents ORDER BY occurred_at_ms DESC LIMIT ?1",
        )
        .bind(limit.clamp(1, 500))
        .fetch_all(&self.pool)
        .await
        .context("SELECT SQLite runtime incidents")
    }

    pub(super) async fn storage_metrics(&self) -> Result<(i64, i64, i64)> {
        let page_count: i64 = sql::query_scalar("PRAGMA page_count")
            .fetch_one(&self.pool)
            .await
            .context("read SQLite page count")?;
        let page_size: i64 = sql::query_scalar("PRAGMA page_size")
            .fetch_one(&self.pool)
            .await
            .context("read SQLite page size")?;
        let mut database_bytes = page_count.saturating_mul(page_size);
        if let Some(path) = &self.database_path {
            let wal = path.with_file_name(format!(
                "{}-wal",
                path.file_name().unwrap_or_default().to_string_lossy()
            ));
            if let Ok(metadata) = std::fs::metadata(wal) {
                database_bytes = database_bytes
                    .saturating_add(i64::try_from(metadata.len()).unwrap_or(i64::MAX));
            }
        }
        let (events, deleted): (i64, i64) = sql::query_as(
            "SELECT (SELECT count(*) FROM events), \
             (SELECT count(*) FROM sessions WHERE deleted_at_ms IS NOT NULL)",
        )
        .fetch_one(&self.pool)
        .await
        .context("read SQLite storage metrics")?;
        Ok((database_bytes, events, deleted))
    }
}

impl SqliteStorage {
    #[allow(clippy::too_many_lines)]
    pub(super) async fn diagnostic_logs(
        &self,
        filter: &DiagnosticLogFilter,
    ) -> Result<Vec<DiagnosticLogSummary>> {
        let incidents: Vec<RuntimeIncidentWithProvider> = sql::query_as(
            "SELECT incident.id, incident.occurred_at_ms, incident.updated_at_ms, \
             incident.source, incident.classification, incident.severity, incident.state, \
             incident.summary, incident.fingerprint, incident.session_id, incident.client_id, \
             incident.machine_id, incident.trace_id, incident.build, incident.evidence_start_ms, \
             incident.evidence_end_ms, incident.detail, incident.recovered_at_ms, \
             incident.recovery_outcome, session.provider \
             FROM runtime_incidents incident LEFT JOIN sessions session \
             ON session.id = incident.session_id \
             WHERE incident.occurred_at_ms >= ?1 AND incident.occurred_at_ms <= ?2",
        )
        .bind(filter.since_ms)
        .bind(filter.until_ms)
        .fetch_all(&self.pool)
        .await
        .context("load SQLite runtime diagnostics")?;
        let mut summaries = incidents
            .into_iter()
            .map(RuntimeIncidentWithProvider::into_parts)
            .map(|(incident, provider)| {
                let agent = provider.as_deref().and_then(|provider| {
                    crate::plugin_runtime_args::adapter_slot_for_provider(provider)
                        .map(str::to_owned)
                });
                DiagnosticLogSummary {
                    id: format!("runtime:{}", incident.id),
                    occurred_at_ms: incident.occurred_at_ms,
                    kind: "session_error".to_owned(),
                    severity: incident.severity,
                    state: incident.state,
                    title: diagnostic_title(&incident.classification),
                    summary: incident.summary,
                    session_ref: incident.session_id,
                    provider,
                    agent,
                    model: None,
                    classification: Some(incident.classification),
                }
            })
            .collect::<Vec<_>>();

        let provider_records = load_diagnostic_provider_usage_records(
            &self.pool,
            filter.since_ms.saturating_sub(30 * 60 * 1_000),
            filter.until_ms,
        )
        .await?;
        let mut previous = std::collections::HashMap::<
            (String, String, String, String),
            ProviderUsageRecord,
        >::new();
        for record in &provider_records {
            let key = provider_record_session_key(record).map(|key| {
                (
                    key.0.to_owned(),
                    key.1.to_owned(),
                    key.2.to_owned(),
                    key.3.to_owned(),
                )
            });
            if record.occurred_at_ms >= filter.since_ms {
                if record.request_purpose == "interactive" && record.status >= 400 {
                    summaries.push(DiagnosticLogSummary {
                        id: format!(
                            "provider:{}:{}:{}",
                            record.machine_id, record.producer_id, record.sequence
                        ),
                        occurred_at_ms: record.occurred_at_ms,
                        kind: "provider_error".to_owned(),
                        severity: provider_error_severity(record.status).to_owned(),
                        state: "failed".to_owned(),
                        title: diagnostic_http_title(record.status),
                        summary: provider_error_summary(record),
                        session_ref: record.session_fingerprint.clone(),
                        provider: Some(record.provider.clone()),
                        agent: Some(record.agent.clone()),
                        model: Some(record.billing_model().to_owned())
                            .filter(|value| !value.is_empty()),
                        classification: Some(
                            provider_error_classification(record.status).to_owned(),
                        ),
                    });
                }
                if record.request_purpose == "cache_keepalive" {
                    summaries.push(DiagnosticLogSummary {
                        id: format!(
                            "keepalive:{}:{}:{}",
                            record.machine_id, record.producer_id, record.sequence
                        ),
                        occurred_at_ms: record.occurred_at_ms,
                        kind: "cache_anomaly".to_owned(),
                        severity: keepalive_severity(record).to_owned(),
                        state: keepalive_state(&record.cache_keepalive_outcome).to_owned(),
                        title: diagnostic_keepalive_title(&record.cache_keepalive_outcome)
                            .to_owned(),
                        summary: keepalive_summary(record),
                        session_ref: record.session_fingerprint.clone(),
                        provider: Some(record.provider.clone()),
                        agent: Some(record.agent.clone()),
                        model: Some(record.billing_model().to_owned())
                            .filter(|value| !value.is_empty()),
                        classification: Some(format!(
                            "cache_keepalive_{}",
                            record.cache_keepalive_outcome
                        )),
                    });
                }
                if let Some(key) = &key
                    && let Some(prior) = previous.get(key)
                    && diagnostic_cache_transition(record, prior)
                {
                    let intervening_error = provider_records.iter().any(|candidate| {
                        candidate.machine_id == record.machine_id
                            && candidate.producer_id == record.producer_id
                            && candidate.account_fingerprint == record.account_fingerprint
                            && candidate.agent == record.agent
                            && candidate.session_fingerprint == record.session_fingerprint
                            && candidate.request_purpose == "interactive"
                            && candidate.occurred_at_ms > prior.occurred_at_ms
                            && candidate.occurred_at_ms < record.occurred_at_ms
                            && candidate.status >= 400
                    });
                    let cause = diagnostic_cache_cause(record, prior, intervening_error);
                    summaries.push(DiagnosticLogSummary {
                        id: format!(
                            "cache:{}:{}:{}",
                            record.machine_id, record.producer_id, record.sequence
                        ),
                        occurred_at_ms: record.occurred_at_ms,
                        kind: "cache_anomaly".to_owned(),
                        severity: "warning".to_owned(),
                        state: "observed".to_owned(),
                        title: cache_transition_title(cause).to_owned(),
                        summary: diagnostic_cache_summary(record, prior),
                        session_ref: record.session_fingerprint.clone(),
                        provider: Some(record.provider.clone()),
                        agent: Some(record.agent.clone()),
                        model: Some(record.billing_model().to_owned())
                            .filter(|value| !value.is_empty()),
                        classification: Some(cause.to_owned()),
                    });
                }
            }
            if diagnostic_lineage_eligible(record)
                && let Some(key) = key
            {
                previous.insert(key, record.clone());
            }
        }

        let action_logs = self.service_action_logs().await?;
        summaries.extend(
            action_logs
                .into_iter()
                .filter(|log| (filter.since_ms..=filter.until_ms).contains(&log.created_at_ms))
                .map(|log| DiagnosticLogSummary {
                    id: format!("automation:{}", log.id),
                    occurred_at_ms: log.created_at_ms,
                    kind: "automation".to_owned(),
                    severity: match log.status.as_str() {
                        "failed" => "error",
                        "retrying" | "unknown" => "warning",
                        _ => "info",
                    }
                    .to_owned(),
                    state: log.status,
                    title: format!(
                        "{} {}",
                        diagnostic_title(&log.provider),
                        log.action.replace('_', " ")
                    ),
                    summary: log.message,
                    session_ref: None,
                    provider: Some(log.provider.clone()),
                    agent: crate::plugin_runtime_args::adapter_slot_for_provider(&log.provider)
                        .map(str::to_owned),
                    model: None,
                    classification: Some("provider_automation".to_owned()),
                }),
        );
        summaries.retain(|summary| matches_diagnostic_filter(summary, filter));
        summaries.sort_by(|left, right| {
            right
                .occurred_at_ms
                .cmp(&left.occurred_at_ms)
                .then_with(|| right.id.cmp(&left.id))
        });
        summaries.truncate(usize::try_from(filter.limit.clamp(1, 100)).unwrap_or(100) + 1);
        Ok(summaries)
    }

    #[allow(clippy::too_many_lines)]
    pub(super) async fn diagnostic_log_detail(
        &self,
        id: &str,
    ) -> Result<Option<DiagnosticLogDetail>> {
        if let Some(incident_id) = id.strip_prefix("runtime:") {
            let incident: Option<RuntimeIncident> = sql::query_as(
                "SELECT id, occurred_at_ms, updated_at_ms, source, classification, severity, \
                 state, summary, fingerprint, session_id, client_id, machine_id, trace_id, build, \
                 evidence_start_ms, evidence_end_ms, detail, recovered_at_ms, recovery_outcome \
                 FROM runtime_incidents WHERE id = ?1",
            )
            .bind(incident_id)
            .fetch_optional(&self.pool)
            .await
            .context("load SQLite runtime diagnostic detail")?;
            return Ok(incident.map(|incident| runtime_diagnostic_detail(id, incident)));
        }
        if let Some(action_id) = id.strip_prefix("automation:") {
            let Ok(action_id) = action_id.parse::<i64>() else {
                return Ok(None);
            };
            let row = sql::query_as::<
                _,
                (
                    String,
                    String,
                    String,
                    String,
                    String,
                    String,
                    Option<String>,
                    Option<String>,
                    i64,
                ),
            >(
                "SELECT provider, action, trigger, status, phase, message, credit_id, \
                 idempotency_suffix, created_at_ms FROM provider_action_logs WHERE id = ?1 AND provider NOT LIKE 'account-%'",
            )
            .bind(action_id)
            .fetch_optional(&self.pool)
            .await
            .context("load SQLite automation diagnostic detail")?;
            let Some((provider, action, trigger, status, phase, message, credit_id, key, at)) = row
            else {
                return Ok(None);
            };
            let mut fields = vec![
                diagnostic_field("Log ID", id, true),
                diagnostic_field("Provider", provider.clone(), false),
                diagnostic_field("Action", action.clone(), false),
                diagnostic_field("Trigger", trigger, false),
                diagnostic_field("Status", status, false),
                diagnostic_field("Phase", phase, false),
            ];
            optional_diagnostic_field(&mut fields, "Credit ID", credit_id, true);
            optional_diagnostic_field(&mut fields, "Idempotency suffix", key, true);
            return Ok(Some(DiagnosticLogDetail {
                id: id.to_owned(),
                kind: "automation".to_owned(),
                occurred_at_ms: at,
                title: format!(
                    "{} {}",
                    diagnostic_title(&provider),
                    action.replace('_', " ")
                ),
                summary: message,
                sections: vec![DiagnosticLogSection {
                    title: "Automation".to_owned(),
                    fields,
                }],
                evidence: None,
            }));
        }
        let (kind, prefix) = if id.starts_with("provider:") {
            ("provider_error", "provider:")
        } else if id.starts_with("cache:") {
            ("cache_anomaly", "cache:")
        } else if id.starts_with("keepalive:") {
            ("cache_keepalive", "keepalive:")
        } else {
            return Ok(None);
        };
        let Some((machine_id, producer_id, sequence)) = parse_provider_diagnostic_id(id, prefix)
        else {
            return Ok(None);
        };
        let query = format!(
            "SELECT {PROVIDER_USAGE_COLUMNS} FROM provider_usage_events \
             WHERE machine_id = ?1 AND producer_id = ?2 AND sequence = ?3"
        );
        let record: Option<ProviderUsageRecord> = sql::query_as(&query)
            .bind(machine_id)
            .bind(producer_id)
            .bind(sequence)
            .fetch_optional(&self.pool)
            .await
            .context("load SQLite provider diagnostic detail")?;
        let Some(record) = record else {
            return Ok(None);
        };
        let previous_query = format!(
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
        let previous: Option<ProviderUsageRecord> = sql::query_as(&previous_query)
            .bind(machine_id)
            .bind(producer_id)
            .bind(&record.account_fingerprint)
            .bind(&record.agent)
            .bind(&record.session_fingerprint)
            .bind(record.occurred_at_ms)
            .bind(record.sequence)
            .fetch_optional(&self.pool)
            .await
            .context("load previous SQLite provider diagnostic event")?;
        let intervening_provider_errors = if let Some(previous) = &previous {
            sql::query_scalar::<_, i64>(
                "SELECT count(*) FROM provider_usage_events WHERE machine_id = ?1 \
                 AND producer_id = ?2 AND account_fingerprint = ?3 AND agent = ?4 \
                 AND session_fingerprint IS ?5 AND request_purpose = 'interactive' \
                 AND occurred_at_ms > ?6 AND occurred_at_ms < ?7 AND status >= 400",
            )
            .bind(machine_id)
            .bind(producer_id)
            .bind(&record.account_fingerprint)
            .bind(&record.agent)
            .bind(&record.session_fingerprint)
            .bind(previous.occurred_at_ms)
            .bind(record.occurred_at_ms)
            .fetch_one(&self.pool)
            .await
            .context("count intervening SQLite provider errors")?
        } else {
            0
        };
        Ok(provider_diagnostic_detail(
            id,
            kind,
            &record,
            previous.as_ref(),
            intervening_provider_errors,
        ))
    }

    pub(super) async fn ingest_provider_usage(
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

    pub(super) async fn provider_usage_summary(
        &self,
        provider: &str,
        days: i32,
        retention_days: i32,
    ) -> Result<serde_json::Value> {
        let timestamp = now_ms();
        let from_ms = timestamp.saturating_sub(i64::from(days).saturating_mul(86_400_000));
        let records =
            load_provider_usage_records(&self.pool, provider, from_ms, timestamp, None, None)
                .await?;
        let breakdown = usage_breakdown(&records);
        let last_day_records = load_provider_usage_records(
            &self.pool,
            provider,
            timestamp.saturating_sub(86_400_000),
            timestamp,
            None,
            None,
        )
        .await?;
        let last_24_hours = usage_breakdown(&last_day_records);
        let daily = daily_usage(&records);
        let producers = recent_provider_usage_coverage(&self.pool, provider, from_ms).await?;
        let retention_from =
            timestamp.saturating_sub(i64::from(retention_days).saturating_mul(86_400_000));
        let available_agents = load_provider_usage_records(
            &self.pool,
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

    pub(super) async fn provider_usage_activity(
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
        let records =
            load_provider_usage_records(&self.pool, provider, from_ms, to_ms, agent, model_family)
                .await?;
        let breakdown = usage_breakdown(&records);
        let timeline = timeline_usage(&records, bucket)?;
        let lineage_records = load_provider_usage_records(
            &self.pool,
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
        let producers = provider_usage_coverage(&self.pool, provider, &records, agent).await?;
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

    pub(super) async fn purge_provider_usage(&self, retention_days: i32) -> Result<u64> {
        let cutoff = now_ms().saturating_sub(i64::from(retention_days) * 86_400_000);
        let result = sql::query("DELETE FROM provider_usage_events WHERE received_at_ms < ?1")
            .bind(cutoff)
            .execute(&self.pool)
            .await
            .context("purge SQLite provider usage ledger")?;
        Ok(result.rows_affected())
    }
}

#[cfg(test)]
mod baseline_compatibility_tests {
    use super::*;

    #[tokio::test]
    async fn complete_legacy_ledger_is_marked_without_reapplying_schema() {
        let root = std::env::temp_dir().join(format!(
            "cowboy-sqlite-baseline-compat-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let storage = SqliteStorage::connect("sqlite::memory:", root.join("artifacts"))
            .await
            .unwrap();
        storage.migrate().await.unwrap();

        sql::query("DELETE FROM _sqlx_migrations WHERE version = ?1")
            .bind(crate::migration_compat::SQLITE_BASELINE_VERSION)
            .execute(&storage.pool)
            .await
            .unwrap();
        let machines_before: i64 = sql::query_scalar("SELECT count(*) FROM machines")
            .fetch_one(&storage.pool)
            .await
            .unwrap();

        storage.migrate().await.unwrap();

        let versions: Vec<i64> =
            sql::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
                .fetch_all(&storage.pool)
                .await
                .unwrap();
        let expected_versions = (1_i64..crate::migration_compat::SQLITE_BASELINE_VERSION)
            .chain(SQLITE_MIGRATIONS.iter().map(|migration| migration.version))
            .collect::<Vec<_>>();
        assert_eq!(versions, expected_versions);
        let machines_after: i64 = sql::query_scalar("SELECT count(*) FROM machines")
            .fetch_one(&storage.pool)
            .await
            .unwrap();
        assert_eq!(machines_after, machines_before);
        let _ = std::fs::remove_dir_all(root);
    }
}

#[cfg(test)]
mod event_batch_tests {
    use super::*;
    use crate::store::fixtures::{SqliteWriteLatch, session};
    use crate::task_notifications::Occurrence;
    use crate::transcript_anchors::AnchorWrite;
    use serde_json::json;

    const ACCOUNT: &str = "975f85ed-fc49-4315-8932-2561d60ab956";
    const CHILD: &str = "cab9694d-99bf-457d-8e16-a3b9ad5a9ce7";

    async fn database() -> Result<(tempfile::TempDir, SqliteStorage)> {
        let dir = tempfile::tempdir()?;
        let db = SqliteStorage::connect("sqlite::memory:", dir.path().join("images")).await?;
        db.migrate().await?;
        sql::query("INSERT INTO users(id,username,password_algo,password_hash) VALUES ('u','u','test','test')")
            .execute(&db.pool).await?;
        let mut meta = session("s");
        meta.provider = "antigravity".into();
        meta.provider_account_id = ACCOUNT.parse().unwrap();
        meta.owner_user_id = Some("u".into());
        db.insert_session(&meta).await?;
        Ok((dir, db))
    }

    fn update(seq: u64, update: serde_json::Value) -> Envelope {
        Envelope {
            session_id: "s".into(),
            seq,
            cmid: Some("message".into()),
            event: Event::Update { update },
        }
    }

    fn image() -> Envelope {
        update(
            2,
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"image","data":"A".repeat(65_536)}}),
        )
    }

    fn anchor(seq: u64, rebase: bool) -> AnchorWrite {
        AnchorWrite {
            session_id: "s".into(),
            key: "key".into(),
            seq,
            rebase,
        }
    }

    #[tokio::test]
    async fn upsert_event_rows_preserve_order_and_projections() -> Result<()> {
        let (dir, db) = database().await?;
        let mut events: Vec<_> = (1..=130)
            .map(|seq| {
                update(
                    seq,
                    json!({
                        "sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": format!("row\0{seq}")}
                    }),
                )
            })
            .collect();
        events.push(image());
        events.push(update(
            3,
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "t",
                "rawInput": {"body": "x".repeat(65_536)}
            }),
        ));
        for seq in [130, 131, 131] {
            events.push(Envelope {
                session_id: "s".into(),
                seq,
                cmid: None,
                event: Event::TurnEnd {
                    stop_reason: "EndTurn".into(),
                    usage: None,
                },
            });
        }
        events.push(update(
            1,
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"last"}}),
        ));
        let mut expected = std::collections::BTreeMap::new();
        let reference = crate::artifacts::ArtifactStore::new(dir.path().join("reference"))?;
        for event in &events {
            let mut payload = crate::persistence::persisted_event_payload(event)?;
            strip_nul(&mut payload);
            reference.externalize_images(&mut payload)?;
            expected.insert(i64::try_from(event.seq)?, serde_json::to_string(&payload)?);
        }
        let anchors = [
            anchor(5, false),
            anchor(9, false),
            anchor(7, true),
            anchor(4, true),
        ];
        let intent = Occurrence::permission("s", 8);
        for next in [132, 12] {
            db.upsert_event_batch(
                &events,
                &HashMap::from([("s".into(), next)]),
                &anchors,
                std::slice::from_ref(&intent),
            )
            .await?;
        }
        let actual: Vec<(i64, String)> =
            sql::query_as("SELECT seq,payload FROM events ORDER BY seq")
                .fetch_all(&db.pool)
                .await?;
        assert_eq!(actual, expected.into_iter().collect::<Vec<_>>());
        let state: (i64, i64, i64) = sql::query_as(
            "SELECT next_seq,seq,agent_no FROM sessions JOIN transcript_anchors ON session_id=id",
        )
        .fetch_one(&db.pool)
        .await?;
        assert_eq!(state, (132, 7, 1));
        let intents: Vec<(String, String, String, i64, i64)> = sql::query_as(
            "SELECT dedupe_key,owner_user_id,category,due_at_ms-created_at_ms, \
             expires_at_ms-created_at_ms FROM notification_intents",
        )
        .fetch_all(&db.pool)
        .await?;
        assert_eq!(
            intents,
            vec![(
                intent.dedupe_key,
                "u".into(),
                intent.category.code().into(),
                intent.category.delay_ms(),
                intent.category.ttl_ms()
            )]
        );
        let facts: Vec<(i64, String)> = sql::query_as(
            "SELECT turn_end_seq,stop_reason FROM turn_cache_facts ORDER BY turn_end_seq",
        )
        .fetch_all(&db.pool)
        .await?;
        assert_eq!(
            facts,
            vec![(130, "end_turn".into()), (131, "end_turn".into())]
        );
        Ok(())
    }

    #[tokio::test]
    async fn upsert_event_artifact_pinned_before_writer_and_collectible_after_rollback()
    -> Result<()> {
        let (dir, db) = database().await?;
        let latch = SqliteWriteLatch::new("sessions::upsert_event_batch");
        let events = [image()];
        let highwaters = HashMap::from([("s".into(), 66)]);
        let anchors = [anchor(u64::MAX, false)];
        let write = latch.scope(db.upsert_event_batch(&events, &highwaters, &anchors, &[]));
        tokio::pin!(write);
        tokio::select! {
            () = latch.reached() => (),
            result = &mut write => panic!("writer did not reach latch: {result:?}"),
        }
        let path = std::fs::read_dir(dir.path().join("images"))?
            .next()
            .unwrap()?
            .path();
        assert_eq!(std::fs::read(&path)?, vec![0; 49_152]);
        assert_eq!(
            db.artifacts
                .prune_unreferenced(&std::collections::HashSet::new(), Duration::ZERO)?,
            0
        );
        assert!(path.exists());
        latch.release();
        assert!(write.await.unwrap_err().to_string().contains("anchor seq"));
        let state: (i64, i64) =
            sql::query_as("SELECT next_seq,(SELECT count(*) FROM events) FROM sessions")
                .fetch_one(&db.pool)
                .await?;
        assert_eq!(state, (0, 0));
        assert_eq!(
            db.artifacts
                .prune_unreferenced(&std::collections::HashSet::new(), Duration::ZERO)?,
            1
        );
        Ok(())
    }

    #[tokio::test]
    async fn upsert_event_artifact_rejects_purge_before_publication_and_handles_stage_failure()
    -> Result<()> {
        let (dir, db) = database().await?;
        let mut missing = image();
        missing.session_id = "missing".into();
        let error = db
            .upsert_event_batch(&[missing], &HashMap::new(), &[], &[])
            .await
            .unwrap_err();
        assert!(is_foreign_key_violation_error(&error), "{error:#}");
        sql::query(
            "INSERT INTO native_conversation_purges(operation_id,machine_id,provider_id,account_id, \
             source_session_id,native_conversation_id,state,created_at_ms,updated_at_ms) \
             VALUES ('op','hawk','antigravity',?1,'old',?2,'purging',1,1)",
        )
        .bind(ACCOUNT)
        .bind(CHILD)
        .execute(&db.pool)
        .await?;
        let child = update(
            1,
            json!({"sessionUpdate":"cowboy_subagent","sessionId":CHILD}),
        );
        let highwaters = HashMap::from([("s".into(), 66)]);
        let error = db
            .upsert_event_batch(&[image(), child], &highwaters, &[], &[])
            .await
            .unwrap_err();
        assert_eq!(
            crate::store::native_conversation_purges::native_conversation_purge_conflict_id(&error),
            Some(CHILD)
        );
        let root = dir.path().join("images");
        std::fs::remove_dir(root)?;
        let error = db
            .upsert_event_batch(&[image()], &highwaters, &[], &[])
            .await
            .unwrap_err();
        assert!(error.to_string().contains("creating artifact"), "{error:#}");
        let count: i64 = sql::query_scalar("SELECT count(*) FROM events")
            .fetch_one(&db.pool)
            .await?;
        assert_eq!(count, 0);
        Ok(())
    }

    #[tokio::test]
    async fn upsert_event_missing_session_image_probe_surfaces_fk_under_writer_contention()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let url = format!("sqlite://{}?mode=rwc", dir.path().join("wal.db").display());
        let db = SqliteStorage::connect(&url, dir.path().join("images")).await?;
        db.migrate().await?;
        let holder = sql::immediate(&db.pool, "test::writer_contention").await?;
        let mut missing = image();
        missing.session_id = "missing".into();
        let events = [missing];
        let highwaters = HashMap::new();
        let probe = db.upsert_event_batch(&events, &highwaters, &[], &[]);
        let release = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            sql::rollback(holder).await
        };
        let (result, released) = tokio::join!(probe, release);
        released?;
        let error = result.unwrap_err();
        assert!(is_foreign_key_violation_error(&error), "{error:#}");
        Ok(())
    }
}
