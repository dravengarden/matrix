//! Durable local outbox for provider usage observed by Machine-local gateways.

#![warn(clippy::pedantic)]
#![allow(clippy::assert_is_empty)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate
)]

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result};
use rusqlite::{Connection, OpenFlags, OptionalExtension as _, params};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::UnixListener;

use crate::machine_protocol::{
    MachineEvent, PROVIDER_USAGE_MAX_DURATION_MS, PROVIDER_USAGE_MAX_KEEPALIVE_MS,
    PROVIDER_USAGE_MAX_REQUEST_BYTES, PROVIDER_USAGE_MAX_SERVER_TOOL_REQUESTS,
    PROVIDER_USAGE_MAX_SHAPE_COUNT, PROVIDER_USAGE_MAX_TOKENS, ProviderUsageEvent,
};

const MAX_EVENT_BYTES: usize = 16 * 1024;
const MAX_BATCH: usize = 100;

#[derive(Debug, Deserialize)]
struct GatewayUsage {
    #[serde(default = "default_schema_version")]
    schema_version: u16,
    event_id: String,
    producer_id: String,
    occurred_at_ms: i64,
    account_fingerprint: String,
    provider: String,
    agent: String,
    model: String,
    #[serde(default = "unknown_dimension")]
    model_family: String,
    #[serde(default)]
    resolved_model: Option<String>,
    #[serde(default)]
    model_revision: Option<String>,
    #[serde(default = "unknown_dimension")]
    request_role: String,
    status: u16,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    reasoning_tokens: Option<u64>,
    cache_hit_tokens: Option<u64>,
    cache_miss_tokens: Option<u64>,
    #[serde(default = "legacy_dimension")]
    operation: String,
    #[serde(default = "legacy_dimension")]
    protocol: String,
    #[serde(default = "legacy_dimension")]
    client_protocol: String,
    #[serde(default = "legacy_dimension")]
    upstream_protocol: String,
    #[serde(default = "legacy_dimension")]
    translation_mode: String,
    #[serde(default = "unknown_dimension")]
    thinking_mode: String,
    #[serde(default = "unknown_dimension")]
    reasoning_effort: String,
    #[serde(default)]
    session_fingerprint: Option<String>,
    #[serde(default = "unattributed_dimension")]
    session_attribution: String,
    #[serde(default = "unattributed_dimension")]
    traffic_source: String,
    #[serde(default)]
    static_prefix_fingerprint: Option<String>,
    #[serde(default)]
    request_prefix_fingerprint: Option<String>,
    #[serde(default)]
    gateway_build: Option<String>,
    #[serde(default)]
    gateway_boot_id: Option<String>,
    #[serde(default = "legacy_dimension")]
    cache_observation: String,
    #[serde(default)]
    usage_observed: Option<bool>,
    #[serde(default)]
    completed: Option<bool>,
    #[serde(default)]
    streaming: Option<bool>,
    #[serde(default)]
    duration_ms: Option<u64>,
    #[serde(default)]
    request_bytes: Option<u64>,
    #[serde(default)]
    input_item_count: Option<u64>,
    #[serde(default)]
    tool_count: Option<u64>,
    #[serde(default)]
    system_block_count: Option<u64>,
    #[serde(default)]
    has_previous_response_id: Option<bool>,
    #[serde(default)]
    compatibility_fixes: Option<u64>,
    #[serde(default = "interactive_dimension")]
    request_purpose: String,
    #[serde(default = "not_applicable_dimension")]
    cache_keepalive_outcome: String,
    #[serde(default)]
    cache_keepalive_algorithm: Option<String>,
    #[serde(default)]
    cache_keepalive_attempt: Option<u64>,
    #[serde(default)]
    cache_keepalive_interval_ms: Option<u64>,
    #[serde(default)]
    cache_keepalive_source_age_ms: Option<u64>,
    #[serde(default)]
    source_request_prefix_fingerprint: Option<String>,
    #[serde(default)]
    search_requests: Option<u64>,
    #[serde(default)]
    fetch_requests: Option<u64>,
}

const fn default_schema_version() -> u16 {
    1
}

fn legacy_dimension() -> String {
    "legacy".to_owned()
}

fn unknown_dimension() -> String {
    "unknown".to_owned()
}

fn unattributed_dimension() -> String {
    "unattributed".to_owned()
}

fn interactive_dimension() -> String {
    "interactive".to_owned()
}

fn not_applicable_dimension() -> String {
    "not_applicable".to_owned()
}

