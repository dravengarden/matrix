//! Controller-only Spec Inspection, over the existing finite Session Code read
//! authority. The only mutation is the Controller's session pin; no repository
//! path is ever a write target or an evaluator working directory.

use super::{CodeReadScope, CodeState, code_reads, no_store_json, pinned_docs::resources};
use crate::plugin_catalog::PluginCatalog;
use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, put},
};
use serde::Deserialize;
use std::sync::Arc;

pub(super) mod approval;
pub(super) mod bundle;
pub(super) mod history;
pub(super) mod model;
mod pins;
pub(super) mod read;
#[cfg(test)]
mod tests;
pub(super) mod vasco;

use model::{BlobResponse, Inspection, valid_change_id};
use read::{ReadError, Reader};

pub(super) struct Service {
    pins: pins::SpecPinStore,
    pub(super) vasco: vasco::Vasco,
}

impl Default for Service {
    fn default() -> Self {
        Self {
            pins: Default::default(),
            vasco: vasco::Vasco::discover(),
        }
    }
}

/// Share evaluation caches with pinned-doc reads and MCP. Production pins
/// are durable; the separate in-memory pin store is only for store-free tests.
pub(super) fn shared_service() -> &'static Arc<Service> {
    static SERVICE: std::sync::LazyLock<Arc<Service>> =
        std::sync::LazyLock::new(|| Arc::new(Service::default()));
    &SERVICE
}

pub fn routes(catalog: Arc<PluginCatalog>) -> Router<Arc<CodeState>> {
    service_routes(Arc::clone(shared_service()), catalog)
}

fn service_routes(service: Arc<Service>, catalog: Arc<PluginCatalog>) -> Router<Arc<CodeState>> {
    Router::new()
        .route("/api/sessions/{id}/specs", get(list))
        .route("/api/sessions/{id}/specs/file", get(file))
        .route("/api/sessions/{id}/specs/blob/{oid}", get(blob))
        .route("/api/sessions/{id}/specs/pin", put(pin))
        .layer(Extension(service))
        .layer(Extension(catalog))
}

async fn list(
    State(state): State<Arc<CodeState>>,
    Extension(service): Extension<Arc<Service>>,
    Extension(catalog): Extension<Arc<PluginCatalog>>,
    authority: code_reads::Authority,
    Path(id): Path<String>,
) -> Response {
    if state.hub.session_code_scope(&id).is_none() {
        return ReadError::NotFound.into_response();
    }
    let session_id = id.as_str();
    code_reads::scoped(authority, session_id, |context| async move {
        let CodeReadScope::Session(scope) = &context.scope else {
            return ReadError::NotFound.into_response();
        };
        let owner = scope.session().owner_user_id();
        let machine = scope.session().machine_id();
        if !resources::for_machine(&state, &catalog, machine)
            .await
            .has_spec_driver()
        {
            return no_store_json(StatusCode::OK, Inspection::default());
        }
        let mut inspection = match service
            .selection(state.store.as_ref(), session_id, owner)
            .await
        {
            Ok(inspection) => inspection,
            Err(_) => return pin_unavailable(),
        };
        match Reader::new(&state, &context) {
            Ok(reader) => inspect(&service.vasco, &reader, session_id, &mut inspection).await,
            Err(error) => inspection.diagnose(error.message()),
        }
        if !resources::for_machine(&state, &catalog, machine)
            .await
            .has_spec_driver()
        {
            inspection = Inspection::default();
        }
        no_store_json(StatusCode::OK, inspection)
    })
    .await
}

impl Service {
    /// The durable human pin is never changed by a presentation. Agent
    /// selection is a projection of active agent-presented rows, not another pin.
    pub(super) async fn selection(
        &self,
        store: Option<&crate::store::Store>,
        session: &str,
        owner: Option<&str>,
    ) -> anyhow::Result<Inspection> {
        let human = self.pins.get(store, session).await?;
        let mut inspection = Inspection::new(human);
        if inspection.active_spec_id.is_none()
            && let (Some(store), Some(owner)) = (store, owner)
        {
            let docs = store.list_session_pinned_docs(owner, session).await?;
            inspection.active_spec_id = latest_agent_spec(&docs);
        }
        Ok(inspection)
    }
}

