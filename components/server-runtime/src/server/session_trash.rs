//! Sessions Trash commands and retention (`docs/sessions-folders.md#trash`).
//!
//! Trash is a Controller-only state: moving a session there hibernates its
//! idle worker and keeps everything else. Permanent deletion reuses the one
//! session-deletion lifecycle, whether requested or due to retention. Explicit
//! session Trash moves a sidebar subtree; Replace retirement does not.
use super::session_actor::deleting;
use super::*;
use crate::prompt_origin::RequestCaller;
use crate::session_folders::FolderActor;
use crate::store::TrashIdleResult;
use std::collections::HashSet;
mod blocking;
pub(super) mod origin;
mod startup_failures;
mod workers;
mod worktree_cleanup;
pub(super) use blocking::blocking_work;
pub(super) use startup_failures::reap_startup_failures;
pub(crate) use workers::Removed;

pub const TRASHED_REFUSAL: &str = crate::core::TRASHED_SESSION_REFUSAL;

/// How often the retention sweep looks for expired Trash and for requested
/// folder deletions still waiting on a remote session stop. One in-memory scan.
const RETENTION_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

/// Trashed folders whose permanent deletion was requested while a session in
/// them was still stopping. Permission was checked at request time.
static PENDING_FOLDER_PURGES: std::sync::LazyLock<parking_lot::Mutex<HashSet<(String, i64)>>> =
    std::sync::LazyLock::new(Default::default);
/// Let Machines reconnect first: a remote session is deleted only after its
/// execution environment confirms the stop.
const RETENTION_DELAY: std::time::Duration = std::time::Duration::from_secs(2 * 60);

/// True while any continuation destination (live or in Trash) can still invoke
/// Cancel Switch to return its sole bootstrap prompt to `source_id`.
fn handoff_cancel_pinned(state: &AppState, source_id: &str) -> bool {
    state.hub.session_list().into_iter().any(|meta| {
        super::session_context::is_cancellable_handoff_destination(state, source_id, &meta)
    })
}

fn wall_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn mutable_sessions(
    state: &AppState,
    principal: &ProductPrincipal,
    session_ids: &[String],
) -> Result<(), String> {
    for session_id in session_ids {
        let owner = state
            .hub
            .session_info(session_id)
            .ok_or("Session no longer exists")?
            .meta
            .owner_user_id;
        if !principal.can_mutate(owner.as_deref()) {
            return Err("not allowed to change this session".into());
        }
    }
    Ok(())
}

fn trash_actor(state: &AppState, principal: &ProductPrincipal) -> Result<FolderActor, String> {
    if !principal.can_reorder() {
        return Err("viewers cannot delete sessions".into());
    }
    Ok(folder_actor(state, principal))
}

/// An implicit cascade target must stay inside the Agent API caller's
/// existing owner and execution-Machine boundary, just like a named target.
/// The exact additional rows are checked at reservation/claim time (not just
/// a preflight snapshot). This changes no creator grant or call authority.
#[derive(Default)]
struct CascadeAccess {
    person: bool,
    agent: Option<(String, Option<String>)>,
    machine: Option<String>,
}

impl CascadeAccess {
    fn new(state: &AppState, caller: &RequestCaller) -> Result<Self, String> {
        let RequestCaller::Agent { session_id } = caller else {
            return Ok(Self {
                person: caller.is_person(),
                ..Self::default()
            });
        };
        let parent = state
            .hub
            .session_info(session_id)
            .ok_or("Session no longer exists")?
            .meta;
        let machine = parent.execution_machine().ok_or("machine_scope_denied")?;
        Ok(Self {
            person: false,
            agent: Some((session_id.clone(), parent.owner_user_id)),
            machine: (!state.colocated_machines.contains(&machine)).then_some(machine),
        })
    }

    fn admit(&self, meta: &crate::core::SessionMeta, interrupt: bool) -> Result<(), String> {
        if let Some((caller, owner)) = &self.agent {
            if interrupt && meta.id == *caller {
                return Err("would_interrupt_caller".into());
            }
            if meta.system || meta.owner_user_id != *owner {
                return Err("not allowed to change this sub-session".into());
            }
            if let Some(machine) = &self.machine
                && meta.execution_machine().as_ref() != Some(machine)
            {
                return Err("machine_scope_denied".into());
            }
        }
        Ok(())
    }
}

enum TrashMode<'a> {
    Explicit(&'a CascadeAccess),
    Retirement,
    StartupFailure(u64),
}

/// Compatibility entry for explicit user/Controller tests.
/// Move sessions and folders to Trash, then release the idle workers.
pub async fn trash(
    state: &Arc<AppState>,
    principal: &ProductPrincipal,
    folder_ids: &[String],
    session_ids: &[String],
) -> Result<(), String> {
    trash_as(
        state,
        principal,
        &RequestCaller::Person,
        folder_ids,
        session_ids,
    )
    .await
}

pub async fn trash_as(
    state: &Arc<AppState>,
    principal: &ProductPrincipal,
    caller: &RequestCaller,
    folder_ids: &[String],
    session_ids: &[String],
) -> Result<(), String> {
    let access = CascadeAccess::new(state, caller)?;
    mutable_sessions(state, principal, session_ids)?;
    for session_id in session_ids {
        session_context::settlement::before_trash(state, session_id).await;
    }
    // Moving its work may already have retired a replaced session.
    let remaining: Vec<String> = session_ids
        .iter()
        .filter(|id| !state.hub.session_is_trashed(id))
        .cloned()
        .collect();
    if remaining.is_empty() && folder_ids.is_empty() && !session_ids.is_empty() {
        return Ok(());
    }
    trash_with_mode(
        state,
        principal,
        folder_ids,
        &remaining,
        TrashMode::Explicit(&access),
    )
    .await
}

/// Replace (and cancelling its unused destination) retires only that row.
pub async fn retire(
    state: &AppState,
    principal: &ProductPrincipal,
    session_id: &str,
) -> Result<(), String> {
    trash_with_mode(
        state,
        principal,
        &[],
        &[session_id.to_owned()],
        TrashMode::Retirement,
    )
    .await
}

/// The Controller's own retirement of a session another one took over.
pub async fn retire_handed_off(state: &AppState, session_id: &str) -> Result<(), String> {
    let trashed = move_to_trash(
        state,
        &FolderActor::local(),
        &[],
        &[session_id.to_owned()],
        wall_ms(),
        TrashMode::Retirement,
    )
    .await?;
    release_trashed(state, &trashed);
    Ok(())
}

