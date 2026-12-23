//! Product routes. The original credential and exact doc/session owner are
//! checked at admission and before returning buffered or newly captured text.

use super::source::{SourceInput, SourceKindInput, check_label};
use super::*;
use crate::store::NullableFieldUpdate;
use axum::{
    Json, Router,
    extract::{FromRequestParts, Path, Query, State},
    http::request::Parts,
    routing::get,
};
use matrix_server_auth::server::product_continuation::ProductContinuation;

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/api/sessions/{id}/pinned-docs",
            get(list_session).post(create),
        )
        .route(
            "/api/sessions/{id}/delegated-reviews",
            get(list_delegated_reviews),
        )
        .route("/api/review-recognizers", get(list_recognizers))
        .route("/api/pinned-docs", get(list_sidebar))
        .route(
            "/api/pinned-docs/{doc_id}",
            get(get_doc).patch(patch).delete(delete),
        )
        .route(
            "/api/pinned-docs/{doc_id}/reload",
            axum::routing::post(reload),
        )
}

struct Authority(ProductContinuation);

impl FromRequestParts<Arc<AppState>> for Authority {
    type Rejection = Failure;

    async fn from_request_parts(parts: &mut Parts, state: &Arc<AppState>) -> Result<Self> {
        let credential = ProductContinuation::capture(
            super::super::ProductRequestAuth::from(state.as_ref()),
            parts
                .extensions
                .get::<super::super::AuthenticatedProductRequest>(),
            &parts.headers,
        )
        .map_err(|_| Self::unauthorized())?;
        Ok(Self(credential))
    }
}

impl Authority {
    fn unauthorized() -> Failure {
        Failure::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Original product credential required",
        )
    }

    async fn owner(&self, state: &AppState, write: bool) -> Result<String> {
        let principal = self
            .0
            .current(super::super::ProductRequestAuth::from(state))
            .await
            .ok_or_else(Self::unauthorized)?;
        if write && !principal.can_mutate(Some(&principal.user_id)) {
            return Err(Failure::denied());
        }
        Ok(principal.user_id)
    }

    async fn recheck(
        &self,
        state: &AppState,
        owner: &str,
        session_id: Option<&str>,
        write: bool,
    ) -> Result<()> {
        if self.owner(state, write).await? != owner {
            return Err(Failure::denied());
        }
        if let Some(id) = session_id {
            origin(state, owner, id).await?;
        }
        Ok(())
    }
}

async fn list_session(
    State(state): State<Arc<AppState>>,
    authority: Authority,
    Path(id): Path<String>,
) -> Result<Response> {
    let owner = authority.owner(&state, false).await?;
    let value = session_docs(&state, &owner, &id).await?;
    authority.recheck(&state, &owner, Some(&id), false).await?;
    Ok(no_store_json(StatusCode::OK, value))
}

