//! Sessions Trash (`docs/sessions-folders.md#trash`): a reversible delete.
//!
//! A trashed session keeps its transcript, worktree and native thread; it only
//! leaves the live list, accepts no work and never launches a worker. A
//! trashed folder keeps its place in the tree so restore rebuilds it. Both are
//! deleted permanently by the Controller's retention sweep or on request.
//! Explicit session Trash carries its ordinary sidebar descendants as one
//! reversible batch. Automatic retirement (including Replace) is single-row.
use std::collections::{HashMap, HashSet};

use super::rule_inputs::{rule_now, rule_status};
use super::session_parent::{sidebar_roots, sidebar_trash_members};
use super::{Hub, Session, SessionMeta, StoreWrite, settings_keys};
use crate::matrix_session_rules::{
    Rules,
    trash::{self, Command, Event, Refusal},
};
use crate::session_folders::{FolderActor, FolderOwner, SessionFolder};

/// The one refusal every wake or work path returns for a trashed session.
pub const TRASHED_SESSION_REFUSAL: &str = "This session is in Trash. Restore it to continue.";

/// A trashed session for the retention sweep: id, owner, trashed-at ms.
pub type TrashedSession = (String, Option<String>, i64);

/// Outcome of a Trash move, for the caller that owns worker lifecycles.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Trashed {
    pub sessions: Vec<String>,
    pub folders: Vec<String>,
}

/// A private Hub reservation. Prompts may no longer start on these sessions,
/// while readers continue seeing their committed Trash state until SQL commits.
pub struct PendingTrash {
    pub result: Trashed,
    pub pins: Vec<(String, Option<String>)>,
    /// Child -> explicitly trashed root, captured before hiding any row.
    pub cascade: Vec<(String, String)>,
    pub startup_failure: Option<crate::store::StartupFailureTrashCheck>,
    candidate: Option<crate::session_folders::SessionFolders>,
    folders_by_owner: Vec<(FolderOwner, Vec<crate::session_folders::SessionFolder>)>,
    now_ms: i64,
    fence: FolderTxGuard,
}

impl Drop for PendingTrash {
    fn drop(&mut self) {
        if let Some(inner) = self.fence.hub.upgrade() {
            Hub { inner }.give_up_trash(&self.result.sessions);
        }
    }
}

impl Hub {
    /// These sessions stay after all, and what came due meanwhile is due now.
    pub(in crate::core) fn give_up_trash(&self, ids: &[String]) {
        let mut due = Vec::new();
        let mut wakeups = Vec::new();
        {
            let mut sessions = self.inner.sessions.lock();
            for id in ids {
                if let Some(session) = sessions.get_mut(id) {
                    let given_up = session.settle_trash(Command::GiveUp);
                    if given_up.is_ok_and(|events| events.contains(&Event::WorkResumed)) {
                        let now = chrono::Utc::now().timestamp_millis();
                        due.extend(session.drafts.iter().filter_map(|draft| {
                            let schedule = draft.schedule.as_ref()?;
                            (schedule.fire_at_ms <= now)
                                .then(|| (id.clone(), draft.id.clone(), schedule.fire_at_ms))
                        }));
                        let wakeup = session.committed_wakeup.clone();
                        let wakeup = wakeup.filter(|(_, at, _)| *at <= now);
                        wakeups.extend(wakeup.map(|wakeup| (id.clone(), wakeup)));
                    }
                }
            }
        }
        for (id, draft, fire_at) in due {
            self.arm_draft_timer(&id, &draft, fire_at);
        }
        for (id, (generation, fire_at, prompt)) in wakeups {
            self.arm_wakeup_timer(&id, generation, fire_at, prompt);
        }
    }
}

/// Outcome of a restore. `notes` explain any place or binding adjustment.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Restored {
    pub sessions: Vec<String>,
    pub folders: Vec<String>,
    pub notes: Vec<String>,
}

/// Holds folder-purge claims until the database commit + announcement complete.
pub struct FolderDraftPurgeGuard {
    hub: std::sync::Weak<super::HubInner>,
    folder_ids: Vec<String>,
}

impl Drop for FolderDraftPurgeGuard {
    fn drop(&mut self) {
        if self.folder_ids.is_empty() {
            return;
        }
        if let Some(inner) = self.hub.upgrade() {
            let mut purging = inner.purging_draft_folders.lock();
            for id in &self.folder_ids {
                if let Some(count) = purging.get_mut(id) {
                    if *count <= 1 {
                        purging.remove(id);
                    } else {
                        *count -= 1;
                    }
                }
            }
        }
    }
}

/// RAII fence rejecting concurrent folder mutations (`"folders"` sync,
/// `trash_items`, `restore_items`, `purge_trashed_folders`) while a
/// single-transaction folder-only Trash or Undo runs across SQL and Hub.
pub struct FolderTxGuard {
    hub: std::sync::Weak<super::HubInner>,
}

impl Drop for FolderTxGuard {
    fn drop(&mut self) {
        if let Some(inner) = self.hub.upgrade() {
            *inner.folder_tx_in_flight.lock() = false;
        }
    }
}

impl Session {
    fn trash_state(&self) -> trash::State {
        trash::State {
            moving: self.trash_pending,
            trashed: self.meta.trashed_at_ms.map(|at_ms| trash::Trashed {
                at_ms,
                with: self.meta.trashed_with.clone(),
            }),
            closing: self.meta.closing,
        }
    }

    /// Decide `command` and install the result; a refusal changes nothing.
    pub(in crate::core) fn settle_trash(
        &mut self,
        command: Command,
    ) -> Result<Vec<Event>, Refusal> {
        let decided = trash::Trash::decide(&self.trash_state(), command, rule_now())?;
        self.install_trash(decided.state);
        Ok(decided.events)
    }

    fn install_trash(&mut self, state: trash::State) {
        let trash::State {
            moving,
            trashed,
            closing,
        } = state;
        self.trash_pending = moving;
        (self.meta.trashed_at_ms, self.meta.trashed_with) =
            trashed.map_or((None, None), |trashed| (Some(trashed.at_ms), trashed.with));
        self.meta.trash_kept &= self.meta.trashed_at_ms.is_some();
        self.meta.closing = closing;
    }
}

fn trash_row(meta: &SessionMeta) -> trash::Row<'_> {
    trash::Row {
        id: &meta.id,
        owner: meta.owner_user_id.as_deref(),
        trashed_at_ms: meta.trashed_at_ms,
        with: meta.trashed_with.as_deref(),
    }
}

/// Expand only explicitly selected sessions, not sessions selected by a
/// folder (that operation has its own keep/move and Undo contract).
fn trash_targets(
    sessions: &HashMap<String, Session>,
    folders: &crate::session_folders::SessionFolders,
    actor: &FolderActor,
    selected: &[String],
    trashed_folders: &[String],
    memberships: &[(String, String)],
) -> Result<Vec<(String, Option<String>)>, String> {
    let mut ids = selected.to_vec();
    for id in selected {
        if !sessions.contains_key(id) {
            return Err("Session no longer exists".into());
        }
    }
    ids.extend(memberships.iter().map(|(id, _)| id.clone()));
    if !trashed_folders.is_empty() {
        ids.extend(
            sessions
                .values()
                .filter(|session| {
                    let meta = &session.meta;
                    !meta.is_orchestrated_child()
                        && !meta
                            .execution_binding
                            .as_ref()
                            .is_some_and(|binding| binding.managed().is_some())
                        && folders
                            .display_folder(
                                actor,
                                &meta.id,
                                super::session_continuation::sidebar_project(meta),
                            )
                            .is_some_and(|folder| trashed_folders.contains(&folder))
                })
                .map(|session| session.meta.id.clone()),
        );
    }
    let mut seen = HashSet::new();
    Ok(ids
        .into_iter()
        .filter_map(|id| {
            let meta = &sessions[&id].meta;
            (meta.trashed_at_ms.is_none() && seen.insert(id.clone())).then(|| {
                let folder = folders.display_folder(
                    actor,
                    &id,
                    super::session_continuation::sidebar_project(meta),
                );
                (id, folder)
            })
        })
        .collect())
}

