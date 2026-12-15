//! Owner-only P10-C Admission Management HTTP API (`/api/admission/...`,
//! `chg-m084ea`, `req-v2a106`, `req-v2a107`, `req-v2a108`).
//!
//! - Account Grants: person-only Owner issue/revoke + redacted grantee-visible read.
//! - Portolan B Profiles: `placement_profile`, `call_policy`, `environment_profile`
//!   versioned CRUD routed through the Portolan compiler, authority check,
//!   Cardea step-up gate, audit log, and outbox.
//! - Owner Budget & Admission Metrics: settled, reserved, unknown, remaining
//!   without double counting; preserves default-off live cutover.

use super::*;
use crate::admin::AdminRole;
use serde_json::json;

pub mod grants;
pub mod profiles;
#[cfg(test)]
mod tests;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/admission/grants",
            get(grants::api_list_owner_grants).post(grants::api_issue_grant),
        )
        .route(
            "/api/admission/grants/visible",
            get(grants::api_list_grantee_grants),
        )
        .route(
            "/api/admission/grants/{grant_id}/revoke",
            post(grants::api_revoke_grant),
        )
        .route("/api/admission/profiles", get(profiles::api_list_profiles))
        .route(
            "/api/admission/profiles/{kind}/{slug}",
            get(profiles::api_get_profile)
                .put(profiles::api_put_profile)
                .layer(DefaultBodyLimit::max(128 * 1024)),
        )
        .route(
            "/api/admission/profiles/{kind}/{slug}/archive",
            post(profiles::api_archive_profile),
        )
        .route(
            "/api/admission/profiles/{kind}/{slug}/bind",
            post(profiles::api_bind_profile),
        )
        .route("/api/admission/metrics", get(api_admission_metrics))
        .layer(Extension(Arc::new(preferences::Challenges::default())))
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
) -> Result<&AuthenticatedProductRequest, Box<Response>> {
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
            "This admission management endpoint requires an authenticated Owner",
        )));
    }
    if auth.principal.user_id.trim().is_empty() {
        return Err(Box::new(error_response(
            StatusCode::FORBIDDEN,
            "owner_only",
            "Authenticated owner identity is missing",
        )));
    }
    Ok(auth)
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

/// Owner-only budget & admission summary metrics (`GET /api/admission/metrics`).
pub async fn api_admission_metrics(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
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
        .p10_owner_admission_metrics(&auth.principal.user_id)
        .await
    {
        Ok(metrics) => no_store_json(StatusCode::OK, &metrics),
        Err(error) => {
            tracing::warn!(%error, "p10 admission metrics query failed");
            error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "admission_metrics_failed",
                "Could not load owner admission metrics",
            )
        }
    }
}
