//! Tier 3 Custom Endpoint registration & update HTTP handler (`req-v2p902`, `req-v2p904`).

use super::*;
use crate::provider_account::ProviderAccountId;
use crate::supply::{
    SupplyV1,
    catalog::custom::{CustomEndpointRegistration, register_custom_endpoint},
    descriptor::{Auth, CustomEndpointSpec, Protocol as DescriptorProtocol, custom},
    destination::{HostResolver, Resolution, Resolver},
};
use serde_json::Value;

const DEFAULT_CUSTOM_CONTEXT_WINDOW: u32 = 128_000;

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

fn validate_explicit_account_id(requested: Option<&str>) -> Result<Option<String>, Box<Response>> {
    match requested {
        Some(raw) => {
            match serde_json::from_value::<ProviderAccountId>(Value::String(raw.to_owned())) {
                Ok(id) if !id.is_default() => Ok(Some(id.as_str().to_owned())),
                _ => Err(Box::new(error_response(
                    StatusCode::BAD_REQUEST,
                    "invalid_account_id",
                    "Custom Endpoint requires a valid non-default Account ID",
                ))),
            }
        }
        None => Ok(None),
    }
}

fn validate_custom_api_token(token: &str) -> Result<(), Box<Response>> {
    if token.is_empty()
        || token.len() > 8192
        || !token.bytes().all(|b| b.is_ascii_graphic())
        || token.starts_with("sk-ant-")
        || token.starts_with("ya29.")
    {
        return Err(Box::new(error_response(
            StatusCode::BAD_REQUEST,
            "invalid_api_token",
            "Custom Endpoint requires a valid non-protected API key",
        )));
    }
    Ok(())
}

fn parse_descriptor_inputs(
    protocol: Protocol,
    auth: Option<&str>,
) -> Result<(DescriptorProtocol, Auth), Box<Response>> {
    let desc_protocol = match protocol {
        Protocol::OpenaiChat => DescriptorProtocol::OpenaiChat,
        Protocol::OpenaiResponses => DescriptorProtocol::OpenaiResponses,
        Protocol::AnthropicMessages => DescriptorProtocol::AnthropicMessages,
        Protocol::Native | Protocol::EmbeddingsV1 => {
            return Err(Box::new(error_response(
                StatusCode::BAD_REQUEST,
                "invalid_protocol",
                "Custom Endpoint supports openai_chat, openai_responses, or anthropic_messages",
            )));
        }
    };
    let parsed_auth = match auth.unwrap_or("bearer") {
        "bearer" => Auth::Bearer,
        "api_key" => Auth::ApiKey,
        _ => {
            return Err(Box::new(error_response(
                StatusCode::BAD_REQUEST,
                "invalid_auth",
                "Custom Endpoint auth must be bearer or api_key",
            )));
        }
    };
    Ok((desc_protocol, parsed_auth))
}

fn build_static_offering_entries(
    provider_pin: &Pin,
    provider_key: &str,
    endpoint_url: &str,
    protocol: Protocol,
    models: &[String],
) -> Vec<(Card, Card)> {
    let mut capabilities = BTreeMap::new();
    capabilities.insert("agentic".to_owned(), Evidence::Verified);
    let placeholder_model = Pin {
        id: "mdl-placeholder".to_owned(),
        revision: 1,
    };
    models
        .iter()
        .map(|model_id| {
            (
                Card::Model {
                    canonical_id: model_id.clone(),
                    maker: provider_key.to_owned(),
                    lineage: Lineage::Exact,
                },
                Card::Offering {
                    provider: provider_pin.clone(),
                    model: placeholder_model.clone(),
                    remote_id: model_id.clone(),
                    endpoint: endpoint_url.to_owned(),
                    protocol,
                    pricing_revision: 1,
                    context_window: DEFAULT_CUSTOM_CONTEXT_WINDOW,
                    data_policy: "custom".to_owned(),
                    capabilities: capabilities.clone(),
                    task: Task::Agentic,
                    serving_hosts: Vec::new(),
                },
            )
        })
        .collect()
}

struct PreparedCustomSave {
    spec: CustomEndpointSpec,
    expected_revision: i64,
    provider_head: Option<Pin>,
    ensured_account_id: String,
    credential_generation: i64,
}

