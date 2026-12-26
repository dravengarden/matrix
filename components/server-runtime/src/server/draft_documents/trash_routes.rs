//! Optimistic permanent draft purge, single-transaction session unsent draft
//! archiving, and single-transaction durable session-draft restoration.

use super::{actor_drafts, *};
use crate::store::draft_documents::{
    AtomicArchiveDraftArgs, AtomicRestoreDraftArgs, AtomicRestoreOutcome, DraftArchiveOptions,
    DraftChange, DraftDocument, DraftKind, DraftMutation, DraftResult, PurgeDraftError,
    PurgeDraftTarget,
};
use crate::{
    server::library::{
        moves::{Place, Staged},
        transfers::Restored,
    },
    store::library::documents::{Began, Draft, Restore},
};
use sha2::Sha256;

/// Which dataset of drafts the client has.
pub(in crate::server) const DATASET_HEADER: &str = "x-cowboy-dataset";

pub(super) fn verify_operator_dataset(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    headers: &HeaderMap,
    action_label: &str,
) -> Result<(), (StatusCode, String)> {
    if !auth.principal.can_reorder() {
        return Err((
            StatusCode::FORBIDDEN,
            format!("{action_label} requires an operator account"),
        ));
    }
    let Some(dataset) = headers.get(DATASET_HEADER).and_then(|v| v.to_str().ok()) else {
        return Err((StatusCode::CONFLICT, "Draft dataset is required".to_owned()));
    };
    if !sync_dataset::matches(&state.service_id, &auth.principal, dataset) {
        return Err((
            StatusCode::CONFLICT,
            "Draft dataset changed; reload before continuing".to_owned(),
        ));
    }
    Ok(())
}

pub(super) async fn await_store_barrier(state: &Arc<AppState>) -> Result<(), (StatusCode, String)> {
    let Some(rx) = state.hub.store_barrier_for::<&str>(&[]) else {
        if state.store.is_some() {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "Durable storage writer is unavailable; try again".to_owned(),
            ));
        }
        return Ok(());
    };
    match rx.await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(message)) => Err((StatusCode::SERVICE_UNAVAILABLE, message)),
        Err(_) => Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "Durable storage synchronization was interrupted; try again".to_owned(),
        )),
    }
}

fn sanitize_archive_title(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let trimmed: String = cleaned.chars().take(160).collect();
    if trimmed.is_empty() {
        "Draft".to_owned()
    } else {
        trimmed
    }
}