fn latest_agent_spec(
    docs: &[crate::store::session_pinned_docs::SessionPinnedDoc],
) -> Option<String> {
    use crate::store::session_pinned_docs::{
        PinnedDocPresentedBy, PinnedDocSourceKind, PinnedDocStatus,
    };
    // Store returns active rows by newest update. Sidebar placement is
    // independent of the active session pin; only an unpin removes it.
    docs.iter()
        .find(|doc| {
            doc.presented_by == PinnedDocPresentedBy::Agent
                && doc.source_kind == PinnedDocSourceKind::VascoSpec
                && doc.status == PinnedDocStatus::Active
                && doc.change_id.is_some()
        })
        .and_then(|doc| doc.change_id.clone())
}

pub(super) async fn inspect(
    vasco: &vasco::Vasco,
    reader: &Reader<'_>,
    id: &str,
    inspection: &mut Inspection,
) {
    let explicit = inspection.active_spec_id.clone();
    let inventory = match bundle::inventory(reader, vasco, id).await {
        Ok(inventory) => inventory,
        Err(error) => {
            inspection.diagnose(error);
            return;
        }
    };
    inspection.vasco_version = inventory.vasco_version;
    inspection.available = inventory.evaluation.is_some();
    for diagnostic in inventory.diagnostics {
        inspection.diagnose(diagnostic);
    }
    if let Some(evaluation) = inventory.evaluation {
        inspection.active_changes = evaluation.status.clone();
        inspection.worktree_changes = evaluation
            .status
            .iter()
            .filter(|change| change.touched)
            .cloned()
            .collect();
        inspection.living_specs = evaluation.living_specs();
        if inspection.active_spec_id.is_none() {
            inspection.active_spec_id = inspection
                .worktree_changes
                .first()
                .map(|change| change.id.clone());
        }
    }
    // An invalid or byte-capped package still exists. Do not substitute an old
    // archive merely because Vasco could not evaluate its current contents.
    if let Some(pin) = explicit
        && !inventory.present_changes.contains(&pin)
    {
        // A pin can name an ID that never existed. Bound the history lookup
        // as well as its number of Repository pages.
        let lookup = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            history::closed_snapshot(reader, &pin, inventory.head.as_deref()),
        )
        .await;
        match lookup {
            Ok(Ok(Some(snapshot))) => {
                inspection.available = true;
                inspection.closed_snapshot = Some(snapshot);
            }
            Ok(Ok(None)) => {
                inspection.diagnose("Pinned spec is absent from this Session's history")
            }
            Ok(Err(error)) => inspection.diagnose(error),
            Err(_) => inspection.diagnose("Closing commit lookup timed out"),
        }
    }
}

#[derive(Deserialize)]
struct FileQuery {
    path: String,
}

async fn file(
    State(state): State<Arc<CodeState>>,
    Extension(service): Extension<Arc<Service>>,
    Extension(catalog): Extension<Arc<PluginCatalog>>,
    authority: code_reads::Authority,
    Path(id): Path<String>,
    Query(query): Query<FileQuery>,
) -> Response {
    if !read::clean_path(&query.path) {
        return ReadError::InvalidPath.into_response();
    }
    if state.hub.session_code_scope(&id).is_none() {
        return ReadError::NotFound.into_response();
    }
    let session_id = id.as_str();
    code_reads::scoped(authority, session_id, |context| async move {
        let CodeReadScope::Session(scope) = &context.scope else {
            return ReadError::NotFound.into_response();
        };
        let machine = scope.session().machine_id();
        let active = resources::for_machine(&state, &catalog, machine).await;
        let driver = match active.spec_driver(Some(&query.path)) {
            Ok(driver) => driver,
            Err(error) => return error.into_response(),
        };
        let result = async {
            let reader = Reader::new(&state, &context)?;
            bundle::spec_file(&reader, &service.vasco, session_id, query.path).await
        }
        .await;
        match result {
            Ok(mut file) => {
                let active = resources::for_machine(&state, &catalog, machine).await;
                if active.spec_driver(Some(&file.path)).ok() != Some(driver) {
                    return driver_unavailable();
                }
                file.approval_action =
                    approval::VerifiedChange::from_file(&file).and_then(|change| {
                        let title = file
                            .spec_meta
                            .as_ref()
                            .and_then(|m| m["title"].as_str())
                            .unwrap_or("");
                        change.directive(driver, None, Some(session_id), title, false)
                    });
                no_store_json(StatusCode::OK, file)
            }
            Err(error) => error.into_response(),
        }
    })
    .await
}

