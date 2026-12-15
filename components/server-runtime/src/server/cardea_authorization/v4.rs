//! Matrix is the registered requester and consumer. The browser supplies no
//! Machine observation, policy, display surface, target or Cardea credential.
use super::*;
use crate::oidc::cardea_v4::Approval;
use cowboy_server_auth::server::cardea_grant::v4::Review;
use serde_json::json;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    intent_id: String,
    machine: String,
    plugin: String,
    version: String,
    digest: String,
    approval: Option<Approval>,
}

pub(super) async fn handle(
    State(state): State<Arc<AppState>>,
    Extension(verified): Extension<AuthenticatedProductRequest>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if state
        .product_authentication
        .provider("cardea")
        .and_then(|p| p.v4())
        .is_none()
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    if headers
        .get(CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.split(';').next())
        != Some("application/json")
    {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
    }
    // Never return serde errors containing portions of an operator submission.
    let Ok(request) = serde_json::from_slice::<Request>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    install(state, &verified, &headers, request)
        .await
        .unwrap_or_else(|_| StatusCode::CONFLICT.into_response())
}

async fn install(
    state: Arc<AppState>,
    verified: &AuthenticatedProductRequest,
    headers: &HeaderMap,
    request: Request,
) -> anyhow::Result<Response> {
    let store = state.store.as_ref().context("missing store")?;
    let profile = state
        .product_authentication
        .provider("cardea")
        .and_then(|p| p.v4())
        .context("missing profile")?;
    let user = operator(&state, profile.subject())
        .await
        .context("invalid operator")?;
    let id = &request.intent_id;
    let review = Review::capture(
        ProductRequestAuth::from(state.as_ref()),
        &state.service_id,
        id,
        &user,
        verified,
        headers,
        state.convergence_freeze.clone(),
    )?;
    let selected = Input {
        machine: request.machine,
        plugin: request.plugin,
        version: request.version,
        digest: request.digest,
        target: None,
        envelope_digest: None,
    };
    // An ambiguous start is read-only, including the gap before installer reservation.
    if let Some(op) = store.plugin_install_operation(id).await? {
        let row = store.v4_intent(id).await?;
        let intent = &op.intent;
        anyhow::ensure!(
            row.started == 1
                && intent.service_id == state.service_id
                && intent.actor
                    == (Actor::Product {
                        user_id: user.id.clone()
                    })
                && intent.machine_id == selected.machine
                && intent.plugin_id == selected.plugin
                && intent.plugin_version == selected.version
                && intent.generation_digest == selected.digest,
            "different operation"
        );
        let completed = matches!(
            op.phase,
            InstallPhase::Completed | InstallPhase::AuthenticationPending
        );
        return Ok(
            Json(json!({"intent_id":id,"installed":completed,"phase":op.phase})).into_response(),
        );
    }
    let current = observe(&state, selected.clone())
        .await
        .context("installation unavailable")?;
    let Some(approval) = request.approval else {
        let request_id = review.submit(&current).await?;
        return Ok(Json(json!({"intent_id":id,"request_id":request_id})).into_response());
    };
    let consumed = review.consume(&current, &approval).await?;
    let checked = observe(&state, selected)
        .await
        .context("installation changed")?;
    let grant = consumed.start(checked).await?;
    let approval = operator_approval::OperatorApproval::capture_cardea(&state.service_id, grant);
    Ok(plugin_install::confirmed_install(
        state.plugins.clone(),
        current.machine,
        current.plugin,
        PluginInstallRequest {
            operation_id: id.clone(),
            version: current.version,
            digest: current.digest,
        },
        approval,
    )
    .await)
}
