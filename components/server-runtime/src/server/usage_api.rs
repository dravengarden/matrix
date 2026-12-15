//! Usage, executor and provider reset handlers.

use super::*;
use crate::store::supply::{BillingMode, Card, ChargeKind, CostProvenance, Facet};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize)]
pub struct PassiveSpendEntryPayload {
    pub receipt_id: String,
    pub contribution_key: String,
    pub account_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entitlement_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offering_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offering_revision: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pricing_revision: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub downstream_host: Option<String>,
    pub cost_provenance: CostProvenance,
    pub cost_usd_micros: Option<i64>,
    pub billing_mode: BillingMode,
    pub charge_kind: ChargeKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<i64>,
    pub entry_count: i64,
    pub recorded_at_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PassiveSpendProjectionPayload {
    pub spend_entries: Vec<PassiveSpendEntryPayload>,
    pub total_rows: i64,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub earliest_recorded_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_recorded_at_ms: Option<i64>,
}

pub(crate) async fn project_passive_spend(
    store: &Store,
    owner: &str,
) -> anyhow::Result<PassiveSpendProjectionPayload> {
    let aggregate = store.aggregate_passive_spend(owner).await?;
    if aggregate.buckets.is_empty() {
        return Ok(PassiveSpendProjectionPayload {
            spend_entries: Vec::new(),
            total_rows: aggregate.total_rows,
            truncated: aggregate.truncated,
            earliest_recorded_at_ms: aggregate.earliest_recorded_at_ms,
            latest_recorded_at_ms: aggregate.latest_recorded_at_ms,
        });
    }
    let account_labels: BTreeMap<String, String> = match store.provider_accounts(owner).await {
        Ok(reg) => reg
            .accounts
            .into_iter()
            .map(|a| (a.id.as_str().to_owned(), a.label))
            .collect(),
        Err(error) => {
            tracing::warn!(%error, "passive spend account label lookup failed");
            BTreeMap::new()
        }
    };
    let provider_labels: BTreeMap<String, String> =
        match super::supply_api::load_all_cards(store, owner, Facet::Provider).await {
            Ok(cards) => cards
                .into_iter()
                .filter_map(|(_, card)| match card {
                    Card::Provider {
                        provider_key,
                        label,
                        ..
                    } => Some((provider_key, label)),
                    _ => None,
                })
                .collect(),
            Err(error) => {
                tracing::warn!(%error, "passive spend provider label lookup failed");
                BTreeMap::new()
            }
        };
    let model_labels: BTreeMap<String, String> =
        match super::supply_api::load_all_cards(store, owner, Facet::Model).await {
            Ok(cards) => cards
                .into_iter()
                .filter_map(|(pin, card)| match card {
                    Card::Model { canonical_id, .. } => Some((pin.id, canonical_id)),
                    _ => None,
                })
                .collect(),
            Err(error) => {
                tracing::warn!(%error, "passive spend model label lookup failed");
                BTreeMap::new()
            }
        };
    let agent_labels: BTreeMap<String, String> = match store.agents(owner).await {
        Ok(agents) => agents.into_iter().map(|(id, a)| (id, a.name)).collect(),
        Err(error) => {
            tracing::warn!(%error, "passive spend agent label lookup failed");
            BTreeMap::new()
        }
    };

    let spend_entries = aggregate
        .buckets
        .into_iter()
        .enumerate()
        .map(|(idx, bucket)| {
            let cost_usd_micros = match bucket.cost_provenance {
                CostProvenance::Unknown => None,
                CostProvenance::Reported | CostProvenance::Estimated => {
                    bucket.total_cost_usd_micros
                }
            };
            let account_label = account_labels.get(&bucket.account_id).cloned();
            let provider_label = bucket
                .provider_key
                .as_ref()
                .and_then(|key| provider_labels.get(key))
                .cloned();
            let model_label = bucket
                .model_id
                .as_ref()
                .and_then(|id| model_labels.get(id))
                .cloned();
            let agent_label = bucket
                .agent_id
                .as_ref()
                .and_then(|id| agent_labels.get(id))
                .cloned();
            PassiveSpendEntryPayload {
                receipt_id: format!("agg:{idx}"),
                contribution_key: "sql_rollup".to_owned(),
                account_id: bucket.account_id,
                account_label,
                entitlement_id: bucket.entitlement_id,
                provider_key: bucket.provider_key,
                provider_label,
                offering_id: None,
                offering_revision: None,
                model_id: bucket.model_id,
                model_label,
                runtime: None,
                agent_id: bucket.agent_id,
                agent_label,
                pricing_revision: None,
                downstream_host: bucket.downstream_host,
                cost_provenance: bucket.cost_provenance,
                cost_usd_micros,
                billing_mode: bucket.billing_mode,
                charge_kind: bucket.charge_kind,
                input_tokens: None,
                output_tokens: None,
                entry_count: bucket.row_count,
                recorded_at_ms: bucket.latest_recorded_at_ms,
            }
        })
        .collect();
    Ok(PassiveSpendProjectionPayload {
        spend_entries,
        total_rows: aggregate.total_rows,
        truncated: aggregate.truncated,
        earliest_recorded_at_ms: aggregate.earliest_recorded_at_ms,
        latest_recorded_at_ms: aggregate.latest_recorded_at_ms,
    })
}

pub async fn usage_response_for_owner(
    state: &AppState,
    snapshot: crate::usage::UsageSnapshot,
    owner: Option<&str>,
) -> Response {
    let bindings = state.usage.plugin_bindings();
    let enriched = crate::usage::with_session_usage(
        snapshot,
        &state.hub.session_list(),
        &state.provider_catalog,
        &bindings,
    );
    let mut payload = match serde_json::to_value(&enriched) {
        Ok(value) => value,
        Err(_) => return Json(enriched).into_response(),
    };
    if let (Some(store), Some(owner)) = (state.store.as_ref(), owner.filter(|o| !o.is_empty())) {
        match project_passive_spend(store, owner).await {
            Ok(projection) => {
                if let (Some(obj), Ok(passive_val)) =
                    (payload.as_object_mut(), serde_json::to_value(&projection))
                {
                    obj.insert("passive".to_owned(), passive_val);
                }
            }
            Err(error) => {
                tracing::warn!(%error, "passive spend ledger projection failed");
            }
        }
    }
    ([(header::CACHE_CONTROL, "no-store")], Json(payload)).into_response()
}

pub async fn api_usage(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
) -> Response {
    let owner = authenticated
        .as_ref()
        .map(|Extension(auth)| auth.principal.user_id.as_str());
    usage_response_for_owner(&state, state.usage.snapshot().await, owner).await
}

pub async fn api_usage_executors(State(state): State<Arc<AppState>>) -> Response {
    match state.usage.execution_settings().await {
        Ok(settings) => Json(settings).into_response(),
        Err(error) => {
            tracing::warn!(%error, "usage execution settings read failed");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "Usage execution settings are unavailable",
            )
                .into_response()
        }
    }
}