/// Members of an original cascade, not a fresh walk of mutable presentation
/// edges. A separately restored/re-trashed child has no such membership.
fn cascade_members<'a>(
    sessions: &'a HashMap<String, Session>,
    root: &'a SessionMeta,
) -> impl Iterator<Item = &'a SessionMeta> {
    sessions
        .values()
        .map(|session| &session.meta)
        .filter(move |meta| trash_row(meta).went_with(&trash_row(root)))
}

fn expand_restored_sessions(
    sessions: &HashMap<String, Session>,
    targets: &mut Vec<String>,
    admit: &impl Fn(&SessionMeta) -> Result<(), String>,
) -> Result<(), String> {
    let selected: HashSet<_> = targets.iter().map(String::as_str).collect();
    // The initial roots are either explicitly selected or coming back with
    // a restored folder. A member points directly at its original batch root.
    let mut additional = Vec::new();
    for member in sessions.values().map(|session| &session.meta) {
        if let Some(root) = member.trashed_with.as_deref()
            && selected.contains(root)
            && !selected.contains(member.id.as_str())
            && trash_row(member).went_with(&trash_row(&sessions[root].meta))
        {
            admit(member)?;
            additional.push(member.id.clone());
        }
    }
    targets.extend(additional);
    Ok(())
}

/// What is refused until the next start, and why.
#[derive(Default)]
pub(super) struct UntilRestart {
    /// Every change of a folder: nobody knows the folders.
    folders: std::sync::OnceLock<std::sync::Arc<str>>,
    /// Every new order of the sidebar: nobody knows the old one.
    orders: std::sync::OnceLock<std::sync::Arc<str>>,
    /// Every permanent deletion of a session in the Trash.
    trash: std::sync::OnceLock<std::sync::Arc<str>>,
}

impl Hub {
    /// Whether the session is in Trash. Unknown sessions are not.
    #[must_use]
    pub fn session_is_trashed(&self, session_id: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get(session_id)
            .is_some_and(|session| session.trash_state().refuses_work())
    }

    /// What the actor of the session has to go by in this turn. The Hub keeps the
    /// marks, whoever has the queue. None: there is no such session here.
    #[must_use]
    pub fn trash_facts(&self, session_id: &str) -> Option<trash::State> {
        let sessions = self.inner.sessions.lock();
        sessions.get(session_id).map(Session::trash_state)
    }

    /// Close the last ingress race: a caller may have passed the server's
    /// Trash admission right before we reserved the row. Its new explicit
    /// mutation must not land behind the SQL check for unused child work.
    /// Call while holding the session lock, before accepting the mutation.
    pub(super) fn reject_reserved_trash_mutation(
        &self,
        session: &super::Session,
        cmid: Option<&str>,
    ) -> bool {
        if !session.trash_state().refuses_work() {
            return false;
        }
        if let Some(cmid) = cmid {
            self.command_result(
                &session.meta.id,
                cmid,
                super::CommandOutcome::Rejected,
                TRASHED_SESSION_REFUSAL,
            );
        }
        self.broadcast_error(
            Some(session.meta.id.clone()),
            TRASHED_SESSION_REFUSAL.into(),
        );
        true
    }

    /// Move sessions and folders to Trash at `now_ms`, atomically. A folder
    /// takes every live folder below it and every session filed anywhere in
    /// it, each pinned to its current folder so the structure survives a later
    /// project rebinding. An explicitly selected session also carries its
    /// ordinary sidebar descendants, using the live Replace-parent projection.
    /// Nothing changes when any affected session cannot stop now; the error
    /// names the first one.
    ///
    /// # Errors
    /// An unknown, foreign or already trashed item, or a session that is
    /// working, closing or a non-crashed system session.
    pub fn trash_items(
        &self,
        actor: &FolderActor,
        folder_ids: &[String],
        session_ids: &[String],
        now_ms: i64,
    ) -> Result<Trashed, String> {
        let reservation = self.reserve_trash_items(actor, folder_ids, session_ids, now_ms)?;
        Ok(self.commit_reserved_trash(reservation, false))
    }

    fn trash_standing(&self, session: &Session) -> trash::Standing {
        let meta = &session.meta;
        trash::Standing {
            status: rule_status(meta.status),
            changing: self.execution_changing(&meta.id)
                || session.clear_pending
                || (self.inner.notice_claims.lock())
                    .in_flight_pending_commits
                    .contains_key(&meta.id),
            orchestrated: meta.is_orchestrated_child(),
            system: meta.system,
            in_flight: self.waiting(session).in_flight,
            background: meta.background_tasks > 0,
        }
    }

    pub fn reserve_trash_items(
        &self,
        actor: &FolderActor,
        folder_ids: &[String],
        session_ids: &[String],
        now_ms: i64,
    ) -> Result<PendingTrash, String> {
        self.reserve_trash_items_inner(actor, folder_ids, session_ids, now_ms, None, true)
    }

    /// Internal retirement is intentionally not a user cascade: a source's
    /// children follow the live continuation instead of entering Trash.
    pub fn reserve_retirement_trash(
        &self,
        actor: &FolderActor,
        session_id: &str,
        now_ms: i64,
    ) -> Result<PendingTrash, String> {
        self.reserve_trash_items_inner(actor, &[], &[session_id.to_owned()], now_ms, None, false)
    }

    /// Same reversible Trash transaction, with stricter automatic admission.
    /// The failure observation's sequence fences a concurrent retry, even
    /// one that already crashed again while this cleanup was awaiting I/O.
    pub fn reserve_startup_failure_trash(
        &self,
        actor: &FolderActor,
        session_id: &str,
        next_seq: u64,
        now_ms: i64,
    ) -> Result<PendingTrash, String> {
        self.reserve_trash_items_inner(
            actor,
            &[],
            &[session_id.to_owned()],
            now_ms,
            Some(next_seq),
            false,
        )
    }

    fn reserve_trash_items_inner(
        &self,
        actor: &FolderActor,
        folder_ids: &[String],
        session_ids: &[String],
        now_ms: i64,
        startup_failure_seq: Option<u64>,
        cascade: bool,
    ) -> Result<PendingTrash, String> {
        let _guard = self.inner.sync_apply_gate.lock();
        let fence = self.begin_folder_tx()?;
        let (result, pins, folders_by_owner, candidate, startup_failure, memberships) = {
            let mut sessions = self.inner.sessions.lock();
            let folders = self.inner.folders.lock();
            let mut candidate = folders.clone();
            let (trashed_folders, owners) = candidate.trash(actor, folder_ids, now_ms)?;
            let memberships = if cascade {
                sidebar_trash_members(&sessions, &folders, session_ids)
            } else {
                Vec::new()
            };
            let targets = trash_targets(
                &sessions,
                &folders,
                actor,
                session_ids,
                &trashed_folders,
                &memberships,
            )?;
            let mut startup_failure = None;
            let mut reserved = Vec::with_capacity(targets.len());
            for (id, _) in &targets {
                let session = &sessions[id];
                if !actor.sees_all && session.meta.owner_user_id != actor.user_id {
                    return Err("not allowed to change this session".into());
                }
                let standing = self.trash_standing(session);
                let reserve = Command::Reserve { standing };
                let decided = trash::Trash::decide(&session.trash_state(), reserve, rule_now());
                let reason = match decided {
                    Ok(outcome) => {
                        reserved.push((id.clone(), outcome.state));
                        None
                    }
                    Err(refusal) => Some(refusal),
                };
                if let Some(reason) = reason {
                    if reason == Refusal::Changing {
                        return Err("A session mutation is in progress; retry Trash".into());
                    }
                    let label = if memberships.iter().any(|(child, _)| child == id) {
                        "Sub-session "
                    } else {
                        ""
                    };
                    return Err(format!("{label}\"{}\" {reason}", session.meta.title));
                }
                if let Some(next_seq) = startup_failure_seq {
                    if self.has_startup_prompt(session)
                        || session.next_seq != next_seq
                        || !self.can_auto_trash_startup_failure(session)
                        || !self.startup_cleanup_is_current(session, next_seq)
                        || self
                            .inner
                            .notice_claims
                            .lock()
                            .in_flight_pending_commits
                            .contains_key(id)
                    {
                        return Err("Child no longer qualifies for failed-launch cleanup".into());
                    }
                    startup_failure = Some(crate::store::StartupFailureTrashCheck::new(
                        next_seq,
                        &session.queue,
                    ));
                }
            }
            // Only now, when every one of them can go.
            for (id, state) in reserved {
                if let Some(session) = sessions.get_mut(&id) {
                    session.install_trash(state);
                }
            }
            // Only filed sessions are pinned: an unfiled one keeps following
            // its project binding after restore.
            let filed: Vec<_> = targets
                .iter()
                .filter(|(_, folder)| folder.is_some())
                .cloned()
                .collect();
            let pins = candidate.pin(&filed);
            let folders_by_owner: Vec<_> = owners
                .iter()
                .map(|owner| (owner.clone(), candidate.folders_of(owner.as_deref())))
                .collect();
            (
                Trashed {
                    sessions: targets.into_iter().map(|(id, _)| id).collect(),
                    folders: trashed_folders,
                },
                pins,
                folders_by_owner,
                candidate,
                startup_failure,
                memberships,
            )
        };
        Ok(PendingTrash {
            result,
            pins,
            cascade: memberships,
            startup_failure,
            folders_by_owner,
            candidate: Some(candidate),
            now_ms,
            fence,
        })
    }

