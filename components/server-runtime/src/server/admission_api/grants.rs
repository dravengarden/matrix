//! Owner-only Account Grant HTTP handlers + redacted grantee-visible read
//! (`/api/admission/grants/...`, `req-v2a106`).

use super::{error_response, no_store_json, require_owner, require_store};
use crate::server::*;
use crate::store::p10_management::{
    NewP10AccountGrant, P10AccountGrantLimits, P10AccountGrantScope,
};
use serde_json::json;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListGrantsQuery {
    #[serde(default)]
    pub include_revoked: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssueAccountGrantRequest {
    pub owner_confirmed: bool,
    #[serde(default)]
    pub grant_id: Option<String>,
    pub grantee_principal: String,
    pub account_id: String,
    pub credential_id: String,
    pub entitlement_id: String,
    pub credential_schema: String,
    #[serde(default)]
    pub allowed_tasks: Vec<String>,
    #[serde(default)]
    pub allowed_agents: Vec<String>,
    #[serde(default)]
    pub allowed_offerings: Vec<String>,
    #[serde(default)]
    pub scope: P10AccountGrantScope,
    #[serde(default)]
    pub limits: P10AccountGrantLimits,
    pub expires_at_ms: i64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevokeAccountGrantRequest {
    #[serde(default = "default_true")]
    pub owner_confirmed: bool,
    #[serde(default)]
    pub expected_revision: Option<i64>,
}

const fn default_true() -> bool {
    true
}

pub async fn api_list_owner_grants(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    Query(query): Query<ListGrantsQuery>,
) -> Response {
    let auth = match require_owner(authenticated.as_ref(), false) {
        Ok(auth) => auth,
        Err(resp) => return *resp,
    };
    let store = match require_store(&state) {
        Ok(store) => store,
        Err(resp) => return *resp,
    };
    match store
        .p10_list_owner_account_grants(&auth.principal.user_id, query.include_revoked)
        .await
    {
        Ok(grants) => no_store_json(StatusCode::OK, &json!({ "grants": grants })),
        Err(error) => {
            tracing::warn!(%error, "list owner grants failed");
            error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "grants_list_failed",
                "Could not list account grants",
            )
        }
    }
}

/// Redacted grantee view of active non-expired grants issued to the caller.
/// Never exposes owner secrets, credential IDs, browsers, residency, Sessions,
/// or owner metrics (`req-v2a106`).
pub async fn api_list_grantee_grants(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
) -> Response {
    let Some(Extension(auth)) = authenticated else {
        return error_response(
            StatusCode::UNAUTHORIZED,
            "authentication_required",
            "Authentication is required",
        );
    };
    let principal = auth.principal.user_id.trim();
    if principal.is_empty() {
        return error_response(
            StatusCode::FORBIDDEN,
            "principal_missing",
            "Authenticated principal is missing",
        );
    }
    let store = match require_store(&state) {
        Ok(store) => store,
        Err(resp) => return *resp,
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    match store
        .p10_list_grantee_active_grants(principal, now_ms)
        .await
    {
        Ok(grants) => no_store_json(StatusCode::OK, &json!({ "grants": grants })),
        Err(error) => {
            tracing::warn!(%error, "list grantee grants failed");
            error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "grants_list_failed",
                "Could not load visible grants",
            )
        }
    }
}

/// Issue a person-authorized, revocable non-owner Account Grant (`POST /api/admission/grants`).
pub async fn api_issue_grant(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    Json(body): Json<IssueAccountGrantRequest>,
) -> Response {
    let auth = match require_owner(authenticated.as_ref(), true) {
        Ok(auth) => auth,
        Err(resp) => return *resp,
    };
    if !body.owner_confirmed {
        return error_response(
            StatusCode::BAD_REQUEST,
            "owner_confirmation_required",
            "Issuing an account grant requires explicit owner confirmation",
        );
    }
    let store = match require_store(&state) {
        Ok(store) => store,
        Err(resp) => return *resp,
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    let req = NewP10AccountGrant {
        owner_user_id: auth.principal.user_id.clone(),
        grant_id: body.grant_id,
        grantee_principal: body.grantee_principal,
        account_id: body.account_id,
        credential_id: body.credential_id,
        entitlement_id: body.entitlement_id,
        credential_schema: body.credential_schema,
        allowed_tasks: body.allowed_tasks,
        allowed_agents: body.allowed_agents,
        allowed_offerings: body.allowed_offerings,
        scope: body.scope,
        limits: body.limits,
        expires_at_ms: body.expires_at_ms,
        now_ms,
    };
    match store.p10_issue_account_grant(&req).await {
        Ok(record) => no_store_json(StatusCode::CREATED, &json!({ "grant": record })),
        Err(error) => {
            let msg = error.to_string();
            let (status, code) = if msg.contains("account_owner_only_schema")
                || msg.contains("forbidden_pi_anthropic_oauth")
                || msg.contains("unshareable_credential_schema")
                || msg.contains("grant_offering_provider_mismatch")
            {
                (StatusCode::FORBIDDEN, msg.as_str())
            } else if msg.contains("grant_offering_not_found") {
                (StatusCode::BAD_REQUEST, "grant_offering_not_found")
            } else {
                (StatusCode::BAD_REQUEST, "invalid_grant")
            };
            error_response(status, code, "Account grant refused")
        }
    }
}

/// Revoke an owner-issued Account Grant (`POST /api/admission/grants/{grant_id}/revoke`).
pub async fn api_revoke_grant(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    Path(grant_id): Path<String>,
    Json(body): Json<RevokeAccountGrantRequest>,
) -> Response {
    let auth = match require_owner(authenticated.as_ref(), true) {
        Ok(auth) => auth,
        Err(resp) => return *resp,
    };
    if !body.owner_confirmed {
        return error_response(
            StatusCode::BAD_REQUEST,
            "owner_confirmation_required",
            "Revoking an account grant requires explicit owner confirmation",
        );
    }
    let store = match require_store(&state) {
        Ok(store) => store,
        Err(resp) => return *resp,
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    match store
        .p10_revoke_account_grant(
            &auth.principal.user_id,
            &grant_id,
            body.expected_revision,
            now_ms,
        )
        .await
    {
        Ok(record) => no_store_json(StatusCode::OK, &json!({ "grant": record })),
        Err(error) => {
            let msg = error.to_string();
            let (status, code) = if msg.contains("grant_not_found") {
                (StatusCode::NOT_FOUND, "grant_not_found")
            } else if msg.contains("revision_conflict") {
                (StatusCode::CONFLICT, "revision_conflict")
            } else {
                (StatusCode::BAD_REQUEST, "invalid_revoke")
            };
            error_response(status, code, "Could not revoke account grant")
        }
    }
}