pub async fn api_usage_executor_update(
    State(state): State<Arc<AppState>>,
    Path(provider): Path<String>,
    Json(request): Json<UsageExecutorUpdate>,
) -> Response {
    match state
        .usage
        .set_execution_machine(&provider, request.machine_id)
        .await
    {
        Ok(()) => api_usage_executors(State(state)).await,
        Err(error) => {
            tracing::warn!(%error, "usage execution settings update failed");
            (StatusCode::BAD_REQUEST, "Could not save usage Machine. Select an enrolled Machine and an account with a usage collector.").into_response()
        }
    }
}

pub fn usage_response(state: &AppState, snapshot: crate::usage::UsageSnapshot) -> Response {
    let bindings = state.usage.plugin_bindings();
    Json(crate::usage::with_session_usage(
        snapshot,
        &state.hub.session_list(),
        &state.provider_catalog,
        &bindings,
    ))
    .into_response()
}

pub async fn api_usage_refresh(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    Query(query): Query<UsageRefreshQuery>,
) -> Response {
    let owner = authenticated
        .as_ref()
        .map(|Extension(auth)| auth.principal.user_id.as_str());
    // One global refresh covers every account the caller sees, named ones
    // included, instead of one client request per account.
    if let Some(owner) = owner {
        provider_accounts::usage::refresh_owner_accounts(&state.accounts, owner);
    }
    if query.wait == Some(false) {
        return match state.usage.request_refresh(None).await {
            Ok(snapshot) => usage_response_for_owner(&state, snapshot, owner).await,
            Err(error) => (StatusCode::BAD_REQUEST, error.to_string()).into_response(),
        };
    }
    usage_response_for_owner(&state, state.usage.refresh().await, owner).await
}

