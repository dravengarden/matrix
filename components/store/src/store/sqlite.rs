//! `SQLite` implementation of the stable [`super::Store`] API.

pub(super) mod durability;
mod machine_identity;
mod session_metadata;
mod startup;
use crate::store::observed_sql as sql;
use std::str::FromStr as _;
use std::time::Duration;

use anyhow::Result;
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};

use super::usage::sqlite::{
    self as usage_rows, ProviderUsageRecord, cache_is_high, cache_is_low,
    load_diagnostic_provider_usage_records,
};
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
    pub(super) auth: std::sync::Arc<super::auth::place::AuthPlace>,
}

pub(super) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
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

pub(super) fn runtime_diagnostic_detail(
    id: &str,
    incident: RuntimeIncident,
) -> DiagnosticLogDetail {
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
            auth: std::sync::Arc::default(),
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
        super::managed_calls::project_events_sqlite(&mut transaction, events, now_ms(), None)
            .await?;
        super::turn_cache_facts::project_events_sqlite(
            &mut transaction,
            events,
            &newly_inserted_turn_ends,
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
    ) -> Result<bool> {
        let mut queue_json = serde_json::to_value(queue).context("serialize SQLite queue")?;
        let mut drafts_json = serde_json::to_value(drafts).context("serialize SQLite drafts")?;
        strip_nul(&mut queue_json);
        strip_nul(&mut drafts_json);
        let updated = sql::query(
            "UPDATE sessions SET queue = ?1, drafts = ?2, updated_at_ms = ?3 WHERE id = ?4",
        )
        .bind(&queue_json)
        .bind(&drafts_json)
        .bind(now_ms())
        .bind(session_id)
        .execute(&self.pool)
        .await
        .with_context(|| format!("UPDATE SQLite session pending {session_id}"))?;
        Ok(updated.rows_affected() > 0)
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
        // The Hub forgets the session, so a later exit of its worker is not
        // written any more: the deletion records the end itself.
        sql::query(
            "UPDATE sessions SET deleted_at_ms = ?2, \
             status = CASE WHEN status IN ('starting','running','busy') THEN 'exited' ELSE status END \
             WHERE id = ?1 AND deleted_at_ms IS NULL",
        )
        .bind(session_id)
        .bind(now)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("soft-delete SQLite session {session_id}"))?;
        sql::commit(tx).await?;
        Ok(())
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
        incidents: Vec<RuntimeIncident>,
    ) -> Result<Vec<DiagnosticLogSummary>> {
        let sessions: std::collections::BTreeSet<_> = incidents
            .iter()
            .filter_map(|incident| incident.session_id.as_deref())
            .collect();
        let providers: std::collections::HashMap<String, String> = sql::query_as(
            "SELECT id, provider FROM sessions WHERE id IN (SELECT value FROM json_each(?1))",
        )
        .bind(serde_json::to_string(&sessions)?)
        .fetch_all(&self.pool)
        .await
        .context("load SQLite providers of runtime diagnostics")?
        .into_iter()
        .collect();
        let mut summaries = incidents
            .into_iter()
            .map(|incident| {
                let session = incident.session_id.as_ref();
                let provider = session.and_then(|id| providers.get(id)).cloned();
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
            let incident = self.runtime_incident(incident_id).await?;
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
        let Some(record) =
            usage_rows::load_event(&self.pool, (machine_id, producer_id, sequence)).await?
        else {
            return Ok(None);
        };
        let previous = usage_rows::load_previous_event(&self.pool, &record).await?;
        let intervening_provider_errors = if let Some(previous) = &previous {
            usage_rows::count_errors_between(&self.pool, previous, &record).await?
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