#[derive(Clone)]
pub struct ProviderUsageSpool {
    connection: Arc<parking_lot::Mutex<Connection>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUsageSpoolStatus {
    pub observed_at_ms: i64,
    pub pending_events: u64,
    pub pending_v3_events: u64,
    pub v3_drained: bool,
    pub pending_v4_events: u64,
    pub v4_drained: bool,
    pub producers: Vec<ProviderUsageProducerStatus>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUsageProducerStatus {
    pub producer_id: String,
    pub next_sequence: u64,
    pub pending_events: u64,
    pub schemas: Vec<ProviderUsageSchemaStatus>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUsageSchemaStatus {
    pub schema_version: u16,
    pub pending_events: u64,
    pub first_pending_sequence: Option<u64>,
    pub last_pending_sequence: Option<u64>,
    pub last_acknowledged_sequence: Option<u64>,
    pub last_acknowledged_at_ms: Option<i64>,
}

impl ProviderUsageSpool {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating usage spool directory {}", parent.display()))?;
        }
        let connection = Connection::open(path)
            .with_context(|| format!("opening provider usage spool {}", path.display()))?;
        connection.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
             CREATE TABLE IF NOT EXISTS producers (
               producer_id TEXT PRIMARY KEY, next_sequence INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS events (
               producer_id TEXT NOT NULL, sequence INTEGER NOT NULL,
               event_id TEXT NOT NULL UNIQUE, payload TEXT NOT NULL,
               PRIMARY KEY (producer_id, sequence)
             );
             CREATE TABLE IF NOT EXISTS acknowledgements (
               producer_id TEXT NOT NULL, schema_version INTEGER NOT NULL,
               last_sequence INTEGER NOT NULL, acknowledged_at_ms INTEGER NOT NULL,
               PRIMARY KEY (producer_id, schema_version)
             );",
        )?;
        Ok(Self {
            connection: Arc::new(parking_lot::Mutex::new(connection)),
        })
    }

    fn ingest(&self, input: &[u8]) -> Result<()> {
        let mut event: GatewayUsage =
            serde_json::from_slice(input).context("decode usage event")?;
        validate(&event)?;
        let mut connection = self.connection.lock();
        let transaction = connection.transaction()?;
        if transaction
            .query_row(
                "SELECT 1 FROM events WHERE event_id = ?1",
                [&event.event_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
        {
            transaction.commit()?;
            return Ok(());
        }
        let sequence: i64 = transaction.query_row(
            "INSERT INTO producers (producer_id, next_sequence) VALUES (?1, 2)
                 ON CONFLICT (producer_id) DO UPDATE SET next_sequence = next_sequence + 1
                 RETURNING next_sequence - 1",
            [&event.producer_id],
            |row| row.get(0),
        )?;
        let protocol = ProviderUsageEvent {
            schema_version: event.schema_version,
            producer_id: event.producer_id.clone(),
            sequence: u64::try_from(sequence).context("negative usage sequence")?,
            occurred_at_ms: event.occurred_at_ms,
            account_fingerprint: std::mem::take(&mut event.account_fingerprint),
            provider: std::mem::take(&mut event.provider),
            agent: std::mem::take(&mut event.agent),
            model: std::mem::take(&mut event.model),
            model_family: std::mem::take(&mut event.model_family),
            resolved_model: event.resolved_model.take(),
            model_revision: event.model_revision.take(),
            request_role: std::mem::take(&mut event.request_role),
            status: event.status,
            input_tokens: event.input_tokens,
            output_tokens: event.output_tokens,
            reasoning_tokens: event.reasoning_tokens,
            cache_hit_tokens: event.cache_hit_tokens,
            cache_miss_tokens: event.cache_miss_tokens,
            operation: std::mem::take(&mut event.operation),
            protocol: std::mem::take(&mut event.protocol),
            client_protocol: std::mem::take(&mut event.client_protocol),
            upstream_protocol: std::mem::take(&mut event.upstream_protocol),
            translation_mode: std::mem::take(&mut event.translation_mode),
            thinking_mode: std::mem::take(&mut event.thinking_mode),
            reasoning_effort: std::mem::take(&mut event.reasoning_effort),
            session_fingerprint: event.session_fingerprint.take(),
            session_attribution: std::mem::take(&mut event.session_attribution),
            traffic_source: std::mem::take(&mut event.traffic_source),
            static_prefix_fingerprint: event.static_prefix_fingerprint.take(),
            request_prefix_fingerprint: event.request_prefix_fingerprint.take(),
            gateway_build: event.gateway_build.take(),
            gateway_boot_id: event.gateway_boot_id.take(),
            cache_observation: std::mem::take(&mut event.cache_observation),
            usage_observed: event.usage_observed,
            completed: event.completed,
            streaming: event.streaming,
            duration_ms: event.duration_ms,
            request_bytes: event.request_bytes,
            input_item_count: event.input_item_count,
            tool_count: event.tool_count,
            system_block_count: event.system_block_count,
            has_previous_response_id: event.has_previous_response_id,
            compatibility_fixes: event.compatibility_fixes,
            request_purpose: std::mem::take(&mut event.request_purpose),
            cache_keepalive_outcome: std::mem::take(&mut event.cache_keepalive_outcome),
            cache_keepalive_algorithm: event.cache_keepalive_algorithm.take(),
            cache_keepalive_attempt: event.cache_keepalive_attempt,
            cache_keepalive_interval_ms: event.cache_keepalive_interval_ms,
            cache_keepalive_source_age_ms: event.cache_keepalive_source_age_ms,
            source_request_prefix_fingerprint: event.source_request_prefix_fingerprint.take(),
            search_requests: event.search_requests,
            fetch_requests: event.fetch_requests,
        };
        transaction.execute(
            "INSERT INTO events (producer_id, sequence, event_id, payload) VALUES (?1, ?2, ?3, ?4)",
            params![
                protocol.producer_id,
                sequence,
                event.event_id,
                serde_json::to_string(&protocol)?
            ],
        )?;
        transaction.commit()?;
        drop(connection);
        crate::logs::wait_cache::gateway_usage(&event.event_id, &protocol);
        Ok(())
    }

    pub fn pending_batch(&self) -> Result<Option<MachineEvent>> {
        let connection = self.connection.lock();
        let producer: Option<String> = connection
            .query_row(
                "SELECT producer_id FROM events ORDER BY sequence LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let Some(producer_id) = producer else {
            return Ok(None);
        };
        let mut statement = connection.prepare(
            "SELECT payload FROM events WHERE producer_id = ?1 ORDER BY sequence LIMIT ?2",
        )?;
        let events = statement
            .query_map(params![producer_id, MAX_BATCH], |row| {
                row.get::<_, String>(0)
            })?
            .map(|row| serde_json::from_str::<ProviderUsageEvent>(&row?).map_err(Into::into))
            .collect::<Result<Vec<_>>>()?;
        let Some(first) = events.first() else {
            return Ok(None);
        };
        Ok(Some(MachineEvent::ProviderUsageBatch {
            producer_id: producer_id.clone(),
            first_sequence: first.sequence,
            last_sequence: events.last().map_or(first.sequence, |event| event.sequence),
            events,
        }))
    }

    pub fn acknowledge(&self, producer_id: &str, sequence: u64) -> Result<()> {
        let sequence = i64::try_from(sequence).unwrap_or(i64::MAX);
        let acknowledged_at_ms = unix_ms();
        let mut connection = self.connection.lock();
        let transaction = connection.transaction()?;
        let acknowledged = {
            let mut statement = transaction.prepare(
                "SELECT coalesce(cast(json_extract(payload, '$.schema_version') AS INTEGER), 1), \
                 max(sequence) FROM events WHERE producer_id = ?1 AND sequence <= ?2 \
                 GROUP BY coalesce(cast(json_extract(payload, '$.schema_version') AS INTEGER), 1)",
            )?;
            statement
                .query_map(params![producer_id, sequence], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        transaction.execute(
            "DELETE FROM events WHERE producer_id = ?1 AND sequence <= ?2",
            params![producer_id, sequence],
        )?;
        for (schema_version, last_sequence) in acknowledged {
            transaction.execute(
                "INSERT INTO acknowledgements (producer_id, schema_version, last_sequence, \
                 acknowledged_at_ms) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT (producer_id, schema_version) DO UPDATE SET \
                 last_sequence = max(acknowledgements.last_sequence, excluded.last_sequence), \
                 acknowledged_at_ms = CASE WHEN excluded.last_sequence >= acknowledgements.last_sequence \
                   THEN excluded.acknowledged_at_ms ELSE acknowledgements.acknowledged_at_ms END",
                params![producer_id, schema_version, last_sequence, acknowledged_at_ms],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn read_status(path: &Path) -> Result<ProviderUsageSpoolStatus> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .with_context(|| {
                format!("opening provider usage spool read-only {}", path.display())
            })?;
        status_from_connection(&connection)
    }
}

fn unix_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(i64::MAX)
}

fn status_from_connection(connection: &Connection) -> Result<ProviderUsageSpoolStatus> {
    let mut producers = BTreeMap::<String, ProviderUsageProducerStatus>::new();
    {
        let mut statement = connection
            .prepare("SELECT producer_id, next_sequence FROM producers ORDER BY producer_id")?;
        for row in statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })? {
            let (producer_id, next_sequence) = row?;
            producers.insert(
                producer_id.clone(),
                ProviderUsageProducerStatus {
                    producer_id,
                    next_sequence: u64::try_from(next_sequence)
                        .context("negative next sequence")?,
                    pending_events: 0,
                    schemas: (1..=4)
                        .map(|schema_version| ProviderUsageSchemaStatus {
                            schema_version,
                            ..ProviderUsageSchemaStatus::default()
                        })
                        .collect(),
                },
            );
        }
    }
    {
        let mut statement = connection.prepare(
            "SELECT producer_id, \
             coalesce(cast(json_extract(payload, '$.schema_version') AS INTEGER), 1), \
             count(*), min(sequence), max(sequence) FROM events \
             GROUP BY producer_id, \
             coalesce(cast(json_extract(payload, '$.schema_version') AS INTEGER), 1) \
             ORDER BY producer_id",
        )?;
        for row in statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })? {
            let (producer_id, schema_version, pending, first, last) = row?;
            let producer = producers.get_mut(&producer_id).with_context(|| {
                format!("usage events reference unknown producer {producer_id}")
            })?;
            let schema_version =
                u16::try_from(schema_version).context("invalid pending schema version")?;
            let pending = u64::try_from(pending).context("negative pending count")?;
            producer.pending_events = producer.pending_events.saturating_add(pending);
            let schema = schema_status_mut(producer, schema_version);
            schema.pending_events = pending;
            schema.first_pending_sequence =
                Some(u64::try_from(first).context("negative first pending sequence")?);
            schema.last_pending_sequence =
                Some(u64::try_from(last).context("negative last pending sequence")?);
        }
    }
    load_acknowledgements(connection, &mut producers)?;
    let mut pending_events = 0_u64;
    let mut pending_v3_events = 0_u64;
    let mut pending_v4_events = 0_u64;
    let mut producers = producers.into_values().collect::<Vec<_>>();
    for producer in &mut producers {
        producer.schemas.sort_by_key(|schema| schema.schema_version);
        pending_events = pending_events.saturating_add(producer.pending_events);
        pending_v3_events = pending_v3_events.saturating_add(
            producer
                .schemas
                .iter()
                .find(|schema| schema.schema_version == 3)
                .map_or(0, |schema| schema.pending_events),
        );
        pending_v4_events = pending_v4_events.saturating_add(
            producer
                .schemas
                .iter()
                .find(|schema| schema.schema_version == 4)
                .map_or(0, |schema| schema.pending_events),
        );
    }
    Ok(ProviderUsageSpoolStatus {
        observed_at_ms: unix_ms(),
        pending_events,
        pending_v3_events,
        v3_drained: pending_v3_events == 0,
        pending_v4_events,
        v4_drained: pending_v4_events == 0,
        producers,
    })
}

fn load_acknowledgements(
    connection: &Connection,
    producers: &mut BTreeMap<String, ProviderUsageProducerStatus>,
) -> Result<()> {
    let has_acknowledgements = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'acknowledgements')",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !has_acknowledgements {
        return Ok(());
    }

