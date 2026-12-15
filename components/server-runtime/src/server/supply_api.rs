//! Owner-only Model Supply HTTP endpoints (`/api/supply/...`, Wave P9-B:
//! `req-v2p901`, `req-v2p902`, `req-v2p904`, `req-v2p905`, `req-v2p906`, `req-v2p907`).
//!
//! Every endpoint requires an authenticated person with `AdminRole::Owner`,
//! strictly scopes reads and writes to `auth.principal.user_id`, and never
//! returns raw API keys, vault payloads, or foreign-owner rows.

use super::*;
use crate::admin::AdminRole;
use crate::store::supply::{
    Card, Evidence, Facet, Lineage, Pin, Protocol, ServingHostPin, SpecializedToolGrant, Task,
    ToolGrantTask,
};
use crate::supply::custody::vault_current_generation;
use serde_json::json;
use std::collections::BTreeMap;

mod custom;
mod grants;
mod pins;

pub use custom::api_save_custom_endpoint;
#[cfg(test)]
pub(crate) use custom::save_custom_endpoint_with_resolver;
pub use grants::{api_issue_tool_grant, api_revoke_tool_grant};
pub use pins::api_save_serving_host_pin;

const DEFAULT_OFFERING_LIMIT: u16 = 50;
const MAX_OFFERING_LIMIT: u16 = 100;
const MAX_CATALOG_PAGES: usize = 64;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/supply/overview", get(api_supply_overview))
        .route("/api/supply/passive-spend", get(api_supply_passive_spend))
        .route(
            "/api/supply/custom-endpoints",
            post(api_save_custom_endpoint).layer(DefaultBodyLimit::max(128 * 1024)),
        )
        .route("/api/supply/tool-grants", post(api_issue_tool_grant))
        .route(
            "/api/supply/tool-grants/{grant_id}/revoke",
            post(api_revoke_tool_grant),
        )
        .route(
            "/api/supply/serving-host-pins",
            post(api_save_serving_host_pin),
        )
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SupplyOverviewQuery {
    pub provider_id: Option<String>,
    pub task: Option<Task>,
    pub after: Option<String>,
    pub limit: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderView {
    pub provider_id: String,
    pub revision: i64,
    pub provider_key: String,
    pub descriptor_digest: String,
    pub label: String,
    pub endpoint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelView {
    pub model_id: String,
    pub revision: i64,
    pub canonical_id: String,
    pub maker: String,
    pub lineage: Lineage,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfferingView {
    pub offering_id: String,
    pub offering_revision: i64,
    pub provider_id: String,
    pub provider_revision: i64,
    pub provider_key: String,
    pub provider_label: String,
    pub model_id: String,
    pub model_revision: i64,
    pub canonical_id: String,
    pub maker: String,
    pub lineage: Lineage,
    pub remote_id: String,
    pub endpoint: String,
    pub protocol: Protocol,
    pub pricing_revision: i64,
    pub context_window: u32,
    pub data_policy: String,
    pub zdr_supported: bool,
    pub serving_hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serving_host_pin: Option<ServingHostPin>,
    pub capabilities: BTreeMap<String, Evidence>,
    pub task: Task,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OfferingsPageMeta {
    pub limit: u16,
    pub has_more: bool,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomEndpointView {
    pub provider_id: String,
    pub provider_revision: i64,
    pub provider_key: String,
    pub revision: i64,
    pub label: String,
    pub origin: String,
    pub path: String,
    pub base_url: String,
    pub protocol: Protocol,
    pub models: Vec<String>,
    pub credential_generation: i64,
    pub descriptor_digest: String,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(default)]
    pub offerings_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupplyAccountView {
    pub account_id: String,
    pub label: String,
    pub provider_id: String,
    pub provider_key: String,
    pub billing_mode: String,
    pub entitlement_id: Option<String>,
    pub credential_generation: i64,
    pub agent_initiated_allowed: bool,
    pub ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupplyAgentView {
    pub agent_id: String,
    pub label: String,
    pub current_revision: i64,
    pub runtime: String,
    pub backend_id: String,
    pub account_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolGrantView {
    pub grant_id: String,
    pub task: ToolGrantTask,
    pub tool_id: String,
    pub tool_revision: i64,
    pub offering_id: String,
    pub offering_revision: i64,
    pub agent_id: String,
    pub agent_revision: i64,
    pub account_id: String,
    pub credential_generation: i64,
    pub entitlement_id: String,
    pub usd_cap_micros: i64,
    pub spent_usd_micros: i64,
    pub held_usd_micros: i64,
    pub expires_at_ms: i64,
    pub revoked: bool,
    pub created_at_ms: i64,
    pub revoked_at_ms: Option<i64>,
}

impl From<SpecializedToolGrant> for ToolGrantView {
    fn from(g: SpecializedToolGrant) -> Self {
        Self {
            grant_id: g.grant_id,
            task: g.task,
            tool_id: g.tool_id,
            tool_revision: g.tool_revision,
            offering_id: g.offering.id,
            offering_revision: g.offering.revision,
            agent_id: g.agent.id,
            agent_revision: g.agent.revision,
            account_id: g.account_id,
            credential_generation: g.credential_generation,
            entitlement_id: g.entitlement_id,
            usd_cap_micros: g.cap_usd_micros,
            spent_usd_micros: g.spent_usd_micros,
            held_usd_micros: g.held_usd_micros,
            expires_at_ms: g.expires_at_ms,
            revoked: g.revoked,
            created_at_ms: g.created_at_ms,
            revoked_at_ms: g.revoked_at_ms,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SavedServingHostPin {
    pub scope_key: String,
    pub offering_id: String,
    pub offering_revision: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_revision: Option<i64>,
    pub pinned_hosts: Vec<String>,
    pub allow_fallbacks: bool,
    pub require_zdr: bool,
    pub data_collection_deny: bool,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupplyOverviewResponse {
    pub providers: Vec<ProviderView>,
    pub models: Vec<ModelView>,
    pub offerings: Vec<OfferingView>,
    pub offerings_page: OfferingsPageMeta,
    pub custom_endpoints: Vec<CustomEndpointView>,
    pub accounts: Vec<SupplyAccountView>,
    pub agents: Vec<SupplyAgentView>,
    pub tool_grants: Vec<ToolGrantView>,
    pub serving_host_pins: Vec<SavedServingHostPin>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveCustomEndpointRequest {
    pub provider_key: String,
    pub label: String,
    pub base_url: String,
    pub protocol: Protocol,
    #[serde(default)]
    pub auth: Option<String>,
    pub models: Vec<String>,
    pub api_token: String,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub expected_revision: Option<i64>,
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub provider_revision: Option<i64>,
    #[serde(default)]
    pub credential_generation: Option<i64>,
    #[serde(default)]
    pub owner_confirmed_origin_change: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssueToolGrantRequest {
    pub owner_confirmed: bool,
    #[serde(default)]
    pub operation_id: Option<String>,
    pub agent_id: String,
    pub agent_revision: i64,
    pub task: ToolGrantTask,
    pub offering_id: String,
    pub offering_revision: i64,
    #[serde(default)]
    pub tool_id: Option<String>,
    #[serde(default)]
    pub tool_revision: Option<i64>,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub credential_generation: Option<i64>,
    #[serde(default)]
    pub entitlement_id: Option<String>,
    pub usd_cap_micros: i64,
    pub expires_at_ms: i64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevokeToolGrantRequest {
    #[serde(default = "default_true")]
    pub owner_confirmed: bool,
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveServingHostPinRequest {
    pub offering_id: String,
    pub offering_revision: i64,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub agent_revision: Option<i64>,
    #[serde(default)]
    pub pinned_hosts: Vec<String>,
    #[serde(default)]
    pub allow_fallbacks: bool,
    #[serde(default)]
    pub require_zdr: bool,
    #[serde(default)]
    pub data_collection_deny: bool,
}

pub(super) fn error_response(
    status: StatusCode,
    code: &str,
    message: impl Into<String>,
) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "error": { "code": code, "message": message.into() } })),
    )
        .into_response()
}

pub(super) fn no_store_json<T: Serialize>(status: StatusCode, body: &T) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

pub(super) fn require_owner(
    authenticated: Option<&Extension<AuthenticatedProductRequest>>,
    person_only: bool,
) -> Result<&str, Box<Response>> {
    let Some(Extension(auth)) = authenticated else {
        return Err(Box::new(error_response(
            StatusCode::UNAUTHORIZED,
            "authentication_required",
            "Owner authentication is required",
        )));
    };
    if auth.principal.role != AdminRole::Owner || (person_only && !auth.is_person()) {
        return Err(Box::new(error_response(
            StatusCode::FORBIDDEN,
            "owner_only",
            "This supply endpoint requires an authenticated Owner",
        )));
    }
    let owner = auth.principal.user_id.trim();
    if owner.is_empty() {
        return Err(Box::new(error_response(
            StatusCode::FORBIDDEN,
            "owner_only",
            "Authenticated owner identity is missing",
        )));
    }
    Ok(owner)
}

pub(super) fn require_store(state: &AppState) -> Result<&Store, Box<Response>> {
    state.store.as_ref().ok_or_else(|| {
        Box::new(error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "Persistent storage is unavailable",
        ))
    })
}

pub(crate) async fn load_all_cards(
    store: &Store,
    owner: &str,
    facet: Facet,
) -> anyhow::Result<Vec<(Pin, Card)>> {
    let mut out = Vec::new();
    let mut cursor = String::new();
    for _ in 0..MAX_CATALOG_PAGES {
        let batch = store.supply_cards(owner, facet, &cursor, 100).await?;
        let count = batch.len();
        if let Some((last, _)) = batch.last() {
            cursor.clone_from(&last.id);
        }
        out.extend(batch);
        if count < 100 {
            break;
        }
    }
    Ok(out)
}

pub(super) fn pin_scope_key(
    offering_id: &str,
    offering_revision: i64,
    agent_id: Option<&str>,
    agent_revision: Option<i64>,
) -> String {
    match (agent_id, agent_revision) {
        (Some(aid), Some(arev)) => {
            format!("agent:{aid}@{arev}:{offering_id}@{offering_revision}")
        }
        (Some(aid), None) => format!("agent:{aid}:{offering_id}@{offering_revision}"),
        _ => format!("offering:{offering_id}@{offering_revision}"),
    }
}

type ProviderLookupMap = BTreeMap<(String, i64), (String, String)>;
type ModelLookupMap = BTreeMap<(String, i64), (String, String, Lineage)>;

async fn load_providers_and_custom_endpoints(
    store: &Store,
    owner: &str,
    accounts: &[SupplyAccountView],
) -> anyhow::Result<(
    Vec<ProviderView>,
    ProviderLookupMap,
    Vec<CustomEndpointView>,
)> {
    let provider_cards = load_all_cards(store, owner, Facet::Provider).await?;
    let mut providers = Vec::with_capacity(provider_cards.len());
    let mut provider_map = BTreeMap::new();
    let mut custom_endpoints = Vec::new();
    for (pin, card) in provider_cards {
        let Card::Provider {
            provider_key,
            descriptor_digest,
            label,
            endpoint,
        } = card
        else {
            continue;
        };
        provider_map.insert(
            (pin.id.clone(), pin.revision),
            (provider_key.clone(), label.clone()),
        );
        if let Ok((Some((rev, ..)), _)) = store
            .custom_endpoint_state(owner, &provider_key, Some(&pin.id))
            .await
            && let Ok(record) = store.load_custom_endpoint(owner, &provider_key, rev).await
        {
            let account_id = accounts
                .iter()
                .find(|a| a.provider_key == provider_key && a.provider_id == "matrix-pi")
                .map(|a| a.account_id.clone());
            custom_endpoints.push(CustomEndpointView {
                provider_id: pin.id.clone(),
                provider_revision: pin.revision,
                provider_key: record.provider_key,
                revision: record.revision,
                label: record.label,
                origin: record.origin,
                path: record.path,
                base_url: record.base_url,
                protocol: record.protocol,
                offerings_count: record.models.len(),
                models: record.models,
                credential_generation: record.credential_generation,
                descriptor_digest: record.descriptor_digest,
                created_at_ms: record.created_at_ms,
                account_id,
            });
        }
        providers.push(ProviderView {
            provider_id: pin.id,
            revision: pin.revision,
            provider_key,
            descriptor_digest,
            label,
            endpoint,
        });
    }
    Ok((providers, provider_map, custom_endpoints))
}

async fn load_models(
    store: &Store,
    owner: &str,
) -> anyhow::Result<(Vec<ModelView>, ModelLookupMap)> {
    let model_cards = load_all_cards(store, owner, Facet::Model).await?;
    let mut models = Vec::with_capacity(model_cards.len());
    let mut model_map = BTreeMap::new();
    for (pin, card) in model_cards {
        let Card::Model {
            canonical_id,
            maker,
            lineage,
        } = card
        else {
            continue;
        };
        model_map.insert(
            (pin.id.clone(), pin.revision),
            (canonical_id.clone(), maker.clone(), lineage),
        );
        models.push(ModelView {
            model_id: pin.id,
            revision: pin.revision,
            canonical_id,
            maker,
            lineage,
        });
    }
    Ok((models, model_map))
}

async fn load_paged_offerings(
    store: &Store,
    owner: &str,
    query: &SupplyOverviewQuery,
    provider_map: &ProviderLookupMap,
    model_map: &ModelLookupMap,
) -> anyhow::Result<(
    Vec<OfferingView>,
    OfferingsPageMeta,
    Vec<SavedServingHostPin>,
)> {
    let limit = query
        .limit
        .unwrap_or(DEFAULT_OFFERING_LIMIT)
        .clamp(1, MAX_OFFERING_LIMIT);
    let after = query.after.as_deref().unwrap_or("");
    let fetch_limit = limit.min(MAX_OFFERING_LIMIT - 1).saturating_add(1);
    let mut raw_offerings = store
        .page_offerings_with_pins(
            owner,
            query.provider_id.as_deref(),
            query.task,
            after,
            fetch_limit,
        )
        .await?;
    let has_more = raw_offerings.len() > usize::from(limit);
    if has_more {
        raw_offerings.truncate(usize::from(limit));
    }
    let next_cursor = has_more
        .then(|| raw_offerings.last().map(|(pin, _, _)| pin.id.clone()))
        .flatten();
    let mut offerings = Vec::with_capacity(raw_offerings.len());
    let mut saved_pins = Vec::new();
    for (pin, card, serving_host_pin) in raw_offerings {
        let Card::Offering {
            provider,
            model,
            remote_id,
            endpoint,
            protocol,
            pricing_revision,
            context_window,
            data_policy,
            capabilities,
            task,
            serving_hosts,
        } = card
        else {
            continue;
        };
        let (provider_key, provider_label) =
            match provider_map.get(&(provider.id.clone(), provider.revision)) {
                Some(found) => found.clone(),
                None => match store
                    .supply_revision(owner, Facet::Provider, &provider)
                    .await
                {
                    Ok(Card::Provider {
                        provider_key,
                        label,
                        ..
                    }) => (provider_key, label),
                    _ => (provider.id.clone(), provider.id.clone()),
                },
            };
        let (canonical_id, maker, lineage) =
            match model_map.get(&(model.id.clone(), model.revision)) {
                Some(found) => found.clone(),
                None => match store.supply_revision(owner, Facet::Model, &model).await {
                    Ok(Card::Model {
                        canonical_id,
                        maker,
                        lineage,
                    }) => (canonical_id, maker, lineage),
                    _ => (remote_id.clone(), "unknown".into(), Lineage::Unknown),
                },
            };
        let zdr_supported = data_policy == "zdr"
            || matches!(
                capabilities.get("zdr"),
                Some(Evidence::Verified | Evidence::Discovered | Evidence::Declared)
            );
        if let Some(ref shp) = serving_host_pin {
            saved_pins.push(SavedServingHostPin {
                scope_key: pin_scope_key(&pin.id, pin.revision, None, None),
                offering_id: pin.id.clone(),
                offering_revision: pin.revision,
                agent_id: None,
                agent_revision: None,
                pinned_hosts: shp.pinned_hosts.clone(),
                allow_fallbacks: shp.allow_fallbacks,
                require_zdr: shp.require_zdr,
                data_collection_deny: shp.data_collection_deny,
                updated_at_ms: 0,
            });
        }
        offerings.push(OfferingView {
            offering_id: pin.id,
            offering_revision: pin.revision,
            provider_id: provider.id,
            provider_revision: provider.revision,
            provider_key,
            provider_label,
            model_id: model.id,
            model_revision: model.revision,
            canonical_id,
            maker,
            lineage,
            remote_id,
            endpoint,
            protocol,
            pricing_revision,
            context_window,
            data_policy,
            zdr_supported,
            serving_hosts,
            serving_host_pin,
            capabilities,
            task,
        });
    }
    Ok((
        offerings,
        OfferingsPageMeta {
            limit,
            has_more,
            next_cursor,
        },
        saved_pins,
    ))
}

async fn load_supply_accounts(
    state: &AppState,
    store: &Store,
    owner: &str,
) -> anyhow::Result<Vec<SupplyAccountView>> {
    let registry = store.provider_accounts(owner).await?;
    let entitlements = store.account_entitlement_ids(owner).await?;
    let mut accounts = Vec::new();
    for acct in registry.accounts.iter().filter(|a| !a.revoking) {
        let meta = match store.account_metadata(owner, acct.id.as_str()).await {
            Ok(meta) => meta,
            Err(error) => {
                tracing::warn!(%error, account_id = acct.id.as_str(), "account metadata read failed");
                None
            }
        };
        let (provider_key, billing_mode, agent_initiated_allowed, ready) = match &meta {
            Some(m) => (
                m.vendor.clone(),
                if m.kind == "subscription" {
                    "subscription".to_owned()
                } else {
                    "api_usd".to_owned()
                },
                m.agent_initiated_use.as_deref() == Some("allow"),
                acct.available() && m.credential_lifecycle == "ready",
            ),
            None => (
                acct.provider_id.clone(),
                "api_usd".to_owned(),
                false,
                acct.available(),
            ),
        };
        let credential_generation = match vault_current_generation(
            &state.provider_auth,
            acct.id.as_str(),
        ) {
            Ok(Some(generation)) => i64::try_from(generation).unwrap_or(0),
            Ok(None) => 0,
            Err(error) => {
                tracing::warn!(%error, account_id = acct.id.as_str(), "vault generation read failed");
                0
            }
        };
        accounts.push(SupplyAccountView {
            account_id: acct.id.as_str().to_owned(),
            label: acct.label.clone(),
            provider_id: acct.provider_id.clone(),
            provider_key,
            billing_mode,
            entitlement_id: entitlements.get(acct.id.as_str()).cloned(),
            credential_generation,
            agent_initiated_allowed,
            ready,
        });
    }
    Ok(accounts)
}

async fn build_overview(
    state: &AppState,
    store: &Store,
    owner: &str,
    query: &SupplyOverviewQuery,
) -> anyhow::Result<SupplyOverviewResponse> {
    let accounts = load_supply_accounts(state, store, owner).await?;
    let (providers, provider_map, custom_endpoints) =
        load_providers_and_custom_endpoints(store, owner, &accounts).await?;
    let (models, model_map) = load_models(store, owner).await?;
    let (offerings, offerings_page, serving_host_pins) =
        load_paged_offerings(store, owner, query, &provider_map, &model_map).await?;
    let agents = store
        .agents(owner)
        .await?
        .into_iter()
        .filter(|(_, a)| !a.archived && a.alias_of.is_none())
        .map(|(id, a)| SupplyAgentView {
            agent_id: id,
            label: a.name,
            current_revision: a.current_revision,
            runtime: a.definition.runtime,
            backend_id: a.definition.backend_id,
            account_id: a.definition.account_id,
        })
        .collect();
    let tool_grants = store
        .list_tool_grants(owner)
        .await?
        .into_iter()
        .map(ToolGrantView::from)
        .collect();
    Ok(SupplyOverviewResponse {
        providers,
        models,
        offerings,
        offerings_page,
        custom_endpoints,
        accounts,
        agents,
        tool_grants,
        serving_host_pins,
    })
}

pub async fn api_supply_overview(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    Query(query): Query<SupplyOverviewQuery>,
) -> Response {
    let owner = match require_owner(authenticated.as_ref(), false) {
        Ok(owner) => owner,
        Err(resp) => return *resp,
    };
    let store = match require_store(&state) {
        Ok(store) => store,
        Err(resp) => return *resp,
    };
    match build_overview(&state, store, owner, &query).await {
        Ok(overview) => no_store_json(StatusCode::OK, &overview),
        Err(error) => {
            tracing::warn!(%error, "supply overview read failed");
            error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "supply_overview_failed",
                "Could not load model supply overview",
            )
        }
    }
}

/// Dedicated owner-only passive spend projection endpoint so live WS global
/// usage broadcasts never overwrite or carry owner-scoped spend rows.
pub async fn api_supply_passive_spend(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
) -> Response {
    let owner = match require_owner(authenticated.as_ref(), false) {
        Ok(owner) => owner,
        Err(resp) => return *resp,
    };
    let store = match require_store(&state) {
        Ok(store) => store,
        Err(resp) => return *resp,
    };
    match super::usage_api::project_passive_spend(store, owner).await {
        Ok(projection) => no_store_json(StatusCode::OK, &projection),
        Err(error) => {
            tracing::warn!(%error, "passive spend projection failed");
            error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "passive_spend_failed",
                "Could not load passive spend attribution",
            )
        }
    }
}

#[cfg(test)]
mod tests;
