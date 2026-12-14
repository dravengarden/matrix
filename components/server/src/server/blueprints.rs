//! Optional, authenticated browser operations. Workspace bytes cross the
//! boundary, never a service directory, Git handle, or local filename.
use super::*;
use cowboy::portolan::{
    compiler,
    mirror::{
        Mirror,
        operations::{Caller, Review},
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

struct Pending {
    owner: String,
    browser: String,
    review: Review,
    expires: Instant,
}
struct Service {
    mirror: Mirror,
    reviews: tokio::sync::Mutex<BTreeMap<String, Arc<Pending>>>,
}
pub(super) fn routes(mirror: Option<Mirror>) -> Router<Arc<AppState>> {
    let Some(mirror) = mirror else {
        return Router::new();
    };
    Router::new()
        .route("/api/config/checkout", axum::routing::post(checkout))
        .route("/api/config/plan", axum::routing::post(plan))
        .route("/api/config/apply", axum::routing::post(apply))
        .layer(Extension(Arc::new(Service {
            mirror,
            reviews: tokio::sync::Mutex::default(),
        })))
}
type Refusal = (StatusCode, &'static str);
const DENIED: Refusal = (StatusCode::FORBIDDEN, "config_denied");
const LAG: Refusal = (StatusCode::SERVICE_UNAVAILABLE, "config_lag");
const STALE: Refusal = (StatusCode::CONFLICT, "stale_base");

fn principal<'a>(
    state: &AppState,
    auth: &'a AuthenticatedProductRequest,
) -> Result<(&'a str, &'a str), Refusal> {
    let session = automations::auth::require_interactive_browser(auth)?;
    if auth.principal.role != crate::admin::AdminRole::Owner
        || !state
            .hub
            .observe_product_permissions(&auth.principal.username)
            .is_some_and(|p| {
                p.role() == crate::admin::AdminRole::Owner
                    && p.current(&state.hub, &auth.principal.username)
            })
    {
        return Err(DENIED);
    }
    Ok((&auth.principal.user_id, session))
}
fn failure(cause: &anyhow::Error) -> Refusal {
    if let Some(refusal) = cause.downcast_ref::<compiler::Error>() {
        return (StatusCode::UNPROCESSABLE_ENTITY, refusal.hint());
    }
    if cause.to_string() == "stale_base" {
        return STALE;
    }
    (StatusCode::CONFLICT, "config_refused")
}
async fn checkout(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Extension(service): Extension<Arc<Service>>,
) -> Result<Json<Value>, Refusal> {
    let (owner, _) = principal(&state, &auth)?;
    let (base, files) = service
        .mirror
        .checkout(owner)
        .await
        .map_err(|e| failure(&e))?;
    let mut docs = Vec::new();
    for (path, data) in files {
        let content = String::from_utf8(data).map_err(|cause| {
            tracing::warn!(
                offset = cause.utf8_error().valid_up_to(),
                "invalid projection"
            );
            LAG
        })?;
        docs.push(json!({"path":path,"content":content}));
    }
    Ok(Json(json!({"base":base,"files":docs})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    path: String,
    content: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    base: i64,
    files: Vec<Document>,
}
async fn plan(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Extension(service): Extension<Arc<Service>>,
    Json(input): Json<Input>,
) -> Result<Json<Value>, Refusal> {
    let (owner, browser) = principal(&state, &auth)?;
    let mut files = compiler::files::Files::new();
    for doc in input.files {
        if files.insert(doc.path, doc.content.into_bytes()).is_some() {
            return Err((StatusCode::BAD_REQUEST, "duplicate_path"));
        }
    }
    let review = service
        .mirror
        .plan(
            &Caller {
                defaults_hub: Some(&state.hub),
                owner,
                agent_session: None,
            },
            files,
        )
        .await
        .map_err(|e| failure(&e))?;
    if review.base() != input.base {
        return Err(STALE);
    }
    let plan = review.plan();
    let response =
        json!({"digest":plan.digest,"impact":plan.impact,"requires_step_up":plan.requires_step_up});
    let mut pending = service.reviews.lock().await;
    let now = Instant::now();
    pending.retain(|_, v| v.expires > now);
    if pending.len() >= 16 {
        return Err((StatusCode::TOO_MANY_REQUESTS, "pending_plan_limit"));
    }
    pending.insert(
        plan.digest.clone(),
        Arc::new(Pending {
            owner: owner.into(),
            browser: browser.into(),
            review,
            expires: now + Duration::from_secs(300),
        }),
    );
    Ok(Json(response))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Apply {
    digest: String,
    operation_id: String,
    #[serde(default)]
    confirm_earlier_deletion: bool,
}
async fn apply(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Extension(service): Extension<Arc<Service>>,
    Json(input): Json<Apply>,
) -> Result<Json<Value>, Refusal> {
    let (owner, browser) = principal(&state, &auth)?;
    let store = state.store.as_ref().ok_or(LAG)?;
    let receipt = json!({"status":"committed","digest":input.digest});
    if store
        .blueprint_replay(owner, None, &input.operation_id, &input.digest)
        .await
        .map_err(|e| failure(&e))?
    {
        return Ok(Json(receipt));
    }
    let pending = service
        .reviews
        .lock()
        .await
        .get(&input.digest)
        .cloned()
        .ok_or(STALE)?;
    if pending.expires <= Instant::now() || pending.owner != owner || pending.browser != browser {
        return Err(DENIED);
    }
    principal(&state, &auth)?;
    let confirmation = if pending.review.plan().requires_step_up {
        if !input.confirm_earlier_deletion {
            return Err((
                StatusCode::PRECONDITION_REQUIRED,
                "confirm_earlier_deletion",
            ));
        }
        automations::auth::require_stepped_up_browser(&auth, now_ms())?;
        let session = auth
            .cookie_session
            .as_ref()
            .filter(|s| s.auth_provider_id.is_some())
            .ok_or(DENIED)?;
        let verified = session
            .passkey_verified_at_ms
            .unwrap_or(session.primary_authenticated_at_ms);
        Some(crate::store::portolan::Confirmation {
            owner,
            digest: &input.digest,
            session,
            expires_ms: verified.saturating_add(PASSKEY_MANAGEMENT_STEP_UP_MAX_AGE_MS),
        })
    } else {
        None
    };
    service
        .mirror
        .apply_confirmed(
            &Caller {
                defaults_hub: Some(&state.hub),
                owner,
                agent_session: None,
            },
            &pending.review,
            &input.operation_id,
            confirmation,
        )
        .await
        .map_err(|e| failure(&e))?;
    service.reviews.lock().await.remove(&input.digest);
    Ok(Json(receipt))
}
