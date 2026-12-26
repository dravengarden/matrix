//! Product writing routes deliberately have no session/Machine extractor.
use super::*;
use crate::store::{
    draft_documents::{DraftArchiveOptions, DraftChange, DraftMutation, DraftResult},
    library::{folders::Refused, side::LibraryUnavailable},
};

mod actor_drafts;
mod folder_trash_routes;
mod trash_routes;
pub use folder_trash_routes::{purge_trash_plan, trash_folder_only, undo_trash_folder_only};
#[cfg(test)]
pub(super) use trash_routes::DATASET_HEADER;
pub(super) use trash_routes::schedule_exact_eq;
pub use trash_routes::{purge, read_literal_purge, restore_to_session, trash_session_draft};

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(serde_json::json!({"error": message}))).into_response()
}

/// Why a request failed. The library says for itself why it takes no change now;
/// anything else is only logged, and the caller has the words for it.
fn failed(e: &anyhow::Error, doing: &str, message: &str) -> (StatusCode, String) {
    if e.is::<LibraryUnavailable>() {
        return (StatusCode::SERVICE_UNAVAILABLE, e.to_string());
    }
    if e.is::<Refused>() {
        return (StatusCode::CONFLICT, e.to_string());
    }
    tracing::error!(error = %e, "{doing}");
    (StatusCode::INTERNAL_SERVER_ERROR, message.to_owned())
}

fn failure(e: &anyhow::Error, doing: &str, message: &str) -> Response {
    let (status, message) = failed(e, doing, message);
    error(status, &message)
}

/// A document without its authored content: what the library lists and the
/// `drafts` push announces.
fn metadata(document: &crate::store::draft_documents::DraftDocument) -> serde_json::Value {
    let mut metadata = serde_json::to_value(document).expect("document serializes");
    let object = metadata.as_object_mut().expect("document object");
    object.remove("body");
    object.remove("attachments");
    metadata
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
) -> Response {
    let Some(store) = &state.store else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Durable storage is unavailable",
        );
    };
    match store.draft_documents(&auth.principal.user_id).await {
        Ok(documents) => {
            let entries: Vec<_> = documents.iter().map(metadata).collect();
            (
                [(header::CACHE_CONTROL, "no-store")],
                Json(serde_json::json!({"entries": entries})),
            )
                .into_response()
        }
        Err(e) => failure(&e, "read draft library", "Could not load drafts"),
    }
}

pub async fn read(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
) -> Response {
    let Some(store) = &state.store else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Durable storage is unavailable",
        );
    };
    match store.draft_document(&auth.principal.user_id, &id).await {
        Ok(Some(d)) => ([(header::CACHE_CONTROL, "no-store")], Json(d)).into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, "Draft not found"),
        Err(e) => failure(&e, "read draft", "Could not load draft"),
    }
}

pub async fn history(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
) -> Response {
    let Some(store) = &state.store else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Durable storage is unavailable",
        );
    };
    match store.draft_history(&auth.principal.user_id, &id).await {
        Ok(history) => ([(header::CACHE_CONTROL, "no-store")], Json(history)).into_response(),
        Err(e) => failure(&e, "read draft recovery", "Could not load recovery history"),
    }
}

/// The History list without content (`draft_history_index`); a client
/// fetches a version's text and attachments only when it is opened.
pub async fn history_index(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
) -> Response {
    let Some(store) = &state.store else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Durable storage is unavailable",
        );
    };
    match store
        .draft_history_index(&auth.principal.user_id, &id)
        .await
    {
        Ok(index) => ([(header::CACHE_CONTROL, "no-store")], Json(index)).into_response(),
        Err(e) => failure(
            &e,
            "read draft recovery index",
            "Could not load recovery history",
        ),
    }
}

pub async fn history_snapshot(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path((id, revision)): Path<(String, i64)>,
) -> Response {
    let Some(store) = &state.store else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Durable storage is unavailable",
        );
    };
    match store
        .draft_history_snapshot(&auth.principal.user_id, &id, revision)
        .await
    {
        // A kept snapshot never changes: a client may cache it for good.
        Ok(Some(snapshot)) => (
            [(
                header::CACHE_CONTROL,
                "private, max-age=31536000, immutable",
            )],
            Json(snapshot),
        )
            .into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, "This version is no longer kept"),
        Err(e) => failure(
            &e,
            "read draft recovery snapshot",
            "Could not load this version",
        ),
    }
}

