//! Person-only Relace specialized tool grant issuance and revocation (`req-v2p906`).

use super::*;
use crate::store::supply::NewToolGrant;

async fn resolve_tool_grant_account(
    store: &Store,
    owner: &str,
    provider_key: &str,
    requested: Option<&str>,
) -> Result<String, Box<Response>> {
    let registry = store.provider_accounts(owner).await.map_err(|error| {
        tracing::warn!(%error, "account registry read failed during grant resolution");
        Box::new(error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "account_lookup_failed",
            "Could not load owner Accounts",
        ))
    })?;
    let mut matching = Vec::new();
    for acct in registry
        .accounts
        .iter()
        .filter(|a| a.provider_id == "matrix-pi" && a.available() && a.portable_credentials)
    {
        let meta = match store.account_metadata(owner, acct.id.as_str()).await {
            Ok(Some(meta)) => meta,
            Ok(None) => continue,
            Err(error) => {
                tracing::warn!(%error, account_id = acct.id.as_str(), "account metadata lookup failed");
                continue;
            }
        };
        if meta.vendor == provider_key
            && meta.kind == "api_key"
            && meta.credential_schema == "ordinary-api-key-v1"
            && meta.custody == "portable"
            && meta.credential_lifecycle == "ready"
        {
            matching.push(acct.id.as_str().to_owned());
        }
    }
    if let Some(explicit) = requested {
        if matching.iter().any(|id| id == explicit) {
            return Ok(explicit.to_owned());
        }
        return Err(Box::new(error_response(
            StatusCode::BAD_REQUEST,
            "account_not_found",
            "Requested Account is unavailable or does not match this specialized Provider",
        )));
    }
    match matching.as_slice() {
        [] => Err(Box::new(error_response(
            StatusCode::BAD_REQUEST,
            "account_not_found",
            "No ready portable Account matches this specialized Provider",
        ))),
        [only] => Ok(only.clone()),
        _ => Err(Box::new(error_response(
            StatusCode::BAD_REQUEST,
            "ambiguous_account",
            "Multiple Accounts match this Provider; select an explicit account_id",
        ))),
    }
}

fn validate_operation_id(raw: Option<&str>) -> Result<Option<String>, Box<Response>> {
    let Some(value) = raw else {
        return Ok(None);
    };
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
        return Err(Box::new(error_response(
            StatusCode::BAD_REQUEST,
            "invalid_operation_id",
            "operation_id must be 1-128 non-control characters",
        )));
    }
    Ok(Some(trimmed.to_owned()))
}

async fn resolve_offering_provider_key(
    store: &Store,
    owner: &str,
    offering_pin: &Pin,
) -> Result<String, Box<Response>> {
    let (card, _) = store
        .supply_offering_revision_with_pin(owner, offering_pin)
        .await
        .map_err(|error| {
            tracing::debug!(%error, "offering revision lookup missed");
            Box::new(error_response(
                StatusCode::NOT_FOUND,
                "offering_not_found",
                "Offering was not found for this Owner",
            ))
        })?;
    let Card::Offering { provider, .. } = card else {
        return Err(Box::new(error_response(
            StatusCode::BAD_REQUEST,
            "invalid_offering",
            "Target supply pin is not an Offering",
        )));
    };
    match store
        .supply_revision(owner, Facet::Provider, &provider)
        .await
    {
        Ok(Card::Provider { provider_key, .. }) => Ok(provider_key),
        _ => Err(Box::new(error_response(
            StatusCode::NOT_FOUND,
            "provider_not_found",
            "Offering Provider was not found",
        ))),
    }
}

