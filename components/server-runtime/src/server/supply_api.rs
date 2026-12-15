//! Owner-only Model Supply HTTP endpoints (`/api/supply/...`, Wave P9-B:
//! `req-v2p901`, `req-v2p902`, `req-v2p904`, `req-v2p905`, `req-v2p906`).
//!
//! Every endpoint requires an authenticated person with `AdminRole::Owner`,
//! strictly scopes reads and writes to `auth.principal.user_id`, and never
//! returns raw API keys, vault payloads, or foreign-owner rows.

use super::*;
use crate::provider_account::ProviderAccountId;
use crate::store::supply::{
    Card, Evidence, Facet, Lineage, NewToolGrant, Pin, Protocol, SpecializedToolGrant, Task,
    ToolGrantTask,
};
use crate::supply::{
    catalog::custom::{CustomEndpointRegistration, register_custom_endpoint},
    custody::vault_current_generation,
    descriptor::{Auth, CustomEndpointSpec, Protocol as DescriptorProtocol, builtin},
    destination::{HostResolver, Resolution, Resolver},
    pi::{ServingHostPin, validate_serving_host_pin},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const DEFAULT_OFFERING_LIMIT: u16 = 50;
const MAX_OFFERING_LIMIT: u16 = 100;
const MAX_CATALOG_PAGES: usize = 16;

static SERVING_HOST_PINS_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/supply/overview", get(api_supply_overview))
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupplyAccountView {
    pub account_id: String,
    pub label: String,
    pub provider_id: String,
    pub provider_key: String,
    pub billing_mode: String,
    pub entitlement_id: String,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

fn default_custom_auth() -> Auth {
    Auth::Bearer
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveCustomEndpointRequest {
    pub provider_key: String,
    pub label: String,
    pub base_url: String,
    pub protocol: DescriptorProtocol,
    #[serde(default = "default_custom_auth")]
    pub auth: Auth,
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
    #[serde(default)]
    pub owner_confirmed: bool,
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

fn no_store_json<T: Serialize>(status: StatusCode, body: &T) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

fn error_response(status: StatusCode, code: &'static str, message: impl Into<String>) -> Response {
    no_store_json(
        status,
        &json!({ "error": { "code": code, "message": message.into() } }),
    )
}

fn require_owner(
    authenticated: Option<&Extension<AuthenticatedProductRequest>>,
    mutation: bool,
) -> Result<&str, Box<Response>> {
    let Some(Extension(auth)) = authenticated else {
        return Err(Box::new(error_response(
            StatusCode::UNAUTHORIZED,
            "authentication_required",
            "Owner authentication is required",
        )));
    };
    if mutation && let Some(refusal) = auth.account_write_refusal() {
        return Err(Box::new(refusal));
    }
    if !auth.is_person() || auth.principal.role != crate::admin::AdminRole::Owner {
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

fn require_store(state: &AppState) -> Result<&Store, Box<Response>> {
    state.store.as_ref().ok_or_else(|| {
        Box::new(error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "store_unavailable",
            "Persistent storage is unavailable",
        ))
    })
}

async fn load_all_cards(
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

fn serving_host_pins_path(state: &AppState, owner: &str) -> std::path::PathBuf {
    let mut hasher = Sha256::new();
    hasher.update(b"matrix:supply:serving-host-pins:v1\0");
    hasher.update(owner.as_bytes());
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let root = state
        .service_config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    root.join("supply-serving-host-pins")
        .join(format!("{digest}.json"))
}

fn pin_scope_key(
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

fn read_serving_host_pins_locked(
    path: &std::path::Path,
) -> anyhow::Result<BTreeMap<String, SavedServingHostPin>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(error.into()),
    }
}

fn load_serving_host_pins(
    state: &AppState,
    owner: &str,
) -> anyhow::Result<BTreeMap<String, SavedServingHostPin>> {
    let _guard = SERVING_HOST_PINS_LOCK.lock();
    read_serving_host_pins_locked(&serving_host_pins_path(state, owner))
}

fn deterministic_custom_account_id(owner: &str, provider_key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"matrix:supply:custom-endpoint-account:v1\0");
    hasher.update(owner.as_bytes());
    hasher.update(b"\0");
    hasher.update(provider_key.as_bytes());
    let digest = hasher.finalize();
    let mut b = [0u8; 16];
    b.copy_from_slice(&digest[..16]);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b[6],
        b[7],
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    )
}

type ProviderLabelMap = BTreeMap<(String, i64), (String, String)>;
type ModelMetaMap = BTreeMap<(String, i64), (String, String, Lineage)>;

async fn load_providers_and_custom_endpoints(
    store: &Store,
    owner: &str,
) -> anyhow::Result<(Vec<ProviderView>, ProviderLabelMap, Vec<CustomEndpointView>)> {
    let raw = load_all_cards(store, owner, Facet::Provider).await?;
    let mut providers = Vec::with_capacity(raw.len());
    let mut map = BTreeMap::new();
    let mut custom_endpoints = Vec::new();
    for (pin, card) in raw {
        if let Card::Provider {
            provider_key,
            descriptor_digest,
            label,
            endpoint,
        } = card
        {
            map.insert(
                (pin.id.clone(), pin.revision),
                (provider_key.clone(), label.clone()),
            );
            if let Ok((Some((rev, _, _, _)), _)) = store
                .custom_endpoint_state(owner, &provider_key, Some(&pin.id))
                .await
                && let Ok(rec) = store.load_custom_endpoint(owner, &provider_key, rev).await
            {
                custom_endpoints.push(CustomEndpointView {
                    provider_id: pin.id.clone(),
                    provider_revision: pin.revision,
                    provider_key: rec.provider_key,
                    revision: rec.revision,
                    label: rec.label,
                    origin: rec.origin,
                    path: rec.path,
                    base_url: rec.base_url,
                    protocol: rec.protocol,
                    models: rec.models,
                    credential_generation: rec.credential_generation,
                    descriptor_digest: rec.descriptor_digest,
                    created_at_ms: rec.created_at_ms,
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
    }
    Ok((providers, map, custom_endpoints))
}

async fn load_models(store: &Store, owner: &str) -> anyhow::Result<(Vec<ModelView>, ModelMetaMap)> {
    let raw = load_all_cards(store, owner, Facet::Model).await?;
    let mut models = Vec::with_capacity(raw.len());
    let mut map = BTreeMap::new();
    for (pin, card) in raw {
        if let Card::Model {
            canonical_id,
            maker,
            lineage,
        } = card
        {
            map.insert(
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
    }
    Ok((models, map))
}

async fn load_paged_offerings(
    store: &Store,
    owner: &str,
    query: &SupplyOverviewQuery,
    provider_map: &ProviderLabelMap,
    model_map: &ModelMetaMap,
) -> anyhow::Result<(Vec<OfferingView>, OfferingsPageMeta)> {
    let limit = query
        .limit
        .unwrap_or(DEFAULT_OFFERING_LIMIT)
        .clamp(1, MAX_OFFERING_LIMIT);
    let after = query.after.as_deref().unwrap_or("");
    let fetch_limit = if limit < MAX_OFFERING_LIMIT {
        limit + 1
    } else {
        MAX_OFFERING_LIMIT
    };
    let mut raw = store
        .page_offerings(
            owner,
            query.provider_id.as_deref(),
            query.task,
            after,
            fetch_limit,
        )
        .await?;
    let has_more = if limit < MAX_OFFERING_LIMIT {
        if raw.len() > usize::from(limit) {
            raw.truncate(usize::from(limit));
            true
        } else {
            false
        }
    } else if let Some((last, _)) = raw.last() {
        !store
            .page_offerings(owner, query.provider_id.as_deref(), query.task, &last.id, 1)
            .await?
            .is_empty()
    } else {
        false
    };
    let next_cursor = if has_more {
        raw.last().map(|(pin, _)| pin.id.clone())
    } else {
        None
    };

    let mut offerings = Vec::with_capacity(raw.len());
    for (pin, card) in raw {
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
    ))
}

async fn load_supply_accounts(
    state: &AppState,
    store: &Store,
    owner: &str,
) -> anyhow::Result<Vec<SupplyAccountView>> {
    let registry = store.provider_accounts(owner).await?;
    let mut accounts = Vec::new();
    for acct in registry.accounts.iter().filter(|a| !a.revoking) {
        let meta = store
            .account_metadata(owner, acct.id.as_str())
            .await
            .ok()
            .flatten();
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
        let credential_generation =
            vault_current_generation(&state.provider_auth, acct.id.as_str())
                .ok()
                .flatten()
                .and_then(|g| i64::try_from(g).ok())
                .unwrap_or(0);
        accounts.push(SupplyAccountView {
            account_id: acct.id.as_str().to_owned(),
            label: acct.label.clone(),
            provider_id: acct.provider_id.clone(),
            provider_key,
            billing_mode,
            entitlement_id: format!("ent-{}", acct.id.as_str()),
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
    let (providers, provider_map, custom_endpoints) =
        load_providers_and_custom_endpoints(store, owner).await?;
    let (models, model_map) = load_models(store, owner).await?;
    let (offerings, offerings_page) =
        load_paged_offerings(store, owner, query, &provider_map, &model_map).await?;
    let accounts = load_supply_accounts(state, store, owner).await?;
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
    let serving_host_pins = load_serving_host_pins(state, owner)?
        .into_values()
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

struct PreResolvedHost {
    host: String,
    result: std::result::Result<Resolution, String>,
}

impl Resolver for PreResolvedHost {
    fn resolve(&self, host: &str) -> anyhow::Result<Resolution> {
        if host != self.host {
            anyhow::bail!("unexpected resolution host");
        }
        match &self.result {
            Ok(res) => Ok(Resolution {
                aliases: res.aliases.clone(),
                addresses: res.addresses.clone(),
            }),
            Err(msg) => anyhow::bail!("{msg}"),
        }
    }
}

pub async fn api_save_custom_endpoint(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    Json(request): Json<SaveCustomEndpointRequest>,
) -> Response {
    let owner = match require_owner(authenticated.as_ref(), true) {
        Ok(owner) => owner,
        Err(resp) => return *resp,
    };
    let store = match require_store(&state) {
        Ok(store) => store,
        Err(resp) => return *resp,
    };
    let parsed_host = crate::supply::descriptor::destination::parse(&request.base_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned));
    let resolver = match parsed_host {
        Some(host) => {
            let lookup_host = host.clone();
            let result = tokio::task::spawn_blocking(move || HostResolver.resolve(&lookup_host))
                .await
                .map_err(|error| format!("destination DNS check cancelled: {error}"))
                .and_then(|r| r.map_err(|e| e.to_string()));
            PreResolvedHost { host, result }
        }
        None => PreResolvedHost {
            host: String::new(),
            result: Err("invalid custom endpoint URL".to_owned()),
        },
    };
    save_custom_endpoint_with_resolver(&state, store, owner, request, &resolver).await
}

fn resolve_custom_account_id(
    owner: &str,
    provider_key: &str,
    requested: Option<&str>,
) -> Result<String, Box<Response>> {
    match requested {
        Some(raw) => {
            match serde_json::from_value::<ProviderAccountId>(Value::String(raw.to_owned())) {
                Ok(id) if !id.is_default() => Ok(id.as_str().to_owned()),
                _ => Err(Box::new(error_response(
                    StatusCode::BAD_REQUEST,
                    "invalid_account_id",
                    "Custom Endpoint requires a valid non-default Account ID",
                ))),
            }
        }
        None => Ok(deterministic_custom_account_id(owner, provider_key)),
    }
}

pub(crate) async fn save_custom_endpoint_with_resolver(
    state: &AppState,
    store: &Store,
    owner: &str,
    request: SaveCustomEndpointRequest,
    resolver: &impl Resolver,
) -> Response {
    let account_id = match resolve_custom_account_id(
        owner,
        &request.provider_key,
        request.account_id.as_deref(),
    ) {
        Ok(id) => id,
        Err(resp) => return *resp,
    };
    let (ep_head, prov_head) = match store
        .custom_endpoint_state(owner, &request.provider_key, request.provider_id.as_deref())
        .await
    {
        Ok(heads) => heads,
        Err(_) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "custom_endpoint_lookup_failed",
                "Could not inspect existing Custom Endpoint state",
            );
        }
    };
    let expected_revision = request
        .expected_revision
        .unwrap_or_else(|| ep_head.as_ref().map_or(0, |(rev, ..)| *rev));
    let Some(next_rev_u64) = expected_revision
        .checked_add(1)
        .and_then(|v| u64::try_from(v).ok())
    else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_revision",
            "Custom Endpoint revision must be valid and positive",
        );
    };
    let provider_head = match (request.provider_id, request.provider_revision) {
        (Some(id), Some(revision)) => Some(Pin { id, revision }),
        (Some(_), None) | (None, Some(_)) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "invalid_provider_head",
                "Provide both provider_id and provider_revision together",
            );
        }
        (None, None) if expected_revision > 0 => {
            prov_head.map(|(id, revision, ..)| Pin { id, revision })
        }
        (None, None) => None,
    };
    let credential_generation = request.credential_generation.unwrap_or_else(|| {
        ep_head
            .as_ref()
            .map_or(1, |(_, _, prior_gen, _)| prior_gen.saturating_add(1))
    });
    let spec = CustomEndpointSpec {
        provider_key: request.provider_key,
        revision: next_rev_u64,
        label: request.label,
        base_url: request.base_url,
        protocol: request.protocol,
        auth: request.auth,
        models: request.models,
    };
    let reg = CustomEndpointRegistration {
        owner,
        account_id: &account_id,
        expected_revision,
        provider_head: provider_head.as_ref(),
        credential_generation,
        owner_confirmed_origin_change: request.owner_confirmed_origin_change,
        api_token: &request.api_token,
        now_ms: now_ms(),
    };
    match register_custom_endpoint(store, &state.provider_auth, &spec, &reg, resolver).await {
        Ok(registered) => {
            let status = if registered.record.revision == 1 {
                StatusCode::CREATED
            } else {
                StatusCode::OK
            };
            let view = CustomEndpointView {
                provider_id: registered.provider_pin.id,
                provider_revision: registered.provider_pin.revision,
                provider_key: registered.record.provider_key,
                revision: registered.record.revision,
                label: registered.record.label,
                origin: registered.record.origin,
                path: registered.record.path,
                base_url: registered.record.base_url,
                protocol: registered.record.protocol,
                models: registered.record.models,
                credential_generation: registered.record.credential_generation,
                descriptor_digest: registered.record.descriptor_digest,
                created_at_ms: registered.record.created_at_ms,
            };
            no_store_json(status, &view)
        }
        Err(error) => {
            let raw = error.to_string();
            let safe_msg = if !request.api_token.is_empty() && raw.contains(&request.api_token) {
                "Custom Endpoint registration failed".to_owned()
            } else {
                raw
            };
            let (status, code) = if safe_msg.contains("owner confirmation") {
                (StatusCode::CONFLICT, "origin_change_confirmation_required")
            } else if safe_msg.contains("conflict") || safe_msg.contains("stale provider head") {
                (StatusCode::CONFLICT, "custom_endpoint_conflict")
            } else {
                (StatusCode::BAD_REQUEST, "invalid_custom_endpoint")
            };
            error_response(status, code, safe_msg)
        }
    }
}

async fn resolve_tool_grant_account(
    store: &Store,
    owner: &str,
    offering_provider_key: &str,
    requested_account: Option<String>,
) -> Result<String, Box<Response>> {
    if let Some(id) = requested_account {
        let Ok(Some(meta)) = store.account_metadata(owner, &id).await else {
            return Err(Box::new(error_response(
                StatusCode::NOT_FOUND,
                "account_not_found",
                "Selected Account was not found for this Owner",
            )));
        };
        if meta.vendor != offering_provider_key {
            return Err(Box::new(error_response(
                StatusCode::BAD_REQUEST,
                "account_provider_mismatch",
                "Account does not match the Offering Provider",
            )));
        }
        return Ok(id);
    }
    let Ok(registry) = store.provider_accounts(owner).await else {
        return Err(Box::new(error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "account_lookup_failed",
            "Could not resolve owner Account for specialized tool grant",
        )));
    };
    for acct in registry.accounts.iter().filter(|a| a.available()) {
        if let Ok(Some(meta)) = store.account_metadata(owner, acct.id.as_str()).await
            && meta.vendor == offering_provider_key
        {
            return Ok(acct.id.as_str().to_owned());
        }
    }
    Err(Box::new(error_response(
        StatusCode::BAD_REQUEST,
        "account_not_found",
        "No available owner Account matches this Offering Provider",
    )))
}

pub async fn api_issue_tool_grant(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    Json(request): Json<IssueToolGrantRequest>,
) -> Response {
    let owner = match require_owner(authenticated.as_ref(), true) {
        Ok(owner) => owner,
        Err(resp) => return *resp,
    };
    let store = match require_store(&state) {
        Ok(store) => store,
        Err(resp) => return *resp,
    };
    if !request.owner_confirmed {
        return error_response(
            StatusCode::BAD_REQUEST,
            "owner_confirmation_required",
            "Explicit owner confirmation is required to issue a specialized tool grant",
        );
    }
    let agent = match store.agent(owner, &request.agent_id).await {
        Ok(Some(agent)) if !agent.archived && agent.alias_of.is_none() => agent,
        Ok(_) => {
            return error_response(
                StatusCode::NOT_FOUND,
                "agent_not_found",
                "Selected Agent was not found or is archived",
            );
        }
        Err(_) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "agent_lookup_failed",
                "Could not verify selected Agent",
            );
        }
    };
    if agent.current_revision != request.agent_revision {
        return error_response(
            StatusCode::CONFLICT,
            "stale_agent_revision",
            format!(
                "Agent revision {} is stale; current revision is {}",
                request.agent_revision, agent.current_revision
            ),
        );
    }
    let offering_pin = Pin {
        id: request.offering_id.clone(),
        revision: request.offering_revision,
    };
    let offering_provider_key = match store
        .supply_revision(owner, Facet::Offering, &offering_pin)
        .await
    {
        Ok(Card::Offering { provider, .. }) => {
            match store
                .supply_revision(owner, Facet::Provider, &provider)
                .await
            {
                Ok(Card::Provider { provider_key, .. }) => provider_key,
                _ => {
                    return error_response(
                        StatusCode::NOT_FOUND,
                        "provider_not_found",
                        "Offering Provider was not found",
                    );
                }
            }
        }
        _ => {
            return error_response(
                StatusCode::NOT_FOUND,
                "offering_not_found",
                "Selected specialized Offering was not found",
            );
        }
    };
    let account_id =
        match resolve_tool_grant_account(store, owner, &offering_provider_key, request.account_id)
            .await
        {
            Ok(id) => id,
            Err(resp) => return *resp,
        };
    let credential_generation = request.credential_generation.unwrap_or_else(|| {
        vault_current_generation(&state.provider_auth, &account_id)
            .ok()
            .flatten()
            .and_then(|g| i64::try_from(g).ok())
            .filter(|g| *g > 0)
            .unwrap_or(1)
    });
    let tool_id = request.tool_id.unwrap_or_else(|| match request.task {
        ToolGrantTask::Apply => "relace.fast_apply".to_owned(),
        ToolGrantTask::Embed => "relace.embed".to_owned(),
    });
    let new_grant = NewToolGrant {
        owner_confirmed: request.owner_confirmed,
        agent: Pin {
            id: request.agent_id,
            revision: request.agent_revision,
        },
        tool_id,
        tool_revision: request.tool_revision.unwrap_or(1),
        task: request.task,
        offering: offering_pin,
        account_id: account_id.clone(),
        credential_generation,
        entitlement_id: request
            .entitlement_id
            .unwrap_or_else(|| format!("ent-{account_id}")),
        expires_at_ms: request.expires_at_ms,
        cap_usd_micros: request.usd_cap_micros,
        now_ms: now_ms(),
    };
    match store.issue_tool_grant(owner, &new_grant).await {
        Ok(grant) => no_store_json(StatusCode::CREATED, &ToolGrantView::from(grant)),
        Err(error) => {
            let msg = error.to_string();
            let (status, code) = if msg.contains("agent revision") {
                (StatusCode::CONFLICT, "stale_agent_revision")
            } else {
                (StatusCode::BAD_REQUEST, "invalid_tool_grant")
            };
            error_response(status, code, msg)
        }
    }
}

pub async fn api_revoke_tool_grant(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    Path(grant_id): Path<String>,
    body: Option<Json<RevokeToolGrantRequest>>,
) -> Response {
    let owner = match require_owner(authenticated.as_ref(), true) {
        Ok(owner) => owner,
        Err(resp) => return *resp,
    };
    let store = match require_store(&state) {
        Ok(store) => store,
        Err(resp) => return *resp,
    };
    let owner_confirmed = body.is_none_or(|Json(req)| req.owner_confirmed);
    if !owner_confirmed {
        return error_response(
            StatusCode::BAD_REQUEST,
            "owner_confirmation_required",
            "Explicit owner confirmation is required to revoke a specialized tool grant",
        );
    }
    let existing = match store.load_tool_grant(owner, &grant_id).await {
        Ok(grant) => grant,
        Err(_) => {
            return error_response(
                StatusCode::NOT_FOUND,
                "tool_grant_not_found",
                "Specialized tool grant was not found",
            );
        }
    };
    if existing.revoked {
        return error_response(
            StatusCode::CONFLICT,
            "tool_grant_already_revoked",
            "Specialized tool grant is already revoked",
        );
    }
    if let Err(error) = store
        .revoke_tool_grant(owner, &grant_id, true, now_ms())
        .await
    {
        return error_response(
            StatusCode::CONFLICT,
            "tool_grant_revoke_failed",
            error.to_string(),
        );
    }
    match store.load_tool_grant(owner, &grant_id).await {
        Ok(updated) => no_store_json(StatusCode::OK, &ToolGrantView::from(updated)),
        Err(_) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "tool_grant_reload_failed",
            "Grant revoked, but could not reload updated record",
        ),
    }
}

fn write_serving_host_pin_atomic(
    path: &std::path::Path,
    saved: &SavedServingHostPin,
) -> anyhow::Result<()> {
    use std::io::Write;
    let _guard = SERVING_HOST_PINS_LOCK.lock();
    let Some(parent) = path.parent() else {
        anyhow::bail!("serving host pin path has no parent directory");
    };
    std::fs::create_dir_all(parent)?;
    let mut pins = read_serving_host_pins_locked(path)?;
    pins.insert(saved.scope_key.clone(), saved.clone());
    let payload = serde_json::to_vec_pretty(&pins)?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("pins.json");
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&tmp_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(&payload)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp_path, path)?;
    Ok(())
}

