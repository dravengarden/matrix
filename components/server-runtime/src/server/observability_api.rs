//! Health, version, metrics, observability ingestion, diagnostic logs and the
//! usage broadcast.

use super::*;
mod perf;
pub use perf::api_observability_perf;

pub async fn healthz(State(state): State<Arc<AppState>>) -> Response {
    if !state.runtime_health.is_healthy(state.store.is_some()) {
        return (StatusCode::SERVICE_UNAVAILABLE, "background task degraded").into_response();
    }
    if state
        .persistence_health
        .as_ref()
        .is_some_and(|health| !health.is_healthy())
    {
        (StatusCode::SERVICE_UNAVAILABLE, "persistence degraded").into_response()
    } else {
        "ok".into_response()
    }
}

/// A build identifier the SPA polls to detect a frontend rollout. `index.html`
/// references the content-hashed JS/CSS bundles, so hashing it keeps `/version`
/// aligned with the files currently exposed through the stable web-root path.
pub async fn version(State(state): State<Arc<AppState>>) -> Response {
    let web_root = state
        .web_roots
        .current(false)
        .await
        .unwrap_or_else(|| state.web_root.clone());
    match tokio::fs::read(web_root.join("index.html")).await {
        Ok(bytes) => Json(VersionResponse {
            version: content_hash(&bytes),
        })
        .into_response(),
        Err(error) => {
            tracing::warn!(%error, web_root = %state.web_root.display(), "reading web version failed");
            (StatusCode::NOT_FOUND, "UI not built").into_response()
        }
    }
}

pub async fn api_metrics(
    State(state): State<Arc<AppState>>,
    query: Result<
        Query<crate::memory_observability::MemorySchemaQuery>,
        axum::extract::rejection::QueryRejection,
    >,
) -> Response {
    use crate::memory_observability::{MEMORY_SCHEMA_ERROR, MemorySchema, RuntimeMemoryFields};
    let Ok(Query(query)) = query else {
        return analytical_bad_request(MEMORY_SCHEMA_ERROR);
    };
    let memory = match MemorySchema::resolve(query.memory_schema) {
        Ok(MemorySchema::Provider) => RuntimeMemoryFields::not_installed(),
        Ok(MemorySchema::Legacy) => legacy_service_memory(),
        Err(error) => return analytical_bad_request(error),
    };
    let sessions_live = state.hub.session_list().len();
    let (db_bytes, events_rows, sessions_deleted) = match &state.store {
        Some(s) => s.observed_storage_metrics().await.unwrap_or((0, 0, 0)),
        None => (0, i64::try_from(state.hub.event_total()).unwrap_or(0), 0),
    };
    let runtime = state.runtime_router.stats();
    let code_cache = state.code.code_cache.metrics();
    let hub_memory = state.hub.memory_stats();
    no_store(
        Json(Metrics {
            db_bytes,
            events_rows,
            sessions_live,
            sessions_deleted,
            memory,
            persistence_pending: state.persistence_health.as_ref().map_or(0, |h| h.pending()),
            persistence_pending_bytes: state
                .persistence_health
                .as_ref()
                .map_or(0, |h| h.pending_bytes()),
            persistence_dropped: state.persistence_health.as_ref().map_or(0, |h| h.dropped()),
            persistence_failed_batches: state
                .persistence_health
                .as_ref()
                .map_or(0, |h| h.failed_batches()),
            persistence_last_error: state
                .persistence_health
                .as_ref()
                .and_then(|h| h.last_error()),
            incident_writes_lost: incident_writes_lost(&state),
            runtime_connected: state.runtime_router.has_connected_runtime(),
            runtime_workers: runtime.workers,
            runtime_busy_workers: runtime.busy_workers,
            runtime_draining_workers: runtime.draining_workers,
            runtime_handoff_workers: runtime.handoff_workers,
            runtime_pending_commands: runtime.pending_commands,
            code_cache_bytes: code_cache.bytes,
            code_cache_hits: code_cache.hits,
            code_cache_misses: code_cache.misses,
            code_cache_evictions: code_cache.evictions,
            observability_pending: state.observability.health().pending(),
            observability_pending_bytes: state.observability.health().pending_bytes(),
            observability_duplicate_batches: state.observability.health().duplicate_batches(),
            observability_failed_file_batches: state.observability.health().failed_file_batches(),
            observability_failed_incident_batches: state
                .observability
                .health()
                .failed_incident_batches(),
            observability_dropped_export_batches: state
                .observability
                .health()
                .dropped_export_batches(),
            observability_accepted_batches: state.observability.health().accepted_batches(),
            observability_dropped_batches: state.observability.health().dropped_batches(),
            observability_failed_log_batches: state.observability.health().failed_log_batches(),
            observability_failed_metric_batches: state
                .observability
                .health()
                .failed_metric_batches(),
            observability_failed_trace_batches: state.observability.health().failed_trace_batches(),
            observability_rejected_export_items: state
                .observability
                .health()
                .rejected_export_items(),
            hub_session_count: hub_memory.session_count,
            hub_hot_log_bytes: hub_memory.hot_log_bytes,
            hub_broadcast_last_bytes: hub_memory.broadcast_last_bytes,
        })
        .into_response(),
    )
}