async fn resolve_verified_grant_binding(
    state: &AppState,
    store: &Store,
    owner: &str,
    offering_pin: &Pin,
    request: &IssueToolGrantRequest,
) -> Result<(String, String, i64), Box<Response>> {
    let offering_provider_key = resolve_offering_provider_key(store, owner, offering_pin).await?;
    let account_id = resolve_tool_grant_account(
        store,
        owner,
        &offering_provider_key,
        request.account_id.as_deref(),
    )
    .await?;
    let real_entitlement_id = match store.account_entitlement_id(owner, &account_id).await {
        Ok(Some(ent)) => ent,
        Ok(None) => {
            return Err(Box::new(error_response(
                StatusCode::BAD_REQUEST,
                "missing_entitlement",
                "Account has no durable Entitlement bound; cannot issue specialized tool grant",
            )));
        }
        Err(error) => {
            tracing::warn!(%error, "account entitlement lookup failed");
            return Err(Box::new(error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "entitlement_lookup_failed",
                "Could not verify Account Entitlement",
            )));
        }
    };
    if let Some(supplied) = request.entitlement_id.as_deref()
        && supplied != real_entitlement_id
    {
        return Err(Box::new(error_response(
            StatusCode::BAD_REQUEST,
            "entitlement_mismatch",
            "Supplied entitlement_id does not match the Account's durable Entitlement",
        )));
    }
    let live_generation = match vault_current_generation(&state.provider_auth, &account_id) {
        Ok(Some(generation)) if generation > 0 => i64::try_from(generation).map_err(|error| {
            tracing::warn!(%error, "vault generation overflow");
            Box::new(error_response(
                StatusCode::CONFLICT,
                "missing_vault_credential",
                "Selected Account has an invalid vault credential generation",
            ))
        })?,
        Ok(_) => {
            return Err(Box::new(error_response(
                StatusCode::CONFLICT,
                "missing_vault_credential",
                "Selected Account has no active vault credential generation",
            )));
        }
        Err(error) => {
            tracing::warn!(%error, "vault generation lookup failed");
            return Err(Box::new(error_response(
                StatusCode::CONFLICT,
                "missing_vault_credential",
                "Could not read live vault credential generation for selected Account",
            )));
        }
    };
    if let Some(supplied) = request.credential_generation
        && supplied != live_generation
    {
        return Err(Box::new(error_response(
            StatusCode::CONFLICT,
            "stale_credential_generation",
            format!(
                "Supplied credential_generation {supplied} does not match live vault generation {live_generation}"
            ),
        )));
    }
    Ok((account_id, real_entitlement_id, live_generation))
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
    let operation_id = match validate_operation_id(request.operation_id.as_deref()) {
        Ok(op) => op,
        Err(resp) => return *resp,
    };
    if request.agent_revision <= 0
        || request.offering_revision <= 0
        || request.usd_cap_micros <= 0
        || request.expires_at_ms <= now_ms()
    {
        return error_response(
            StatusCode::BAD_REQUEST,
            "invalid_tool_grant",
            "Grant requires positive Agent revision, Offering revision, USD cap, and future expiry",
        );
    }
    let offering_pin = Pin {
        id: request.offering_id.clone(),
        revision: request.offering_revision,
    };
    let (account_id, real_entitlement_id, live_generation) =
        match resolve_verified_grant_binding(&state, store, owner, &offering_pin, &request).await {
            Ok(binding) => binding,
            Err(resp) => return *resp,
        };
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
        account_id,
        credential_generation: live_generation,
        entitlement_id: real_entitlement_id,
        expires_at_ms: request.expires_at_ms,
        cap_usd_micros: request.usd_cap_micros,
        now_ms: now_ms(),
    };
    match store
        .issue_tool_grant_idempotent(owner, operation_id.as_deref(), &new_grant)
        .await
    {
        Ok((grant, replayed)) => {
            let status = if replayed {
                StatusCode::OK
            } else {
                StatusCode::CREATED
            };
            no_store_json(status, &ToolGrantView::from(grant))
        }
        Err(error) => {
            let msg = error.to_string();
            let (status, code) = if msg.contains("operation_id_conflict") {
                (StatusCode::CONFLICT, "operation_id_conflict")
            } else if msg.contains("agent revision") {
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
        Err(error) => {
            tracing::warn!(%error, "tool grant reload failed after revoke");
            error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "tool_grant_reload_failed",
                "Grant revoked, but could not reload updated record",
            )
        }
    }
}