    pub fn commit_reserved_trash(&self, mut pending: PendingTrash, durable: bool) -> Trashed {
        let _guard = self.inner.sync_apply_gate.lock();
        {
            let mut sessions = self.inner.sessions.lock();
            let before = sidebar_roots(&sessions);
            {
                let mut settings = self.inner.settings.lock();
                let memberships: HashMap<_, _> = pending
                    .cascade
                    .iter()
                    .map(|(id, root)| (id.as_str(), root))
                    .collect();
                for id in &pending.result.sessions {
                    if let Some(session) = sessions.get_mut(id) {
                        let _committed = session.settle_trash(Command::Commit {
                            at_ms: pending.now_ms,
                            with: memberships.get(id.as_str()).map(|root| (*root).clone()),
                        });
                        let key = format!("{}{id}", settings_keys::SESSION_TRASHED_WITH_PREFIX);
                        if let Some(root) = &session.meta.trashed_with {
                            settings.insert(
                                key,
                                serde_json::json!({"root": root, "trashed_at_ms": pending.now_ms}),
                            );
                        } else {
                            settings.remove(&key);
                        }
                    }
                }
            }
            *self.inner.folders.lock() = pending
                .candidate
                .take()
                .expect("one committed Trash projection");
            self.reproject_sidebar_parents(&mut sessions, before, None);
        }
        // An actor that has seen it in the Trash knows a restore when it sees one.
        for id in &pending.result.sessions {
            self.tell_actor(
                id,
                crate::matrix_session_rules::session::Command::KeepMissed,
            );
        }
        if durable {
            self.broadcast_trash(&pending.result.sessions);
        } else {
            self.persist_trash(
                &pending.result.sessions,
                Some(pending.now_ms),
                std::mem::take(&mut pending.pins),
                std::mem::take(&mut pending.folders_by_owner),
                std::mem::take(&mut pending.cascade),
            );
        }
        std::mem::take(&mut pending.result)
    }

    /// Restore sessions and folders from Trash. A folder brings back
    /// everything below it; a session restores the remaining members of its
    /// original cascade. Restoring an individual member drops its membership.
    /// A session whose folder is gone or still in Trash returns to the nearest
    /// live ancestor, or the top level.
    ///
    /// # Errors
    /// An unknown, foreign or live item.
    pub fn restore_items(
        &self,
        actor: &FolderActor,
        folder_ids: &[String],
        session_ids: &[String],
    ) -> Result<Restored, String> {
        self.restore_items_checked(actor, folder_ids, session_ids, |_| Ok(()))
    }

    pub fn restore_items_checked(
        &self,
        actor: &FolderActor,
        folder_ids: &[String],
        session_ids: &[String],
        admit: impl Fn(&SessionMeta) -> Result<(), String>,
    ) -> Result<Restored, String> {
        let _guard = self.inner.sync_apply_gate.lock();
        let (restored, pins, folders_by_owner, timers) = {
            let mut sessions = self.inner.sessions.lock();
            let mut folders = self.inner.folders.lock();
            let mut candidate = folders.clone();
            if *self.inner.folder_tx_in_flight.lock() {
                return Err("Another folder Trash operation is in progress; try again".into());
            }
            let (restored_folders, owners, mut notes) = candidate.restore(actor, folder_ids)?;
            {
                let purging = self.inner.purging_draft_folders.lock();
                if restored_folders.iter().any(|id| purging.contains_key(id)) {
                    return Err("Folder is being deleted permanently; try again".into());
                }
            }
            let mut targets: Vec<String> = Vec::new();
            for id in session_ids {
                let session = sessions.get(id).ok_or("Session no longer exists")?;
                if session.meta.trashed_at_ms.is_none() {
                    return Err(format!("\"{}\" is not in Trash", session.meta.title));
                }
                targets.push(id.clone());
            }
            for (id, session) in sessions.iter() {
                if session.meta.trashed_at_ms.is_some()
                    && !targets.contains(id)
                    && candidate
                        .placement_of(id)
                        .is_some_and(|folder| restored_folders.iter().any(|r| r == folder))
                {
                    targets.push(id.clone());
                }
            }
            expand_restored_sessions(&sessions, &mut targets, &admit)?;
            // Every target, chosen or carried by its folder, must belong to
            // the actor, and none may already be on its way to deletion: a
            // restore must never report success for a session about to vanish.
            for id in &targets {
                let meta = &sessions[id].meta;
                if !actor.sees_all && meta.owner_user_id != actor.user_id {
                    return Err("not allowed to change this session".into());
                }
                let state = sessions[id].trash_state();
                if trash::Trash::decide(&state, Command::Restore, rule_now()).is_err() {
                    return Err(format!("\"{}\" is being deleted permanently", meta.title));
                }
            }
            let mut pins = Vec::new();
            for id in &targets {
                let placed = candidate.placement_of(id).map(str::to_owned);
                if let Some(folder) = placed.filter(|folder| !folder.is_empty())
                    && candidate.nearest_live(Some(&folder)).as_deref() != Some(folder.as_str())
                {
                    let target = candidate.nearest_live(Some(&folder));
                    pins.push((id.clone(), target));
                }
            }
            let moved = pins.len();
            let pins = candidate.pin(&pins);
            if moved > 0 && folder_ids.is_empty() && targets.len() == 1 {
                notes.push("Its folder is not available, so it was restored to the nearest available folder.".into());
            } else if moved > 0 {
                notes.push(format!(
                    "{moved} sessions were restored to the nearest available folder."
                ));
            }
            let before = sidebar_roots(&sessions);
            {
                let mut settings = self.inner.settings.lock();
                for id in &targets {
                    for prefix in [
                        settings_keys::SESSION_TRASHED_WITH_PREFIX,
                        settings_keys::SESSION_TRASH_KEPT_PREFIX,
                    ] {
                        settings.remove(&format!("{prefix}{id}"));
                    }
                    let session = sessions.get_mut(id).expect("locked session");
                    let _restored = session.settle_trash(Command::Restore);
                }
            }
            let mut timers = Vec::with_capacity(targets.len());
            for id in &targets {
                let session = sessions.get_mut(id).expect("locked session");
                self.suppress_restored_startup_cleanup(session);
                timers.push((id.clone(), self.settle_restored(session)));
            }
            *folders = candidate;
            self.reproject_sidebar_parents(&mut sessions, before, None);
            let folders_by_owner: Vec<(FolderOwner, _)> = owners
                .iter()
                .map(|owner| (owner.clone(), folders.folders_of(owner.as_deref())))
                .collect();
            (
                Restored {
                    sessions: targets,
                    folders: restored_folders,
                    notes,
                },
                pins,
                folders_by_owner,
                timers,
            )
        };
        // Sessions leave Trash in storage before their folders do: a crash in
        // between must never leave a restored folder holding sessions that
        // retention would still delete.
        self.persist_trash(&restored.sessions, None, pins, folders_by_owner, Vec::new());
        for (id, timers) in timers {
            self.settle_timers(&id, timers);
            // Its actor has the timers, and one may still wait its turn.
            self.tell_actor(
                &id,
                crate::matrix_session_rules::session::Command::KeepMissed,
            );
        }
        Ok(restored)
    }