async fn trash_with_mode(
    state: &AppState,
    principal: &ProductPrincipal,
    folder_ids: &[String],
    session_ids: &[String],
    mode: TrashMode<'_>,
) -> Result<(), String> {
    let actor = trash_actor(state, principal)?;
    mutable_sessions(state, principal, session_ids)?;
    let explicit = matches!(mode, TrashMode::Explicit(_));
    let trashed = move_to_trash(state, &actor, folder_ids, session_ids, wall_ms(), mode).await?;
    if explicit {
        for session_id in &trashed.sessions {
            session_context::settlement::trashed_by_owner(state, session_id).await;
        }
    }
    release_trashed(state, &trashed);
    Ok(())
}

fn release_trashed(state: &AppState, trashed: &crate::core::Trashed) {
    for session_id in &trashed.sessions {
        let Some(meta) = state.hub.session_row(session_id) else {
            continue;
        };
        if meta.execution_binding.is_none()
            || meta
                .execution_binding
                .as_ref()
                .is_some_and(|b| b.is_colocated())
                && meta.require_colocated_admission().is_ok()
        {
            if let Some(runtime) = state.runtime_router.runtime(&meta.machine_id) {
                runtime.release_trashed_worker(session_id);
            }
        } else if state.supervisor.has_live_worker(session_id)
            && let Err(reason) = state.supervisor.hibernate_session(session_id)
        {
            tracing::info!(session = %session_id, %reason, "trashed session kept its idle worker");
        }
    }
    tracing::info!(
        sessions = trashed.sessions.len(),
        folders = trashed.folders.len(),
        "moved items to Trash"
    );
}

async fn move_to_trash(
    state: &AppState,
    actor: &FolderActor,
    folders: &[String],
    sessions: &[String],
    now: i64,
    mode: TrashMode<'_>,
) -> Result<crate::core::Trashed, String> {
    let reservation = match mode {
        TrashMode::StartupFailure(next_seq) => {
            state
                .hub
                .reserve_startup_failure_trash(actor, &sessions[0], next_seq, now)?
        }
        TrashMode::Retirement => state
            .hub
            .reserve_retirement_trash(actor, &sessions[0], now)?,
        TrashMode::Explicit(_) => state
            .hub
            .reserve_trash_items(actor, folders, sessions, now)?,
    };
    let members: HashSet<_> = reservation
        .cascade
        .iter()
        .map(|(id, _)| id.as_str())
        .collect();
    let label = |id: &str| {
        let title = state
            .hub
            .session_info(id)
            .map_or_else(|| id.to_owned(), |info| info.meta.title);
        let prefix = if members.contains(id) {
            "Sub-session "
        } else {
            ""
        };
        format!("{prefix}\"{title}\"")
    };
    if let TrashMode::Explicit(access) = mode {
        for (id, _) in &reservation.cascade {
            let meta = state
                .hub
                .session_info(id)
                .ok_or("Sub-session no longer exists")?
                .meta;
            access.admit(&meta, true)?;
        }
    }
    for id in &reservation.result.sessions {
        if state.supervisor.has_live_worker(id)
            && (matches!(mode, TrashMode::StartupFailure(_))
                || state.hub.worker_pins(id) != Some(0))
        {
            return Err(format!(
                "{} has background work or its worker has not reported task state.",
                label(id)
            ));
        }
    }
    if let Some(store) = state.store.as_ref() {
        for id in &reservation.result.sessions {
            super::moved_rows::settled(&state.hub, store, id).await?;
        }
        if let Some(barrier) = state.hub.store_barrier_for(&reservation.result.sessions)
            && !matches!(
                tokio::time::timeout(std::time::Duration::from_secs(5), barrier).await,
                Ok(Ok(Ok(true)))
            )
        {
            return Err("Pending session metadata could not be persisted before Trash.".into());
        }
        let moved = store
            .trash_idle_sessions_with_cascade(
                &reservation.result.sessions,
                &reservation.result.folders,
                &reservation.pins,
                now,
                reservation.startup_failure.as_ref(),
                &reservation.cascade,
            )
            .await
            .map_err(|error| {
                tracing::warn!(%error, "reversible Trash transaction failed");
                "Could not move items to Trash".to_owned()
            })?;
        match moved {
            TrashIdleResult::Moved => {}
            TrashIdleResult::SessionRefused(id) => {
                let work = store
                    .session_work(&id)
                    .await
                    .ok()
                    .and_then(|rows| blocking_work(&rows));
                return Err(match work {
                    Some(work) => format!(
                        "{} still has {work}. Let that finish or stop it, then move it to Trash.",
                        label(&id)
                    ),
                    None => format!(
                        "{} is busy or changed while moving to Trash. Try again when it is idle.",
                        label(&id)
                    ),
                });
            }
            TrashIdleResult::FolderChanged => {
                return Err("A folder changed while moving to Trash.".into());
            }
        }
    }
    let result = state
        .hub
        .commit_reserved_trash(reservation, state.store.is_some());
    let person = matches!(mode, TrashMode::Explicit(access) if access.person);
    for id in &result.sessions {
        origin::session(id).record(&state.hub, now, person);
    }
    for id in &result.folders {
        origin::folder(id).record(&state.hub, now, person);
    }
    Ok(result)
}

pub fn restore(
    state: &Arc<AppState>,
    principal: &ProductPrincipal,
    folder_ids: &[String],
    session_ids: &[String],
) -> Result<(), String> {
    restore_as(
        state,
        principal,
        &RequestCaller::Person,
        folder_ids,
        session_ids,
    )
}

pub fn restore_as(
    state: &Arc<AppState>,
    principal: &ProductPrincipal,
    caller: &RequestCaller,
    folder_ids: &[String],
    session_ids: &[String],
) -> Result<(), String> {
    let access = CascadeAccess::new(state, caller)?;
    let actor = trash_actor(state, principal)?;
    mutable_sessions(state, principal, session_ids)?;
    let restored = state
        .hub
        .restore_items_checked(&actor, folder_ids, session_ids, |meta| {
            access.admit(meta, false)
        })?;
    tracing::info!(
        sessions = restored.sessions.len(),
        folders = restored.folders.len(),
        notes = ?restored.notes,
        "restored items from Trash"
    );
    let state = Arc::clone(state);
    tokio::spawn(async move {
        if let Some(barrier) = state.hub.store_barrier_for(&restored.sessions)
            && !matches!(barrier.await, Ok(Ok(true)))
        {
            return;
        }
        let state = &state;
        futures::future::join_all(restored.sessions.into_iter().map(|session_id| async move {
            if state.hub.cold_awaits_provider_recovery(&session_id)
                && let Err(error) = state
                    .hub
                    .ensure_resident(&session_id, "trash_restore")
                    .await
            {
                tracing::warn!(%session_id, %error, "cannot hydrate restored Provider recovery");
            }
            if let Err(error) =
                super::colocated_preparation::resume_restored(state, &session_id).await
            {
                tracing::warn!(%session_id, %error, "cannot resume restored colocated workspace");
            }
        }))
        .await;
    });
    Ok(())
}