    let mut statement = connection.prepare(
        "SELECT producer_id, schema_version, last_sequence, acknowledged_at_ms \
         FROM acknowledgements ORDER BY producer_id, schema_version",
    )?;
    for row in statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)?,
        ))
    })? {
        let (producer_id, schema_version, sequence, acknowledged_at_ms) = row?;
        let Some(producer) = producers.get_mut(&producer_id) else {
            continue;
        };
        let schema_version =
            u16::try_from(schema_version).context("invalid acknowledged schema version")?;
        let schema = schema_status_mut(producer, schema_version);
        schema.last_acknowledged_sequence =
            Some(u64::try_from(sequence).context("negative acknowledged sequence")?);
        schema.last_acknowledged_at_ms = Some(acknowledged_at_ms);
    }
    Ok(())
}

fn schema_status_mut(
    producer: &mut ProviderUsageProducerStatus,
    schema_version: u16,
) -> &mut ProviderUsageSchemaStatus {
    if let Some(index) = producer
        .schemas
        .iter()
        .position(|schema| schema.schema_version == schema_version)
    {
        return &mut producer.schemas[index];
    }
    producer.schemas.push(ProviderUsageSchemaStatus {
        schema_version,
        ..ProviderUsageSchemaStatus::default()
    });
    producer.schemas.last_mut().expect("schema was inserted")
}