    /// Permanently remove trashed folders that hold no session any more.
    /// Sessions are deleted first through their own lifecycle; a folder whose
    /// session deletion is still pending stays for the next attempt.
    pub fn purge_trashed_folders(&self, actor: &FolderActor, folder_ids: &[String]) -> Vec<String> {
        self.purge_folders(actor, folder_ids, None, false)
    }

    /// A subtree can contain an older Trash entry with its own origin and deadline.
    /// Treat every ineligible descendant as occupied throughout the purge.
    pub fn expire_trashed_folders(&self, expected: &[(String, i64)]) -> Vec<String> {
        self.purge_folders(&FolderActor::local(), &[], Some(expected), true)
    }

    fn purge_folders(
        &self,
        actor: &FolderActor,
        folder_ids: &[String],
        expected: Option<&[(String, i64)]>,
        retention: bool,
    ) -> Vec<String> {
        let _guard = self.inner.sync_apply_gate.lock();
        if *self.inner.folder_tx_in_flight.lock() {
            return Vec::new();
        }
        let (removed, folders_by_owner) = {
            let sessions = self.inner.sessions.lock();
            let mut folders = self.inner.folders.lock();
            let mut occupied: HashSet<String> = sessions
                .keys()
                .filter_map(|id| folders.placement_of(id).map(str::to_owned))
                .collect();
            // In the order of the request, which is the order of the answer.
            let eligible: Vec<String>;
            let targets = if let Some(expected) = expected {
                let trashed = folders.trashed();
                let same = |folder: &SessionFolder, (id, at): &(String, i64)| {
                    *id == folder.id && Some(*at) == folder.trashed_at_ms
                };
                eligible = (expected.iter())
                    .filter(|wanted| trashed.iter().any(|folder| same(folder, wanted)))
                    .map(|(id, _)| id.clone())
                    .collect();
                if retention {
                    let others = (trashed.into_iter())
                        .filter(|folder| !expected.iter().any(|wanted| same(folder, wanted)));
                    occupied.extend(others.map(|folder| folder.id));
                }
                &eligible[..]
            } else {
                folder_ids
            };
            let (removed, owners) = folders.purge(actor, targets, &occupied);
            let folders_by_owner: Vec<_> = owners
                .iter()
                .map(|owner| (owner.clone(), folders.folders_of(owner.as_deref())))
                .collect();
            (removed, folders_by_owner)
        };
        if !removed.is_empty() {
            self.persist_trash(&[], None, Vec::new(), folders_by_owner, Vec::new());
        }
        removed
    }

    /// Admit a permanent deletion of trashed folders for `actor`.
    pub fn check_trashed_folders(
        &self,
        actor: &FolderActor,
        folder_ids: &[String],
    ) -> Result<(), String> {
        self.inner.folders.lock().check_trashed(actor, folder_ids)
    }

    /// Snapshot the remaining members of a session's original Trash cascade
    /// for preflight. Deletion claims them again under the session lock.
    pub fn trashed_cascade_members(&self, session_id: &str) -> Vec<SessionMeta> {
        let sessions = self.inner.sessions.lock();
        sessions
            .get(session_id)
            .filter(|root| root.meta.trashed_at_ms.is_some())
            .map(|root| cascade_members(&sessions, &root.meta).cloned().collect())
            .unwrap_or_default()
    }

    /// Claim a trashed session and its still-trashed batch under the same
    /// lock, so restore (including independent child restore) cannot race
    /// deletion. Already closing members have their own deletion underway.
    /// Children come first and the root last.
    pub fn claim_trash_deletion_batch(
        &self,
        session_id: &str,
        expected_trashed_at_ms: Option<i64>,
        admit: impl Fn(&SessionMeta) -> Result<(), String>,
    ) -> Result<Vec<String>, String> {
        let mut sessions = self.inner.sessions.lock();
        let claim = Command::ClaimDeletion {
            seen: expected_trashed_at_ms,
        };
        let Some(root) = sessions.get(session_id).filter(|session| {
            trash::Trash::decide(&session.trash_state(), claim.clone(), rule_now()).is_ok()
        }) else {
            return Ok(Vec::new());
        };
        self.trash_deletion_allowed(&root.meta)?;
        let mut targets = Vec::new();
        for member in cascade_members(&sessions, &root.meta) {
            if !member.closing {
                admit(member)?;
                targets.push(member.id.clone());
            }
        }
        targets.sort_unstable();
        targets.push(session_id.to_owned());
        let before = sidebar_roots(&sessions);
        for id in &targets {
            let session = sessions.get_mut(id).expect("locked session");
            let _claimed = session.settle_trash(claim.clone());
        }
        self.reproject_sidebar_parents(&mut sessions, before, None);
        for id in &targets {
            self.broadcast_session_locked(&sessions, id);
        }
        Ok(targets)
    }

    /// The Trash marks of the sessions could not be compared with the library.
    /// Until the next start none of them leads to a deletion.
    pub fn refuse_trash_deletion(&self, reason: std::sync::Arc<str>) {
        let _ = self.inner.until_restart.trash.set(reason);
    }

    fn trash_deletion_allowed(&self, meta: &SessionMeta) -> Result<(), String> {
        if let Some(reason) = self.inner.until_restart.trash.get() {
            return Err(format!(
                "Sessions in Trash cannot be deleted permanently until Matrix has restarted \
                 and checked them: {reason}"
            ));
        }
        if meta.trash_kept {
            return Err(format!(
                "\"{}\" cannot be deleted permanently yet: after a backup was restored, only \
                 one copy had it in Trash. Restore it first, then delete it.",
                meta.title
            ));
        }
        Ok(())
    }

    /// Why this session of the Trash may not be deleted permanently now.
    pub fn check_trash_deletion(&self, session_id: &str) -> Result<(), String> {
        let sessions = self.inner.sessions.lock();
        sessions
            .get(session_id)
            .map_or(Ok(()), |session| self.trash_deletion_allowed(&session.meta))
    }

    pub fn claim_trash_deletion(
        &self,
        session_id: &str,
        expected_trashed_at_ms: Option<i64>,
    ) -> bool {
        self.claim_trash_deletion_batch(session_id, expected_trashed_at_ms, |_| Ok(()))
            .is_ok_and(|claimed| !claimed.is_empty())
    }

    /// A session's explicit folder placement, if it is filed in a folder.
    pub fn session_folder_placement(&self, session_id: &str) -> Option<String> {
        self.inner
            .folders
            .lock()
            .placement_of(session_id)
            .filter(|folder| !folder.is_empty())
            .map(str::to_owned)
    }

    /// RAII claim preventing concurrent `restore_items` from restoring any
    /// trashed folder whose drafts are currently being permanently purged.
    pub fn claim_folder_draft_purge(
        &self,
        owner: &str,
        expected: &[(String, i64)],
    ) -> Result<FolderDraftPurgeGuard, String> {
        if expected.is_empty() {
            return Ok(FolderDraftPurgeGuard {
                hub: std::sync::Arc::downgrade(&self.inner),
                folder_ids: Vec::new(),
            });
        }
        let _guard = self.inner.sync_apply_gate.lock();
        let folders = self.inner.folders.lock();
        let mut claimed = Vec::with_capacity(expected.len());
        for (folder_id, expected_ts) in expected {
            let Some(folder) = folders.trashed().into_iter().find(|f| f.id == *folder_id) else {
                return Err("Folder is no longer in Trash; refresh and try again".into());
            };
            if folder
                .owner_user_id
                .as_deref()
                .is_some_and(|folder_owner| folder_owner != owner)
            {
                return Err("Not allowed to delete drafts in this folder".into());
            }
            if folder.trashed_at_ms != Some(*expected_ts) {
                return Err("Folder changed since Trash was opened; refresh and try again".into());
            }
            if !claimed.contains(folder_id) {
                claimed.push(folder_id.clone());
            }
        }
        let mut purging = self.inner.purging_draft_folders.lock();
        for id in &claimed {
            *purging.entry(id.clone()).or_insert(0) += 1;
        }
        Ok(FolderDraftPurgeGuard {
            hub: std::sync::Arc::downgrade(&self.inner),
            folder_ids: claimed,
        })
    }