async fn blob(
    State(state): State<Arc<CodeState>>,
    Extension(catalog): Extension<Arc<PluginCatalog>>,
    authority: code_reads::Authority,
    Path((id, oid)): Path<(String, String)>,
) -> Response {
    if !read::full_oid(&oid) {
        return ReadError::InvalidPath.into_response();
    }
    if state.hub.session_code_scope(&id).is_none() {
        return ReadError::NotFound.into_response();
    }
    let session_id = id.as_str();
    code_reads::scoped(authority, session_id, |context| async move {
        let CodeReadScope::Session(scope) = &context.scope else {
            return ReadError::NotFound.into_response();
        };
        let machine = scope.session().machine_id();
        if !resources::for_machine(&state, &catalog, machine)
            .await
            .has_spec_driver()
        {
            return driver_unavailable();
        }
        let result = async { Reader::new(&state, &context)?.blob(&oid).await }.await;
        if !resources::for_machine(&state, &catalog, machine)
            .await
            .has_spec_driver()
        {
            return driver_unavailable();
        }
        match result {
            Ok(text) => no_store_json(
                StatusCode::OK,
                BlobResponse {
                    oid,
                    text,
                    truncated: false,
                },
            ),
            Err(ReadError::TooLarge) => no_store_json(
                StatusCode::OK,
                BlobResponse {
                    oid,
                    text: String::new(),
                    truncated: true,
                },
            ),
            Err(error) => error.into_response(),
        }
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PinRequest {
    active_spec_id: Option<String>,
}

async fn pin(
    State(state): State<Arc<CodeState>>,
    Extension(service): Extension<Arc<Service>>,
    Extension(catalog): Extension<Arc<PluginCatalog>>,
    authenticated: Option<Extension<super::AuthenticatedProductRequest>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(request): Json<PinRequest>,
) -> Response {
    // Pins may be changed while the Machine is offline. This is a session
    // metadata mutation, not a Code read, so use the original product
    // credential and the normal session-mutation policy.
    use matrix_server_auth::server::product_continuation::ProductContinuation;
    let auth = super::ProductRequestAuth::from(state.as_ref());
    let Ok(credential) = ProductContinuation::capture(
        auth,
        authenticated.as_ref().map(|Extension(value)| value),
        &headers,
    ) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let driver_available = request.active_spec_id.is_none()
        || resources::for_session(&state, &catalog, &id)
            .await
            .has_spec_driver();
    let Some(principal) = credential
        .current(super::ProductRequestAuth::from(state.as_ref()))
        .await
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some(info) = state.hub.session_info(&id) else {
        return ReadError::NotFound.into_response();
    };
    if !super::principal_can_see_session_meta(&principal, &info.meta) {
        return ReadError::NotFound.into_response();
    }
    if !principal.can_mutate(info.meta.owner_user_id.as_deref()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if request
        .active_spec_id
        .as_deref()
        .is_some_and(|id| !valid_change_id(id))
    {
        return ReadError::InvalidPath.into_response();
    }
    if !driver_available {
        return driver_unavailable();
    }
    match service
        .pins
        .set(state.store.as_ref(), &id, request.active_spec_id.clone())
        .await
    {
        Ok(()) => no_store_json(
            StatusCode::OK,
            serde_json::json!({
                "pinned_spec_id": request.active_spec_id,
                "active_spec_id": request.active_spec_id,
            }),
        ),
        Err(_) => pin_unavailable(),
    }
}

fn pin_unavailable() -> Response {
    no_store_json(
        StatusCode::SERVICE_UNAVAILABLE,
        serde_json::json!({"error": "Spec pin store unavailable"}),
    )
}

fn driver_unavailable() -> Response {
    no_store_json(
        StatusCode::SERVICE_UNAVAILABLE,
        serde_json::json!({"error": "Spec review driver unavailable"}),
    )
}