/// Delete trashed items now. Folders go once their sessions are gone; a
/// remote session whose stop is unconfirmed keeps its folder for a retry.
pub(crate) fn purge(
    state: &Arc<AppState>,
    principal: &ProductPrincipal,
    caller: &RequestCaller,
    folder_ids: &[String],
    session_ids: &[String],
    removed: &Removed,
) -> Result<(), String> {
    let actor = trash_actor(state, principal)?;
    let access = CascadeAccess::new(state, caller)?;
    mutable_sessions(state, principal, session_ids)?;
    // Ownership of every folder, and of everything below it, is checked
    // before anything is deleted or queued for a retry.
    state.hub.check_trashed_folders(&actor, folder_ids)?;
    let (trashed_sessions, trashed_folders) = state.hub.trash_contents();
    let mut doomed: Vec<String> = Vec::new();
    for session_id in session_ids {
        if !trashed_sessions.iter().any(|(id, _, _)| id == session_id) {
            return Err("Only items in Trash can be deleted permanently".into());
        }
        doomed.push(session_id.clone());
    }
    let subtree: Vec<String> = folder_ids
        .iter()
        .flat_map(|folder| {
            trashed_folders
                .iter()
                .filter(|candidate| {
                    candidate.id == *folder
                        || folder_is_below(&trashed_folders, &candidate.id, folder)
                })
                .map(|candidate| candidate.id.clone())
                .collect::<Vec<_>>()
        })
        .collect();
    for (session_id, _, _) in &trashed_sessions {
        if !doomed.contains(session_id)
            && state
                .hub
                .session_folder_placement(session_id)
                .is_some_and(|folder| subtree.contains(&folder))
        {
            doomed.push(session_id.clone());
        }
    }
    mutable_sessions(state, principal, &doomed)?;
    for id in &doomed {
        for member in state.hub.trashed_cascade_members(id) {
            access.admit(&member, true)?;
        }
    }
    // All or nothing: a folder must not lose only some of its sessions.
    for id in &doomed {
        state.hub.check_trash_deletion(id)?;
        removed.batch(state, id)?;
    }
    let mut first_error = None;
    for session_id in &doomed {
        if handoff_cancel_pinned(state, session_id) {
            first_error.get_or_insert_with(|| {
                "Wait until the new agent starts or cancel the switch before permanently deleting the original session".to_owned()
            });
            continue;
        }
        if let Err(error) = delete_claimed(state, session_id, None, &access, removed) {
            first_error.get_or_insert(error);
        }
    }
    let removed = state.hub.purge_trashed_folders(&actor, folder_ids);
    PENDING_FOLDER_PURGES.lock().extend(
        trashed_folders
            .iter()
            .filter(|folder| folder_ids.contains(&folder.id) && !removed.contains(&folder.id))
            .filter_map(|folder| Some((folder.id.clone(), folder.trashed_at_ms?))),
    );
    first_error.map_or(Ok(()), Err)
}

fn folder_is_below(
    folders: &[crate::session_folders::SessionFolder],
    candidate: &str,
    ancestor: &str,
) -> bool {
    let mut cursor = folders
        .iter()
        .find(|folder| folder.id == candidate)
        .and_then(|folder| folder.parent.clone());
    for _ in 0..=folders.len() {
        let Some(id) = cursor else {
            return false;
        };
        if id == ancestor {
            return true;
        }
        cursor = folders
            .iter()
            .find(|folder| folder.id == id)
            .and_then(|folder| folder.parent.clone());
    }
    false
}

const HANDOFF_PINNED: &str = "Wait until the new agent starts or cancel the switch before permanently deleting the original session";

/// Permanently delete a trashed session and the still-trashed members of
/// its original cascade. Claim all of them before stopping any worker.
fn delete_claimed(
    state: &Arc<AppState>,
    session_id: &str,
    expected_trashed_at_ms: Option<i64>,
    access: &CascadeAccess,
    removed: &Removed,
) -> Result<(), String> {
    let members = state.hub.trashed_cascade_members(session_id);
    if handoff_cancel_pinned(state, session_id)
        || members
            .iter()
            .any(|meta| handoff_cancel_pinned(state, &meta.id))
    {
        return Err(HANDOFF_PINNED.into());
    }
    let root = state.hub.session_info(session_id).map(|info| info.meta);
    let batch: Vec<_> = root.iter().chain(&members).collect();
    let is_meant = |at| root.as_ref().and_then(|root| root.trashed_at_ms) == Some(at);
    if expected_trashed_at_ms.is_none_or(is_meant) {
        state.hub.check_trash_deletion(session_id)?;
        for meta in &batch {
            removed.check(state, meta)?;
        }
    }
    let ids: Vec<_> = batch.iter().map(|meta| meta.id.clone()).collect();
    if deleting::is_early(state, &ids) && expected_trashed_at_ms.is_none_or(is_meant) {
        for meta in &batch {
            access.admit(meta, true)?;
        }
        if deleting::waits(state, session_id, &ids) {
            return Ok(());
        }
    }
    let claimed =
        state
            .hub
            .claim_trash_deletion_batch(session_id, expected_trashed_at_ms, |meta| {
                access.admit(meta, true)
            })?;
    for id in &claimed {
        if let Some(meta) = state.hub.session_row(id)
            && let Err(reason) = removed.check(state, &meta)
        {
            release_deletion_claims(state, &claimed);
            return Err(reason);
        }
    }
    // Re-check after claiming, fencing concurrent Restore and handoffs.
    if claimed.iter().any(|id| handoff_cancel_pinned(state, id)) {
        release_deletion_claims(state, &claimed);
        return Err(HANDOFF_PINNED.into());
    }
    for (index, id) in claimed.iter().enumerate() {
        if let Err(error) = delete_one(state, id) {
            release_deletion_claims(state, &claimed[index..]);
            return Err(error);
        }
    }
    Ok(())
}

/// The same for sessions that have come back from their actors. `trashed_at_ms`
/// is the time in the Trash that somebody decided about.
pub(super) fn delete_returned(
    state: &Arc<AppState>,
    session_id: &str,
    trashed_at_ms: Option<i64>,
) -> Result<(), String> {
    match trashed_at_ms {
        Some(_) => delete_claimed(
            state,
            session_id,
            trashed_at_ms,
            &CascadeAccess::default(),
            &Removed::default(),
        ),
        None => delete_one(state, session_id),
    }
}

fn release_deletion_claims(state: &AppState, claimed: &[String]) {
    for id in claimed {
        state.hub.set_closing(id, false);
    }
}