pub async fn mutate(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    headers: HeaderMap,
    Json(mutation): Json<DraftMutation>,
) -> Response {
    if !auth.principal.can_reorder() {
        return error(
            StatusCode::FORBIDDEN,
            "Editing requires an operator account",
        );
    }
    let Some(dataset) = headers
        .get("x-cowboy-dataset")
        .and_then(|v| v.to_str().ok())
    else {
        return error(StatusCode::CONFLICT, "Draft dataset is required");
    };
    if !sync_dataset::matches(&state.service_id, &auth.principal, dataset) {
        return error(
            StatusCode::CONFLICT,
            "Draft dataset changed; reload before saving",
        );
    }
    let Some(store) = &state.store else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Durable storage is unavailable",
        );
    };
    if let DraftChange::Create {
        parent_id: Some(pid),
        ..
    }
    | DraftChange::Move {
        parent_id: Some(pid),
    } = &mutation.change
        && state.hub.folder_is_trashing_only(pid)
    {
        return error(
            StatusCode::CONFLICT,
            "Destination folder is moving to Trash; try again",
        );
    }
    // Replays return today's document, possibly from a later stay in Trash.
    // Never turn a retry into evidence for expiring that stay.
    let fresh_trash = matches!(
        mutation.change,
        DraftChange::Trash | DraftChange::Create { trashed: true, .. }
    ) && matches!(
        store
            .draft_operation_document(&auth.principal.user_id, &mutation.operation_id)
            .await,
        Ok(None)
    );
    let folders = owner_folders(&state, &auth.principal.user_id);
    match store
        .mutate_draft_document_with_options(
            &auth.principal.user_id,
            &mutation,
            &folders,
            &DraftArchiveOptions::default(),
        )
        .await
    {
        Ok(outcome) => match outcome.result {
            DraftResult::Applied(document) => {
                if let Some(folder) = outcome.imported_folder {
                    state.hub.adopt_imported_draft_folder(folder);
                }
                if fresh_trash && mutation.expected_revision.checked_add(1) == Some(document.revision)
                    && let Some(at) = document.trashed_at_ms
                {
                    super::session_trash::origin::draft(&auth.principal.user_id, &document.id)
                        .record(&state.hub, at, auth.is_person());
                }
                state.hub.announce_draft(&auth.principal.user_id, metadata(&document));
                Json(document).into_response()
            }
            DraftResult::Conflict(document) => (StatusCode::CONFLICT, Json(serde_json::json!({"error": "This draft changed elsewhere. Your local version has been kept.", "current": document}))).into_response(),
            DraftResult::Invalid(message) => error(StatusCode::UNPROCESSABLE_ENTITY, &message),
            DraftResult::Purged { id, revision } => (
                StatusCode::GONE,
                Json(serde_json::json!({"error": "This draft was permanently deleted", "id": id, "purged": true, "revision": revision})),
            )
                .into_response(),
        },
        Err(e) => failure(&e, "persist draft", "Could not save draft; retry with the same operation"),
    }
}

fn owner_folders(
    state: &Arc<AppState>,
    owner_id: &str,
) -> Vec<crate::session_folders::SessionFolder> {
    state.hub.sync_value("folders")["folders"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|value| {
            serde_json::from_value::<crate::session_folders::SessionFolder>(value).ok()
        })
        .filter(|folder| {
            folder
                .owner_user_id
                .as_deref()
                .is_none_or(|owner| owner == owner_id)
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopyUndo {
    text: String,
    content: Vec<serde_json::Value>,
}

const KEPT: &str = "This draft was edited, scheduled, sent or removed; it has been kept";

pub async fn undo_copy(
    State(state): State<Arc<AppState>>,
    Path((id, cmid)): Path<(String, String)>,
    Json(request): Json<CopyUndo>,
) -> Response {
    if state.hub.is_actor_session(&id) {
        return match actor_drafts::undo_copy(&state, &id, &cmid, request).await {
            Ok(()) => StatusCode::NO_CONTENT.into_response(),
            Err((status, message)) => error(status, &message),
        };
    }
    if state
        .hub
        .remove_draft_if_unchanged(&id, &cmid, &request.text, &request.content)
    {
        StatusCode::NO_CONTENT.into_response()
    } else {
        error(StatusCode::CONFLICT, KEPT)
    }
}

#[cfg(test)]
mod route_tests {
    use axum::{Router, extract::Path, routing::get};

    /// The History index and a numbered version share one path position; the
    /// literal segment must win, and the full list must stay where old
    /// clients read it.
    #[tokio::test]
    async fn history_routes_coexist() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let app = Router::new()
            .route("/api/drafts/{id}/history", get(|| async { "list" }))
            .route("/api/drafts/{id}/history/index", get(|| async { "index" }))
            .route(
                "/api/drafts/{id}/history/{revision}",
                get(|Path((_, revision)): Path<(String, i64)>| async move {
                    format!("version {revision}")
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let read = |path: &'static str| async move {
            let response = reqwest::get(format!("http://{address}{path}"))
                .await
                .unwrap();
            (response.status().as_u16(), response.text().await.unwrap())
        };
        assert_eq!(
            read("/api/drafts/doc/history").await,
            (200, "list".to_owned())
        );
        assert_eq!(
            read("/api/drafts/doc/history/index").await,
            (200, "index".to_owned())
        );
        assert_eq!(
            read("/api/drafts/doc/history/7").await,
            (200, "version 7".to_owned())
        );
        assert_eq!(read("/api/drafts/doc/history/latest").await.0, 400);
    }

    #[tokio::test]
    async fn purge_route_does_not_mask_reading_draft_named_purge() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let app = Router::new()
            .route(
                "/api/drafts/purge",
                get(|| async { "read:purge" }).post(|| async { "post:purge" }),
            )
            .route(
                "/api/drafts/{id}",
                get(|Path(id): Path<String>| async move { format!("read:{id}") }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::new();
        let get_purge = client
            .get(format!("http://{address}/api/drafts/purge"))
            .send()
            .await
            .unwrap();
        assert_eq!(get_purge.status().as_u16(), 200);
        assert_eq!(get_purge.text().await.unwrap(), "read:purge");
        let post_purge = client
            .post(format!("http://{address}/api/drafts/purge"))
            .send()
            .await
            .unwrap();
        assert_eq!(post_purge.status().as_u16(), 200);
        assert_eq!(post_purge.text().await.unwrap(), "post:purge");
    }
}