/// Serve `GET /api/drafts/purge` as a normal read of the document literally
/// named `"purge"`, so the literal `POST /api/drafts/purge` route never masks it.
pub async fn read_literal_purge(
    state: State<Arc<AppState>>,
    auth: Extension<AuthenticatedProductRequest>,
) -> Response {
    super::read(state, auth, Path("purge".to_owned())).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PurgeDraftsRequest {
    targets: Vec<PurgeDraftTarget>,
}

pub async fn purge(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    headers: HeaderMap,
    Json(request): Json<PurgeDraftsRequest>,
) -> Response {
    if let Err((status, msg)) = verify_operator_dataset(&state, &auth, &headers, "Deleting drafts")
    {
        return error(status, &msg);
    }
    if request.targets.is_empty() || request.targets.len() > 500 {
        return error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Provide between 1 and 500 draft targets",
        );
    }
    let Some(store) = &state.store else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Durable storage is unavailable",
        );
    };
    let owner = &auth.principal.user_id;
    let mut folder_claims: Vec<(String, i64)> = Vec::new();
    for target in &request.targets {
        match store.draft_document(owner, &target.id).await {
            Ok(Some(doc)) if !doc.deleted => {
                if let Some(parent_id) = doc.parent_id {
                    folder_claims.push((parent_id, target.expected_trashed_at_ms));
                }
            }
            Ok(_) => {}
            Err(e) => {
                let message = "Could not delete drafts permanently";
                return failure(&e, "inspect draft before purge", message);
            }
        }
    }
    let _claim_guard = match state.hub.claim_folder_draft_purge(owner, &folder_claims) {
        Ok(guard) => guard,
        Err(message) => return error(StatusCode::CONFLICT, &message),
    };
    if let Err((status, msg)) = await_store_barrier(&state).await {
        return error(status, &msg);
    }
    match store.purge_trashed_drafts(owner, &request.targets).await {
        Ok(Ok(purged)) => {
            state.hub.announce_draft_purged(owner, &purged);
            let entries: Vec<_> = purged
                .iter()
                .map(|(id, revision)| serde_json::json!({ "id": id, "revision": revision }))
                .collect();
            let ids: Vec<&str> = purged.iter().map(|(id, _)| id.as_str()).collect();
            (
                [(header::CACHE_CONTROL, "no-store")],
                Json(serde_json::json!({ "purged": ids, "entries": entries })),
            )
                .into_response()
        }
        Ok(Err(PurgeDraftError::Conflict(message))) => error(StatusCode::CONFLICT, &message),
        Ok(Err(PurgeDraftError::Invalid(message))) => {
            error(StatusCode::UNPROCESSABLE_ENTITY, &message)
        }
        Err(e) => failure(
            &e,
            "purge trashed drafts",
            "Could not delete drafts permanently",
        ),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrashSessionDraftRequest {
    pub(super) operation_id: String,
    expected_text: String,
    expected_content: Vec<serde_json::Value>,
    expected_schedule: Option<crate::core::DraftSchedule>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    attachments: Vec<serde_json::Value>,
}

impl TrashSessionDraftRequest {
    /// The client saw the draft as it is.
    pub(super) fn expects(
        &self,
        row: &crate::core::QueuedMessage,
    ) -> Result<(), (StatusCode, String)> {
        if row.text == self.expected_text
            && row.content == self.expected_content
            && schedule_exact_eq(row.schedule.as_ref(), self.expected_schedule.as_ref())
        {
            return Ok(());
        }
        Err((StatusCode::CONFLICT, CHANGED.to_owned()))
    }
}

pub(super) const CHANGED: &str =
    "This draft was edited, attached, or rescheduled elsewhere; refresh and try again";

pub(in crate::server) fn schedule_exact_eq(
    actual: Option<&crate::core::DraftSchedule>,
    expected: Option<&crate::core::DraftSchedule>,
) -> bool {
    match (actual, expected) {
        (None, None) => true,
        (Some(a), Some(b)) => a.fire_at_ms == b.fire_at_ms && a.delivery == b.delivery,
        _ => false,
    }
}

/// Keep only attachment projections whose embedded ACP block matches a real
/// non-text block from the authoritative session row (R3-12).
fn filter_verified_attachments(
    row_content: &[serde_json::Value],
    caller_attachments: Vec<serde_json::Value>,
) -> Vec<serde_json::Value> {
    let mut available: Vec<&serde_json::Value> = row_content
        .iter()
        .filter(|b| {
            matches!(
                b.get("type").and_then(serde_json::Value::as_str),
                Some("image" | "resource")
            )
        })
        .collect();
    let mut verified = Vec::with_capacity(caller_attachments.len());
    for att in caller_attachments {
        if let Some(block) = att.get("block")
            && let Some(pos) = available.iter().position(|b| *b == block)
        {
            available.swap_remove(pos);
            verified.push(att);
        }
    }
    verified
}

pub(super) struct PreparedArchive {
    pub(super) mutation: DraftMutation,
    pub(super) raw_content_json: String,
    pub(super) source_origin_json: Option<String>,
    pub(super) is_recovery: bool,
    pub(super) archive_hash: String,
}

pub(super) fn prepare_archive_payload(
    owner: &str,
    session_id: &str,
    row: &crate::core::QueuedMessage,
    request: TrashSessionDraftRequest,
) -> Result<PreparedArchive, (StatusCode, String)> {
    let title = sanitize_archive_title(if request.title.trim().is_empty() {
        row.text
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("Draft")
    } else {
        &request.title
    });
    let raw_content_json = serde_json::to_string(&row.content).map_err(|e| {
        tracing::error!(error = %e, "serialize queue draft raw content");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not archive draft to Trash".to_owned(),
        )
    })?;
    let source_origin_json = row
        .origin
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|e| {
            tracing::error!(error = %e, "serialize queue draft origin");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not archive draft to Trash".to_owned(),
            )
        })?;
    let is_recovery = row.id.starts_with("recovery-");
    let durable_row_key = row.cmid.as_deref().unwrap_or(&row.id);
    let digest = Sha256::digest(
        format!(
            "{owner}:{session_id}:{durable_row_key}:{}",
            request.operation_id
        )
        .as_bytes(),
    );
    let doc_id =
        cowboy::model::short_id::mint_deterministic("sd", &digest, cowboy::model::short_id::TIER_M);
    let archive_hash = crate::admin::hex_sha256(
        &serde_json::to_vec(&serde_json::json!({
            "session_id": session_id,
            "row_key": durable_row_key,
            "text": row.text,
            "raw_content_json": raw_content_json,
            "schedule": row.schedule,
            "origin": row.origin,
            "is_recovery": is_recovery,
        }))
        .unwrap_or_default(),
    );
    let verified_attachments = filter_verified_attachments(&row.content, request.attachments);
    let mutation = DraftMutation {
        operation_id: request.operation_id,
        document_id: doc_id,
        expected_revision: 0,
        change: DraftChange::Create {
            kind: DraftKind::Document,
            title,
            parent_id: None,
            body: row.text.clone(),
            attachments: verified_attachments,
            trashed: true,
            source_session_id: Some(session_id.to_owned()),
        },
    };
    Ok(PreparedArchive {
        mutation,
        raw_content_json,
        source_origin_json,
        is_recovery,
        archive_hash,
    })
}