/// Explicit permanent deletion on a trashed root includes its original
/// batch. A live session skipping Trash keeps the existing single-row
/// lifecycle; live descendants have not consented to a Trash cascade.
pub fn delete_now(state: &Arc<AppState>, session_id: &str) -> Result<(), String> {
    delete_as(
        state,
        session_id,
        &RequestCaller::Person,
        &Removed::default(),
    )
}

pub(crate) fn delete_as(
    state: &Arc<AppState>,
    session_id: &str,
    caller: &RequestCaller,
    removed: &Removed,
) -> Result<(), String> {
    let access = CascadeAccess::new(state, caller)?;
    // Serialize this admission with an in-progress reversible Trash commit.
    // In particular a live row reserved for that commit cannot be removed
    // before its batch's SQL update finishes.
    let _fence = state.hub.begin_folder_tx()?;
    if state
        .hub
        .session_info(session_id)
        .is_some_and(|info| info.meta.trashed_at_ms.is_some())
    {
        delete_claimed(state, session_id, None, &access, removed)
    } else {
        delete_one(state, session_id)
    }
}

/// The one permanent session deletion: stop the agent first (so it pushes no
/// more events into a soon-to-be-gone Hub session), then drop Hub state and
/// broadcast. A remote environment confirms its stop before the row goes.
fn delete_one(state: &Arc<AppState>, session_id: &str) -> Result<(), String> {
    if handoff_cancel_pinned(state, session_id) {
        return Err(
            "Wait until the new agent starts or cancel the switch before permanently deleting the original session"
                .into(),
        );
    }
    super::moved_rows::may_delete(&state.hub, session_id)?;
    if deleting::waits(state, session_id, &[session_id.to_owned()]) {
        return Ok(());
    }
    let meta = state.hub.session_info(session_id).map(|info| info.meta);
    let colocated = meta.as_ref().is_some_and(|meta| {
        meta.execution_binding
            .as_ref()
            .is_some_and(|binding| binding.is_colocated())
            && meta.require_colocated_admission().is_ok()
    });
    let binding = meta.and_then(|meta| meta.execution_binding);
    if binding
        .as_ref()
        .is_some_and(|binding| binding.managed().is_some())
    {
        managed_calls::delete_child(state, session_id)
    } else if binding.is_some() && !colocated {
        let result = execution::sessions::delete(state, session_id);
        managed_calls::parent_deleted(state, session_id);
        result
    } else if state.store.is_some()
        && state
            .background_commands
            .may_have_active_commands(session_id)
    {
        background_commands::delete_local_session_async(state, session_id)
    } else {
        state.supervisor.delete_session(session_id);
        state.hub.delete_session(session_id);
        managed_calls::parent_deleted(state, session_id);
        Ok(())
    }
}