pub async fn api_usage_provider_refresh(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    axum::extract::Path(provider): axum::extract::Path<String>,
    Query(query): Query<UsageRefreshQuery>,
) -> Response {
    let owner = authenticated
        .as_ref()
        .map(|Extension(auth)| auth.principal.user_id.as_str());
    let result = if query.wait == Some(false) {
        state.usage.request_refresh(Some(&provider)).await
    } else {
        state.usage.refresh_provider(&provider).await
    };
    match result {
        Ok(snapshot) => usage_response_for_owner(&state, snapshot, owner).await,
        Err(error) => (StatusCode::BAD_REQUEST, error.to_string()).into_response(),
    }
}

pub async fn api_usage_activity(
    State(state): State<Arc<AppState>>,
    Path(provider): Path<String>,
    Query(query): Query<UsageActivityQuery>,
) -> Response {
    let bindings = state.usage.plugin_bindings();
    let Some(binding) = bindings
        .iter()
        .find(|binding| binding.account == provider && binding.activity)
    else {
        return (
            StatusCode::NOT_FOUND,
            "provider does not expose usage activity",
        )
            .into_response();
    };
    let Some(store) = state.store.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "provider usage persistence is unavailable",
        )
            .into_response();
    };
    let allowed_models = binding
        .activity_models
        .iter()
        .map(|entry| entry.id.as_str())
        .collect::<Vec<_>>();
    let allowed_agents = binding
        .activity_agents
        .iter()
        .map(|entry| entry.id.as_str())
        .collect::<Vec<_>>();
    let filter = match parse_usage_activity_filter(&query, &allowed_models, &allowed_agents) {
        Ok(filter) => filter,
        Err(error) => return (StatusCode::BAD_REQUEST, error).into_response(),
    };
    match store
        .provider_usage_activity(
            &provider,
            filter.from_ms,
            filter.to_ms,
            &filter.agents,
            &filter.models,
        )
        .await
    {
        Ok(mut activity) => {
            if let Some(object) = activity.as_object_mut() {
                object.insert("window".to_owned(), filter.window.into());
                object.insert("observedAtMs".to_owned(), crate::usage::now_ms().into());
            }
            Json(state.usage.decorate_activity(&provider, activity).await).into_response()
        }
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

pub async fn api_provider_reset(
    State(state): State<Arc<AppState>>,
    Path(provider): Path<String>,
    Json(request): Json<ResetRequest>,
) -> Response {
    if !reset_provider_supported(&state, &provider) {
        return (
            StatusCode::BAD_REQUEST,
            "provider does not support usage resets",
        )
            .into_response();
    }
    if request.confirm != "confirm" {
        return (StatusCode::BAD_REQUEST, "confirmation must be confirm").into_response();
    }
    let key = new_reset_idempotency_key();
    if let Some(store) = state.store.as_ref() {
        let _ = store
            .append_provider_action_log(
                &provider,
                "manual",
                "started",
                "preflight",
                "Manual reset attempt started",
                Some(&request.expected_credit_id),
                Some(&key),
                now_ms(),
            )
            .await;
    }
    match state
        .usage
        .consume_nearest_reset(&provider, &key, Some(&request.expected_credit_id))
        .await
    {
        Ok(result) => {
            if let Some(store) = state.store.as_ref() {
                let _ = store
                    .append_provider_action_log(
                        &provider,
                        "manual",
                        "succeeded",
                        "provider_response",
                        &result.outcome,
                        result.credit_id.as_deref(),
                        Some(&key),
                        now_ms(),
                    )
                    .await;
            }
            Json(result).into_response()
        }
        Err(error) => {
            if let Some(store) = state.store.as_ref() {
                let status = if error.call_may_have_reached_provider {
                    "unknown"
                } else {
                    "failed"
                };
                let phase = if error.call_may_have_reached_provider {
                    "consume"
                } else {
                    "preflight"
                };
                let _ = store
                    .append_provider_action_log(
                        &provider,
                        "manual",
                        status,
                        phase,
                        &error.to_string(),
                        error.credit_id.as_deref(),
                        Some(&key),
                        now_ms(),
                    )
                    .await;
            }
            // Machine-readable: only `reset_failed` says nothing was sent;
            // the shared Web handler treats anything else as unknown.
            let code = if error.call_may_have_reached_provider {
                "reset_outcome_unknown"
            } else {
                "reset_failed"
            };
            (
                StatusCode::CONFLICT,
                Json(
                    serde_json::json!({"error":{"code":code,"message":error.to_string(),
                    "credit_id":error.credit_id}}),
                ),
            )
                .into_response()
        }
    }
}

pub async fn api_provider_reset_schedule(
    State(state): State<Arc<AppState>>,
    Path(provider): Path<String>,
    Json(request): Json<ResetScheduleRequest>,
) -> Response {
    if !reset_provider_supported(&state, &provider) {
        return (
            StatusCode::BAD_REQUEST,
            "provider does not support usage resets",
        )
            .into_response();
    }
    if request.confirm != "confirm" {
        return (StatusCode::BAD_REQUEST, "confirmation must be confirm").into_response();
    }
    if request.fire_at_ms < now_ms().saturating_add(60_000) {
        return (
            StatusCode::BAD_REQUEST,
            "schedule must be at least one minute in the future",
        )
            .into_response();
    }
    let Some(store) = state.store.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "persistent scheduling unavailable",
        )
            .into_response();
    };
    let key = new_reset_idempotency_key();
    if let Err(error) = store
        .upsert_provider_reset(&provider, request.fire_at_ms, &key)
        .await
    {
        return (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
    }
    let _ = store
        .append_provider_action_log(
            &provider,
            "scheduled",
            "scheduled",
            "timer",
            "Reset scheduled",
            None,
            Some(&key),
            now_ms(),
        )
        .await;
    state
        .usage
        .set_reset_schedule(
            &provider,
            Some(crate::usage::ResetSchedule {
                fire_at_ms: request.fire_at_ms,
            }),
        )
        .await;
    Json(state.usage.snapshot().await).into_response()
}