/// The library in the ledger, for moves of the drafts of this session. None while
/// the main Store has it. The caller has the lock of the session.
pub(super) async fn home_place(
    state: &Arc<AppState>,
    store: &crate::store::Store,
    session_id: &str,
) -> anyhow::Result<Option<Place>> {
    let Some(home) = store.library_writer().await? else {
        return Ok(None);
    };
    let place = Place {
        hub: state.hub.clone(),
        store: store.clone(),
        home,
        session: session_id.to_owned(),
        actors: state.session_maintenance.commands.as_ref().clone(),
    };
    place.settle().await?;
    Ok(Some(place))
}

/// The session has no such draft: an earlier request with this ID may have moved it.
pub(super) async fn archived_before(
    store: &crate::store::Store,
    owner: &str,
    session_id: &str,
    operation: &str,
) -> Result<serde_json::Value, (StatusCode, String)> {
    if let Ok(Some(existing_id)) = store.draft_operation_document(owner, operation).await
        && let Ok(Some(existing)) = store.draft_document(owner, &existing_id).await
        && existing.source_session_id.as_deref() == Some(session_id)
    {
        return Ok(
            serde_json::json!({ "archived": true, "removed": true, "draft": super::metadata(&existing) }),
        );
    }
    Err((StatusCode::NOT_FOUND, "Draft no longer exists".to_owned()))
}

fn announce_archived(
    state: &Arc<AppState>,
    owner: &str,
    draft: &DraftDocument,
) -> serde_json::Value {
    state.hub.announce_draft(owner, super::metadata(draft));
    serde_json::json!({ "archived": true, "removed": true, "draft": super::metadata(draft) })
}

/// What a client hears once the library has the draft, or did not take it.
pub(super) fn archive_answer(
    state: &Arc<AppState>,
    owner: &str,
    began: Began,
) -> Result<serde_json::Value, (StatusCode, String)> {
    match began {
        Began::Recorded { document, .. } | Began::Archived(document) => {
            Ok(announce_archived(state, owner, &document))
        }
        Began::Invalid(message) => Err((StatusCode::UNPROCESSABLE_ENTITY, message)),
        Began::Conflict(_) | Began::Purged { .. } | Began::Restored { .. } | Began::NotFound => {
            Err((
                StatusCode::CONFLICT,
                "Archive operation conflicted; refresh and try again".to_owned(),
            ))
        }
    }
}

