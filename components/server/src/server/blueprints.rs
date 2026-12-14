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
    _proposal: Option<Arc<cowboy::portolan::proposals::Proposal>>,
    owner: String,
    browser: String,
    permissions: crate::core::ProductPermissionObservation,
    review: Review,
    expires: Instant,
    challenge: Option<String>,
    config: Arc<cowboy::config::Config>,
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
        || !auth.permissions.as_ref().is_some_and(|p| {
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
struct Share {
    session: String,
    name: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    proposal: Option<Share>,
    base: i64,
    files: Vec<Document>,
}
async fn plan(
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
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
                services: Some(&Owners(&state)),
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
    let (challenge, public_key) = if plan.requires_step_up {
        let provider = cardea(&state, &auth)?;
        let cowboy::oidc::CardeaPasskeyOptionsOutcome::Ready {
            public_key,
            cookie_token,
            ..
        } = state
            .oidc_transactions
            .begin_cardea_passkey(provider, peer.ip())
            .await
            .map_err(challenge_error)?
        else {
            return Err(DENIED);
        };
        (Some(cookie_token), Some(public_key))
    } else {
        (None, None)
    };
    let response = json!({"digest":plan.digest,"impact":plan.impact,"requires_step_up":plan.requires_step_up,"publicKey":public_key});
    let mut pending = service.reviews.lock().await;
    let now = Instant::now();
    pending.retain(|_, v| v.expires > now);
    if pending.len() >= 16 {
        return Err((StatusCode::TOO_MANY_REQUESTS, "pending_plan_limit"));
    }
    let expires = now + Duration::from_secs(300);
    let proposal = input
        .proposal
        .map(|share| {
            cowboy::portolan::proposals::grant(
                &review,
                &state.hub,
                &auth.principal.username,
                auth.permissions.clone().ok_or(DENIED)?,
                &share.session,
                &share.name,
                expires,
            )
            .ok_or(DENIED)
        })
        .transpose()?;
    pending.insert(
        plan.digest.clone(),
        Arc::new(Pending {
            _proposal: proposal,
            owner: owner.into(),
            browser: browser.into(),
            permissions: auth.permissions.clone().ok_or(DENIED)?,
            review,
            challenge,
            config: state.service_config.current(),
            expires,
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
    #[serde(default)]
    confirm_widening: bool,
    assertion: Option<Value>,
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
        let deletion = pending
            .review
            .plan()
            .impact
            .contains_key("preferences/trash");
        if deletion && !input.confirm_earlier_deletion || !deletion && !input.confirm_widening {
            return Err((
                StatusCode::PRECONDITION_REQUIRED,
                if deletion {
                    "confirm_earlier_deletion"
                } else {
                    "confirm_widening"
                },
            ));
        }
        let session = auth.cookie_session.as_ref().ok_or(DENIED)?;
        let identity = state
            .oidc_transactions
            .complete_cardea_passkey(
                cardea(&state, &auth)?,
                pending.challenge.as_deref().ok_or(DENIED)?,
                input.assertion.as_ref().ok_or(DENIED)?,
            )
            .await
            .map_err(challenge_error)?;
        if session.auth_subject.as_ref() != Some(&identity.subject)
            || session.auth_issuer.as_ref() != Some(&identity.issuer)
        {
            return Err(DENIED);
        }
        Some(crate::store::portolan::Confirmation {
            owner,
            digest: &input.digest,
            session,
            expires_ms: now_ms().saturating_add(30_000),
        })
    } else {
        None
    };
    let request = commit_request(
        &state,
        &auth,
        &pending,
        confirmation.as_ref().map(|c| c.expires_ms),
    )?;
    crate::store::portolan::authorization::authorized(
        request,
        service.mirror.apply_confirmed(
            &Caller {
                services: Some(&Owners(&state)),
                defaults_hub: Some(&state.hub),
                owner,
                agent_session: None,
            },
            &pending.review,
            &input.operation_id,
            confirmation,
        ),
    )
    .await
    .map_err(|e| failure(&e))?;
    service.reviews.lock().await.remove(&input.digest);
    Ok(Json(receipt))
}

fn challenge_error<E>(error: E) -> Refusal {
    tracing::warn!(
        kind = std::any::type_name_of_val(&error),
        "Cardea plan challenge refused"
    );
    DENIED
}
fn cardea<'a>(
    state: &'a AppState,
    auth: &AuthenticatedProductRequest,
) -> Result<&'a cowboy::oidc::OidcProvider, Refusal> {
    let session = auth.cookie_session.as_ref().ok_or(DENIED)?;
    let provider = state
        .product_authentication
        .provider("cardea")
        .ok_or(DENIED)?
        .as_ref();
    if session.auth_provider_id.as_deref() != Some("cardea")
        || provider.account() != auth.principal.username
        || !provider.cardea_consumer_passkey_available()
    {
        return Err(DENIED);
    }
    Ok(provider)
}
fn commit_request(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    pending: &Arc<Pending>,
    proof_expires_ms: Option<i64>,
) -> Result<crate::store::portolan::authorization::Request, Refusal> {
    let state = state.clone();
    let auth = auth.clone();
    let pending = pending.clone();
    Ok(crate::store::portolan::authorization::Request {
        purpose: crate::store::portolan::authorization::Purpose::Blueprint,
        session: auth.cookie_session.clone().ok_or(DENIED)?,
        digest: pending.review.plan().digest.clone(),
        proof_expires_ms,
        proof: pending
            .challenge
            .as_ref()
            .map(|token| crate::admin::hex_sha256(token.as_bytes())),
        registry_revision: pending.review.registry_revision(),
        current: Box::new(move || {
            pending.expires > Instant::now()
                && Arc::ptr_eq(&pending.config, &state.service_config.current())
                && principal(&state, &auth).is_ok()
                && auth.permissions.as_ref().is_some_and(|applying| {
                    permissions_current(
                        &state.hub,
                        &auth.principal.username,
                        &pending.permissions,
                        applying,
                    )
                })
        }),
    })
}

struct Owners<'a>(&'a AppState);
use cowboy::portolan::mirror::owners::ServiceResult;
impl cowboy::portolan::mirror::owners::Owners for Owners<'_> {
    fn agent_defaults(
        &self,
        current: &crate::store::reader_floor::AgentRevision,
        fields: &Value,
    ) -> anyhow::Result<crate::store::reader_floor::AgentRevision> {
        agents::blueprint_defaults(self.0, current, fields)
    }
    fn admission<'a>(
        &'a self,
        owner: &'a str,
        d: &'a crate::store::reader_floor::AgentRevision,
    ) -> ServiceResult<'a, String> {
        Box::pin(agents::blueprint_admission(self.0, owner, d))
    }
    fn preferences<'a>(
        &'a self,
        owner: &'a str,
        operation: &'a str,
        change: &'a crate::store::preferences::PreferenceChange,
        commit: crate::store::portolan::BlueprintCommit<'a>,
    ) -> ServiceResult<'a, ()> {
        Box::pin(async move {
            let result =
                preferences::commit_value(self.0, owner, operation, change, None, Some(commit))
                    .await
                    .map_err(anyhow::Error::msg)?;
            anyhow::ensure!(result["status"] == "committed", "preference conflict");
            Ok(())
        })
    }
}

fn permissions_current(
    hub: &crate::core::Hub,
    username: &str,
    planning: &crate::core::ProductPermissionObservation,
    applying: &crate::core::ProductPermissionObservation,
) -> bool {
    planning.current(hub, username) && applying.current(hub, username)
}

#[test]
fn restored_owner_cannot_apply_a_plan_from_before_revocation() {
    use crate::admin::{AdminRole, PERMISSIONS_SETTING};
    let hub = crate::core::Hub::new();
    let role =
        |role: AdminRole| hub.set_setting(PERMISSIONS_SETTING.into(), json!({"default_role":role}));
    role(AdminRole::Owner);
    let planned = hub.observe_product_permissions("owner").unwrap();
    role(AdminRole::Viewer);
    role(AdminRole::Owner);
    let applying = hub.observe_product_permissions("owner").unwrap();
    assert!(permissions_current(&hub, "owner", &applying, &applying));
    assert!(!permissions_current(&hub, "owner", &planned, &applying));
    assert!(!permissions_current(&hub, "owner", &applying, &planned));
}