    /// Per-key async serialization lock for session-draft transfers and restores.
    #[must_use]
    pub fn draft_transfer_lock(&self, key: &str) -> std::sync::Arc<tokio::sync::Mutex<()>> {
        self.inner
            .draft_transfer_locks
            .lock()
            .entry(key.to_owned())
            .or_insert_with(|| std::sync::Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    /// Install the fence and enqueue the drain under the same gate as a
    /// normal folder write. Never hold the synchronous gate over an await.
    pub async fn ordered_folder_change(&self) -> Result<impl Send + use<>, String> {
        let order = self.folder_tx_lock().lock_owned().await;
        let (fence, drain) = {
            let _gate = self.inner.sync_apply_gate.lock();
            (self.begin_folder_tx()?, self.store_barrier_for::<&str>(&[]))
        };
        match drain {
            Some(ack) => {
                if !matches!(ack.await, Ok(Ok(true))) {
                    return Err("unavailable".into());
                }
            }
            None if self.has_store_writer() => return Err("unavailable".into()),
            None => {}
        }
        Ok((fence, order))
    }

    /// Preserve live session placements while publishing the committed defaults.
    pub fn publish_agent_folders(&self, folders: Vec<crate::session_folders::SessionFolder>) {
        let _gate = self.inner.sync_apply_gate.lock();
        self.inner.folders.lock().set_folders(folders);
        self.sync_broadcast("folders", Vec::new());
    }

    pub fn folder_tx_lock(&self) -> std::sync::Arc<tokio::sync::Mutex<()>> {
        self.inner.folder_tx_lock.clone()
    }

    /// The stored folders cannot be read, so the empty tree here is not true.
    /// Every change of a folder, a place or the Trash is refused until the next
    /// start: it would overwrite them, or wait in the write queue for ever.
    pub fn lose_folders(&self, reason: std::sync::Arc<str>) {
        let _ = self.inner.until_restart.folders.set(reason);
    }

    pub(super) fn ensure_folders_known(&self) -> Result<(), String> {
        match self.inner.until_restart.folders.get() {
            Some(reason) => Err(format!("Folders are unavailable: {reason}")),
            None => Ok(()),
        }
    }

    /// The sidebar shows its default order. A new one could not be stored, and would
    /// be gone after a reload.
    pub fn lose_orders(&self, reason: std::sync::Arc<str>) {
        let _ = self.inner.until_restart.orders.set(reason);
    }

    #[must_use]
    pub fn orders_are_lost(&self) -> bool {
        self.inner.until_restart.orders.get().is_some()
    }

    pub(super) fn ensure_orders_known(&self) -> Result<(), String> {
        match self.inner.until_restart.orders.get() {
            Some(reason) => Err(format!(
                "The sidebar order was not saved, because it cannot be read now: {reason}"
            )),
            None => Ok(()),
        }
    }

    /// What the sidebar has to say in place of an empty list.
    pub(super) fn sidebar_unavailable(&self) -> serde_json::Value {
        serde_json::json!({
            "folders": self.inner.until_restart.folders.get().is_some(),
            "order": self.orders_are_lost(),
        })
    }

    /// Install the Hub-wide folder-transaction fence before draining the store
    /// barrier and running a single-transaction folder-only Trash or Undo.
    pub fn begin_folder_tx(&self) -> Result<FolderTxGuard, String> {
        self.ensure_folders_known()?;
        let mut active = self.inner.folder_tx_in_flight.lock();
        if *active {
            return Err("Another folder Trash operation is in progress; try again".into());
        }
        *active = true;
        Ok(FolderTxGuard {
            hub: std::sync::Arc::downgrade(&self.inner),
        })
    }

    #[must_use]
    pub fn folder_is_trashing_only(&self, _folder_id: &str) -> bool {
        *self.inner.folder_tx_in_flight.lock()
    }

    /// Preview a folder-only Trash move without mutating Hub memory: resolves
    /// both explicit AND implicit project-bound sessions inside `folder_id`
    /// (R3-20), checks ownership of every affected folder/session, and gathers
    /// every affected owner's folder list for ONE atomic SQL commit (R3-6, R3-21).
    #[allow(clippy::type_complexity)]
    pub fn preview_trash_folder_only(
        &self,
        actor: &FolderActor,
        folder_id: &str,
        now_ms: i64,
    ) -> Result<
        (
            crate::session_folders::SessionFolders,
            crate::session_folders::TrashFolderOnlyDelta,
            Vec<(FolderOwner, Vec<crate::session_folders::SessionFolder>)>,
        ),
        String,
    > {
        let _guard = self.inner.sync_apply_gate.lock();
        let sessions = self.inner.sessions.lock();
        let folders = self.inner.folders.lock();
        if self
            .inner
            .purging_draft_folders
            .lock()
            .contains_key(folder_id)
        {
            return Err("Folder is being deleted permanently; try again".into());
        }
        let implicit_sessions: Vec<String> = sessions
            .values()
            .filter(|s| !s.meta.closing && s.meta.trashed_at_ms.is_none() && !s.meta.system)
            .filter(|s| {
                let s_actor = FolderActor {
                    user_id: s.meta.owner_user_id.clone(),
                    sees_all: s.meta.owner_user_id.is_none(),
                };
                folders
                    .display_folder(
                        &s_actor,
                        &s.meta.id,
                        super::session_continuation::sidebar_project(&s.meta),
                    )
                    .as_deref()
                    == Some(folder_id)
            })
            .map(|s| s.meta.id.clone())
            .collect();
        let mut candidate = folders.clone();
        let delta =
            candidate.trash_folder_only(actor, folder_id, now_ms, &implicit_sessions, |sid| {
                let Some(session) = sessions.get(sid) else {
                    return Ok(());
                };
                if !actor.sees_all && session.meta.owner_user_id != actor.user_id {
                    return Err("Not allowed to move another user's session in this folder".into());
                }
                Ok(())
            })?;
        let folders_by_owner: Vec<_> = delta
            .affected_owners
            .iter()
            .map(|owner| (owner.clone(), candidate.folders_of(owner.as_deref())))
            .collect();
        Ok((candidate, delta, folders_by_owner))
    }

    /// Preview undoing a server-recorded folder-only Trash receipt without
    /// mutating Hub memory (R3-6, R3-7, R3-20, R3-21).
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    pub fn preview_undo_trash_folder_only(
        &self,
        actor: &FolderActor,
        folder_id: &str,
        expected_trashed_at_ms: i64,
        destination: Option<&str>,
        previous_project: Option<&str>,
        moved_folders: &[String],
        moved_sessions: &[crate::session_folders::MovedSessionDelta],
    ) -> Result<
        (
            crate::session_folders::SessionFolders,
            Vec<(FolderOwner, Vec<crate::session_folders::SessionFolder>)>,
            Vec<(String, Option<String>)>,
        ),
        String,
    > {
        let _guard = self.inner.sync_apply_gate.lock();
        let sessions = self.inner.sessions.lock();
        let folders = self.inner.folders.lock();
        if self
            .inner
            .purging_draft_folders
            .lock()
            .contains_key(folder_id)
        {
            return Err("Folder is being deleted permanently; try again".into());
        }
        let mut candidate = folders.clone();
        let (affected_owners, pins) = candidate.undo_trash_folder_only(
            actor,
            folder_id,
            expected_trashed_at_ms,
            destination,
            previous_project,
            moved_folders,
            moved_sessions,
            |sid| {
                let Some(session) = sessions.get(sid) else {
                    return Err("Session no longer exists".into());
                };
                if session.meta.closing || session.meta.trashed_at_ms.is_some() {
                    return Err("Session is unavailable".into());
                }
                if !actor.sees_all && session.meta.owner_user_id != actor.user_id {
                    return Err("Not allowed to move this session".into());
                }
                Ok(())
            },
        )?;
        let folders_by_owner: Vec<_> = affected_owners
            .into_iter()
            .map(|owner| {
                let list = candidate.folders_of(owner.as_deref());
                (owner, list)
            })
            .collect();
        Ok((candidate, folders_by_owner, pins))
    }

    /// Install an already-SQL-committed folder snapshot into Hub memory and
    /// broadcast `"folders"` (called ONLY after the atomic SQL tx commits).
    pub fn commit_folder_tx(&self, committed: crate::session_folders::SessionFolders) {
        let _guard = self.inner.sync_apply_gate.lock();
        *self.inner.folders.lock() = committed;
        self.sync_broadcast("folders", Vec::new());
    }

    /// Purge only folders whose current `trashed_at_ms` still matches the
    /// exact timestamp the caller confirmed (R3-13).
    pub fn purge_trashed_folders_guarded(
        &self,
        actor: &FolderActor,
        expected: &[(String, i64)],
    ) -> Vec<String> {
        self.purge_folders(actor, &[], Some(expected), false)
    }

    /// Adopt a newly DB-inserted imported legacy Draft folder into Hub memory
    /// and broadcast `"folders"` (called only on fresh deleted->live commits).
    pub fn adopt_imported_draft_folder(&self, folder: crate::session_folders::SessionFolder) {
        let _guard = self.inner.sync_apply_gate.lock();
        let changed = self.inner.folders.lock().adopt_imported_live(folder);
        if changed {
            let value = self.inner.folders.lock().value();
            self.sync_emit("folders", value, Vec::new());
        }
    }

    pub fn announce_draft_purged(&self, owner: &str, purged: &[(String, i64)]) {
        if purged.is_empty() {
            return;
        }
        let mut payload = serde_json::Map::new();
        {
            let mut announcements = self.inner.draft_announcements.lock();
            let documents = announcements.entry(owner.to_owned()).or_default();
            for (id, revision) in purged {
                let newer = documents
                    .get(id)
                    .and_then(|previous| previous.get("revision"))
                    .and_then(serde_json::Value::as_i64)
                    .is_none_or(|previous| *revision > previous);
                if !newer {
                    continue;
                }
                let entry = serde_json::json!({
                    "id": id,
                    "purged": true,
                    "revision": revision,
                });
                documents.insert(id.clone(), entry.clone());
                payload.insert(id.clone(), entry);
            }
        }
        if payload.is_empty() {
            return;
        }
        self.sync_emit(
            "drafts",
            serde_json::json!({ owner: serde_json::Value::Object(payload) }),
            Vec::new(),
        );
    }

    /// Every trashed session (id, owner, trashed-at ms) and trashed folder,
    /// for the retention sweep.
    pub fn trash_contents(
        &self,
    ) -> (
        Vec<TrashedSession>,
        Vec<crate::session_folders::SessionFolder>,
    ) {
        let sessions = self
            .inner
            .sessions
            .lock()
            .values()
            .filter_map(|session| {
                session.meta.trashed_at_ms.map(|at| {
                    (
                        session.meta.id.clone(),
                        session.meta.owner_user_id.clone(),
                        at,
                    )
                })
            })
            .collect();
        (sessions, self.inner.folders.lock().trashed())
    }

    fn persist_trash(
        &self,
        sessions: &[String],
        trashed_at_ms: Option<i64>,
        pins: Vec<(String, Option<String>)>,
        folders_by_owner: Vec<(FolderOwner, Vec<crate::session_folders::SessionFolder>)>,
        cascade: Vec<(String, String)>,
    ) {
        if let Some(tx) = self.inner.store_tx.as_ref() {
            let session_write = (!sessions.is_empty()).then(|| StoreWrite::SetSessionsTrashed {
                session_ids: sessions.to_vec(),
                trashed_at_ms,
                cascade,
            });
            let mut writes: Vec<StoreWrite> = folders_by_owner
                .into_iter()
                .map(
                    |(owner_user_id, folders)| StoreWrite::ReplaceSessionFolders {
                        owner_user_id,
                        folders,
                    },
                )
                .collect();
            if !pins.is_empty() {
                writes.push(StoreWrite::UpdateSessionPlacement { placements: pins });
            }
            if let Some(write) = session_write {
                if trashed_at_ms.is_none() {
                    writes.insert(0, write);
                } else {
                    writes.push(write);
                }
            }
            for write in writes {
                let _ = tx.send(write);
            }
        }
        self.broadcast_trash(sessions);
    }

    fn broadcast_trash(&self, sessions: &[String]) {
        self.sync_broadcast("folders", Vec::new());
        if sessions.len() > super::session_broadcast::SESSION_DELTA_BATCH_LIMIT {
            self.broadcast_sessions();
        } else {
            for id in sessions {
                self.broadcast_session(id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{SessionOrigin, Status};
    use serde_json::json;

    fn hub(sessions: &[&str]) -> Hub {
        let hub = Hub::new();
        for id in sessions {
            hub.create_local_session(
                (*id).to_owned(),
                "claude-code".to_owned(),
                "/tmp".to_owned(),
                (*id).to_owned(),
                SessionOrigin::Web,
                false,
            );
        }
        hub
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn replacement_waits_for_admitted_folder_mutations_and_publishes_sync() {
        let hub = hub(&[]);
        let mut events = hub.subscribe();
        let task = {
            let _gate = hub.inner.sync_apply_gate.lock();
            let other = hub.clone();
            let task = tokio::spawn(async move { other.ordered_folder_change().await.unwrap() });
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while hub.folder_tx_lock().try_lock().is_ok() {
                assert!(std::time::Instant::now() < deadline);
                std::thread::yield_now();
            }
            assert!(!*hub.inner.folder_tx_in_flight.lock());
            task
        };
        let fence = task.await.unwrap();
        assert!(*hub.inner.folder_tx_in_flight.lock());
        hub.publish_agent_folders(vec![]);
        assert!(
            matches!(events.try_recv().unwrap().outbound(),crate::core::Outbound::SyncPatch{state,..} if state=="folders")
        );
        drop(fence);
        assert!(!*hub.inner.folder_tx_in_flight.lock());
    }

    fn folders(hub: &Hub, mutation: &str, id: &str, args: serde_json::Value) {
        hub.sync_apply("folders", id.to_owned(), mutation, &args)
            .unwrap();
    }

    fn placement(hub: &Hub, session: &str) -> serde_json::Value {
        hub.sync_value("folders")["placement"][session].clone()
    }

    fn ids(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn a_folder_takes_its_subtree_and_restores_in_place() {
        let hub = hub(&["filed", "nested", "outside"]);
        folders(
            &hub,
            "create",
            "c1",
            json!({"id": "f-a", "name": "A", "parent": null}),
        );
        folders(
            &hub,
            "create",
            "c2",
            json!({"id": "f-b", "name": "B", "parent": "f-a"}),
        );
        folders(
            &hub,
            "place",
            "p1",
            json!({"session_ids": ["filed"], "folder": "f-a"}),
        );
        folders(
            &hub,
            "place",
            "p2",
            json!({"session_ids": ["nested"], "folder": "f-b"}),
        );
        let actor = FolderActor::local();

        let trashed = hub.trash_items(&actor, &ids(&["f-a"]), &[], 1_000).unwrap();
        assert_eq!(trashed.folders, ids(&["f-a", "f-b"]));
        let mut sessions = trashed.sessions.clone();
        sessions.sort();
        assert_eq!(sessions, ids(&["filed", "nested"]));
        assert!(hub.session_is_trashed("filed"));
        assert!(!hub.session_is_trashed("outside"));
        assert_eq!(
            hub.sync_value("folders")["folders"][0]["trashed_at_ms"],
            1_000
        );
        // A trashed folder accepts nothing new.
        assert!(
            hub.sync_apply(
                "folders",
                "p3".into(),
                "place",
                &json!({"session_ids": ["outside"], "folder": "f-a"})
            )
            .is_err()
        );

        let restored = hub.restore_items(&actor, &ids(&["f-a"]), &[]).unwrap();
        assert_eq!(restored.folders, ids(&["f-a", "f-b"]));
        assert!(!hub.session_is_trashed("filed") && !hub.session_is_trashed("nested"));
        assert_eq!(placement(&hub, "nested"), "f-b");
        assert!(
            hub.sync_value("folders")["folders"][0]
                .get("trashed_at_ms")
                .is_none()
        );
    }

    /// A recovery or deletion of the execution would finish on a session that
    /// was cleared or put away meanwhile.
    #[test]
    fn execution_maintenance_holds_a_clear_and_the_trash() {
        let hub = hub(&["s"]);
        let actor = FolderActor::local();
        let maintenance = hub.reserve_execution_maintenance("s").unwrap();
        let error = hub.trash_items(&actor, &[], &ids(&["s"]), 1).unwrap_err();
        assert!(error.contains("in progress"), "{error}");
        assert!(hub.begin_clear_conversation("s").is_err());
        assert!(!hub.session_is_trashed("s"));
        drop(maintenance);
        hub.trash_items(&actor, &[], &ids(&["s"]), 1).unwrap();
    }

    #[test]
    fn a_working_session_refuses_the_whole_move() {
        let hub = hub(&["idle", "busy"]);
        folders(
            &hub,
            "create",
            "c1",
            json!({"id": "f-a", "name": "A", "parent": null}),
        );
        folders(
            &hub,
            "place",
            "p1",
            json!({"session_ids": ["idle", "busy"], "folder": "f-a"}),
        );
        hub.set_status("busy", Status::Busy, None);
        let error = hub
            .trash_items(&FolderActor::local(), &ids(&["f-a"]), &[], 1)
            .unwrap_err();
        assert!(error.contains("\"busy\" is working"), "{error}");
        assert!(!hub.session_is_trashed("idle"));
        assert!(
            hub.sync_value("folders")["folders"][0]
                .get("trashed_at_ms")
                .is_none()
        );
    }

    #[test]
    fn a_session_restores_to_the_nearest_live_folder() {
        let hub = hub(&["s"]);
        folders(
            &hub,
            "create",
            "c1",
            json!({"id": "f-a", "name": "A", "parent": null}),
        );
        folders(
            &hub,
            "create",
            "c2",
            json!({"id": "f-b", "name": "B", "parent": "f-a"}),
        );
        folders(
            &hub,
            "place",
            "p1",
            json!({"session_ids": ["s"], "folder": "f-b"}),
        );
        let actor = FolderActor::local();
        hub.trash_items(&actor, &ids(&["f-b"]), &[], 5).unwrap();
        let restored = hub.restore_items(&actor, &[], &ids(&["s"])).unwrap();
        assert_eq!(restored.sessions, ids(&["s"]));
        assert_eq!(placement(&hub, "s"), "f-a");
        // The emptied folder stays in Trash until it is purged.
        assert_eq!(
            hub.purge_trashed_folders(&actor, &ids(&["f-b"])),
            ids(&["f-b"])
        );
        assert_eq!(
            hub.sync_value("folders")["folders"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn purge_waits_for_sessions_still_in_a_folder() {
        let hub = hub(&["s"]);
        folders(
            &hub,
            "create",
            "c1",
            json!({"id": "f-a", "name": "A", "parent": null}),
        );
        folders(
            &hub,
            "place",
            "p1",
            json!({"session_ids": ["s"], "folder": "f-a"}),
        );
        let actor = FolderActor::local();
        hub.trash_items(&actor, &ids(&["f-a"]), &[], 5).unwrap();
        assert!(hub.purge_trashed_folders(&actor, &ids(&["f-a"])).is_empty());
        assert!(hub.delete_session("s"));
        assert_eq!(
            hub.purge_trashed_folders(&actor, &ids(&["f-a"])),
            ids(&["f-a"])
        );
    }

    #[test]
    fn an_unfiled_session_keeps_following_its_project() {
        let hub = hub(&["s"]);
        let actor = FolderActor::local();
        hub.trash_items(&actor, &[], &ids(&["s"]), 9).unwrap();
        assert!(placement(&hub, "s").is_null());
        let (sessions, _) = hub.trash_contents();
        assert_eq!(sessions, vec![("s".to_owned(), None, 9)]);
        hub.restore_items(&actor, &[], &ids(&["s"])).unwrap();
        assert!(placement(&hub, "s").is_null());
        assert!(hub.restore_items(&actor, &[], &ids(&["s"])).is_err());
    }

    #[test]
    fn a_claimed_deletion_refuses_restore_and_a_stale_claim_is_skipped() {
        let hub = hub(&["s", "t"]);
        let actor = FolderActor::local();
        hub.trash_items(&actor, &[], &ids(&["s", "t"]), 10).unwrap();
        // Judged at time 10, restored and trashed again at 20: the old
        // judgement can no longer claim it.
        hub.restore_items(&actor, &[], &ids(&["t"])).unwrap();
        hub.trash_items(&actor, &[], &ids(&["t"]), 20).unwrap();
        assert!(!hub.claim_trash_deletion("t", Some(10)));
        assert!(hub.claim_trash_deletion("s", Some(10)));
        assert!(!hub.claim_trash_deletion("s", None));
        let error = hub.restore_items(&actor, &[], &ids(&["s"])).unwrap_err();
        assert!(error.contains("being deleted"), "{error}");
        assert!(hub.session_is_trashed("s"));
    }

    #[test]
    fn folder_draft_purge_claim_blocks_restore_and_folder_only_trash_keeps_contents() {
        let hub = hub(&["s"]);
        folders(
            &hub,
            "create",
            "c1",
            json!({"id": "f-parent", "name": "Parent", "parent": null}),
        );
        folders(
            &hub,
            "create",
            "c2",
            json!({"id": "f-child", "name": "Child", "parent": "f-parent"}),
        );
        folders(
            &hub,
            "place",
            "p1",
            json!({"session_ids": ["s"], "folder": "f-parent"}),
        );
        let actor = FolderActor::local();
        let (candidate, delta, _) = hub
            .preview_trash_folder_only(&actor, "f-parent", 42)
            .unwrap();
        hub.commit_folder_tx(candidate);
        assert_eq!(delta.moved_folders, ids(&["f-child"]));
        assert_eq!(
            delta
                .moved_sessions
                .iter()
                .map(|m| m.session_id.as_str())
                .collect::<Vec<_>>(),
            vec!["s"]
        );
        assert!(!hub.session_is_trashed("s"));
        assert_eq!(placement(&hub, "s"), "");

        let guard = hub
            .claim_folder_draft_purge("local", &[("f-parent".into(), 42)])
            .unwrap();
        let err = hub
            .restore_items(&actor, &ids(&["f-parent"]), &[])
            .unwrap_err();
        assert!(err.contains("being deleted permanently"), "{err}");
        drop(guard);
        let restored = hub.restore_items(&actor, &ids(&["f-parent"]), &[]).unwrap();
        assert_eq!(restored.folders, ids(&["f-parent"]));
    }

    #[test]
    fn folder_only_trash_fence_and_exact_undo_preserve_unrelated_items() {
        let hub = hub(&["s1", "s2"]);
        folders(
            &hub,
            "create",
            "c1",
            json!({"id": "f-parent", "name": "Parent", "parent": null}),
        );
        folders(
            &hub,
            "create",
            "c2",
            json!({"id": "f-child", "name": "Child", "parent": "f-parent"}),
        );
        folders(
            &hub,
            "place",
            "p1",
            json!({"session_ids": ["s1"], "folder": "f-parent"}),
        );
        let actor = FolderActor::local();
        let guard = hub.begin_folder_tx().unwrap();
        assert!(hub.folder_is_trashing_only("f-parent"));
        assert!(
            hub.trash_items(&actor, &ids(&["f-parent"]), &[], 100)
                .is_err()
        );
        let (candidate, delta, _) = hub
            .preview_trash_folder_only(&actor, "f-parent", 100)
            .unwrap();
        hub.commit_folder_tx(candidate);
        drop(guard);
        assert_eq!(delta.trashed_at_ms, 100);
        assert_eq!(delta.moved_folders, ids(&["f-child"]));
        assert_eq!(
            delta
                .moved_sessions
                .iter()
                .map(|m| m.session_id.as_str())
                .collect::<Vec<_>>(),
            vec!["s1"]
        );
        // Wrong trashed_at_ms refuses undo.
        assert!(
            hub.preview_undo_trash_folder_only(
                &actor,
                "f-parent",
                99,
                delta.destination.as_deref(),
                delta.previous_project.as_deref(),
                &delta.moved_folders,
                &delta.moved_sessions,
            )
            .is_err()
        );
        let (undone, _, _) = hub
            .preview_undo_trash_folder_only(
                &actor,
                "f-parent",
                100,
                delta.destination.as_deref(),
                delta.previous_project.as_deref(),
                &delta.moved_folders,
                &delta.moved_sessions,
            )
            .unwrap();
        hub.commit_folder_tx(undone);
        assert_eq!(placement(&hub, "s1"), "f-parent");
    }

    #[test]
    fn crashed_system_session_can_move_to_trash_while_non_crashed_is_refused() {
        let hub = Hub::new();
        for (id, status) in [
            ("sys-live", Status::Running),
            ("sys-exited", Status::Exited),
            ("sys-crashed", Status::Crashed),
        ] {
            hub.create_local_session(
                id.to_owned(),
                "codex".to_owned(),
                "/tmp".to_owned(),
                id.to_owned(),
                SessionOrigin::Api,
                true,
            );
            hub.set_status(id, status, None);
        }
        let actor = FolderActor::local();
        let err_live = hub
            .trash_items(&actor, &[], &ids(&["sys-live"]), 100)
            .unwrap_err();
        assert!(err_live.contains("is a system session"), "{err_live}");
        let err_exited = hub
            .trash_items(&actor, &[], &ids(&["sys-exited"]), 100)
            .unwrap_err();
        assert!(err_exited.contains("is a system session"), "{err_exited}");

        let trashed = hub
            .trash_items(&actor, &[], &ids(&["sys-crashed"]), 100)
            .unwrap();
        assert_eq!(trashed.sessions, ids(&["sys-crashed"]));
        assert!(hub.session_is_trashed("sys-crashed"));
    }

    fn child(hub: &Hub, id: &str, parent: &str) {
        hub.set_setting(format!("session_created_by:{id}"), json!(parent));
        hub.refresh_session_sidebar_meta(id);
    }

    #[test]
    fn explicit_session_cascade_refuses_busy_child_then_restores_the_whole_batch() {
        let hub = hub(&[
            "root",
            "child",
            "grandchild",
            "detached",
            "filed-away",
            "old-trash",
            "trigger",
        ]);
        child(&hub, "child", "root");
        hub.set_forked_from("grandchild", Some("child".into()));
        child(&hub, "detached", "root");
        child(&hub, "filed-away", "root");
        child(&hub, "old-trash", "root");
        child(&hub, "trigger", "root");
        {
            let mut sessions = hub.inner.sessions.lock();
            let trigger = &mut sessions.get_mut("trigger").unwrap().meta;
            trigger.origin = SessionOrigin::Api;
            trigger.title = "[External Intake: fixture]".into();
        }
        hub.project_sidebar_detached("detached", true);
        folders(
            &hub,
            "create",
            "another-folder",
            json!({"id":"away","name":"Elsewhere"}),
        );
        folders(
            &hub,
            "place",
            "place-away",
            json!({"session_ids":["filed-away"],"folder":"away"}),
        );
        let actor = FolderActor::local();
        hub.trash_items(&actor, &[], &ids(&["old-trash"]), 5)
            .unwrap();
        hub.set_status("grandchild", Status::Busy, None);
        let error = hub
            .trash_items(&actor, &[], &ids(&["root"]), 5)
            .unwrap_err();
        assert!(error.contains("\"grandchild\" is working"), "{error}");
        for id in ["root", "child", "grandchild"] {
            assert!(!hub.session_is_trashed(id), "{id}");
            assert!(hub.setting(&format!("session_trashed_with:{id}")).is_none());
        }
        hub.set_status("grandchild", Status::Running, None);
        let trashed = hub.trash_items(&actor, &[], &ids(&["root"]), 5).unwrap();
        assert_eq!(
            trashed.sessions.into_iter().collect::<HashSet<_>>(),
            ids(&["root", "child", "grandchild"])
                .into_iter()
                .collect::<HashSet<_>>()
        );
        for id in ["child", "grandchild"] {
            assert_eq!(
                hub.setting(&format!("session_trashed_with:{id}")),
                Some(json!({"root":"root", "trashed_at_ms":5}))
            );
        }
        for id in ["detached", "filed-away", "trigger"] {
            assert!(!hub.session_is_trashed(id), "{id}");
        }
        let restored = hub.restore_items(&actor, &[], &ids(&["root"])).unwrap();
        assert_eq!(
            restored.sessions.into_iter().collect::<HashSet<_>>(),
            ids(&["root", "child", "grandchild"]).into_iter().collect()
        );
        for id in ["root", "child", "grandchild"] {
            assert!(!hub.session_is_trashed(id), "{id}");
            assert!(hub.setting(&format!("session_trashed_with:{id}")).is_none());
        }
        // The same timestamp is not membership; a previously trashed child stays.
        assert!(hub.session_is_trashed("old-trash"));
    }

    #[test]
    fn independent_restore_and_retrash_do_not_join_the_old_purge_batch() {
        let hub = hub(&["root", "child", "grandchild"]);
        child(&hub, "child", "root");
        child(&hub, "grandchild", "child");
        let actor = FolderActor::local();
        hub.trash_items(&actor, &[], &ids(&["root"]), 10).unwrap();

        let restored = hub.restore_items(&actor, &[], &ids(&["child"])).unwrap();
        assert_eq!(restored.sessions, ["child"]);
        // Re-trash at exactly the same time, but as an independent session.
        hub.trash_items(&actor, &[], &ids(&["child"]), 10).unwrap();
        let targets = hub
            .claim_trash_deletion_batch("root", Some(10), |_| Ok(()))
            .unwrap();
        assert_eq!(targets, ["grandchild", "root"]);
        assert!(!hub.session_info("child").unwrap().meta.closing);
        assert!(
            hub.restore_items(&actor, &[], &ids(&["grandchild"]))
                .is_err()
        );
    }

    #[test]
    fn cascade_respects_owner_managed_and_orchestrated_child_lifecycles() {
        let hub = hub(&["root", "ordinary"]);
        child(&hub, "ordinary", "root");
        let base = hub.session_info("ordinary").unwrap().meta;
        for (id, mut meta) in [
            ("foreign", base.clone()),
            ("managed", base.clone()),
            ("orchestrated", base.clone()),
        ] {
            meta.id = id.into();
            match id {
                "foreign" => meta.owner_user_id = Some("other".into()),
                "managed" => {
                    meta.execution_binding = Some(
                        crate::execution_environment::ExecutionBinding::from_record(json!({
                            "schema": 1, "phase": "managed_child", "session_id": "managed",
                            "parent_session_id": "root", "machine_id": "hawk",
                            "workspace_id": "repo", "cwd": "/tmp", "profile": "read_only_v1",
                        })),
                    )
                }
                _ => meta.subagent_parent_id = Some("root".into()),
            }
            assert!(hub.project_persisted_session(meta));
        }
        assert!(hub.is_managed_child("managed"));
        assert!(hub.is_orchestrated_child("orchestrated"));
        let trashed = hub
            .trash_items(&FolderActor::local(), &[], &ids(&["root"]), 1)
            .unwrap();
        assert_eq!(trashed.sessions, ["root", "ordinary"]);
        for id in ["foreign", "managed", "orchestrated"] {
            assert!(!hub.session_is_trashed(id), "{id}");
        }
    }
}