async fn run_archive_session_draft(
    state: Arc<AppState>,
    store: crate::store::Store,
    owner: String,
    session_id: String,
    draft_id: String,
    request: TrashSessionDraftRequest,
) -> Result<serde_json::Value, (StatusCode, String)> {
    let session_lock = state.hub.draft_transfer_lock(&format!("sess:{session_id}"));
    let _session_guard = session_lock.lock().await;
    if state.hub.is_actor_session(&session_id) {
        return actor_drafts::archive(&state, &store, &owner, &session_id, &draft_id, request)
            .await;
    }
    let library = home_place(&state, &store, &session_id).await;
    let not_archived = |e: anyhow::Error| {
        let message = "Could not archive draft to Trash";
        failed(&e, "archive session draft", message)
    };
    let (row, _reservation) = match state.hub.reserve_draft_for_transfer(&session_id, &draft_id) {
        Ok(Some(reserved)) => reserved,
        Ok(None) => {
            library.map_err(not_archived)?;
            return archived_before(&store, &owner, &session_id, &request.operation_id).await;
        }
        Err(msg) => return Err((StatusCode::CONFLICT, msg.to_owned())),
    };
    request.expects(&row)?;
    let (_, _, mut commit) = state
        .hub
        .stage_atomic_draft_removal(&session_id, &row.id)
        .map_err(|msg| (StatusCode::CONFLICT, msg.to_owned()))?;
    if let Err(err) = await_store_barrier(&state).await {
        state.hub.abort_durable_draft_transfer(&mut commit);
        return Err(err);
    }
    let (next_queue, next_drafts) = match state.hub.snapshot_for_staged_transfer(&commit) {
        Ok(pair) => pair,
        Err(msg) => {
            state.hub.abort_durable_draft_transfer(&mut commit);
            return Err((StatusCode::CONFLICT, msg.to_owned()));
        }
    };
    if row.text.trim().is_empty() && row.content.is_empty() {
        if let Err(e) = store
            .update_pending(&session_id, &next_queue, &next_drafts)
            .await
        {
            tracing::error!(error = %e, "remove empty session draft");
            state.hub.abort_durable_draft_transfer(&mut commit);
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "Could not durably remove empty draft; try again".to_owned(),
            ));
        }
        state.hub.commit_durable_draft_transfer(&mut commit);
        return Ok(serde_json::json!({ "archived": false, "removed": true }));
    }
    let prepared = match prepare_archive_payload(&owner, &session_id, &row, request) {
        Ok(p) => p,
        Err(err) => {
            state.hub.abort_durable_draft_transfer(&mut commit);
            return Err(err);
        }
    };
    // The Hub lets the draft go when `commit` is dropped.
    let place = library.map_err(not_archived)?;
    let folders = super::owner_folders(&state, &owner);
    let opts = DraftArchiveOptions {
        raw_content_json: Some(&prepared.raw_content_json),
        source_origin_json: prepared.source_origin_json.as_deref(),
        source_is_recovery: prepared.is_recovery,
        request_hash_override: Some(&prepared.archive_hash),
        allow_session_provenance: true,
    };
    if let Some(place) = place {
        let row_key = row.cmid.as_ref().unwrap_or(&row.id);
        let staged = Staged {
            lists: (next_queue, next_drafts),
            commit: &mut commit,
        };
        let archived = async {
            let draft = Draft::new(&owner, &prepared.mutation, &folders, &opts)?;
            place.archive(draft, row_key, staged).await
        };
        return archive_answer(&state, &owner, archived.await.map_err(not_archived)?);
    }
    match store
        .atomic_archive_session_draft(AtomicArchiveDraftArgs {
            owner: &owner,
            session_id: &session_id,
            mutation: &prepared.mutation,
            shared_folders: &folders,
            opts: &opts,
            next_queue: &next_queue,
            next_drafts: &next_drafts,
        })
        .await
    {
        Ok(DraftResult::Applied(doc)) => {
            state.hub.commit_durable_draft_transfer(&mut commit);
            Ok(announce_archived(&state, &owner, &doc))
        }
        Ok(DraftResult::Invalid(msg)) => {
            state.hub.abort_durable_draft_transfer(&mut commit);
            Err((StatusCode::UNPROCESSABLE_ENTITY, msg))
        }
        Ok(DraftResult::Conflict(_) | DraftResult::Purged { .. }) => {
            state.hub.abort_durable_draft_transfer(&mut commit);
            Err((
                StatusCode::CONFLICT,
                "Archive operation conflicted; refresh and try again".to_owned(),
            ))
        }
        Err(e) => {
            state.hub.abort_durable_draft_transfer(&mut commit);
            Err(not_archived(e))
        }
    }
}