fn legacy_service_memory() -> crate::memory_observability::RuntimeMemoryFields {
    let daemon = daemon_memory();
    let cgroup = crate::memory_observability::own_cgroup_memory().unwrap_or_default();
    crate::memory_observability::RuntimeMemoryFields {
        daemon_rss_bytes: Some(daemon.rss_bytes),
        daemon_rss_peak_bytes: Some(daemon.rss_peak_bytes),
        cgroup_memory_bytes: Some(cgroup.current_bytes),
        cgroup_memory_peak_bytes: Some(cgroup.peak_bytes),
        provider: None,
    }
}

pub async fn api_observability_batch(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Json(mut batch): Json<TelemetryBatch>,
) -> Response {
    if batch
        .context
        .session_id
        .as_deref()
        .is_some_and(|session| !session_is_visible(&state.hub, &authenticated.principal, session))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    // The browser cannot forge a different Machine association for a session.
    batch.context.machine_id = batch
        .context
        .session_id
        .as_deref()
        .and_then(|session| state.hub.session_info(session))
        .map(|session| session.meta.machine_id);
    match state
        .observability
        .submit(&authenticated.principal.user_id, batch)
    {
        Ok(()) => (StatusCode::ACCEPTED, Json(SubmitReceipt { accepted: true })).into_response(),
        Err(message)
            if matches!(
                message,
                "observability queue full" | "observability unavailable"
            ) =>
        {
            (StatusCode::SERVICE_UNAVAILABLE, message).into_response()
        }
        Err(message) => (StatusCode::BAD_REQUEST, message).into_response(),
    }
}

pub async fn api_observability_incidents(State(state): State<Arc<AppState>>) -> Response {
    let Some(store) = state.store.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "incident ledger unavailable",
        )
            .into_response();
    };
    match store.runtime_incidents(200).await {
        Ok(incidents) => Json(incidents).into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

// ProductOrAdminOperator is enforced by HTTP middleware and by the MCP
// route adapter. The latter always provides the current product principal;
// a real admin-cookie request takes the separate admin branch, never a
// product Owner's sees_every_session shortcut.
fn observability_scope(
    state: &AppState,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    headers: &HeaderMap,
) -> Result<cowboy::observability_overview::PrincipalScope, StatusCode> {
    use cowboy::observability_overview::PrincipalScope;
    if let Some(Extension(auth)) = authenticated {
        if !auth.principal.can_reorder() {
            return Err(StatusCode::FORBIDDEN);
        }
        return Ok(if state.product_auth_enabled {
            PrincipalScope::Product(auth.principal.user_id)
        } else {
            PrincipalScope::All
        });
    }
    require_admin_role(&state.hub, headers, crate::admin::AdminRole::Operator)?;
    Ok(PrincipalScope::All)
}

fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

// The v1 SPA shipped a closed, six-domain decoder. A cached PWA must be
// able to read the rest of its evidence even after the Controller gains a
// new registry domain. Modern clients opt into the full projection; no
// record is removed from storage or the typed digest.
fn extended_signal_domains(headers: &HeaderMap) -> bool {
    headers
        .get("x-matrix-signal-domains")
        .is_some_and(|value| value == "extended")
}

fn project_signal_domains(
    mut value: serde_json::Value,
    extended: bool,
    field: &str,
    omitted: &str,
) -> serde_json::Value {
    if extended {
        return value;
    }
    let Some(rows) = value
        .get_mut(field)
        .and_then(serde_json::Value::as_array_mut)
    else {
        return value;
    };
    let before = rows.len();
    rows.retain(|row| {
        matches!(
            row["domain"].as_str(),
            Some("transcript" | "richtext" | "draft" | "queue" | "delivery" | "network")
        )
    });
    let removed = before - rows.len();
    if removed > 0 {
        value[omitted] = value[omitted]
            .as_u64()
            .unwrap_or(0)
            .saturating_add(removed as u64)
            .into();
        value["omitted_extended_domains"] = removed.into();
    }
    value
}

pub(super) fn analytical_bad_request(message: &'static str) -> Response {
    no_store(
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error":message})),
        )
            .into_response(),
    )
}