async fn list_delegated_reviews(
    State(state): State<Arc<AppState>>,
    authority: Authority,
    Path(id): Path<String>,
) -> Result<Response> {
    let owner = authority.owner(&state, false).await?;
    let value = delegation::list_delegated_reviews(&state, &owner, &id).await?;
    authority.recheck(&state, &owner, Some(&id), false).await?;
    Ok(no_store_json(StatusCode::OK, value))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecognizerQuery {
    session_id: Option<String>,
}

async fn list_recognizers(
    State(state): State<Arc<AppState>>,
    authority: Authority,
    Query(query): Query<RecognizerQuery>,
) -> Result<Response> {
    let owner = authority.owner(&state, false).await?;
    let value =
        resources::advertised_recognizers_response(&state, &owner, query.session_id.as_deref())
            .await?;
    authority
        .recheck(&state, &owner, query.session_id.as_deref(), false)
        .await?;
    Ok(no_store_json(StatusCode::OK, value))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SidebarQuery {
    #[serde(default)]
    include_trashed: bool,
}

async fn list_sidebar(
    State(state): State<Arc<AppState>>,
    authority: Authority,
    Query(query): Query<SidebarQuery>,
) -> Result<Response> {
    let owner = authority.owner(&state, false).await?;
    let mut docs = Vec::new();
    for doc in store(&state)?.list_sidebar_pinned_docs(&owner).await? {
        if !query.include_trashed && doc.trashed_at_ms.is_some() {
            continue;
        }
        if let Some(id) = &doc.session_id
            && let Err(error) = origin(&state, &owner, id).await
        {
            if error.code == "not_found" {
                continue;
            }
            return Err(error);
        }
        docs.push(doc);
    }
    authority.recheck(&state, &owner, None, false).await?;
    Ok(no_store_json(StatusCode::OK, json!({"docs":docs})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    source: Option<SourceInput>,
    #[serde(alias = "kind")]
    source_kind: Option<SourceKindInput>,
    uri: Option<String>,
    path: Option<String>,
    change_id: Option<String>,
    message_id: Option<String>,
    draft_id: Option<String>,
    title: Option<String>,
    revision_label: Option<String>,
}

async fn create(
    State(state): State<Arc<AppState>>,
    authority: Authority,
    Path(id): Path<String>,
    Json(request): Json<Create>,
) -> Result<Response> {
    let owner = authority.owner(&state, true).await?;
    let meta = session_for_pin(&state, &owner, &id)?;
    let input = match request.source {
        Some(source)
            if request.source_kind.is_none()
                && request.uri.is_none()
                && request.path.is_none()
                && request.change_id.is_none()
                && request.message_id.is_none()
                && request.draft_id.is_none()
                && request.revision_label.is_none() =>
        {
            source
        }
        Some(_) => {
            return Err(Failure::invalid(
                "Supply either source or the legacy flat source fields",
            ));
        }
        None => SourceInput {
            kind: request
                .source_kind
                .ok_or_else(|| Failure::invalid("Missing document source"))?,
            path: request.path,
            uri: request.uri,
            change_id: request.change_id,
            message_id: request.message_id,
            draft_id: request.draft_id,
            revision_label: request.revision_label,
        },
    };
    let source = input.resolve(&state, &meta, false).await?;
    check_label(
        request.title.as_deref(),
        256,
        "title must be short single-line text",
    )?;
    let (source, live) = source::capture(&state, &meta, source).await?;
    authority.recheck(&state, &owner, Some(&id), true).await?;
    session_for_pin(&state, &owner, &id)?;
    let input = source::input(
        source,
        &live,
        PinnedDocPresentedBy::Human,
        request.title,
        None,
        false,
    );
    let doc = store(&state)?
        .create_or_update_pinned_doc_preview(
            &owner,
            &id,
            None,
            &input,
            &live.text,
            live.truncated,
            now_ms(),
        )
        .await?;
    let detail = Detail::captured(&state, doc, live).await?;
    authority
        .recheck(&state, &owner, detail.doc.session_id.as_deref(), true)
        .await?;
    Ok(no_store_json(StatusCode::CREATED, detail))
}

async fn detail_response(
    state: &AppState,
    authority: &Authority,
    id: &str,
    reload: bool,
) -> Result<Response> {
    let owner = authority.owner(state, reload).await?;
    let _lock = lock_doc(id).await;
    let doc = find_doc(state, &owner, id).await?;
    let detail = if reload {
        // Observe first, then recheck the original credential at the actual
        // write boundary (not after a long Machine read).
        let mut detail = detail::read(state, doc).await?;
        authority
            .recheck(state, &owner, detail.doc.session_id.as_deref(), true)
            .await?;
        detail::reload_observed(state, &mut detail).await?;
        detail
    } else {
        detail::read(state, doc).await?
    };
    authority
        .recheck(state, &owner, detail.doc.session_id.as_deref(), reload)
        .await?;
    Ok(no_store_json(StatusCode::OK, detail))
}

async fn get_doc(
    State(state): State<Arc<AppState>>,
    authority: Authority,
    Path(id): Path<String>,
) -> Result<Response> {
    detail_response(&state, &authority, &id, false).await
}

async fn reload(
    State(state): State<Arc<AppState>>,
    authority: Authority,
    Path(id): Path<String>,
) -> Result<Response> {
    detail_response(&state, &authority, &id, true).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    status: Option<PinnedDocStatus>,
    promoted_to_sidebar: Option<bool>,
    sidebar_folder_id: Option<String>,
    trashed: Option<bool>,
}

async fn patch(
    State(state): State<Arc<AppState>>,
    authority: Authority,
    Path(id): Path<String>,
    Json(request): Json<Patch>,
) -> Result<Response> {
    let owner = authority.owner(&state, true).await?;
    let _lock = lock_doc(&id).await;
    let _folder_order = state.hub.folder_tx_lock().lock_owned().await;
    let doc = find_doc(&state, &owner, &id).await?;
    let update = PinnedDocPlacementUpdate {
        status: request.status,
        promoted_to_sidebar: request.promoted_to_sidebar,
        sidebar_folder_id: request.sidebar_folder_id,
        trashed_at_ms: match request.trashed {
            Some(value) => {
                NullableFieldUpdate::Set(value.then(|| doc.trashed_at_ms.unwrap_or_else(now_ms)))
            }
            None => NullableFieldUpdate::Unchanged,
        },
        ..Default::default()
    };
    // Flush a just-created folder before publishing a durable placement.
    // Do not hold the folder writer's order across its barrier.
    if update
        .sidebar_folder_id
        .as_ref()
        .is_some_and(|folder| !folder.is_empty())
        && let Some(barrier) = state.hub.store_barrier_for::<&str>(&[])
        && !matches!(
            tokio::time::timeout(std::time::Duration::from_secs(5), barrier).await,
            Ok(Ok(Ok(true)))
        )
    {
        return Err(Failure::unavailable(
            "Sidebar folder has not been persisted",
        ));
    }
    let _placement_order = folders::order_placements().await;
    if let Some(folder) = &update.sidebar_folder_id {
        folders::validate_destination(&state, &owner, folder).await?;
    }
    if doc.session_id.is_none() && update.promoted_to_sidebar == Some(false) {
        return Err(Failure::conflict(
            "Detached document must remain in the sidebar until removed",
        ));
    }
    authority
        .recheck(&state, &owner, doc.session_id.as_deref(), true)
        .await?;
    let updated = store(&state)?
        .update_pinned_doc_placement(&owner, &id, &update, now_ms())
        .await?;
    // The ordered folder writer clears this placement before any durable
    // removal. No post-write race can leave a reference to a deleted folder.
    authority
        .recheck(&state, &owner, updated.session_id.as_deref(), true)
        .await?;
    Ok(no_store_json(StatusCode::OK, updated))
}

async fn delete(
    State(state): State<Arc<AppState>>,
    authority: Authority,
    Path(id): Path<String>,
) -> Result<Response> {
    let owner = authority.owner(&state, true).await?;
    let _lock = lock_doc(&id).await;
    let doc = find_doc(&state, &owner, &id).await?;
    authority
        .recheck(&state, &owner, doc.session_id.as_deref(), true)
        .await?;
    if !store(&state)?.delete_pinned_doc(&owner, &id).await? {
        return Err(Failure::not_found());
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}