pub async fn trash_session_draft(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    headers: HeaderMap,
    Path((session_id, draft_id)): Path<(String, String)>,
    Json(request): Json<TrashSessionDraftRequest>,
) -> Response {
    if let Err((status, msg)) =
        verify_operator_dataset(&state, &auth, &headers, "Moving drafts to Trash")
    {
        return error(status, &msg);
    }
    let Some(store) = state.store.clone() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Durable storage is unavailable",
        );
    };
    let Some(info) = state.hub.session_info(&session_id) else {
        return error(StatusCode::NOT_FOUND, "Session no longer exists");
    };
    if !auth
        .principal
        .can_mutate(info.meta.owner_user_id.as_deref())
    {
        return error(StatusCode::FORBIDDEN, "Not allowed to change this session");
    }
    // Run in a request-independent task so client cancellation or timeout never
    // drops locks/fences while the atomic SQL commit is in flight (R3-5).
    let (tx, rx) = tokio::sync::oneshot::channel();
    let owner = auth.principal.user_id.clone();
    tokio::spawn(async move {
        let fresh = matches!(
            store
                .draft_operation_document(&owner, &request.operation_id)
                .await,
            Ok(None)
        );
        let res = run_archive_session_draft(
            Arc::clone(&state),
            store,
            owner.clone(),
            session_id,
            draft_id,
            request,
        )
        .await;
        if fresh
            && let Ok(answer) = &res
            && let Some(id) = answer["draft"]["id"].as_str()
            && let Some(at) = answer["draft"]["trashed_at_ms"].as_i64()
        {
            super::super::session_trash::origin::draft(&owner, id).record(
                &state.hub,
                at,
                auth.is_person(),
            );
        }
        let _ = tx.send(res);
    });
    match rx.await {
        Ok(Ok(body)) => ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response(),
        Ok(Err((status, msg))) => error(status, &msg),
        Err(_) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Draft archive task ended unexpectedly",
        ),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreToSessionRequest {
    pub(super) operation_id: String,
    pub(super) session_id: String,
    pub(super) expected_revision: i64,
    pub(super) expected_trashed_at_ms: i64,
}

fn build_fallback_content(doc: &DraftDocument) -> Vec<serde_json::Value> {
    let mut blocks = Vec::new();
    if !doc.body.trim().is_empty() {
        blocks.push(serde_json::json!({ "type": "text", "text": doc.body }));
    }
    for att in &doc.attachments {
        if let Some(block) = att.get("block") {
            blocks.push(block.clone());
        }
    }
    blocks
}

#[allow(clippy::type_complexity)]
async fn load_verified_restore_record(
    store: &crate::store::Store,
    owner: &str,
    draft_id: &str,
    cmid: &str,
    request: &RestoreToSessionRequest,
) -> Result<
    Result<crate::store::draft_documents::DraftTrashRestoreRecord, serde_json::Value>,
    (StatusCode, String),
> {
    let not_read = |e: anyhow::Error| {
        let message = "Could not restore draft";
        failed(&e, "load draft for session restore", message)
    };
    let tombstone = store.draft_tombstone(owner, draft_id).await;
    if let Some(tomb) = tombstone.map_err(not_read)? {
        if tomb.restore_op_id.as_deref() == Some(request.operation_id.as_str())
            && tomb.restore_session_id.as_deref() == Some(request.session_id.as_str())
            && tomb.restore_expected_revision == Some(request.expected_revision)
            && tomb.restore_expected_trashed_at_ms == Some(request.expected_trashed_at_ms)
        {
            return Ok(Err(serde_json::json!({
                "session_id": request.session_id,
                "restored_draft_id": tomb.restored_row_id,
                "restored_cmid": cmid,
                "purged_draft_id": draft_id,
            })));
        }
        return Err((
            StatusCode::GONE,
            "This draft was permanently deleted".to_owned(),
        ));
    }
    let Some(record) = store
        .draft_trash_for_restore(owner, draft_id)
        .await
        .map_err(not_read)?
    else {
        return Err((StatusCode::NOT_FOUND, "Draft not found".to_owned()));
    };
    let doc = &record.document;
    if !doc.deleted
        || doc.revision != request.expected_revision
        || doc.trashed_at_ms != Some(request.expected_trashed_at_ms)
        || doc.source_session_id.as_deref() != Some(request.session_id.as_str())
    {
        return Err((
            StatusCode::CONFLICT,
            "Draft changed or was already restored elsewhere; refresh and try again".to_owned(),
        ));
    }
    Ok(Ok(record))
}

