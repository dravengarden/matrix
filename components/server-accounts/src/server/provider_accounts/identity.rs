use super::*;
use crate::store::provider_accounts::identities::IdentityChange;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    dataset: String,
    change: IdentityChange,
}

pub async fn update(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Json(input): Json<Request>,
) -> Response {
    if !auth.is_person() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(store) = state.store.as_ref() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    match store
        .change_identity(
            &auth.principal.user_id,
            &input.change,
            || {
                auth.is_person()
                    && sync_dataset::matches(&state.service_id, &auth.principal, &input.dataset)
            },
            |provider| metadata::group_method(&state, provider),
        )
        .await
    {
        Ok(()) => {
            state.hub.announce_preferences(
                &auth.principal.user_id,
                "provider_accounts",
                input.change.registry_revision,
            );
            Json(json!({"result":"committed"})).into_response()
        }
        Err(_) => (
            StatusCode::CONFLICT,
            "Identity unavailable or changed. Reload accounts.",
        )
            .into_response(),
    }
}