fn persist_serving_host_pin(
    state: &AppState,
    owner: &str,
    saved: &SavedServingHostPin,
) -> Response {
    let path = serving_host_pins_path(state, owner);
    match write_serving_host_pin_atomic(&path, saved) {
        Ok(()) => no_store_json(StatusCode::OK, saved),
        Err(error) => {
            tracing::warn!(%error, "serving host pin persistence failed");
            error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "serving_host_pin_save_failed",
                "Could not persist Serving Host pin",
            )
        }
    }
}

pub async fn api_save_serving_host_pin(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    Json(request): Json<SaveServingHostPinRequest>,
) -> Response {
    let owner = match require_owner(authenticated.as_ref(), true) {
        Ok(owner) => owner,
        Err(resp) => return *resp,
    };
    let store = match require_store(&state) {
        Ok(store) => store,
        Err(resp) => return *resp,
    };
    let offering_pin = Pin {
        id: request.offering_id.clone(),
        revision: request.offering_revision,
    };
    let offering_card = match store
        .supply_revision(owner, Facet::Offering, &offering_pin)
        .await
    {
        Ok(card) => card,
        Err(_) => {
            return error_response(
                StatusCode::NOT_FOUND,
                "offering_not_found",
                "Offering was not found for this Owner",
            );
        }
    };
    let Card::Offering {
        provider,
        data_policy,
        serving_hosts,
        ..
    } = offering_card
    else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_offering",
            "Target supply pin is not an Offering",
        );
    };
    let provider_key = match store
        .supply_revision(owner, Facet::Provider, &provider)
        .await
    {
        Ok(Card::Provider { provider_key, .. }) => provider_key,
        _ => {
            return error_response(
                StatusCode::NOT_FOUND,
                "provider_not_found",
                "Offering Provider was not found",
            );
        }
    };
    let Ok(descriptor) = builtin(&provider_key) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "serving_host_pin_unsupported",
            "Serving Host pins are only supported on OpenRouter Offerings",
        );
    };
    if let Some(agent_id) = request.agent_id.as_deref() {
        let agent = match store.agent(owner, agent_id).await {
            Ok(Some(agent)) if !agent.archived && agent.alias_of.is_none() => agent,
            _ => {
                return error_response(
                    StatusCode::NOT_FOUND,
                    "agent_not_found",
                    "Scoped Agent was not found or is archived",
                );
            }
        };
        if let Some(expected_rev) = request.agent_revision
            && agent.current_revision != expected_rev
        {
            return error_response(
                StatusCode::CONFLICT,
                "stale_agent_revision",
                format!(
                    "Agent revision {expected_rev} is stale; current revision is {}",
                    agent.current_revision
                ),
            );
        }
    }
    let pin = ServingHostPin {
        pinned_hosts: request.pinned_hosts.clone(),
        allow_fallbacks: request.allow_fallbacks,
        require_zdr: request.require_zdr,
        data_collection_deny: request.data_collection_deny,
    };
    if let Err(error) =
        validate_serving_host_pin(&descriptor, Some(&data_policy), &serving_hosts, &pin)
    {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_serving_host_pin",
            error.to_string(),
        );
    }
    let saved = SavedServingHostPin {
        scope_key: pin_scope_key(
            &request.offering_id,
            request.offering_revision,
            request.agent_id.as_deref(),
            request.agent_revision,
        ),
        offering_id: request.offering_id,
        offering_revision: request.offering_revision,
        agent_id: request.agent_id,
        agent_revision: request.agent_revision,
        pinned_hosts: request.pinned_hosts,
        allow_fallbacks: request.allow_fallbacks,
        require_zdr: request.require_zdr,
        data_collection_deny: request.data_collection_deny,
        updated_at_ms: now_ms(),
    };
    persist_serving_host_pin(&state, owner, &saved)
}

#[cfg(test)]
mod tests;