pub async fn api_provider_reset_cancel(
    State(state): State<Arc<AppState>>,
    Path(provider): Path<String>,
) -> Response {
    if !reset_provider_supported(&state, &provider) {
        return (
            StatusCode::BAD_REQUEST,
            "provider does not support usage resets",
        )
            .into_response();
    }
    let Some(store) = state.store.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "persistent scheduling unavailable",
        )
            .into_response();
    };
    if let Err(error) = store.delete_provider_reset(&provider).await {
        return (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
    }
    let _ = store
        .append_provider_action_log(
            &provider,
            "scheduled",
            "cancelled",
            "timer",
            "Scheduled reset cancelled",
            None,
            None,
            now_ms(),
        )
        .await;
    state.usage.set_reset_schedule(&provider, None).await;
    StatusCode::NO_CONTENT.into_response()
}

/// Service collector lanes are Service-wide; a named account's lane
/// (`account-<id>`, its credit IDs, outcomes and diagnostics) is visible only
/// to the account's owner. The filter runs in SQL before the row limit. HTTP
/// and MCP (`usage.logs`) read through this handler; the diagnostics view
/// never lists named lanes.
pub async fn api_usage_logs(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
) -> Response {
    let Some(store) = state.store.as_ref() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "persistent logs unavailable",
        )
            .into_response();
    };
    let lanes = match store.provider_accounts(&auth.principal.user_id).await {
        Ok(registry) => registry
            .accounts
            .iter()
            .map(|account| provider_accounts::usage::reset::lane(&account.id))
            .collect::<Vec<_>>(),
        Err(error) => {
            return (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response();
        }
    };
    match store.visible_provider_action_logs(100, &lanes).await {
        Ok(logs) => Json(logs).into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}

/// A committed Service credential supersedes a usage authentication failure.
/// Machine reconnects re-distribute an unchanged generation and must not call this.
pub fn usage_credentials_changed(
    state: &Arc<AppState>,
    statuses: &[crate::provider_service::ProviderAuthenticationStatus],
) {
    for status in statuses
        .iter()
        .filter(|status| status.account_id.is_default())
    {
        let usage = state.usage.clone();
        let provider_id = status.provider_id.clone();
        tokio::spawn(async move { usage.credentials_changed(&provider_id).await });
    }
}

/// Read the current authorized membership. No collector or refresh admission.
pub async fn api_identity_usage(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(account): Path<String>,
) -> Response {
    let Some(store) = state.store.as_ref() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let owner = &auth.principal.user_id;
    let Ok(registry) = store.provider_accounts(owner).await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Ok(groups) = store
        .account_groups(owner, &registry, |p| {
            provider_accounts::metadata::group_method(&state.accounts, p)
        })
        .await
    else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let root = |id: &str| {
        groups
            .get(id)
            .map(|g| g.primary_identity_id.as_ref().unwrap_or(&g.identity_id))
    };
    let bindings = registry
        .accounts
        .iter()
        .filter(|a| {
            let id = a.id.as_str();
            !a.revoking
                && (id == account || (root(&account).is_some() && root(id) == root(&account)))
        })
        .flat_map(|a| {
            // The same portable Credential may have served several Runtimes.
            // Use signed schema membership, never a Vendor or label match.
            let mut providers = if a.portable_credentials {
                state
                    .provider_catalog
                    .portable_account_scope(&a.provider_id)
            } else {
                Vec::new()
            };
            providers.push(a.provider_id.clone());
            providers
                .into_iter()
                .map(move |provider| (provider, a.id.as_str()))
        })
        .collect::<Vec<_>>();
    let credentials = bindings
        .iter()
        .map(|(p, id)| (p.as_str(), *id))
        .collect::<Vec<_>>();
    if !credentials.iter().any(|(_, id)| *id == account) {
        return StatusCode::NOT_FOUND.into_response();
    }
    match store.identity_usage(owner, &credentials, now_ms()).await {
        Ok(report) => (
            [(axum::http::header::CACHE_CONTROL, "no-store")],
            Json(report),
        )
            .into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

#[cfg(test)]
mod passive_spend_projection_tests {
    use super::*;
    use crate::admin::AdminRole;
    use crate::product_auth::ProductPrincipal;
    use crate::prompt_origin::RequestCaller;
    use crate::server::capability_exposure::test_support::OWNER_ID;
    use crate::store::supply::PassiveSpendRecord;
    use axum::body::to_bytes;
    use serde_json::Value;

    fn auth_for(owner: &str) -> AuthenticatedProductRequest {
        AuthenticatedProductRequest {
            principal: ProductPrincipal {
                user_id: owner.to_owned(),
                username: owner.to_owned(),
                role: AdminRole::Owner,
            },
            caller: RequestCaller::Person,
            cookie_session: None,
            device_identity: None,
            permissions: None,
        }
    }

    async fn decode_json(response: Response) -> Value {
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn api_usage_projects_owner_scoped_passive_spend_preserving_zero_and_provenance() {
        let fixture = peer_notices::tests::fixture().await;
        let state = fixture.state.clone();
        let store = state.store.as_ref().unwrap();
        let acc_a = "11111111-1111-4111-8111-111111111111";
        let acc_b = "22222222-2222-4222-8222-222222222222";
        let reg = format!(
            r#"{{"revision":1,"accounts":[{{"id":"{acc_a}","provider_id":"matrix-pi","label":"OpenRouter Main","enabled":true,"portable_credentials":true}},{{"id":"{acc_b}","provider_id":"matrix-pi","label":"Relace Tools","enabled":true,"portable_credentials":true}}],"defaults":{{}}}}"#
        );
        store
            .execute_for_test(&format!(
                "INSERT OR REPLACE INTO provider_account_registries VALUES ('{OWNER_ID}',1,'{reg}')"
            ))
            .await
            .unwrap();

        // $0.00 reported cost (must stay reported + 0, never unknown)
        store
            .append_passive_spend(
                OWNER_ID,
                &PassiveSpendRecord {
                    receipt_id: "rcpt-zero".into(),
                    contribution_key: "turn:1".into(),
                    account_id: acc_a.into(),
                    entitlement_id: Some("ent-or".into()),
                    provider_key: Some("openrouter".into()),
                    offering_id: Some("off-1".into()),
                    offering_revision: Some(1),
                    model_id: Some("mdl-1".into()),
                    runtime: Some("pi".into()),
                    agent_id: Some("agt-1".into()),
                    pricing_revision: Some(1),
                    downstream_host: Some("anthropic".into()),
                    cost_provenance: CostProvenance::Reported,
                    cost_usd_micros: Some(0),
                    billing_mode: BillingMode::ApiUsd,
                    charge_kind: ChargeKind::Turn,
                    input_tokens: Some(100),
                    output_tokens: Some(50),
                    recorded_at_ms: 3_000,
                },
            )
            .await
            .unwrap();

        // Estimated tool charge on second billing account
        store
            .append_passive_spend(
                OWNER_ID,
                &PassiveSpendRecord {
                    receipt_id: "rcpt-tool".into(),
                    contribution_key: "tool:op-1".into(),
                    account_id: acc_b.into(),
                    entitlement_id: Some("ent-relace".into()),
                    provider_key: Some("relace".into()),
                    offering_id: Some("off-2".into()),
                    offering_revision: Some(1),
                    model_id: Some("mdl-2".into()),
                    runtime: Some("pi".into()),
                    agent_id: Some("agt-1".into()),
                    pricing_revision: Some(2),
                    downstream_host: None,
                    cost_provenance: CostProvenance::Estimated,
                    cost_usd_micros: Some(125_000),
                    billing_mode: BillingMode::ApiUsd,
                    charge_kind: ChargeKind::Tool,
                    input_tokens: Some(500),
                    output_tokens: None,
                    recorded_at_ms: 2_000,
                },
            )
            .await
            .unwrap();

        // Unknown cost provenance (must serialize cost_usd_micros: null, never 0)
        store
            .append_passive_spend(
                OWNER_ID,
                &PassiveSpendRecord {
                    receipt_id: "rcpt-unknown".into(),
                    contribution_key: "turn:2".into(),
                    account_id: acc_a.into(),
                    entitlement_id: None,
                    provider_key: Some("custom-lab".into()),
                    offering_id: None,
                    offering_revision: None,
                    model_id: None,
                    runtime: Some("pi".into()),
                    agent_id: None,
                    pricing_revision: None,
                    downstream_host: None,
                    cost_provenance: CostProvenance::Unknown,
                    cost_usd_micros: None,
                    billing_mode: BillingMode::ApiUsd,
                    charge_kind: ChargeKind::Turn,
                    input_tokens: None,
                    output_tokens: None,
                    recorded_at_ms: 1_000,
                },
            )
            .await
            .unwrap();

        // Foreign owner row must never leak to OWNER_ID
        store
            .append_passive_spend(
                "foreign-owner",
                &PassiveSpendRecord {
                    receipt_id: "rcpt-foreign".into(),
                    contribution_key: "turn:foreign".into(),
                    account_id: "99999999-9999-4999-8999-999999999999".into(),
                    entitlement_id: None,
                    provider_key: Some("openrouter".into()),
                    offering_id: None,
                    offering_revision: None,
                    model_id: None,
                    runtime: Some("pi".into()),
                    agent_id: None,
                    pricing_revision: None,
                    downstream_host: None,
                    cost_provenance: CostProvenance::Reported,
                    cost_usd_micros: Some(9_999_999),
                    billing_mode: BillingMode::ApiUsd,
                    charge_kind: ChargeKind::Turn,
                    input_tokens: None,
                    output_tokens: None,
                    recorded_at_ms: 4_000,
                },
            )
            .await
            .unwrap();

        let owner_resp = api_usage(State(state.clone()), Some(Extension(auth_for(OWNER_ID)))).await;
        assert_eq!(owner_resp.status(), StatusCode::OK);
        let body = decode_json(owner_resp).await;
        assert_eq!(body["passive"]["total_rows"], 3);
        assert_eq!(body["passive"]["truncated"], false);
        let entries = body["passive"]["spend_entries"].as_array().unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0]["account_id"], acc_a);
        assert_eq!(entries[0]["account_label"], "OpenRouter Main");
        assert_eq!(entries[0]["cost_provenance"], "reported");
        assert_eq!(entries[0]["cost_usd_micros"], 0);
        assert_eq!(entries[0]["entry_count"], 1);
        assert_eq!(entries[0]["downstream_host"], "anthropic");

        assert_eq!(entries[1]["account_id"], acc_b);
        assert_eq!(entries[1]["account_label"], "Relace Tools");
        assert_eq!(entries[1]["cost_provenance"], "estimated");
        assert_eq!(entries[1]["cost_usd_micros"], 125_000);
        assert_eq!(entries[1]["charge_kind"], "tool");
        assert_eq!(entries[1]["entry_count"], 1);

        assert_eq!(entries[2]["cost_provenance"], "unknown");
        assert!(entries[2]["cost_usd_micros"].is_null());
        assert_eq!(entries[2]["entry_count"], 1);
        assert!(
            !body
                .to_string()
                .contains("99999999-9999-4999-8999-999999999999")
        );

        // Foreign owner sees only their own row
        let foreign_resp = api_usage(
            State(state.clone()),
            Some(Extension(auth_for("foreign-owner"))),
        )
        .await;
        let foreign_body = decode_json(foreign_resp).await;
        assert_eq!(foreign_body["passive"]["total_rows"], 1);
        let foreign_entries = foreign_body["passive"]["spend_entries"].as_array().unwrap();
        assert_eq!(foreign_entries.len(), 1);
        assert_eq!(foreign_entries[0]["cost_usd_micros"], 9_999_999);

        // Unauthenticated caller sees no owner ledger rows
        let anon_resp = api_usage(State(state), None).await;
        let anon_body = decode_json(anon_resp).await;
        assert!(anon_body.get("passive").is_none());
    }

    #[tokio::test]
    async fn api_usage_aggregates_over_500_rows_without_truncation_and_pages_over_100_model_labels()
    {
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = fixture.state.clone();
        let store = state.store.as_ref().unwrap();

        // Seed 105 model cards so the 105th model sits past the first 100-card page.
        let mut last_model_pin = None;
        for i in 0..105_u32 {
            let pin = store
                .append_supply(
                    OWNER_ID,
                    None,
                    &Card::Model {
                        canonical_id: format!("model-canonical-{i:03}"),
                        maker: "openrouter".into(),
                        lineage: crate::store::supply::Lineage::Exact,
                    },
                )
                .await
                .unwrap();
            if i == 104 {
                last_model_pin = Some(pin);
            }
        }
        let target_model = last_model_pin.unwrap();
        let acc = "44444444-4444-4444-8444-444444444444";

        // Insert 525 ledger rows (exceeds the old 500-row cap) at 1_000 micros each.
        for i in 0..525_i64 {
            store
                .append_passive_spend(
                    OWNER_ID,
                    &PassiveSpendRecord {
                        receipt_id: format!("rcpt-{i:04}"),
                        contribution_key: "turn:1".into(),
                        account_id: acc.into(),
                        entitlement_id: Some("ent-bulk0001".into()),
                        provider_key: Some("openrouter".into()),
                        offering_id: None,
                        offering_revision: None,
                        model_id: Some(target_model.id.clone()),
                        runtime: Some("pi".into()),
                        agent_id: None,
                        pricing_revision: Some(1),
                        downstream_host: Some("fireworks".into()),
                        cost_provenance: CostProvenance::Reported,
                        cost_usd_micros: Some(1_000),
                        billing_mode: BillingMode::ApiUsd,
                        charge_kind: ChargeKind::Turn,
                        input_tokens: Some(10),
                        output_tokens: Some(5),
                        recorded_at_ms: 10_000 + i,
                    },
                )
                .await
                .unwrap();
        }

        let resp = api_usage(State(state), Some(Extension(auth_for(OWNER_ID)))).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = decode_json(resp).await;
        assert_eq!(body["passive"]["total_rows"], 525);
        assert_eq!(body["passive"]["truncated"], false);
        assert_eq!(body["passive"]["earliest_recorded_at_ms"], 10_000);
        assert_eq!(body["passive"]["latest_recorded_at_ms"], 10_524);
        let entries = body["passive"]["spend_entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["entry_count"], 525);
        assert_eq!(entries[0]["cost_usd_micros"], 525_000);
        assert_eq!(entries[0]["model_label"], "model-canonical-104");
    }
}
