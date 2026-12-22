//! HTTP endpoints for per-session optional supervision (`GET` / `PUT
//! `/api/sessions/{id}/supervisor`). Owner-only opt-in; zero Hub writes.

use super::{ObserveOutcome, SupervisorNotice};
use crate::config::schema::SESSIONS_SUPERVISOR_ENABLED;
use crate::server::{AppState, AuthenticatedProductRequest, session_is_visible};
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToggleRequest {
    pub enabled: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct SupervisorResponse {
    pub global_enabled: bool,
    pub enabled: bool,
    pub eligible: bool,
    pub status: &'static str,
    pub pack_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<SupervisorNotice>,
}

fn session_eligible(state: &AppState, meta: &crate::core::SessionMeta) -> bool {
    meta.owner_user_id.is_some()
        && !meta.system
        && !meta.closing
        && meta.trashed_at_ms.is_none()
        && !state.hub.is_managed_child(&meta.id)
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
) -> Response {
    let Some(info) = state.hub.session_info(&id) else {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    };
    if !session_is_visible(&state.hub, &auth.principal, &id) {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    }
    let meta = info.meta;
    let Some(owner) = meta.owner_user_id.as_deref() else {
        return (
            StatusCode::FORBIDDEN,
            "only the session owner may view supervision",
        )
            .into_response();
    };
    if owner != auth.principal.user_id {
        return (
            StatusCode::FORBIDDEN,
            "only the session owner may view supervision",
        )
            .into_response();
    }
    let global_enabled = state.service_config.get(&SESSIONS_SUPERVISOR_ENABLED);
    let eligible = session_eligible(&state, &meta);
    let enabled = if eligible && let Some(store) = state.store.as_ref() {
        match store
            .session_supervisor_opt_in_with_revision(owner, &id)
            .await
        {
            Ok((flag, rev)) => state
                .session_supervisor
                .set_cached_opt_in_at_rev(owner, &id, flag, rev),
            Err(error) => {
                tracing::warn!(session = %id, %error, "failed to load session supervisor opt-in");
                return (StatusCode::SERVICE_UNAVAILABLE, "failed to load opt-in").into_response();
            }
        }
    } else {
        false
    };
    if !global_enabled {
        return Json(SupervisorResponse {
            global_enabled: false,
            enabled,
            eligible,
            status: "disabled_globally",
            pack_available: state.session_supervisor.pack_available().await,
            notice: None,
        })
        .into_response();
    }
    if !enabled || !eligible {
        return Json(SupervisorResponse {
            global_enabled: true,
            enabled: false,
            eligible,
            status: "off",
            pack_available: state.session_supervisor.pack_available().await,
            notice: None,
        })
        .into_response();
    }
    let outcome = super::observe_session(&state, &id, false).await;
    let (status, pack_available, notice) = match outcome {
        ObserveOutcome::Observed { notice, .. } => {
            let status = if notice.is_some() {
                "blocked"
            } else {
                "watching"
            };
            (status, true, notice.map(|boxed| *boxed))
        }
        ObserveOutcome::PackUnavailable => ("unavailable", false, None),
        ObserveOutcome::GlobalDisabled => ("disabled_globally", true, None),
        ObserveOutcome::OptedOut | ObserveOutcome::Ineligible => ("off", true, None),
    };
    Json(SupervisorResponse {
        global_enabled: true,
        enabled: true,
        eligible,
        status,
        pack_available,
        notice,
    })
    .into_response()
}

pub async fn set(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    Json(body): Json<ToggleRequest>,
) -> Response {
    if let Some(refusal) = auth.account_write_refusal() {
        return refusal;
    }
    let Some(info) = state.hub.session_info(&id) else {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    };
    if !session_is_visible(&state.hub, &auth.principal, &id) {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    }
    let meta = info.meta;
    let Some(owner) = meta.owner_user_id.as_deref() else {
        return (StatusCode::CONFLICT, "session has no owner").into_response();
    };
    if owner != auth.principal.user_id {
        return (
            StatusCode::FORBIDDEN,
            "only the session owner may change supervision",
        )
            .into_response();
    }
    if !session_eligible(&state, &meta) {
        return (
            StatusCode::CONFLICT,
            "session is not eligible for supervision",
        )
            .into_response();
    }
    let Some(store) = state.store.as_ref() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "store unavailable").into_response();
    };
    let rev = match store
        .set_session_supervisor_opt_in_with_revision(owner, &id, body.enabled)
        .await
    {
        Ok((_, rev)) => rev,
        Err(error) => {
            tracing::warn!(session = %id, %error, "failed to persist session supervisor opt-in");
            return (StatusCode::INTERNAL_SERVER_ERROR, "failed to save opt-in").into_response();
        }
    };
    state
        .session_supervisor
        .set_cached_opt_in_at_rev(owner, &id, body.enabled, rev);
    if !body.enabled {
        let lock = state.session_supervisor.session_lock(&id);
        let _guard = lock.lock().await;
        state.session_supervisor.clear_view(&id);
    }
    get(State(state), Extension(auth), Path(id)).await
}