/// What became of a restore by the library in the ledger.
pub(super) fn outcome(began: Began) -> anyhow::Result<AtomicRestoreOutcome> {
    Ok(match began {
        Began::Recorded { document, .. } => AtomicRestoreOutcome::Committed {
            purged_revision: document.revision + 1,
        },
        Began::Restored { row } => AtomicRestoreOutcome::AlreadyRestored {
            restored_row_id: row,
        },
        Began::Purged { .. } => AtomicRestoreOutcome::Purged,
        Began::NotFound => AtomicRestoreOutcome::NotFound,
        Began::Conflict(reason) => AtomicRestoreOutcome::Conflict(reason),
        Began::Archived(_) | Began::Invalid(_) => {
            anyhow::bail!("the library answered something else")
        }
    })
}

async fn run_restore_to_session(
    state: Arc<AppState>,
    store: crate::store::Store,
    owner: String,
    draft_id: String,
    request: RestoreToSessionRequest,
) -> Result<serde_json::Value, (StatusCode, String)> {
    let draft_lock = state
        .hub
        .draft_transfer_lock(&format!("draft:{owner}:{draft_id}"));
    let _draft_guard = draft_lock.lock().await;
    let session_lock = state
        .hub
        .draft_transfer_lock(&format!("sess:{}", request.session_id));
    let _session_guard = session_lock.lock().await;
    let not_restored = |e: anyhow::Error| {
        let message = "Could not restore draft to session";
        failed(&e, "restore session draft", message)
    };
    let place = home_place(&state, &store, &request.session_id);
    let place = place.await.map_err(not_restored)?;
    let cmid = format!(
        "restore-{}",
        &crate::admin::hex_sha256(
            format!("{owner}:{draft_id}:{}", request.operation_id).as_bytes()
        )[..32]
    );
    let record =
        match load_verified_restore_record(&store, &owner, &draft_id, &cmid, &request).await? {
            Ok(rec) => rec,
            Err(replayed) => return Ok(replayed),
        };
    let doc = &record.document;
    let content: Vec<serde_json::Value> = record
        .raw_content_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Vec<serde_json::Value>>(raw).ok())
        .unwrap_or_else(|| build_fallback_content(doc));
    let origin = record
        .source_origin_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<crate::prompt_origin::DeliveryOrigin>(raw).ok());
    if state.hub.is_actor_session(&request.session_id) {
        let draft = Restored {
            cmid,
            text: doc.body.clone(),
            content,
            origin,
            is_recovery: record.source_is_recovery,
        };
        return actor_drafts::restore(&state, place, &owner, &draft_id, &request, draft).await;
    }
    let (restored_id, _, _, mut commit) = state
        .hub
        .stage_atomic_draft_restore(
            &request.session_id,
            doc.body.clone(),
            content,
            cmid.clone(),
            origin,
            record.source_is_recovery,
        )
        .map_err(|msg| (StatusCode::CONFLICT, msg))?;
    if let Err(err) = await_store_barrier(&state).await {
        state.hub.abort_durable_draft_transfer(&mut commit);
        return Err(err);
    }
    let (next_queue, next_drafts) = match state.hub.snapshot_for_staged_transfer(&commit) {
        Ok(pair) => pair,
        Err(msg) => {
            state.hub.abort_durable_draft_transfer(&mut commit);
            return Err((StatusCode::CONFLICT, msg.to_owned()));
        }
    };
    let restored = match place {
        Some(place) => {
            let restore = Restore {
                owner: owner.clone(),
                operation: request.operation_id.clone(),
                session: request.session_id.clone(),
                document: draft_id.clone(),
                expected_revision: request.expected_revision,
                expected_trashed_at_ms: request.expected_trashed_at_ms,
                row: restored_id.clone(),
                row_key: cmid.clone(),
            };
            let staged = Staged {
                lists: (next_queue, next_drafts),
                commit: &mut commit,
            };
            place.restore(restore, staged).await.and_then(outcome)
        }
        None => {
            store
                .atomic_restore_session_draft(AtomicRestoreDraftArgs {
                    owner: &owner,
                    session_id: &request.session_id,
                    draft_id: &draft_id,
                    operation_id: &request.operation_id,
                    expected_revision: request.expected_revision,
                    expected_trashed_at_ms: request.expected_trashed_at_ms,
                    restored_row_id: &restored_id,
                    next_queue: &next_queue,
                    next_drafts: &next_drafts,
                })
                .await
        }
    };
    // A move by the library has ended `commit`; then this does nothing.
    if matches!(restored, Ok(AtomicRestoreOutcome::Committed { .. })) {
        state.hub.commit_durable_draft_transfer(&mut commit);
    } else {
        state.hub.abort_durable_draft_transfer(&mut commit);
    }
    let restored = restored.map_err(not_restored)?;
    restore_answer(
        &state,
        &owner,
        &draft_id,
        &request,
        (restored_id, cmid),
        restored,
    )
}

