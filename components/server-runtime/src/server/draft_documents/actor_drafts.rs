//! Drafts that leave a session whose queue an actor has, or come back to it. The
//! actor compares the draft with the copy in the commit that lets it go, so
//! nothing has to be reserved. No prompt is sent on any of these ways.
use super::{
    CopyUndo, KEPT, failed,
    trash_routes::{
        CHANGED, RestoreToSessionRequest, TrashSessionDraftRequest, archive_answer,
        archived_before, home_place, outcome, prepare_archive_payload, restore_answer,
    },
    *,
};
use crate::{
    core::QueuedMessage,
    matrix_session_rules::transfer::{Answer, Reason},
    server::{
        actor_commands::{NOT_STORED, UNKNOWN},
        library::{
            moves::{Place, Sessions, new_id},
            transfers::Restored,
        },
    },
    store::library::documents::{Draft, Restore},
};

type Refused = (StatusCode, String);

const BUSY: &str = "This draft is currently sending or moving; try again";
const TRASHED: &str = "This session is in Trash. Restore it to continue.";
/// Moves of these drafts need the library beside the sessions.
const ELSEWHERE: &str = "The Trash cannot take drafts of this session now. Nothing was changed.";

fn conflict(why: &str) -> Refused {
    (StatusCode::CONFLICT, why.to_owned())
}

/// Why the actor did not move the draft.
fn refused(reason: Reason) -> Refused {
    match reason {
        Reason::Trashed => conflict(TRASHED),
        Reason::Reserved | Reason::Held => conflict(BUSY),
        Reason::Missing | Reason::Changed => conflict(CHANGED),
        Reason::Present => conflict("The session has this draft already. Nothing was changed."),
        Reason::NeverTold => (StatusCode::SERVICE_UNAVAILABLE, NOT_STORED.to_owned()),
    }
}

/// The session may change its drafts at all.
fn may_change(state: &AppState, session: &str) -> Result<(), Refused> {
    let Some(info) = state.hub.session_info(session) else {
        return Err((StatusCode::NOT_FOUND, "Session no longer exists".to_owned()));
    };
    if state.hub.is_managed_child(session) {
        return Err(conflict("Managed child sessions cannot modify drafts"));
    }
    if info.meta.closing {
        return Err(conflict("Session is being deleted"));
    }
    if info.meta.trashed_at_ms.is_some() {
        return Err(conflict(TRASHED));
    }
    if info.meta.system {
        return Err(conflict("System sessions cannot modify drafts"));
    }
    Ok(())
}

fn free(state: &AppState, session: &str, draft: &str) -> Result<Option<QueuedMessage>, Refused> {
    let found = state.hub.actor_draft(session, draft);
    match found.map_err(|why| (StatusCode::SERVICE_UNAVAILABLE, why.to_owned()))? {
        Some((_, true)) => Err(conflict(BUSY)),
        Some((row, false)) => Ok(Some(row)),
        None => Ok(None),
    }
}

/// Remove the draft if it still is what the client saw. Nobody takes it. A start
/// ends what is left of this.
async fn remove(
    state: &AppState,
    store: &crate::store::Store,
    session: &str,
    row: QueuedMessage,
) -> Result<(), Refused> {
    let owner = Sessions {
        hub: &state.hub,
        store,
        actors: &state.session_maintenance.commands,
    };
    let transfer = new_id();
    let given = match owner.give(session, &transfer, row).await {
        Ok(record) => Ok(record),
        // Only its answer may be lost.
        Err(_) => owner.ask(session, &transfer).await,
    };
    let given = given.map_err(|error| {
        let error = format!("{error:#}");
        tracing::warn!(
            session,
            error,
            "it is not known whether a draft was removed"
        );
        (StatusCode::SERVICE_UNAVAILABLE, UNKNOWN.to_owned())
    })?;
    if let Err(error) = owner.end(session, &transfer).await {
        let error = format!("{error:#}");
        tracing::warn!(session, transfer, error, "the next start ends this move");
    }
    match given.answer {
        Answer::Moved => Ok(()),
        Answer::Refused { reason } => Err(refused(reason)),
    }
}