fn metrics_within_bounds(event: &GatewayUsage) -> bool {
    ![
        event.input_tokens,
        event.output_tokens,
        event.reasoning_tokens,
        event.cache_hit_tokens,
        event.cache_miss_tokens,
    ]
    .into_iter()
    .flatten()
    .any(|value| value > PROVIDER_USAGE_MAX_TOKENS)
        && event
            .duration_ms
            .is_none_or(|value| value <= PROVIDER_USAGE_MAX_DURATION_MS)
        && event
            .request_bytes
            .is_none_or(|value| value <= PROVIDER_USAGE_MAX_REQUEST_BYTES)
        && ![
            event.input_item_count,
            event.tool_count,
            event.system_block_count,
            event.compatibility_fixes,
        ]
        .into_iter()
        .flatten()
        .any(|value| value > PROVIDER_USAGE_MAX_SHAPE_COUNT)
        && ![
            event.cache_keepalive_interval_ms,
            event.cache_keepalive_source_age_ms,
        ]
        .into_iter()
        .flatten()
        .any(|value| value > PROVIDER_USAGE_MAX_KEEPALIVE_MS)
        && ![event.search_requests, event.fetch_requests]
            .into_iter()
            .flatten()
            .any(|value| value > PROVIDER_USAGE_MAX_SERVER_TOOL_REQUESTS)
}

fn valid_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn valid_optional_hex(value: Option<&String>, length: usize) -> bool {
    value.is_none_or(|value| valid_hex(value, length))
}

fn valid_keepalive_algorithm(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.as_bytes()[0].is_ascii_lowercase()
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
}

fn valid_dimension_slug(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !value.starts_with('-')
        && !value.ends_with('-')
        && !value.contains("--")
}

fn valid_dimension_text(value: &str, max_len: usize) -> bool {
    (1..=max_len).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii() && !byte.is_ascii_control())
}

fn valid_v3_dimensions(event: &GatewayUsage) -> bool {
    let session_valid = match event.session_attribution.as_str() {
        "response_lineage" | "prefix_root" | "explicit" => event.session_fingerprint.is_some(),
        "unattributed" => event.session_fingerprint.is_none(),
        _ => false,
    };
    event.protocol == event.upstream_protocol
        && valid_dimension_slug(&event.model_family)
        && valid_dimension_text(&event.request_role, 64)
        && valid_dimension_text(&event.client_protocol, 64)
        && valid_dimension_text(&event.upstream_protocol, 64)
        && valid_dimension_text(&event.translation_mode, 64)
        && valid_dimension_text(&event.thinking_mode, 64)
        && valid_dimension_text(&event.reasoning_effort, 64)
        && matches!(event.traffic_source.as_str(), "unattributed" | "cowboy")
        && (event.traffic_source != "cowboy" || event.session_attribution == "explicit")
        && session_valid
        && valid_optional_hex(event.session_fingerprint.as_ref(), 32)
        && valid_optional_hex(event.static_prefix_fingerprint.as_ref(), 32)
        && valid_optional_hex(event.request_prefix_fingerprint.as_ref(), 32)
        && valid_optional_hex(event.gateway_build.as_ref(), 16)
        && valid_optional_hex(event.gateway_boot_id.as_ref(), 16)
        && event.static_prefix_fingerprint.is_some()
        && event.request_prefix_fingerprint.is_some()
        && event.gateway_build.is_some()
        && event.gateway_boot_id.is_some()
        && event
            .resolved_model
            .as_ref()
            .is_none_or(|value| valid_dimension_text(value, 128))
        && event
            .model_revision
            .as_ref()
            .is_none_or(|value| valid_dimension_text(value, 128))
}