fn analytical_read_error(error: cowboy::observability_overview::ReadError) -> Response {
    use cowboy::observability_overview::ReadError;
    if let ReadError::Invalid(message) = error {
        return analytical_bad_request(message);
    }
    let status = if error == ReadError::Busy {
        StatusCode::TOO_MANY_REQUESTS
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    let mut response =
        no_store((status, Json(serde_json::json!({"error":error.message()}))).into_response());
    if error == ReadError::Busy {
        response.headers_mut().insert(
            header::RETRY_AFTER,
            axum::http::HeaderValue::from_static("2"),
        );
    }
    response
}

pub async fn api_observability_overview(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    headers: HeaderMap,
    query: Result<
        Query<cowboy::observability_overview::OverviewQuery>,
        axum::extract::rejection::QueryRejection,
    >,
) -> Response {
    let scope = match observability_scope(&state, authenticated, &headers) {
        Ok(scope) => scope,
        Err(status) => return no_store(status.into_response()),
    };
    let Query(query) = match query {
        Ok(query) => query,
        Err(_) => return analytical_bad_request(cowboy::analytical_query::OVERVIEW_QUERY_FIELDS),
    };
    let sources = cowboy::observability_overview::OverviewSources {
        frontend_performance_store: state.frontend_performance_store.clone(),
        logs_dir: state.logs_dir.clone(),
        ui_logs: state.ui_logs.clone(),
        observability: state.observability.clone(),
        store: state.store.clone(),
        hub: state.hub.clone(),
        pilot_scope: crate::config::schema::frontend_performance_scope(&state.service_config)
            .into(),
    };
    no_store(
        match state
            .observability_cache
            .overview(sources, scope, query)
            .await
        {
            Ok(value) => {
                let mut value = project_signal_domains(
                    value,
                    extended_signal_domains(&headers),
                    "anomaly_rollups",
                    "omitted_anomaly_rollups",
                );
                value["native_purge"] =
                    super::native_conversation_gc::overview(state.store.as_ref()).await;
                Json(value).into_response()
            }
            Err(error) => analytical_read_error(error),
        },
    )
}

pub async fn api_observability_ui_anomalies(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    headers: HeaderMap,
    query: Result<
        Query<cowboy::observability_overview::UiAnomaliesQuery>,
        axum::extract::rejection::QueryRejection,
    >,
) -> Response {
    let scope = match observability_scope(&state, authenticated, &headers) {
        Ok(scope) => scope,
        Err(status) => return no_store(status.into_response()),
    };
    let Query(query) = match query {
        Ok(query) => query,
        Err(_) => return analytical_bad_request(cowboy::ui_logs::UI_QUERY_FIELDS),
    };
    no_store(
        match state
            .observability_cache
            .ui_anomalies(state.ui_logs.clone(), scope, query)
            .await
        {
            Ok(value) => Json(project_signal_domains(
                value,
                extended_signal_domains(&headers),
                "items",
                "omitted_items",
            ))
            .into_response(),
            Err(error) => analytical_read_error(error),
        },
    )
}

pub async fn api_signal_digest(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    headers: HeaderMap,
    query: Result<
        Query<super::signal_digest::DigestQuery>,
        axum::extract::rejection::QueryRejection,
    >,
) -> Response {
    let scope = match observability_scope(&state, authenticated, &headers) {
        Ok(scope) => scope,
        Err(status) => return no_store(status.into_response()),
    };
    let Query(query) = match query {
        Ok(query) => query,
        Err(_error) => {
            return analytical_bad_request(
                "signal_digest accepts day (UTC epoch day), offset, limit <= 50",
            );
        }
    };
    no_store(
        match super::signal_digest::read(&state, scope, query).await {
            Ok(value) => Json(value).into_response(),
            Err(error) if error.to_string().starts_with("digest_read_busy:") => {
                analytical_read_error(cowboy::observability_overview::ReadError::Busy)
            }
            Err(error) => {
                super::signal_digest::report_api_failure("read", &error);
                StatusCode::SERVICE_UNAVAILABLE.into_response()
            }
        },
    )
}

pub async fn api_signal_triage(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    headers: HeaderMap,
    Json(request): Json<super::signal_digest::TriageRequest>,
) -> Response {
    let scope = match observability_scope(&state, authenticated, &headers) {
        Ok(scope) => scope,
        Err(status) => return no_store(status.into_response()),
    };
    no_store(
        match super::signal_digest::change(&state, scope, request).await {
            Ok(value) => Json(value).into_response(),
            Err(error) => {
                super::signal_digest::report_api_failure("triage", &error);
                (
                    StatusCode::BAD_REQUEST,
                    "triage update refused; check key, action and deployed regression lock",
                )
                    .into_response()
            }
        },
    )
}

pub async fn api_otlp(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    Path(signal): Path<crate::otlp::Signal>,
    Query(query): Query<OtlpQuery>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        != Some("application/x-protobuf")
        || headers.contains_key(axum::http::header::CONTENT_ENCODING)
    {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    match state.observability.submit_browser_otlp(
        &authenticated.principal.user_id,
        signal,
        &query.batch_id,
        &body,
        crate::config::schema::frontend_performance_scope(&state.service_config),
    ) {
        // All three standard Export*ServiceResponse messages encode a complete
        // success as empty protobuf. Acknowledgement means bounded admission,
        // not guaranteed persistence or delivery by the optional exporter.
        Ok(()) => (
            StatusCode::OK,
            [(axum::http::header::CONTENT_TYPE, "application/x-protobuf")],
            Vec::<u8>::new(),
        )
            .into_response(),
        Err("frontend performance pilot disabled") => StatusCode::FORBIDDEN.into_response(),
        Err("observability queue full" | "observability unavailable") => {
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

/// Takes the diagnostic records of the browser UI. A success says that the
/// store has them, or that this Matrix has no store for them. Any other
/// outcome of the store can be retried on the idle lane.
pub async fn api_ui_logs(
    State(state): State<Arc<AppState>>,
    Extension(authenticated): Extension<AuthenticatedProductRequest>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if headers.contains_key(axum::http::header::CONTENT_ENCODING) {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    let content_type = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .map(str::trim);
    // Allow both `application/json` (fetch) and `text/plain` (`navigator.sendBeacon`).
    if !matches!(content_type, Some("application/json" | "text/plain")) {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    let Ok(batch) = serde_json::from_slice::<crate::ui_logs::UiLogBatch>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    // Older clients have no dataset header. Every new spool upload binds to
    // the exact Service/principal dataset it adopted, including retries of
    // immutable legacy batch bodies. A replacement Service must not accept it.
    if let Some(dataset) = headers.get("x-cowboy-dataset")
        && !dataset.to_str().ok().is_some_and(|value| {
            super::sync_dataset::matches(&state.service_id, &authenticated.principal, value)
        })
    {
        return StatusCode::CONFLICT.into_response();
    }
    match state
        .ui_logs
        .submit(&authenticated.principal.user_id, batch)
        .await
    {
        Ok(
            crate::ui_logs::UiLogAdmission::Accepted(_) | crate::ui_logs::UiLogAdmission::Discarded,
        ) => StatusCode::NO_CONTENT.into_response(),
        Ok(crate::ui_logs::UiLogAdmission::Dropped) => {
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
        Err("UI batch principal changed") => StatusCode::FORBIDDEN.into_response(),
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

/// Fan every usage change out to all clients. A short settle window folds the
/// start and end of concurrent collections into fewer frames.
pub async fn run_usage_broadcast(state: Arc<AppState>) {
    let mut changes = state.usage.subscribe();
    while changes.changed().await.is_ok() {
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        changes.borrow_and_update();
        let bindings = state.usage.plugin_bindings();
        let snapshot = crate::usage::with_session_usage(
            state.usage.snapshot().await,
            &state.hub.session_list(),
            &state.provider_catalog,
            &bindings,
        );
        match serde_json::to_value(snapshot) {
            Ok(snapshot) => state.hub.broadcast_usage(snapshot),
            Err(error) => tracing::warn!(%error, "encoding usage broadcast"),
        }
    }
}

pub fn selected_activity_filters(
    value: Option<&str>,
    allowed: &[&str],
) -> Result<Vec<String>, &'static str> {
    let Some(value) = value.filter(|value| !value.is_empty() && *value != "all") else {
        return Ok(Vec::new());
    };
    let mut selected = Vec::new();
    for item in value.split(',') {
        if item == "all" || !allowed.contains(&item) {
            return Err("invalid activity filter");
        }
        if !selected.iter().any(|existing| existing == item) {
            selected.push(item.to_owned());
        }
    }
    Ok(selected)
}

pub fn parse_usage_activity_filter(
    query: &UsageActivityQuery,
    allowed_models: &[&str],
    allowed_agents: &[&str],
) -> Result<UsageActivityFilter, &'static str> {
    let now = now_ms();
    let (window, from_ms, to_ms) = match (query.from_ms, query.to_ms) {
        (Some(from_ms), Some(to_ms))
            if from_ms > 0
                && to_ms > from_ms
                && to_ms <= now.saturating_add(5 * 60_000)
                && to_ms.saturating_sub(from_ms) <= 30 * 86_400_000 =>
        {
            ("custom".to_owned(), from_ms, to_ms)
        }
        (Some(_), Some(_)) => return Err("invalid activity time range"),
        (None, None) => {
            let window = query.window.as_deref().unwrap_or("24h");
            let window_seconds = match window {
                "1h" => 3_600,
                "2h" => 2 * 3_600,
                "4h" => 4 * 3_600,
                "6h" => 6 * 3_600,
                "8h" => 8 * 3_600,
                "12h" => 12 * 3_600,
                "24h" => 24 * 3_600,
                "7d" => 7 * 86_400,
                "14d" => 14 * 86_400,
                "30d" => 30 * 86_400,
                _ => return Err("invalid activity window"),
            };
            (
                window.to_owned(),
                now.saturating_sub(i64::from(window_seconds) * 1_000),
                now,
            )
        }
        _ => return Err("activity time range requires both boundaries"),
    };
    Ok(UsageActivityFilter {
        window,
        from_ms,
        to_ms,
        models: selected_activity_filters(query.model.as_deref(), allowed_models)?,
        agents: selected_activity_filters(query.agent.as_deref(), allowed_agents)?,
    })
}

pub fn reset_provider_supported(state: &AppState, provider: &str) -> bool {
    state
        .usage
        .reset_provider_ids()
        .iter()
        .any(|id| id == provider)
}

pub fn selected_log_filters(
    value: Option<&str>,
    allowed: &[&str],
) -> Result<Vec<String>, &'static str> {
    match value {
        None | Some("") | Some("all") => Ok(Vec::new()),
        Some(value) => {
            let mut selected = Vec::new();
            for item in value.split(',') {
                if item == "all" || !allowed.contains(&item) {
                    return Err("invalid diagnostic log filter");
                }
                if !selected.iter().any(|existing| existing == item) {
                    selected.push(item.to_owned());
                }
            }
            Ok(selected)
        }
    }
}

pub fn decode_log_cursor(value: Option<&str>) -> Result<Option<DiagnosticLogCursor>, &'static str> {
    let Some(value) = value else {
        return Ok(None);
    };
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(value)
        .map_err(|_| "invalid diagnostic log cursor")?;
    let cursor: DiagnosticLogCursor =
        serde_json::from_slice(&bytes).map_err(|_| "invalid diagnostic log cursor")?;
    if cursor.occurred_at_ms <= 0 || cursor.id.is_empty() || cursor.id.len() > 512 {
        return Err("invalid diagnostic log cursor");
    }
    Ok(Some(cursor))
}

pub fn encode_log_cursor(item: &crate::store::DiagnosticLogSummary) -> Option<String> {
    serde_json::to_vec(&DiagnosticLogCursor {
        occurred_at_ms: item.occurred_at_ms,
        id: item.id.clone(),
    })
    .ok()
    .map(|value| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value))
}

pub fn parse_diagnostic_log_filter(
    query: &DiagnosticLogsQuery,
) -> Result<crate::store::DiagnosticLogFilter, &'static str> {
    let now = now_ms();
    let (since_ms, until_ms) = match (query.from_ms, query.to_ms) {
        (Some(from_ms), Some(to_ms))
            if from_ms > 0
                && to_ms > from_ms
                && to_ms <= now.saturating_add(5 * 60_000)
                && to_ms.saturating_sub(from_ms) <= 365 * 86_400_000 =>
        {
            (from_ms, to_ms)
        }
        (Some(_), Some(_)) => return Err("invalid diagnostic log time range"),
        (None, None) => {
            let window_seconds = match query.window.as_deref().unwrap_or("7d") {
                "1h" => 3_600,
                "24h" => 86_400,
                "7d" => 7 * 86_400,
                "30d" => 30 * 86_400,
                _ => return Err("invalid diagnostic log window"),
            };
            (now.saturating_sub(i64::from(window_seconds) * 1_000), now)
        }
        _ => return Err("diagnostic log time range requires both boundaries"),
    };
    let session_ref = query
        .session
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    if session_ref.as_ref().is_some_and(|value| {
        value.len() > 128
            || !value.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':' | b'.')
            })
    }) {
        return Err("invalid diagnostic log session");
    }
    let cursor = decode_log_cursor(query.cursor.as_deref())?;
    Ok(crate::store::DiagnosticLogFilter {
        since_ms,
        until_ms,
        kinds: selected_log_filters(
            query.kind.as_deref(),
            &[
                "session_error",
                "provider_error",
                "cache_anomaly",
                "automation",
            ],
        )?,
        severities: selected_log_filters(
            query.severity.as_deref(),
            &["info", "warning", "error", "critical"],
        )?,
        states: selected_log_filters(
            query.state.as_deref(),
            &[
                "active",
                "recovered",
                "failed",
                "succeeded",
                "observed",
                "scheduled",
                "started",
                "retrying",
                "unknown",
                "cancelled",
            ],
        )?,
        agents: selected_log_filters(query.agent.as_deref(), &["codex", "claude"])?,
        session_ref,
        cursor_ms: cursor.as_ref().map(|value| value.occurred_at_ms),
        cursor_id: cursor.map(|value| value.id),
        limit: query.limit.unwrap_or(25).clamp(1, 100),
    })
}

pub async fn api_diagnostic_logs(
    State(state): State<Arc<AppState>>,
    Query(query): Query<DiagnosticLogsQuery>,
) -> Response {
    let Some(store) = state.store.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "diagnostic logs unavailable",
        )
            .into_response();
    };
    let filter = match parse_diagnostic_log_filter(&query) {
        Ok(filter) => filter,
        Err(message) => return (StatusCode::BAD_REQUEST, message).into_response(),
    };
    match store.diagnostic_logs(&filter).await {
        Ok(mut items) => {
            let has_more = items.len() > usize::try_from(filter.limit).unwrap_or(100);
            items.truncate(usize::try_from(filter.limit).unwrap_or(100));
            let next_cursor = has_more && !items.is_empty();
            Json(DiagnosticLogPage {
                next_cursor: next_cursor
                    .then(|| items.last().and_then(encode_log_cursor))
                    .flatten(),
                items,
            })
            .into_response()
        }
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

pub async fn api_diagnostic_log_detail(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Response {
    let Some(store) = state.store.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "diagnostic logs unavailable",
        )
            .into_response();
    };
    if id.is_empty() || id.len() > 512 {
        return (StatusCode::BAD_REQUEST, "invalid diagnostic log id").into_response();
    }
    match store.diagnostic_log_detail(&id).await {
        Ok(Some(detail)) => Json(detail).into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

fn incident_writes_lost(state: &AppState) -> u64 {
    let store = state.store.as_ref();
    store.map_or(0, |store| store.incident_writes_lost())
}

pub async fn prometheus_metrics(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if !crate::product_auth::metrics_scrape_allowed(peer, &headers) {
        tracing::info!(reason = "forwarded", "metrics_rejected");
        return StatusCode::NOT_FOUND.into_response();
    }
    let sessions_live = state.hub.session_list().len();
    let (db_bytes, events_rows, sessions_deleted) = match &state.store {
        Some(store) => store.observed_storage_metrics().await.unwrap_or((0, 0, 0)),
        None => (0, i64::try_from(state.hub.event_total()).unwrap_or(0), 0),
    };
    let health = state.persistence_health.as_ref();
    let runtime = state.runtime_router.stats();
    let runtime_connected = state.runtime_router.has_connected_runtime();
    let daemon_memory = daemon_memory();
    let cgroup_memory = crate::memory_observability::own_cgroup_memory().unwrap_or_default();
    let hub_memory = state.hub.memory_stats();
    let body = format!(
        "# TYPE cowboy_up gauge\ncowboy_up {}\n# TYPE cowboy_database_bytes gauge\ncowboy_database_bytes {db_bytes}\n# TYPE cowboy_events_rows gauge\ncowboy_events_rows {events_rows}\n# TYPE cowboy_sessions gauge\ncowboy_sessions{{state=\"live\"}} {sessions_live}\ncowboy_sessions{{state=\"deleted\"}} {sessions_deleted}\n# TYPE cowboy_daemon_rss_bytes gauge\ncowboy_daemon_rss_bytes {}\n# TYPE cowboy_daemon_rss_peak_bytes gauge\ncowboy_daemon_rss_peak_bytes {}\n# TYPE cowboy_cgroup_memory_bytes gauge\ncowboy_cgroup_memory_bytes {}\n# TYPE cowboy_cgroup_memory_peak_bytes gauge\ncowboy_cgroup_memory_peak_bytes {}\n# TYPE cowboy_persistence_pending gauge\ncowboy_persistence_pending {}\n# TYPE cowboy_persistence_pending_bytes gauge\ncowboy_persistence_pending_bytes {}\n# TYPE cowboy_hub_hot_log_bytes gauge\ncowboy_hub_hot_log_bytes {}\n# TYPE cowboy_hub_broadcast_last_bytes gauge\ncowboy_hub_broadcast_last_bytes {}\n# TYPE cowboy_persistence_dropped_total counter\ncowboy_persistence_dropped_total {}\n# TYPE cowboy_persistence_failed_batches_total counter\ncowboy_persistence_failed_batches_total {}\n# TYPE cowboy_persistence_healthy gauge\ncowboy_persistence_healthy {}\n# TYPE cowboy_runtime_connected gauge\ncowboy_runtime_connected {}\n# TYPE cowboy_runtime_workers gauge\ncowboy_runtime_workers {}\n# TYPE cowboy_runtime_busy_workers gauge\ncowboy_runtime_busy_workers {}\n# TYPE cowboy_runtime_draining_workers gauge\ncowboy_runtime_draining_workers {}\n# TYPE cowboy_runtime_handoff_workers gauge\ncowboy_runtime_handoff_workers {}\n# TYPE cowboy_runtime_pending_commands gauge\ncowboy_runtime_pending_commands {}\n# TYPE cowboy_observability_pending gauge\ncowboy_observability_pending {}\n# TYPE cowboy_observability_accepted_batches_total counter\ncowboy_observability_accepted_batches_total {}\n# TYPE cowboy_observability_dropped_batches_total counter\ncowboy_observability_dropped_batches_total {}\n# TYPE cowboy_observability_failed_log_batches_total counter\ncowboy_observability_failed_log_batches_total {}\n# TYPE cowboy_observability_failed_metric_batches_total counter\ncowboy_observability_failed_metric_batches_total {}\n",
        u8::from(state.runtime_health.is_healthy(state.store.is_some()) && runtime_connected),
        daemon_memory.rss_bytes,
        daemon_memory.rss_peak_bytes,
        cgroup_memory.current_bytes,
        cgroup_memory.peak_bytes,
        health.map_or(0, |h| h.pending()),
        health.map_or(0, |h| h.pending_bytes()),
        hub_memory.hot_log_bytes,
        hub_memory.broadcast_last_bytes,
        health.map_or(0, |h| h.dropped()),
        health.map_or(0, |h| h.failed_batches()),
        u8::from(health.is_none_or(|h| h.is_healthy())),
        u8::from(runtime_connected),
        runtime.workers,
        runtime.busy_workers,
        runtime.draining_workers,
        runtime.handoff_workers,
        runtime.pending_commands,
        state.observability.health().pending(),
        state.observability.health().accepted_batches(),
        state.observability.health().dropped_batches(),
        state.observability.health().failed_log_batches(),
        state.observability.health().failed_metric_batches(),
    );
    let body = body
        + &state.observability.health().prometheus()
        + &crate::transcript_anchors::METRICS.prometheus()
        + &notifications::COUNTERS.prometheus()
        + &format!(
            "# TYPE matrix_incident_writes_lost_total counter\nmatrix_incident_writes_lost_total {}\n",
            incident_writes_lost(&state)
        )
        + &state.hub.residency_prometheus()
        + &health.map_or_else(String::new, |health| health.writer_backlog_prometheus());
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        body,
    )
        .into_response()
}

#[cfg(test)]
mod analytical_tests {
    use super::*;
    use serde_json::{Value, json};
    use tower::ServiceExt as _;

    fn req(path: &str) -> axum::http::Request<Body> {
        axum::http::Request::builder()
            .uri(path)
            .extension(AuthenticatedProductRequest {
                principal: ProductPrincipal {
                    user_id: "observer-test".into(),
                    username: "operator".into(),
                    role: crate::admin::AdminRole::Operator,
                },
                caller: crate::prompt_origin::RequestCaller::Person,
                cookie_session: None,
                device_identity: None,
                permissions: None,
            })
            .body(Body::empty())
            .unwrap()
    }

    async fn body(response: Response) -> Value {
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        serde_json::from_slice(
            &axum::body::to_bytes(response.into_body(), 64 * 1024)
                .await
                .unwrap(),
        )
        .unwrap()
    }

    /// UI logs whose store answers every statement with `rows`.
    fn ui_logs(dir: &std::path::Path, rows: &Value) -> cowboy::ui_logs::UiLogs {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let program = dir.join("vela");
        let answer = json!({"coverage":"complete", "truncated":false, "rows":rows});
        std::fs::write(
            &program,
            format!("#!/bin/sh\ncat > /dev/null\necho '{answer}'\n"),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        cowboy::ui_logs::UiLogs::new(
            "http://127.0.0.1:1",
            crate::vela::sql::Reader::new(program, dir.into()),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn legacy_pwa_observability_projection_keeps_its_closed_domain_enum() {
        let mut fixture = super::super::peer_notices::tests::fixture().await;
        let now = chrono::Utc::now().timestamp_millis() - 1000;
        let owner = cowboy::ui_logs::signal_owner_key("observer-test");
        let rows = [
            "signals.client_dropped",
            "network.anomaly.ws_close_abnormal",
        ]
        .map(|code| {
            json!({"oldest_ms":now, "total":2, "count":1, "latest_ms":now, "ts_ms":now,
                "key":"0".repeat(32), "severity":"warning", "code":code,
                "owner":owner, "first_owner":owner, "last_owner":owner,
                "surface":"desktop", "build":"fixture"})
        });
        Arc::get_mut(&mut fixture.state).unwrap().ui_logs =
            ui_logs(fixture._root.path(), &json!(rows));
        let app = Router::new()
            .route(
                "/api/observability/overview",
                get(api_observability_overview),
            )
            .route(
                "/api/observability/ui-anomalies",
                get(api_observability_ui_anomalies),
            )
            .with_state(fixture.state.clone());
        for (path, field) in [
            ("/api/observability/ui-anomalies?window=1h", "items"),
            ("/api/observability/overview?window=1h", "anomaly_rollups"),
        ] {
            let legacy = body(app.clone().oneshot(req(path)).await.unwrap()).await;
            let rows = legacy[field].as_array().unwrap();
            assert!(rows.iter().any(|row| row["domain"] == "network"));
            assert!(rows.iter().all(|row| row["domain"] != "signals"));
            let mut extended = req(path);
            extended
                .headers_mut()
                .insert("x-matrix-signal-domains", "extended".parse().unwrap());
            let extended = body(app.clone().oneshot(extended).await.unwrap()).await;
            assert!(
                extended[field]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["domain"] == "signals")
            );
        }
    }

    #[tokio::test]
    async fn negotiated_memory_projection_keeps_operational_metrics_without_a_provider() {
        let fixture = super::super::peer_notices::tests::fixture().await;
        let app = Router::new()
            .route("/api/metrics", get(api_metrics))
            .route(
                "/api/observability/overview",
                get(api_observability_overview),
            )
            .with_state(fixture.state.clone());
        let get = |path| {
            let app = app.clone();
            async move { body(app.oneshot(req(path)).await.unwrap()).await }
        };
        let legacy = get("/api/metrics").await;
        assert!(legacy["daemon_rss_bytes"].is_number());
        assert!(legacy.get("memory_schema").is_none());
        let modern = get("/api/metrics?memory_schema=2").await;
        assert_eq!(modern["memory_schema"], 2);
        assert_eq!(modern["memory_availability"], "not_installed");
        assert_eq!(modern["cgroup_peak_source"], "unavailable");
        assert!(modern["daemon_rss_bytes"].is_null());
        assert!(modern["cgroup_memory_peak_bytes"].is_null());
        assert!(modern["sessions_live"].is_number());
        assert!(modern["events_rows"].is_number());
        let overview = get("/api/observability/overview?window=1h&memory_schema=2").await;
        assert_eq!(overview["storage"]["runtime"]["memory_schema"], 2);
        assert!(overview["storage"]["runtime"]["daemon_rss_bytes"].is_null());
        let legacy = get("/api/observability/overview?window=1h").await;
        assert!(legacy["storage"]["runtime"].get("memory_schema").is_none());
    }

    #[tokio::test]
    async fn signal_upload_rejects_replaced_dataset_even_for_same_principal() {
        let mut fixture = super::super::peer_notices::tests::fixture().await;
        Arc::get_mut(&mut fixture.state).unwrap().ui_logs = ui_logs(
            fixture._root.path(),
            &json!([{"oldest_ms":null, "total":0}]),
        );
        let app = Router::new()
            .route("/api/telemetry/ui-logs", post(api_ui_logs))
            .with_state(fixture.state.clone());
        let mut request = req("/api/telemetry/ui-logs");
        *request.method_mut() = axum::http::Method::POST;
        request
            .headers_mut()
            .insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
        request.headers_mut().insert(
            "x-cowboy-dataset",
            format!("dataset-{}", "a".repeat(64)).parse().unwrap(),
        );
        *request.body_mut() = Body::from(json!({"principal":"observer-test","batch_id":"fixture-batch",
            "events":[{"code":"signals.client_dropped","level":"warning","fields":{"cause":"overflow","count":1,"channel":"ui"}}]}).to_string());
        let refused = app.clone().oneshot(request).await.unwrap();
        assert_eq!(refused.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn analytical_http_gui_preset_alias_cache_and_fixed_rejections() {
        let mut fixture = super::super::peer_notices::tests::fixture().await;
        // An empty but readable store of UI logs makes the preset observation cacheable.
        Arc::get_mut(&mut fixture.state).unwrap().ui_logs = ui_logs(
            fixture._root.path(),
            &json!([{"oldest_ms":null, "total":0}]),
        );
        let app = Router::new()
            .route(
                "/api/observability/overview",
                get(api_observability_overview),
            )
            .route(
                "/api/observability/ui-anomalies",
                get(api_observability_ui_anomalies),
            )
            .with_state(fixture.state.clone());
        let first = app
            .clone()
            .oneshot(req("/api/observability/overview?window=1d"))
            .await
            .unwrap();
        assert_eq!(first.status(), StatusCode::OK);
        let first = body(first).await;
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        let gui = app
            .clone()
            .oneshot(req(
                "/api/observability/overview?window=24h&surface=all&engine=all&include_trends=true",
            ))
            .await
            .unwrap();
        assert_eq!(gui.status(), StatusCode::OK);
        let gui = body(gui).await;
        assert_eq!(first["window"], "1d");
        assert_eq!(gui["window"], "24h");
        assert_eq!(gui["resolved_query"]["window"]["canonical"], "24h");
        assert_eq!(gui["to_ms"], first["to_ms"], "same cached observation");
        for (path, message) in [
            (
                "/api/observability/overview?window=raw-sentinel",
                "window must be <N>(m|h|d) between 5m and 30d",
            ),
            (
                "/api/observability/overview?raw_sentinel=1",
                cowboy::analytical_query::OVERVIEW_QUERY_FIELDS,
            ),
            (
                "/api/observability/ui-anomalies?window=2h&from_ms=1",
                "pass either window (<N>(m|h|d), 5m..30d) or from_ms/to_ms, not both",
            ),
            (
                "/api/observability/ui-anomalies?raw_sentinel=1",
                cowboy::ui_logs::UI_QUERY_FIELDS,
            ),
        ] {
            let response = app.clone().oneshot(req(path)).await.unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            assert_eq!(body(response).await, json!({"error":message}));
        }
        // One permit-bearing custom refresh, one retryable refusal.
        let path = "/api/observability/overview?window=2h&refresh=true";
        let (a, b) = tokio::join!(
            app.clone().oneshot(req(path)),
            app.clone().oneshot(req(path))
        );
        let (a, b) = (a.unwrap(), b.unwrap());
        let (ok, busy) = if a.status() == StatusCode::OK {
            (a, b)
        } else {
            (b, a)
        };
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(busy.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(busy.headers()[header::RETRY_AFTER], "2");
        assert_eq!(
            body(busy).await,
            json!({"error":cowboy::analytical_query::BUSY_ERROR})
        );
    }
}