/// What a client hears once the session has the draft, or did not get it.
pub(super) fn restore_answer(
    state: &Arc<AppState>,
    owner: &str,
    draft_id: &str,
    request: &RestoreToSessionRequest,
    (restored_id, cmid): (String, String),
    restored: AtomicRestoreOutcome,
) -> Result<serde_json::Value, (StatusCode, String)> {
    let restored_id = match restored {
        AtomicRestoreOutcome::Committed { purged_revision } => {
            state
                .hub
                .announce_draft_purged(owner, &[(draft_id.to_owned(), purged_revision)]);
            Some(restored_id)
        }
        AtomicRestoreOutcome::AlreadyRestored { restored_row_id } => restored_row_id,
        AtomicRestoreOutcome::Purged => {
            return Err((
                StatusCode::GONE,
                "This draft was permanently deleted".to_owned(),
            ));
        }
        AtomicRestoreOutcome::NotFound => {
            return Err((StatusCode::NOT_FOUND, "Draft not found".to_owned()));
        }
        AtomicRestoreOutcome::Conflict(msg) => return Err((StatusCode::CONFLICT, msg)),
    };
    Ok(
        serde_json::json!({ "session_id": request.session_id, "restored_draft_id": restored_id, "restored_cmid": cmid, "purged_draft_id": draft_id }),
    )
}

pub async fn restore_to_session(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    headers: HeaderMap,
    Path(draft_id): Path<String>,
    Json(request): Json<RestoreToSessionRequest>,
) -> Response {
    if let Err((status, msg)) = verify_operator_dataset(&state, &auth, &headers, "Restoring drafts")
    {
        return error(status, &msg);
    }
    let Some(store) = state.store.clone() else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Durable storage is unavailable",
        );
    };
    let Some(info) = state.hub.session_info(&request.session_id) else {
        return error(StatusCode::CONFLICT, "Source session no longer exists");
    };
    if !auth
        .principal
        .can_mutate(info.meta.owner_user_id.as_deref())
    {
        return error(
            StatusCode::FORBIDDEN,
            "Not allowed to restore into this session",
        );
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let owner = auth.principal.user_id.clone();
    tokio::spawn(async move {
        let res = run_restore_to_session(state, store, owner, draft_id, request).await;
        let _ = tx.send(res);
    });
    match rx.await {
        Ok(Ok(body)) => ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response(),
        Ok(Err((status, msg))) => error(status, &msg),
        Err(_) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Draft restore task ended unexpectedly",
        ),
    }
}

#[cfg(test)]
mod id_tests {
    use super::*;
    use cowboy::model::short_id::{TIER_M, is_prefixed_crockford};

    #[tokio::test]
    async fn archive_restore_handler_serializes_both_trash_reservation_orders() {
        archive_restore_handler_contract(None).await;
    }