fn valid_v4_dimensions(event: &GatewayUsage) -> bool {
    if !valid_v3_dimensions(event) {
        return false;
    }
    match event.request_purpose.as_str() {
        "interactive" => {
            event.cache_keepalive_outcome == "not_applicable"
                && event.cache_keepalive_algorithm.is_none()
                && event.cache_keepalive_attempt.is_none_or(|value| value == 0)
                && event
                    .cache_keepalive_interval_ms
                    .is_none_or(|value| value == 0)
                && event
                    .cache_keepalive_source_age_ms
                    .is_none_or(|value| value == 0)
                && event.source_request_prefix_fingerprint.is_none()
        }
        "cache_keepalive" => {
            event.session_attribution == "explicit"
                && event.traffic_source == "cowboy"
                && matches!(
                    event.cache_keepalive_outcome.as_str(),
                    "hit" | "miss" | "partial" | "retryable_error" | "terminal_error" | "preempted"
                )
                && event
                    .cache_keepalive_algorithm
                    .as_deref()
                    .is_some_and(valid_keepalive_algorithm)
                && event
                    .cache_keepalive_attempt
                    .is_some_and(|value| (1..=1_000).contains(&value))
                && event
                    .cache_keepalive_interval_ms
                    .is_some_and(|value| value > 0)
                && event.cache_keepalive_source_age_ms.is_some()
                && valid_optional_hex(event.source_request_prefix_fingerprint.as_ref(), 32)
                && event.source_request_prefix_fingerprint.is_some()
        }
        _ => false,
    }
}

fn valid_usage_token_algebra(event: &GatewayUsage) -> bool {
    if event.schema_version < 2 {
        return true;
    }
    match event.usage_observed {
        Some(false) => {
            event.input_tokens.is_none()
                && event.output_tokens.is_none()
                && event.reasoning_tokens.is_none()
                && event.cache_hit_tokens.is_none()
                && event.cache_miss_tokens.is_none()
                && event.cache_observation == "absent"
        }
        Some(true) => {
            let (Some(input), Some(output), Some(reasoning)) = (
                event.input_tokens,
                event.output_tokens,
                event.reasoning_tokens,
            ) else {
                return false;
            };
            if reasoning > output {
                return false;
            }
            match event.cache_observation.as_str() {
                "absent" => event.cache_hit_tokens.is_none() && event.cache_miss_tokens.is_none(),
                "derived" | "explicit" => {
                    let (Some(hit), Some(miss)) = (event.cache_hit_tokens, event.cache_miss_tokens)
                    else {
                        return false;
                    };
                    hit.checked_add(miss) == Some(input)
                }
                _ => false,
            }
        }
        None => false,
    }
}

fn validate(event: &GatewayUsage) -> Result<()> {
    if event.event_id.is_empty()
        || event.event_id.len() > 128
        || !valid_dimension_slug(&event.producer_id)
        || !valid_dimension_slug(&event.provider)
        || !valid_dimension_slug(&event.agent)
        || event.account_fingerprint.len() != 16
        || !event
            .account_fingerprint
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
        || !valid_dimension_text(&event.model, 128)
        || !(100..=599).contains(&event.status)
        || !matches!(event.schema_version, 1..=4)
        || !valid_dimension_text(&event.operation, 64)
        || !valid_dimension_text(&event.protocol, 64)
        || !matches!(
            event.cache_observation.as_str(),
            "legacy" | "absent" | "derived" | "explicit"
        )
        || !metrics_within_bounds(event)
        || !valid_usage_token_algebra(event)
    {
        anyhow::bail!("invalid gateway usage event");
    }
    if event.schema_version >= 2
        && (event.operation == "legacy"
            || event.protocol == "legacy"
            || event.cache_observation == "legacy"
            || event.usage_observed.is_none()
            || event.completed.is_none()
            || event.streaming.is_none()
            || event.duration_ms.is_none()
            || event.request_bytes.is_none()
            || event.input_item_count.is_none()
            || event.tool_count.is_none()
            || event.system_block_count.is_none()
            || event.has_previous_response_id.is_none()
            || event.compatibility_fixes.is_none())
    {
        anyhow::bail!("incomplete gateway usage event");
    }
    if event.schema_version >= 3 && !valid_v3_dimensions(event) {
        anyhow::bail!("invalid version three gateway usage dimensions");
    }
    if event.schema_version == 4 && !valid_v4_dimensions(event) {
        anyhow::bail!("invalid version four gateway usage dimensions");
    }
    match event.cache_observation.as_str() {
        "absent" if event.cache_hit_tokens.is_some() || event.cache_miss_tokens.is_some() => {
            anyhow::bail!("cache counters must be absent without an observation");
        }
        "derived" | "explicit"
            if event.usage_observed != Some(true)
                || event.cache_hit_tokens.is_none()
                || event.cache_miss_tokens.is_none() =>
        {
            anyhow::bail!("measured cache observations require complete counters");
        }
        _ => {}
    }
    Ok(())
}