/// The caller has the lock of the session.
pub(super) async fn archive(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    owner: &str,
    session: &str,
    draft: &str,
    request: TrashSessionDraftRequest,
) -> Result<serde_json::Value, Refused> {
    let not_archived = |e: anyhow::Error| {
        let message = "Could not archive draft to Trash";
        failed(&e, "archive session draft", message)
    };
    may_change(state, session)?;
    let library = home_place(state, store, session).await;
    let Some(row) = free(state, session, draft)? else {
        library.map_err(not_archived)?;
        return archived_before(store, owner, session, &request.operation_id).await;
    };
    request.expects(&row)?;
    if row.text.trim().is_empty() && row.content.is_empty() {
        remove(state, store, session, row).await?;
        return Ok(serde_json::json!({ "archived": false, "removed": true }));
    }
    let prepared = prepare_archive_payload(owner, session, &row, request)?;
    let place = library.map_err(not_archived)?;
    let place = place.ok_or((StatusCode::SERVICE_UNAVAILABLE, ELSEWHERE.to_owned()))?;
    let options = DraftArchiveOptions {
        raw_content_json: Some(&prepared.raw_content_json),
        source_origin_json: prepared.source_origin_json.as_deref(),
        source_is_recovery: prepared.is_recovery,
        request_hash_override: Some(&prepared.archive_hash),
        allow_session_provenance: true,
    };
    let folders = super::owner_folders(state, owner);
    let draft = Draft::new(owner, &prepared.mutation, &folders, &options).map_err(not_archived)?;
    let moved = place.give_away(draft, row).await.map_err(not_archived)?;
    archive_answer(state, owner, moved.map_err(refused)?)
}

/// The caller has the locks of the draft and of the session.
pub(super) async fn restore(
    state: &Arc<AppState>,
    place: Option<Place>,
    owner: &str,
    document: &str,
    request: &RestoreToSessionRequest,
    draft: Restored,
) -> Result<serde_json::Value, Refused> {
    let not_restored = |e: anyhow::Error| {
        let message = "Could not restore draft to session";
        failed(&e, "restore session draft", message)
    };
    may_change(state, &request.session_id)?;
    let place = place.ok_or((StatusCode::SERVICE_UNAVAILABLE, ELSEWHERE.to_owned()))?;
    let cmid = draft.cmid.clone();
    let restore = Restore {
        owner: owner.to_owned(),
        operation: request.operation_id.clone(),
        session: request.session_id.clone(),
        document: document.to_owned(),
        expected_revision: request.expected_revision,
        expected_trashed_at_ms: request.expected_trashed_at_ms,
        row: String::new(),
        row_key: cmid.clone(),
    };
    let (moved, shown) = place
        .take_back(restore, draft)
        .await
        .map_err(not_restored)?;
    let restored = outcome(moved.map_err(refused)?).map_err(not_restored)?;
    restore_answer(state, owner, document, request, (shown, cmid), restored)
}

/// Remove the copy of a draft that nobody has touched.
pub(super) async fn undo_copy(
    state: &AppState,
    session: &str,
    draft: &str,
    copy: CopyUndo,
) -> Result<(), Refused> {
    let Some(store) = &state.store else {
        return Err((StatusCode::SERVICE_UNAVAILABLE, NOT_STORED.to_owned()));
    };
    let lock = state.hub.draft_transfer_lock(&format!("sess:{session}"));
    let _guard = lock.lock().await;
    let row = match free(state, session, draft) {
        Ok(row) => row.ok_or_else(|| conflict(KEPT))?,
        Err((StatusCode::CONFLICT, _)) => return Err(conflict(KEPT)),
        Err(unread) => return Err(unread),
    };
    if row.schedule.is_some() || row.text != copy.text || row.content != copy.content {
        return Err(conflict(KEPT));
    }
    match remove(state, store, session, row).await {
        Err((StatusCode::CONFLICT, _)) => Err(conflict(KEPT)),
        done => done,
    }
}