    async fn archive_restore_handler_contract(url: Option<&str>) {
        let (sink, mut writes) = crate::core::StoreSink::channel(
            64,
            Arc::new(crate::core::PersistenceHealth::default()),
        );
        let hub = crate::core::Hub::with_store(Some(sink));
        let fixture =
            crate::server::peer_notices::tests::document_fixture_with_hub_url(hub.clone(), url)
                .await;
        let state = fixture.state.clone();
        let store = state.store.as_ref().unwrap().clone();
        let session = "draft-trash-race";
        let owner = fixture
            .add(session, "codex", false)
            .await
            .owner_user_id
            .unwrap();
        hub.set_status(session, crate::core::Status::Exited, None);
        hub.add_draft(
            session,
            "keep".into(),
            vec![],
            Some("draft-cmid".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        let row = hub.queue_and_drafts(session, |_| true).unwrap().1[0].clone();
        let mut archive = Box::pin(run_archive_session_draft(
            state.clone(),
            store.clone(),
            owner.clone(),
            session.into(),
            row.id.clone(),
            TrashSessionDraftRequest {
                operation_id: "archive-race".into(),
                expected_text: row.text.clone(),
                expected_content: row.content.clone(),
                expected_schedule: None,
                title: String::new(),
                attachments: vec![],
            },
        ));
        let ack = loop {
            tokio::select! {
                result = &mut archive => panic!("archive bypassed barrier: {result:?}"),
                write = writes.recv() => {
                    if let Some(crate::core::StoreWrite::Barrier { session_id: None, ack_id: Some(ack), .. }) = write { break ack; }
                }
            }
        };
        hub.store_ack_sink().complete(ack, Ok(true));
        let archived = archive.await.unwrap();
        let draft_id = archived["draft"]["id"].as_str().unwrap().to_owned();
        let doc = store
            .draft_document(&owner, &draft_id)
            .await
            .unwrap()
            .unwrap();
        let request = || RestoreToSessionRequest {
            operation_id: "restore-race".into(),
            session_id: session.into(),
            expected_revision: doc.revision,
            expected_trashed_at_ms: doc.trashed_at_ms.unwrap(),
        };
        let actor = crate::session_folders::FolderActor::local();
        let trash = hub
            .reserve_trash_items(&actor, &[], &[session.into()], 1)
            .unwrap();
        let refused = run_restore_to_session(
            state.clone(),
            store.clone(),
            owner.clone(),
            draft_id.clone(),
            request(),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.0, StatusCode::CONFLICT);
        assert!(
            store
                .draft_document(&owner, &draft_id)
                .await
                .unwrap()
                .unwrap()
                .deleted
        );
        drop(trash);
        // A durable Trash can win even if the Hub has not observed it yet.
        // Exercise the actual database predicate and transaction rollback.
        store
            .set_sessions_trashed(&[session.into()], Some(3))
            .await
            .unwrap();
        let mut refused = Box::pin(run_restore_to_session(
            state.clone(),
            store.clone(),
            owner.clone(),
            draft_id.clone(),
            request(),
        ));
        let ack = loop {
            tokio::select! {
                result = &mut refused => panic!("restore bypassed barrier: {result:?}"),
                write = writes.recv() => {
                    if let Some(crate::core::StoreWrite::Barrier { session_id: None, ack_id: Some(ack), .. }) = write {break ack;}
                }
            }
        };
        hub.store_ack_sink().complete(ack, Ok(true));
        assert!(refused.await.is_err());
        assert!(
            store
                .draft_document(&owner, &draft_id)
                .await
                .unwrap()
                .unwrap()
                .deleted
        );
        store
            .set_sessions_trashed(&[session.into()], None)
            .await
            .unwrap();

        let mut restore = Box::pin(run_restore_to_session(
            state.clone(),
            store.clone(),
            owner.clone(),
            draft_id.clone(),
            request(),
        ));
        let ack = loop {
            tokio::select! {
                result = &mut restore => panic!("restore bypassed barrier: {result:?}"),
                write = writes.recv() => {
                    if let Some(crate::core::StoreWrite::Barrier { session_id: None, ack_id: Some(ack), .. }) = write { break ack; }
                }
            }
        };
        assert!(
            hub.reserve_trash_items(&actor, &[], &[session.into()], 2)
                .is_err()
        );
        hub.store_ack_sink().complete(ack, Ok(true));
        assert!(restore.await.is_ok());
        assert_eq!(hub.queue_and_drafts(session, |_| true).unwrap().1.len(), 1);
    }

    #[test]
    fn archived_session_draft_id_is_short_and_deterministic() {
        let row = serde_json::from_value(serde_json::json!({
            "id": "q1", "text": "draft text", "cmid": "client-1"
        }))
        .unwrap();
        let prepare = |operation: &str| {
            prepare_archive_payload(
                "owner",
                "sess-abcde234",
                &row,
                TrashSessionDraftRequest {
                    operation_id: operation.to_owned(),
                    expected_text: "draft text".to_owned(),
                    expected_content: vec![],
                    expected_schedule: None,
                    title: String::new(),
                    attachments: vec![],
                },
            )
            .unwrap()
        };
        let first = prepare("op-0123456789");
        let retry = prepare("op-0123456789");
        assert_eq!(first.mutation.document_id, retry.mutation.document_id);
        assert!(is_prefixed_crockford(
            &first.mutation.document_id,
            "sd",
            TIER_M
        ));
        assert_ne!(
            first.mutation.document_id,
            prepare("op-123456789a").mutation.document_id
        );
        assert_eq!(first.archive_hash, retry.archive_hash);
    }
}