async fn prepare_custom_endpoint_save(
    state: &AppState,
    store: &Store,
    owner: &str,
    request: &SaveCustomEndpointRequest,
    resolver: &impl Resolver,
) -> Result<PreparedCustomSave, Box<Response>> {
    let explicit_account_id = validate_explicit_account_id(request.account_id.as_deref())?;
    validate_custom_api_token(&request.api_token)?;
    let (desc_protocol, auth) = parse_descriptor_inputs(request.protocol, request.auth.as_deref())?;
    let (ep_head, prov_head) = store
        .custom_endpoint_state(owner, &request.provider_key, request.provider_id.as_deref())
        .await
        .map_err(|error| {
            tracing::warn!(%error, "custom endpoint lookup failed");
            Box::new(error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "custom_endpoint_lookup_failed",
                "Could not inspect existing Custom Endpoint state",
            ))
        })?;
    let expected_revision = request
        .expected_revision
        .unwrap_or_else(|| ep_head.as_ref().map_or(0, |(rev, ..)| *rev));
    let Some(next_rev_u64) = expected_revision
        .checked_add(1)
        .and_then(|v| u64::try_from(v).ok())
    else {
        return Err(Box::new(error_response(
            StatusCode::BAD_REQUEST,
            "invalid_revision",
            "Custom Endpoint revision must be valid and positive",
        )));
    };
    let provider_head = match (&request.provider_id, request.provider_revision) {
        (Some(id), Some(revision)) => Some(Pin {
            id: id.clone(),
            revision,
        }),
        (Some(_), None) | (None, Some(_)) => {
            return Err(Box::new(error_response(
                StatusCode::BAD_REQUEST,
                "invalid_provider_head",
                "Both provider_id and provider_revision must be provided together",
            )));
        }
        (None, None) => prov_head.map(|(id, revision, ..)| Pin { id, revision }),
    };
    let spec = CustomEndpointSpec {
        provider_key: request.provider_key.clone(),
        revision: next_rev_u64,
        label: request.label.clone(),
        base_url: request.base_url.clone(),
        protocol: desc_protocol,
        auth,
        models: request.models.clone(),
    };
    // Pre-validate destination/SSRF/Floor BEFORE provisioning any Account row.
    let pre_verified = custom(&spec, resolver).map_err(|error| {
        Box::new(error_response(
            StatusCode::BAD_REQUEST,
            "invalid_custom_endpoint",
            error.to_string(),
        ))
    })?;
    let supply_v1 = SupplyV1 {
        runtime: "pi".to_owned(),
        provider_key: pre_verified.key().to_owned(),
        credential_schema: pre_verified.schema().to_owned(),
    };
    supply_v1
        .floor(Some(&pre_verified))
        .and_then(|f| f.admit(None))
        .map_err(|error| {
            Box::new(error_response(
                StatusCode::BAD_REQUEST,
                "invalid_custom_endpoint",
                error.to_string(),
            ))
        })?;
    let ensured = store
        .ensure_custom_endpoint_account(
            owner,
            &request.provider_key,
            &request.label,
            explicit_account_id.as_deref(),
        )
        .await
        .map_err(|error| {
            let msg = error.to_string();
            let (status, code) = if msg.contains("account_unavailable") {
                (StatusCode::FORBIDDEN, "account_unavailable")
            } else if msg.contains("account_provider_mismatch") {
                (StatusCode::BAD_REQUEST, "account_provider_mismatch")
            } else {
                (StatusCode::BAD_REQUEST, "custom_endpoint_account_failed")
            };
            Box::new(error_response(status, code, msg))
        })?;
    let live_gen = match vault_current_generation(&state.provider_auth, &ensured.account_id) {
        Ok(Some(g)) => i64::try_from(g).unwrap_or(0),
        Ok(None) => 0,
        Err(error) => {
            tracing::warn!(%error, "vault generation read failed before custom endpoint save");
            0
        }
    };
    let credential_generation = request.credential_generation.unwrap_or_else(|| {
        ep_head
            .as_ref()
            .map_or(0, |(_, _, cg, _)| *cg)
            .max(live_gen)
            + 1
    });
    Ok(PreparedCustomSave {
        spec,
        expected_revision,
        provider_head,
        ensured_account_id: ensured.account_id,
        credential_generation,
    })
}

pub(crate) async fn save_custom_endpoint_with_resolver(
    state: &AppState,
    store: &Store,
    owner: &str,
    request: SaveCustomEndpointRequest,
    resolver: &impl Resolver,
) -> Response {
    let prepared = match prepare_custom_endpoint_save(state, store, owner, &request, resolver).await
    {
        Ok(prepared) => prepared,
        Err(resp) => return *resp,
    };
    let reg = CustomEndpointRegistration {
        owner,
        account_id: &prepared.ensured_account_id,
        expected_revision: prepared.expected_revision,
        provider_head: prepared.provider_head.as_ref(),
        credential_generation: prepared.credential_generation,
        owner_confirmed_origin_change: request.owner_confirmed_origin_change,
        api_token: &request.api_token,
        now_ms: now_ms(),
    };
    let registered =
        match register_custom_endpoint(store, &state.provider_auth, &prepared.spec, &reg, resolver)
            .await
        {
            Ok(registered) => registered,
            Err(error) => {
                let msg = error.to_string();
                let (status, code) = if msg.contains("conflict") || msg.contains("stale") {
                    (StatusCode::CONFLICT, "custom_endpoint_conflict")
                } else if msg.contains("origin change") {
                    (StatusCode::CONFLICT, "origin_change_confirmation_required")
                } else {
                    (StatusCode::BAD_REQUEST, "invalid_custom_endpoint")
                };
                return error_response(status, code, msg);
            }
        };
    let endpoint_url = match registered.verified.endpoint(None) {
        Ok(url) => url.to_string(),
        Err(error) => {
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "custom_endpoint_url_failed",
                error.to_string(),
            );
        }
    };
    let entries = build_static_offering_entries(
        &registered.provider_pin,
        &registered.record.provider_key,
        &endpoint_url,
        registered.record.protocol,
        &registered.record.models,
    );
    let offerings_count = match store
        .ingest_catalog_offerings(owner, &registered.provider_pin, &entries)
        .await
    {
        Ok(pins) => pins.len(),
        Err(error) => {
            tracing::warn!(%error, "custom endpoint static offerings ingest failed");
            return error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "custom_endpoint_offerings_failed",
                "Custom Endpoint saved, but static Offerings could not be registered",
            );
        }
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
        account_id: Some(prepared.ensured_account_id),
        offerings_count,
    };
    let status = if prepared.expected_revision == 0 {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    no_store_json(status, &view)
}