/// Delete Trash past each owner's retention, then the folders it emptied.
pub async fn run_retention(state: Arc<AppState>) {
    let mut tick = tokio::time::interval_at(
        tokio::time::Instant::now() + RETENTION_DELAY,
        RETENTION_INTERVAL,
    );
    let mut shutdown = state.shutdown.clone();
    let mut events = state.hub.subscribe();
    let now = wall_ms();
    let alerts = state.hub.expired_trigger_sessions(now).len();
    let failed_starts = startup_failures::retained(&state).await;
    let trash = due(&state, now).await.kept;
    tracing::info!(
        alerts,
        failed_starts,
        trash,
        total = alerts + failed_starts + trash,
        "automatic deletion paused: items kept at startup"
    );
    let cleanup = worktree_cleanup::run(&state);
    tokio::pin!(cleanup);
    loop {
        if *shutdown.borrow() {
            return;
        }
        tokio::select! {
            () = &mut cleanup => return,
            _ = tick.tick() => retention_pass(&state, wall_ms()).await,
            frame = events.recv() => match frame {
                Ok(frame) => {
                    if let Outbound::Event { envelope } = frame.outbound()
                        && matches!(&envelope.event, Event::TurnEnd { .. })
                    {
                        reap_startup_failures(&state, Some(&envelope.session_id)).await;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    // The durable intent and periodic pass recover missed turns.
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            },
            changed = shutdown.changed() => { if changed.is_err() { return; } },
        }
    }
}

/// The owner's retention, or `None` when it cannot be read now: a failed
/// read must never shorten retention to the default and delete early.
pub(super) async fn retention_days(
    state: &Arc<AppState>,
    cache: &mut HashMap<Option<String>, Option<i64>>,
    owner: Option<&String>,
) -> Option<i64> {
    if let Some(days) = cache.get(&owner.cloned()) {
        return *days;
    }
    let days = match (owner, state.store.as_ref()) {
        (Some(owner), Some(store)) => match store.preferences(owner, "trash").await {
            Ok(preferences) => Some(crate::store::preferences::trash_retention_days(
                preferences.as_ref(),
            )),
            Err(error) => {
                tracing::warn!(%error, "Trash retention skipped an owner: preferences unavailable");
                None
            }
        },
        _ => Some(crate::store::preferences::trash_retention_days(None)),
    };
    cache.insert(owner.cloned(), days);
    days
}

#[derive(Default)]
struct Due {
    sessions: Vec<(String, i64)>,
    folders: Vec<(String, i64)>,
    drafts: Vec<(String, String, i64)>,
    kept: usize,
}

/// Read-only so startup can count overdue items without running a sweep.
async fn due(state: &Arc<AppState>, now_ms: i64) -> Due {
    const DAY_MS: i64 = 86_400_000;
    let mut due = Due::default();
    if state.hub.every_session_held().is_some() {
        return due;
    }
    let (sessions, folders) = state.hub.trash_contents();
    let trashed_drafts = match state.store.as_ref() {
        Some(store) => match store.list_trashed_drafts_for_retention().await {
            Ok(drafts) => drafts,
            Err(error) => {
                tracing::warn!(%error, "Trash retention could not list trashed drafts");
                Vec::new()
            }
        },
        None => Vec::new(),
    };
    let mut cache = HashMap::new();
    for owner in sessions
        .iter()
        .map(|(_, owner, _)| owner.clone())
        .chain(folders.iter().map(|folder| folder.owner_user_id.clone()))
        .chain(
            trashed_drafts
                .iter()
                .map(|(owner, _, _)| Some(owner.clone())),
        )
    {
        retention_days(state, &mut cache, owner.as_ref()).await;
    }
    let expired = |owner: &Option<String>, at: i64| {
        cache
            .get(owner)
            .copied()
            .flatten()
            .is_some_and(|days| at.saturating_add(days.saturating_mul(DAY_MS)) <= now_ms)
    };
    let (sessions, folders) = state.hub.trash_contents();
    for (session_id, owner, trashed_at_ms) in sessions {
        if !expired(&owner, trashed_at_ms)
            || handoff_cancel_pinned(state, &session_id)
            || state.hub.check_trash_deletion(&session_id).is_err()
        {
            continue;
        }
        let deliberate = origin::session(&session_id).deliberate(&state.hub, trashed_at_ms)
            && state
                .hub
                .trashed_cascade_members(&session_id)
                .iter()
                .all(|child| {
                    child
                        .trashed_at_ms
                        .is_some_and(|at| origin::session(&child.id).deliberate(&state.hub, at))
                });
        if deliberate {
            due.sessions.push((session_id, trashed_at_ms));
        } else {
            due.kept += 1;
        }
    }
    for folder in folders {
        if let Some(at) = folder
            .trashed_at_ms
            .filter(|at| expired(&folder.owner_user_id, *at))
        {
            if origin::folder(&folder.id).deliberate(&state.hub, at) {
                due.folders.push((folder.id, at));
            } else {
                due.kept += 1;
            }
        }
    }
    for (owner, id, at) in trashed_drafts {
        if expired(&Some(owner.clone()), at) {
            if origin::draft(&owner, &id).deliberate(&state.hub, at) {
                due.drafts.push((owner, id, at));
            } else {
                due.kept += 1;
            }
        }
    }
    due
}

pub async fn retention_pass(state: &Arc<AppState>, now_ms: i64) {
    if state.hub.every_session_held().is_some() {
        return;
    }
    reap_startup_failures(state, None).await;
    deleting::retry(state);
    let due = due(state, now_ms).await;
    for (id, at) in due.sessions {
        if let Err(error) = delete_claimed(
            state,
            &id,
            Some(at),
            &CascadeAccess::default(),
            &Removed::default(),
        ) {
            tracing::warn!(session = %id, %error, "Trash retention could not delete session");
        }
    }
    let actor = FolderActor::local();
    if !due.folders.is_empty() {
        state.hub.expire_trashed_folders(&due.folders);
    }
    // Only explicit requests may outlive a sweep. Automatic candidates
    // must qualify again on each pass, including their current Trash time.
    let requested: Vec<_> = PENDING_FOLDER_PURGES.lock().drain().collect();
    if !requested.is_empty() {
        let removed = state.hub.purge_trashed_folders_guarded(&actor, &requested);
        let (_, remaining) = state.hub.trash_contents();
        PENDING_FOLDER_PURGES
            .lock()
            .extend(requested.into_iter().filter(|(id, at)| {
                !removed.contains(id)
                    && remaining
                        .iter()
                        .any(|folder| folder.id == *id && folder.trashed_at_ms == Some(*at))
            }));
    }
    if let Some(store) = state.store.as_ref() {
        let mut purged_by_owner: HashMap<String, Vec<(String, i64)>> = HashMap::new();
        for (owner, draft_id, trashed_at_ms) in due.drafts {
            match store
                .purge_expired_draft(&owner, &draft_id, trashed_at_ms)
                .await
            {
                Ok(Some(purged_rev)) => {
                    purged_by_owner
                        .entry(owner)
                        .or_default()
                        .push((draft_id, purged_rev));
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(draft = %draft_id, %error, "Trash retention could not delete draft");
                }
            }
        }
        for (owner, purged) in purged_by_owner {
            tracing::info!(owner = %owner, drafts = purged.len(), "deleted drafts after Trash retention");
            state.hub.announce_draft_purged(&owner, &purged);
        }
    }
}

pub(crate) fn folder_is_below_trashed(
    folders: &[crate::session_folders::SessionFolder],
    candidate: &str,
    ancestor: &str,
) -> bool {
    folder_is_below(folders, candidate, ancestor)
}

pub(crate) fn validate_purge_sessions(
    state: &Arc<AppState>,
    principal: &ProductPrincipal,
    sessions: &[(String, i64)],
) -> Result<(), String> {
    let ids: Vec<String> = sessions.iter().map(|(id, _)| id.clone()).collect();
    mutable_sessions(state, principal, &ids)?;
    for (session_id, _) in sessions {
        state.hub.check_trash_deletion(session_id)?;
        if handoff_cancel_pinned(state, session_id)
            || state
                .hub
                .trashed_cascade_members(session_id)
                .iter()
                .any(|meta| handoff_cancel_pinned(state, &meta.id))
        {
            return Err(HANDOFF_PINNED.into());
        }
    }
    Ok(())
}

pub(crate) fn execute_guarded_purge(
    state: &Arc<AppState>,
    actor: &FolderActor,
    expected_folders: &[(String, i64)],
    expected_sessions: &[(String, i64)],
    removed: &Removed,
) -> Result<(), String> {
    let mut first_error = None;
    for (session_id, expected_ts) in expected_sessions {
        if handoff_cancel_pinned(state, session_id) {
            first_error.get_or_insert_with(|| {
                "Wait until the new agent starts or cancel the switch before permanently deleting the original session".to_owned()
            });
            continue;
        }
        if let Err(error) = delete_claimed(
            state,
            session_id,
            Some(*expected_ts),
            &CascadeAccess::default(),
            removed,
        ) {
            first_error.get_or_insert(error);
        }
    }
    let removed = state
        .hub
        .purge_trashed_folders_guarded(actor, expected_folders);
    PENDING_FOLDER_PURGES.lock().extend(
        expected_folders
            .iter()
            .filter(|(folder, _)| !removed.contains(folder))
            .cloned(),
    );
    first_error.map_or(Ok(()), Err)
}

#[cfg(test)]
pub(crate) mod tests {
    mod returning_worker_tests;
    use super::*;
    use crate::core::{SessionOrigin, SessionRegistration};
    use crate::execution_environment::{
        COLOCATED_PENDING_PHASE, ColocatedPendingV1, ExecutionBinding, WorkspaceLocation,
    };
    use crate::provider_account::ProviderAccountId;
    use crate::runtime_wire::{CoreCommand, WorkerSnapshot};

    fn owner() -> ProductPrincipal {
        ProductPrincipal {
            user_id: super::super::capability_exposure::test_support::OWNER_ID.into(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        }
    }

    #[tokio::test]
    async fn pause_auto_delete_checks_each_draft_and_each_folder_in_a_subtree() {
        use crate::store::draft_documents::{DraftChange, DraftKind, DraftMutation, DraftResult};
        let fixture = super::super::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        let user = owner().user_id;
        for id in ["personal", "unknown", "previous"] {
            let mutation = DraftMutation {
                document_id: id.into(),
                operation_id: format!("create-{id}"),
                expected_revision: 0,
                change: DraftChange::Create {
                    kind: DraftKind::Document,
                    title: id.into(),
                    body: "keep".into(),
                    parent_id: None,
                    attachments: vec![],
                    trashed: true,
                    source_session_id: None,
                },
            };
            let DraftResult::Applied(saved) =
                store.mutate_draft_document(&user, &mutation).await.unwrap()
            else {
                panic!("draft was refused");
            };
            let at = saved.trashed_at_ms.unwrap();
            if id != "unknown" {
                origin::draft(&user, id).record(&state.hub, at - i64::from(id == "previous"), true);
            }
        }
        let folder = |id: &str, parent: Option<&str>| crate::session_folders::SessionFolder {
            id: id.into(),
            owner_user_id: Some(user.clone()),
            name: id.into(),
            position: 0,
            project: None,
            defaults: Default::default(),
            parent: parent.map(str::to_owned),
            trashed_at_ms: Some(1),
        };
        state.hub.restore_session_folders(vec![
            folder("tree", None),
            folder("unclear", Some("tree")),
            folder("alone", None),
        ]);
        for id in ["tree", "alone"] {
            origin::folder(id).record(&state.hub, 1, true);
        }
        assert_eq!(due(state, i64::MAX).await.kept, 3);
        retention_pass(state, i64::MAX).await;
        let (_, left) = state.hub.trash_contents();
        assert_eq!(left.len(), 2);
        assert!(left.iter().all(|f| f.id != "alone"));
        let drafts = store.list_trashed_drafts_for_retention().await.unwrap();
        assert_eq!(drafts.len(), 2);
        assert!(drafts.iter().all(|(_, id, _)| id != "personal"));
    }

    #[tokio::test]
    async fn session_trash_cascade_survives_hub_startup_and_child_restore() {
        let fixture = super::super::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let store = state.store.as_ref().unwrap();
        for id in ["root", "child", "grandchild"] {
            fixture.add(id, "codex", false).await;
        }
        for (id, parent) in [("child", "root"), ("grandchild", "child")] {
            let key = format!("session_created_by:{id}");
            let value = serde_json::json!(parent);
            store.put_setting(&key, &value).await.unwrap();
            state.hub.set_setting(key, value);
            state.hub.refresh_session_sidebar_meta(id);
        }
        trash(state, &owner(), &[], &["root".into()]).await.unwrap();
        let restarted = Hub::new();
        super::super::restore_hub_from_store(store, &restarted)
            .await
            .unwrap();
        assert_eq!(restarted.trashed_cascade_members("root").len(), 2);
        let restored = restarted
            .restore_items(&FolderActor::local(), &[], &["child".into()])
            .unwrap();
        assert_eq!(restored.sessions, ["child"]);
        let restored = restarted
            .restore_items(&FolderActor::local(), &[], &["root".into()])
            .unwrap();
        assert_eq!(restored.sessions, ["root", "grandchild"]);
    }

    pub(crate) fn empty_inventory(state: &AppState, id: &str) {
        let runtime = crate::remote_runtime::RemoteRuntime::for_test(state.hub.clone(), vec![]);
        runtime.connect_for_test();
        runtime.await_inventory_for_test(false);
        state
            .runtime_router
            .install(state.hub.session_machine_id(id).unwrap(), runtime);
    }

    #[tokio::test]
    async fn all_session_purge_paths_delete_only_the_remaining_original_batch() {
        for path in ["delete", "purge", "guarded", "retention"] {
            let fixture = super::super::peer_notices::tests::fixture().await;
            let state = &fixture.state;
            for id in ["root", "keep", "delete-child"] {
                fixture.add(id, "codex", false).await;
            }
            for id in ["keep", "delete-child"] {
                state.hub.set_setting(
                    format!("session_created_by:{id}"),
                    serde_json::json!("root"),
                );
                state.hub.refresh_session_sidebar_meta(id);
            }
            trash(state, &owner(), &[], &["root".into()]).await.unwrap();
            let at = state
                .hub
                .session_info("root")
                .unwrap()
                .meta
                .trashed_at_ms
                .unwrap();
            state
                .hub
                .restore_items(&FolderActor::local(), &[], &["keep".into()])
                .unwrap();
            empty_inventory(state, "root");
            match path {
                "delete" => delete_now(state, "root").unwrap(),
                "purge" => purge(
                    state,
                    &owner(),
                    &RequestCaller::Person,
                    &[],
                    &["root".into()],
                    &Removed::default(),
                )
                .unwrap(),
                "guarded" => execute_guarded_purge(
                    state,
                    &FolderActor::local(),
                    &[],
                    &[("root".into(), at)],
                    &Removed::default(),
                )
                .unwrap(),
                _ => retention_pass(state, at + 31 * 86_400_000).await,
            }
            assert!(state.hub.session_info("root").is_none(), "{path}");
            assert!(state.hub.session_info("delete-child").is_none(), "{path}");
            assert!(state.hub.session_info("keep").is_some(), "{path}");
            assert!(!state.hub.session_is_trashed("keep"), "{path}");
        }
    }

    #[tokio::test]
    async fn no_path_deletes_a_kept_session_or_only_a_part_of_its_folder() {
        let fixture = super::super::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let other = fixture.add("other", "codex", false).await;
        let mut kept = other.clone();
        (kept.id, kept.trashed_at_ms, kept.trash_kept) = ("kept".into(), Some(1), true);
        let store = state.store.as_ref().unwrap();
        store.insert_session(&kept).await.unwrap();
        assert!(state.hub.project_persisted_session(kept));
        trash(state, &owner(), &[], &["other".into()])
            .await
            .unwrap();

        empty_inventory(state, "other");
        let refused = delete_now(state, "kept").unwrap_err();
        assert!(refused.ends_with("Restore it first, then delete it."));
        let both = ["other".into(), "kept".into()];
        purge(
            state,
            &owner(),
            &RequestCaller::Person,
            &[],
            &both,
            &Removed::default(),
        )
        .unwrap_err();
        let (sessions, _) = state.hub.trash_contents();
        let seen: Vec<_> = sessions.into_iter().map(|(id, _, at)| (id, at)).collect();
        validate_purge_sessions(state, &owner(), &seen).unwrap_err();
        assert!(state.hub.session_info("other").is_some());
        execute_guarded_purge(
            state,
            &FolderActor::local(),
            &[],
            &[("kept".into(), 1)],
            &Removed::default(),
        )
        .unwrap_err();
        retention_pass(state, i64::MAX).await;
        assert!(state.hub.session_info("other").is_none());
        assert!(state.hub.session_is_trashed("kept"));

        // After its user has restored it, it is a session like any other.
        state
            .hub
            .restore_items(&FolderActor::local(), &[], &["kept".into()])
            .unwrap();
        trash(state, &owner(), &[], &["kept".into()]).await.unwrap();
        delete_now(state, "kept").unwrap();
        assert!(state.hub.session_info("kept").is_none());
    }

    #[tokio::test]
    async fn agent_cascade_cannot_cross_its_execution_machine_or_trash_itself() {
        let fixture = super::super::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let mut remote = fixture.add("root", "codex", false).await;
        remote.id = "remote-agent".into();
        remote.machine_id = "ovh".into();
        assert!(state.hub.project_persisted_session(remote.clone()));
        state
            .store
            .as_ref()
            .unwrap()
            .insert_session(&remote)
            .await
            .unwrap();
        fixture.add("local-child", "codex", false).await;
        state.hub.set_setting(
            "session_created_by:local-child".into(),
            serde_json::json!("root"),
        );
        state.hub.refresh_session_sidebar_meta("local-child");
        // A local caller might target its own ancestor, but the expanded
        // target list must not include its running conversation.
        let err = trash_as(
            state,
            &owner(),
            &RequestCaller::agent("local-child"),
            &[],
            &["root".into()],
        )
        .await
        .unwrap_err();
        assert_eq!(err, "would_interrupt_caller");
        assert!(!state.hub.session_is_trashed("root"));
        state.hub.set_setting(
            "session_created_by:local-child".into(),
            serde_json::json!("remote-agent"),
        );
        state.hub.refresh_session_sidebar_meta("local-child");
        // Test an exact implicit target admission, distinct from the named
        // target Machine check in the Agent API.
        let access = CascadeAccess::new(state, &RequestCaller::agent("remote-agent")).unwrap();
        assert_eq!(
            access.admit(&state.hub.session_info("local-child").unwrap().meta, true),
            Err("machine_scope_denied".into())
        );
    }

    fn colocated_binding(session_id: &str, account: &ProviderAccountId) -> ExecutionBinding {
        let pending = ColocatedPendingV1 {
            schema: 1,
            phase: COLOCATED_PENDING_PHASE.to_owned(),
            preparation_id: "prep-1".to_owned(),
            session_id: session_id.to_owned(),
            machine_id: "hawk".to_owned(),
            workspace_id: "cowboy".to_owned(),
            source_path: "/sources/cowboy".to_owned(),
            account_id: account.clone(),
            base_session_id: None,
            include_uncommitted: None,
        };
        let colocated = pending
            .finalize(
                WorkspaceLocation {
                    id: "cowboy".to_owned(),
                    worktree_id: session_id.to_owned(),
                    source_path: "/sources/cowboy".to_owned(),
                    cwd: format!("/tasks/{session_id}"),
                },
                "incarnation-1".to_owned(),
            )
            .expect("valid colocated binding");
        ExecutionBinding::from_record(serde_json::json!(colocated))
    }

    fn live_pinned_worker_snapshot(session_id: &str, pins: Option<u32>) -> WorkerSnapshot {
        let mut snapshot = super::super::peer_notices::tests::worker(session_id, "running");
        snapshot.background_tasks = Some(0);
        snapshot.reports_worker_pins = true;
        snapshot.worker_pinned_background_tasks = pins;
        snapshot
    }

    #[tokio::test]
    async fn colocated_pinned_session_refuses_trash_exposes_worker_pinned_and_deletes_permanently()
    {
        let fixture = super::super::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let session_id = "sess-colocated-pinned";
        let account: ProviderAccountId = "5f5f8e08-c104-4982-be58-717f0be79f01".parse().unwrap();
        let binding = colocated_binding(session_id, &account);
        state.hub.create_session(SessionRegistration {
            id: session_id.to_owned(),
            provider: "antigravity".to_owned(),
            provider_version: "0.2.72".to_owned(),
            provider_generation_digest: format!("sha256:{}", "a".repeat(64)),
            provider_account_id: account,
            provider_auth_generation: Some(1),
            provider_behavior: Some(crate::provider::legacy_behavior("antigravity")),
            machine_id: "hawk".to_owned(),
            workspace_id: Some("cowboy".to_owned()),
            workspace_name: Some("cowboy".to_owned()),
            workspace_source_path: Some("/sources/cowboy".to_owned()),
            execution_binding: Some(binding),
            cwd: format!("/tasks/{session_id}"),
            title: "fix a bug".to_owned(),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: Some(super::super::capability_exposure::test_support::OWNER_ID.into()),
            owner_username: Some("owner".to_owned()),
        });
        let meta = state.hub.session_info(session_id).unwrap().meta;
        assert!(meta.require_colocated_admission().is_ok());
        state
            .store
            .as_ref()
            .unwrap()
            .insert_session(&meta)
            .await
            .unwrap();
        let snapshot = live_pinned_worker_snapshot(session_id, None);
        let runtime = crate::remote_runtime::RemoteRuntime::for_test(
            state.hub.clone(),
            vec![snapshot.clone()],
        );
        runtime.connect_for_test();
        state.runtime_router.install("hawk".into(), runtime.clone());
        state.hub.set_status(session_id, Status::Running, None);
        state.hub.observe_worker_background_snapshot(&snapshot);

        assert!(state.supervisor.has_live_worker(session_id));
        assert_eq!(state.hub.worker_pins(session_id), None);
        let listed = state
            .hub
            .session_list_for_client(|_| true)
            .into_iter()
            .find(|session| session.id == session_id)
            .expect("listed session");
        assert_eq!(listed.background_tasks, 0);
        assert!(listed.worker_pinned);
        assert!(
            state
                .hub
                .session_info(session_id)
                .unwrap()
                .meta
                .worker_pinned
        );

        let principal = ProductPrincipal {
            user_id: super::super::capability_exposure::test_support::OWNER_ID.into(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        };
        let err = trash(state, &principal, &[], &[session_id.to_owned()])
            .await
            .expect_err("pinned live worker must not move to Trash");
        assert!(
            err.contains("background work") || err.contains("has not reported task state"),
            "unexpected refusal: {err}"
        );

        let mut rx = state.hub.subscribe();
        delete_now(state, session_id).expect("permanent delete stops pinned colocated worker");
        assert!(state.hub.session_info(session_id).is_none());
        assert!(runtime.pending_for_test().iter().any(|command| matches!(
            command,
            CoreCommand::StopSession { session_id: id, .. } if id == session_id
        )));
        let removed = std::iter::from_fn(|| rx.try_recv().ok())
            .find(|frame| frame.sessions_seq().is_some())
            .expect("permanent delete broadcasts SessionRemoved");
        assert!(matches!(
            removed.outbound(),
            crate::core::Outbound::SessionRemoved { session_id: id } if id == session_id
        ));
    }

    #[tokio::test]
    async fn unpinned_colocated_worker_clears_worker_pinned_and_moves_to_trash() {
        let fixture = super::super::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let session_id = "sess-colocated-unpin";
        let account: ProviderAccountId = "5f5f8e08-c104-4982-be58-717f0be79f01".parse().unwrap();
        let binding = colocated_binding(session_id, &account);
        state.hub.create_session(SessionRegistration {
            id: session_id.to_owned(),
            provider: "antigravity".to_owned(),
            provider_version: "0.2.72".to_owned(),
            provider_generation_digest: format!("sha256:{}", "a".repeat(64)),
            provider_account_id: account,
            provider_auth_generation: Some(1),
            provider_behavior: Some(crate::provider::legacy_behavior("antigravity")),
            machine_id: "hawk".to_owned(),
            workspace_id: Some("cowboy".to_owned()),
            workspace_name: Some("cowboy".to_owned()),
            workspace_source_path: Some("/sources/cowboy".to_owned()),
            execution_binding: Some(binding),
            cwd: format!("/tasks/{session_id}"),
            title: "idle after pin".to_owned(),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: Some(super::super::capability_exposure::test_support::OWNER_ID.into()),
            owner_username: Some("owner".to_owned()),
        });
        let meta = state.hub.session_info(session_id).unwrap().meta;
        state
            .store
            .as_ref()
            .unwrap()
            .insert_session(&meta)
            .await
            .unwrap();
        let snapshot = live_pinned_worker_snapshot(session_id, None);
        let runtime = crate::remote_runtime::RemoteRuntime::for_test(
            state.hub.clone(),
            vec![snapshot.clone()],
        );
        runtime.connect_for_test();
        state.runtime_router.install("hawk".into(), runtime);
        state.hub.set_status(session_id, Status::Running, None);
        state.hub.observe_worker_background_snapshot(&snapshot);
        assert!(
            state
                .hub
                .session_info(session_id)
                .unwrap()
                .meta
                .worker_pinned
        );

        let mut rx = state.hub.subscribe();
        state
            .hub
            .observe_worker_background_level(session_id, 0, Some(Some(0)));
        assert!(
            !state
                .hub
                .session_info(session_id)
                .unwrap()
                .meta
                .worker_pinned
        );
        let update = rx.try_recv().expect("unpin broadcasts updated session");
        assert!(matches!(
            update.outbound(),
            crate::core::Outbound::SessionUpdated { session }
                if session.id == session_id && !session.worker_pinned
        ));

        let principal = ProductPrincipal {
            user_id: super::super::capability_exposure::test_support::OWNER_ID.into(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        };
        trash(state, &principal, &[], &[session_id.to_owned()])
            .await
            .expect("unpinned live worker can move to Trash");
        assert!(state.hub.session_is_trashed(session_id));
    }

    /// `chg-0hf36e` req-s3wk02: a wakeup Trash refused durably never arms
    /// the live scheduler, so it cannot fire after a Restore before its
    /// deadline, while a replacement admitted after Restore arms and fires.
    #[tokio::test]
    async fn refused_wakeup_never_arms_live_scheduler_across_restore() {
        use crate::core::{PersistenceHealth, StoreSink};
        use crate::scheduler::ScheduleCmd;
        use std::time::Duration;

        let root = tempfile::tempdir().unwrap();
        let store = crate::store::Store::connect("sqlite::memory:", root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let health = Arc::new(PersistenceHealth::default());
        let (sink, rx) = StoreSink::channel(8192, health.clone());
        let hub = Hub::with_store(Some(sink));
        let (stop, shutdown) = tokio::sync::watch::channel(false);
        let writer = tokio::spawn(crate::server::background_jobs::run_store_writer_with_acks(
            store.clone(),
            rx,
            health,
            shutdown,
            Some(hub.store_ack_sink()),
        ));
        // The live scheduler, behind a tap recording every arm it receives.
        let (tap_tx, mut armed) = tokio::sync::mpsc::channel(16);
        hub.set_scheduler_tx(tap_tx);
        let (scheduler_tx, scheduler_rx) = tokio::sync::mpsc::channel(16);
        let scheduler = tokio::spawn(crate::scheduler::run_scheduler(hub.clone(), scheduler_rx));
        let flush = || async {
            assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
        };
        let id = "sleeper";
        let meta = crate::store::fixtures::session(id);
        store.insert_session(&meta).await.unwrap();
        assert!(hub.project_persisted_session(meta));

        // Trash wins the race: its durable write commits before the wakeup's.
        store
            .set_sessions_trashed(&[id.to_owned()], Some(1))
            .await
            .unwrap();
        hub.schedule_wakeup(id, 60, "refused wakeup".into());
        flush().await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(armed.try_recv().is_err(), "a refused wakeup never arms");
        assert!(store.load_wakeups().await.unwrap().is_empty());
        assert_eq!(hub.wakeup_generation(id), Some(1));

        // Restore long before the refused wakeup's deadline, then the agent
        // schedules a replacement.
        store
            .set_sessions_trashed(&[id.to_owned()], None)
            .await
            .unwrap();
        hub.schedule_wakeup(id, 60, "replacement wakeup".into());
        let Some(ScheduleCmd::Arm {
            session_id,
            generation,
            fire_at_ms,
            prompt,
        }) = tokio::time::timeout(Duration::from_secs(5), armed.recv())
            .await
            .unwrap()
        else {
            panic!("the admitted replacement arms the scheduler");
        };
        assert_eq!(generation, 2);
        assert_eq!(
            (session_id.as_str(), prompt.as_str()),
            (id, "replacement wakeup")
        );
        assert!(fire_at_ms > 1);
        assert_eq!(hub.wakeup_generation(id), Some(2));
        // A late admission of an older generation never replaces it.
        assert!(!hub.arm_wakeup_if_current(id, 1, 0, "refused wakeup".into()));
        assert!(armed.try_recv().is_err());
        assert_eq!(store.load_wakeups().await.unwrap().len(), 1);

        // Run the armed wakeup now instead of after its 60 s minimum delay.
        scheduler_tx
            .send(ScheduleCmd::Arm {
                session_id,
                generation,
                fire_at_ms: 0,
                prompt,
            })
            .await
            .unwrap();
        let mut texts = Vec::new();
        for _ in 0..200 {
            flush().await;
            let loaded = store.load_all().await.unwrap();
            texts = loaded
                .iter()
                .filter(|session| session.meta.id == id)
                .flat_map(|session| session.queue.iter())
                .filter(|queued| {
                    queued
                        .cmid
                        .as_deref()
                        .is_some_and(|cmid| cmid.starts_with(crate::scheduler::WAKEUP_PREFIX))
                })
                .map(|queued| queued.text.clone())
                .collect::<Vec<_>>();
            if !texts.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(texts, ["replacement wakeup"], "only the replacement fires");
        assert!(store.load_wakeups().await.unwrap().is_empty());
        drop(scheduler_tx);
        scheduler.await.unwrap();
        stop.send(true).unwrap();
        writer.await.unwrap();
    }
}