pub async fn serve(socket: PathBuf, spool: ProviderUsageSpool) -> Result<()> {
    if let Some(parent) = socket.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    if socket.exists() {
        tokio::fs::remove_file(&socket).await?;
    }
    let listener = UnixListener::bind(&socket)
        .with_context(|| format!("binding provider usage socket {}", socket.display()))?;
    tokio::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o660))
        .await
        .with_context(|| format!("setting provider usage socket mode {}", socket.display()))?;
    loop {
        let (mut stream, _) = listener.accept().await?;
        let spool = spool.clone();
        tokio::spawn(async move {
            let mut input = Vec::new();
            let accepted = match (&mut stream)
                .take(u64::try_from(MAX_EVENT_BYTES + 1).unwrap_or(u64::MAX))
                .read_to_end(&mut input)
                .await
            {
                Ok(_) if input.len() <= MAX_EVENT_BYTES => spool.ingest(&input).is_ok(),
                _ => false,
            };
            let _ = stream
                .write_all(if accepted { b"ok\n" } else { b"error\n" })
                .await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spool() -> (ProviderUsageSpool, PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "cowboy-provider-usage-{}-{}.sqlite3",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos()
        ));
        (ProviderUsageSpool::open(&path).expect("open spool"), path)
    }

    fn event(id: &str) -> Vec<u8> {
        let mut event = serde_json::json!({
            "schema_version": 3,
            "event_id": id,
            "producer_id": "codex-deepseek",
            "occurred_at_ms": 1_786_000_000_000_i64,
            "account_fingerprint": "0123456789abcdef",
            "provider": "deepseek",
            "agent": "codex",
            "model": "deepseek-chat",
            "model_family": "flash",
            "resolved_model": "deepseek-v4-flash",
            "model_revision": "fp-v4",
            "request_role": "executor",
            "status": 200,
            "input_tokens": 10,
            "output_tokens": 4,
            "reasoning_tokens": 1,
            "cache_hit_tokens": 7,
            "cache_miss_tokens": 3,
            "operation": "responses",
        });
        event.as_object_mut().expect("event object").extend(
            serde_json::json!({
            "protocol": "responses",
            "client_protocol": "responses",
            "upstream_protocol": "responses",
            "translation_mode": "native",
            "thinking_mode": "enabled",
            "reasoning_effort": "high",
            "session_fingerprint": "11111111111111111111111111111111",
            "session_attribution": "response_lineage",
            "traffic_source": "unattributed",
            "static_prefix_fingerprint": "22222222222222222222222222222222",
            "request_prefix_fingerprint": "33333333333333333333333333333333",
            "gateway_build": "4444444444444444",
            "gateway_boot_id": "5555555555555555",
            "cache_observation": "derived",
            "usage_observed": true,
            "completed": true,
            "streaming": true,
            "duration_ms": 42,
            "request_bytes": 123,
            "input_item_count": 2,
            "tool_count": 1,
            "system_block_count": 1,
            "has_previous_response_id": true,
            "compatibility_fixes": 0
                })
            .as_object()
            .expect("event metadata object")
            .clone(),
        );
        serde_json::to_vec(&event).expect("serialize event")
    }

    #[test]
    fn duplicate_event_is_stored_once_and_acknowledged_after_delivery() {
        let (spool, path) = spool();
        spool.ingest(&event("event-1")).expect("first ingest");
        spool.ingest(&event("event-1")).expect("duplicate ingest");
        let MachineEvent::ProviderUsageBatch {
            producer_id,
            first_sequence,
            last_sequence,
            events,
        } = spool
            .pending_batch()
            .expect("read batch")
            .expect("batch exists")
        else {
            panic!("unexpected event")
        };
        assert_eq!(producer_id, "codex-deepseek");
        assert_eq!((first_sequence, last_sequence, events.len()), (1, 1, 1));
        assert_eq!(events[0].operation, "responses");
        assert_eq!(events[0].cache_observation, "derived");
        assert_eq!(events[0].request_bytes, Some(123));
        assert_eq!(events[0].model_family, "flash");
        assert_eq!(events[0].request_role, "executor");
        drop(spool);

        let reopened = ProviderUsageSpool::open(&path).expect("reopen spool");
        assert!(reopened.pending_batch().expect("replay batch").is_some());
        reopened
            .acknowledge("codex-deepseek", 1)
            .expect("acknowledge batch");
        assert!(reopened.pending_batch().expect("empty batch").is_none());
        drop(reopened);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn status_reports_pending_ranges_and_acknowledgements_by_schema() {
        let (spool, path) = spool();
        spool.ingest(&event("event-v3")).expect("v3 ingest");
        let mut version_two: serde_json::Value =
            serde_json::from_slice(&event("event-v2")).expect("parse v2 event");
        version_two["schema_version"] = 2.into();
        spool
            .ingest(&serde_json::to_vec(&version_two).expect("v2 JSON"))
            .expect("v2 ingest");

        spool
            .acknowledge("codex-deepseek", 1)
            .expect("acknowledge v3");
        let status = ProviderUsageSpool::read_status(&path).expect("read-only status");
        assert_eq!(status.pending_events, 1);
        assert_eq!(status.pending_v3_events, 0);
        assert!(status.v3_drained);
        assert_eq!(status.pending_v4_events, 0);
        assert!(status.v4_drained);
        let producer = &status.producers[0];
        assert_eq!(producer.producer_id, "codex-deepseek");
        assert_eq!(producer.next_sequence, 3);
        assert_eq!(producer.pending_events, 1);
        let version_two = producer
            .schemas
            .iter()
            .find(|schema| schema.schema_version == 2)
            .expect("v2 status");
        assert_eq!(version_two.pending_events, 1);
        assert_eq!(version_two.first_pending_sequence, Some(2));
        assert_eq!(version_two.last_pending_sequence, Some(2));
        assert_eq!(version_two.last_acknowledged_sequence, None);
        let version_three = producer
            .schemas
            .iter()
            .find(|schema| schema.schema_version == 3)
            .expect("v3 status");
        assert_eq!(version_three.pending_events, 0);
        assert_eq!(version_three.first_pending_sequence, None);
        assert_eq!(version_three.last_acknowledged_sequence, Some(1));
        assert!(version_three.last_acknowledged_at_ms.is_some());

        spool
            .acknowledge("codex-deepseek", 2)
            .expect("acknowledge v2");
        let drained = ProviderUsageSpool::read_status(&path).expect("drained read-only status");
        assert_eq!(drained.pending_events, 0);
        let version_two = drained.producers[0]
            .schemas
            .iter()
            .find(|schema| schema.schema_version == 2)
            .expect("drained v2 status");
        assert_eq!(version_two.last_acknowledged_sequence, Some(2));
        assert!(version_two.last_acknowledged_at_ms.is_some());
        drop(spool);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn status_reads_legacy_spool_without_acknowledgement_table() {
        let (spool, path) = spool();
        spool.ingest(&event("legacy-event")).expect("legacy ingest");
        spool
            .connection
            .lock()
            .execute("DROP TABLE acknowledgements", [])
            .expect("remove additive acknowledgement table");

        let status = ProviderUsageSpool::read_status(&path).expect("read legacy spool status");
        assert_eq!(status.pending_events, 1);
        assert_eq!(status.pending_v3_events, 1);
        assert!(!status.v3_drained);
        assert_eq!(status.pending_v4_events, 0);
        assert!(status.v4_drained);
        assert!(
            status.producers[0]
                .schemas
                .iter()
                .all(|schema| schema.last_acknowledged_sequence.is_none())
        );
        drop(spool);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_malformed_dimensions_and_invalid_status() {
        let (spool, path) = spool();
        let mut value: serde_json::Value =
            serde_json::from_slice(&event("event-2")).expect("parse event");
        value["provider"] = "Not_A_Slug".into();
        assert!(spool.ingest(&serde_json::to_vec(&value).unwrap()).is_err());

        let mut value: serde_json::Value =
            serde_json::from_slice(&event("event-3")).expect("parse event");
        value["status"] = 99.into();
        assert!(spool.ingest(&serde_json::to_vec(&value).unwrap()).is_err());
        assert!(spool.pending_batch().expect("empty batch").is_none());
        drop(spool);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn accepts_generic_provider_producer_and_protocol_dimensions() {
        let (spool, path) = spool();
        let mut value: serde_json::Value =
            serde_json::from_slice(&event("future-event")).expect("parse event");
        value["producer_id"] = "future-runtime".into();
        value["provider"] = "future-provider".into();
        value["agent"] = "future-agent".into();
        value["model"] = "future/model-1".into();
        value["model_family"] = "future-family".into();
        value["request_role"] = "scheduler".into();
        value["operation"] = "generate".into();
        value["protocol"] = "future-protocol".into();
        value["client_protocol"] = "future-client".into();
        value["upstream_protocol"] = "future-protocol".into();
        value["translation_mode"] = "future-translation".into();
        value["thinking_mode"] = "adaptive".into();
        value["reasoning_effort"] = "medium".into();
        spool
            .ingest(&serde_json::to_vec(&value).unwrap())
            .expect("generic signed-plugin dimensions accepted by the local spool");

        let MachineEvent::ProviderUsageBatch {
            producer_id,
            events,
            ..
        } = spool
            .pending_batch()
            .expect("read batch")
            .expect("batch exists")
        else {
            panic!("unexpected event")
        };
        assert_eq!(producer_id, "future-runtime");
        assert_eq!(events[0].provider, "future-provider");
        assert_eq!(events[0].agent, "future-agent");
        assert_eq!(events[0].operation, "generate");
        drop(spool);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_metrics_above_supported_bounds() {
        let (spool, path) = spool();
        let mut value: serde_json::Value =
            serde_json::from_slice(&event("oversized-event")).expect("parse event");
        value["cache_hit_tokens"] = (PROVIDER_USAGE_MAX_TOKENS + 1).into();
        assert!(spool.ingest(&serde_json::to_vec(&value).unwrap()).is_err());
        assert!(spool.pending_batch().expect("empty batch").is_none());
        drop(spool);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn forwards_bounded_server_tool_requests() {
        let (spool, path) = spool();
        let mut value: serde_json::Value =
            serde_json::from_slice(&event("server-tools")).expect("parse event");
        value["search_requests"] = 2.into();
        value["fetch_requests"] = 1.into();
        spool
            .ingest(&serde_json::to_vec(&value).expect("server tool JSON"))
            .expect("server tool counts accepted");
        let MachineEvent::ProviderUsageBatch { events, .. } = spool
            .pending_batch()
            .expect("read batch")
            .expect("batch exists")
        else {
            panic!("unexpected event")
        };
        assert_eq!(events[0].search_requests, Some(2));
        assert_eq!(events[0].fetch_requests, Some(1));

        let mut oversized = value;
        oversized["event_id"] = "server-tools-oversized".into();
        oversized["search_requests"] = (PROVIDER_USAGE_MAX_SERVER_TOOL_REQUESTS + 1).into();
        assert!(
            spool
                .ingest(&serde_json::to_vec(&oversized).expect("oversized JSON"))
                .is_err()
        );
        drop(spool);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn accepts_schema_four_cache_keepalive_and_rejects_incomplete_lineage() {
        let (spool, path) = spool();
        let mut value: serde_json::Value =
            serde_json::from_slice(&event("keepalive-hit")).expect("parse event");
        value["schema_version"] = 4.into();
        value["request_purpose"] = "cache_keepalive".into();
        value["cache_keepalive_outcome"] = "hit".into();
        value["cache_keepalive_algorithm"] = "adaptive-replay-v1".into();
        value["cache_keepalive_attempt"] = 1.into();
        value["cache_keepalive_interval_ms"] = 19_800_000.into();
        value["cache_keepalive_source_age_ms"] = 19_801_000.into();
        value["source_request_prefix_fingerprint"] = "66666666666666666666666666666666".into();
        value["session_attribution"] = "explicit".into();
        value["traffic_source"] = "cowboy".into();
        spool
            .ingest(&serde_json::to_vec(&value).expect("keepalive JSON"))
            .expect("valid keepalive accepted");
        let MachineEvent::ProviderUsageBatch { events, .. } = spool
            .pending_batch()
            .expect("read batch")
            .expect("batch exists")
        else {
            panic!("unexpected event")
        };
        assert_eq!(events[0].request_purpose, "cache_keepalive");
        assert_eq!(events[0].cache_keepalive_outcome, "hit");
        assert_eq!(events[0].cache_keepalive_attempt, Some(1));
        let status = ProviderUsageSpool::read_status(&path).expect("read keepalive status");
        assert_eq!(status.pending_v4_events, 1);
        assert!(!status.v4_drained);

        let mut invalid = value;
        invalid["event_id"] = "keepalive-invalid".into();
        invalid
            .as_object_mut()
            .expect("event object")
            .remove("source_request_prefix_fingerprint");
        assert!(
            spool
                .ingest(&serde_json::to_vec(&invalid).expect("invalid JSON"))
                .is_err()
        );
        drop(spool);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn accepts_legacy_events_without_version_two_dimensions() {
        let (spool, path) = spool();
        let mut value: serde_json::Value =
            serde_json::from_slice(&event("legacy-event")).expect("parse event");
        for key in [
            "schema_version",
            "operation",
            "protocol",
            "model_family",
            "resolved_model",
            "model_revision",
            "request_role",
            "client_protocol",
            "upstream_protocol",
            "translation_mode",
            "thinking_mode",
            "reasoning_effort",
            "session_fingerprint",
            "session_attribution",
            "traffic_source",
            "static_prefix_fingerprint",
            "request_prefix_fingerprint",
            "gateway_build",
            "gateway_boot_id",
            "cache_observation",
            "usage_observed",
            "completed",
            "streaming",
            "duration_ms",
            "request_bytes",
            "input_item_count",
            "tool_count",
            "system_block_count",
            "has_previous_response_id",
            "compatibility_fixes",
        ] {
            value.as_object_mut().expect("event object").remove(key);
        }
        spool
            .ingest(&serde_json::to_vec(&value).expect("legacy JSON"))
            .expect("legacy event accepted");
        let MachineEvent::ProviderUsageBatch { events, .. } = spool
            .pending_batch()
            .expect("read batch")
            .expect("batch exists")
        else {
            panic!("unexpected event")
        };
        assert_eq!(events[0].schema_version, 1);
        assert_eq!(events[0].operation, "legacy");
        assert_eq!(events[0].model_family, "unknown");
        assert_eq!(events[0].completed, None);
        drop(spool);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_cache_counters_without_observation() {
        let (spool, path) = spool();
        let mut value: serde_json::Value =
            serde_json::from_slice(&event("invalid-cache")).expect("parse event");
        value["cache_observation"] = "absent".into();
        assert!(spool.ingest(&serde_json::to_vec(&value).unwrap()).is_err());
        drop(spool);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn accepts_unknown_role_for_existing_agent_lanes() {
        let (spool, path) = spool();
        let mut value: serde_json::Value =
            serde_json::from_slice(&event("unknown-codex-role")).expect("parse event");
        value["request_role"] = "unknown".into();
        spool
            .ingest(&serde_json::to_vec(&value).unwrap())
            .expect("unknown Codex role remains honest");
        drop(spool);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn rejects_inconsistent_usage_token_algebra() {
        let (spool, path) = spool();
        let mut cache: serde_json::Value =
            serde_json::from_slice(&event("bad-cache-algebra")).expect("parse event");
        cache["cache_miss_tokens"] = 4.into();
        assert!(spool.ingest(&serde_json::to_vec(&cache).unwrap()).is_err());

        let mut reasoning: serde_json::Value =
            serde_json::from_slice(&event("bad-reasoning-algebra")).expect("parse event");
        reasoning["reasoning_tokens"] = 5.into();
        assert!(
            spool
                .ingest(&serde_json::to_vec(&reasoning).unwrap())
                .is_err()
        );
        drop(spool);
        let _ = std::fs::remove_file(path);
    }
}
