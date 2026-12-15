//! OpenRouter Serving Host & ZDR pin persistence directly inside revisioned
//! `Card::Offering` payloads in the `offerings` table (`req-v2p905`).

use super::*;
use crate::supply::{descriptor::builtin, pi::validate_serving_host_pin};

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
    let (offering_card, _) = match store
        .supply_offering_revision_with_pin(owner, &offering_pin)
        .await
    {
        Ok(found) => found,
        Err(_) => {
            return error_response(
                StatusCode::NOT_FOUND,
                "offering_not_found",
                "Offering was not found for this Owner",
            );
        }
    };
    let Card::Offering {
        ref provider,
        ref data_policy,
        ref serving_hosts,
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
        .supply_revision(owner, Facet::Provider, provider)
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
        validate_serving_host_pin(&descriptor, Some(data_policy), serving_hosts, &pin)
    {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_serving_host_pin",
            error.to_string(),
        );
    }
    let stored_pin = (!pin.is_empty()).then_some(&pin);
    let next_pin = match store
        .append_offering_with_pin(owner, Some(&offering_pin), &offering_card, stored_pin)
        .await
    {
        Ok(next_pin) => next_pin,
        Err(error) => {
            let msg = error.to_string();
            let (status, code) = if msg.contains("conflict") {
                (StatusCode::CONFLICT, "offering_revision_conflict")
            } else {
                (StatusCode::BAD_REQUEST, "serving_host_pin_save_failed")
            };
            return error_response(status, code, msg);
        }
    };
    let saved = SavedServingHostPin {
        scope_key: pin_scope_key(
            &next_pin.id,
            next_pin.revision,
            request.agent_id.as_deref(),
            request.agent_revision,
        ),
        offering_id: next_pin.id,
        offering_revision: next_pin.revision,
        agent_id: request.agent_id,
        agent_revision: request.agent_revision,
        pinned_hosts: request.pinned_hosts,
        allow_fallbacks: request.allow_fallbacks,
        require_zdr: request.require_zdr,
        data_collection_deny: request.data_collection_deny,
        updated_at_ms: now_ms(),
    };
    no_store_json(StatusCode::OK, &saved)
}
