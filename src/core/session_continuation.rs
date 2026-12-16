//! A continuation remains beside its source in both sidebar orderings.
use super::{Hub, QueuedMessage, settings_keys};
use crate::session_folders::{FolderActor, defaults::DefaultKey};
use serde_json::json;

impl Hub {
    pub fn continuation_folder(
        &self,
        source: &str,
        actor: &FolderActor,
    ) -> Result<Option<Option<String>>, String> {
        let source = self.session_info(source).ok_or("Source unavailable")?.meta;
        if !actor.sees_all && source.owner_user_id != actor.user_id {
            return Err("Invalid continuation ownership".into());
        }
        self.inner
            .folders
            .lock()
            .effective_folder(&source.id, actor, sidebar_project(&source))
    }

    /// The caller has admitted a new, fenced destination. All sidebar changes
    /// share the normal sync gate so a concurrent move cannot split the snapshot.
    pub fn place_continuation(
        &self,
        source: &str,
        destination: &str,
        inherit_settings: bool,
        actor: &FolderActor,
    ) -> Result<(), String> {
        let title =
            self.place_beside(source, destination, inherit_settings, actor, Beside::Source)?;
        self.set_setting(
            format!(
                "{}{destination}",
                super::settings_keys::SESSION_CONTINUED_FROM_PREFIX
            ),
            json!(source),
        );
        self.set_continued_from(destination, Some(source.to_owned()));
        self.rename_session(destination, title);
        Ok(())
    }

    /// Fence dispatch on `session_id` and peek its sole queued prompt without
    /// mutating durable queue state yet. Drop the guard to release the fence
    /// if the atomic DB commit fails; call [`Self::commit_cancel_handoff_memory`]
    /// once the DB transaction has committed.
    pub fn begin_cancel_handoff(
        &self,
        session_id: &str,
        cmid: &str,
    ) -> Option<(QueuedMessage, Vec<QueuedMessage>, HandoffCancelGuard)> {
        let (peeked, expected_queue) = {
            let mut sessions = self.inner.sessions.lock();
            let s = sessions.get_mut(session_id)?;
            let mut claims = self.inner.notice_claims.lock();
            if s.cancel_handoff_pending
                || s.in_flight
                || s.dispatch_pending.is_some()
                || s.queue.len() != 1
                || s.queue[0].cmid.as_deref() != Some(cmid)
                || claims.in_flight_pending_commits.contains_key(session_id)
            {
                return None;
            }
            s.cancel_handoff_pending = true;
            claims.in_flight_pending_commits.insert(
                session_id.to_owned(),
                super::hub_managed_calls::DeferredPendingFlush::default(),
            );
            (s.queue[0].clone(), s.queue.clone())
        };
        Some((
            peeked,
            expected_queue,
            HandoffCancelGuard {
                hub: self.clone(),
                session_id: session_id.to_owned(),
                released: false,
            },
        ))
    }

    /// Apply an already-committed handoff cancellation in memory while still
    /// holding the pending-commit fence, publish the committed queue snapshot,
    /// and release the fence atomically so no delayed write-behind snapshot can
    /// restore the cancelled bootstrap prompt.
    pub fn commit_cancel_handoff_memory(
        &self,
        session_id: &str,
        cmid: &str,
        setting_key: String,
        setting_value: serde_json::Value,
        mut guard: HandoffCancelGuard,
    ) {
        self.remove_auth_parent(session_id);
        let snapshot = {
            let mut sessions = self.inner.sessions.lock();
            let before = super::session_parent::sidebar_roots(&sessions);
            {
                let mut settings = self.inner.settings.lock();
                settings.insert(setting_key, setting_value);
                settings.remove(&format!(
                    "{}{session_id}",
                    settings_keys::SESSION_CONTINUED_FROM_PREFIX
                ));
            }
            // The destination could have been deleted after SQL committed
            // cancellation but before this in-memory projection was reached.
            let forgot_purged = self
                .inner
                .purged_sidebar_continuations
                .lock()
                .remove(session_id)
                .is_some();
            let mut claims = self.inner.notice_claims.lock();
            let result = if let Some(s) = sessions.get_mut(session_id) {
                if let Some(pos) = s.queue.iter().position(|m| m.cmid.as_deref() == Some(cmid)) {
                    let removed = s.queue.remove(pos);
                    if s.editing.as_deref() == Some(removed.id.as_str()) {
                        s.editing = None;
                        s.editing_token = None;
                    }
                }
                let cleared_continued = s.meta.continued_from.take().is_some();
                s.cancel_handoff_pending = false;
                let queue = s.queue.clone();
                let drafts = s.drafts.clone();
                self.finish_in_flight_pending_commit(session_id, &queue, &drafts, &mut claims);
                Some((queue, drafts, cleared_continued))
            } else {
                claims.in_flight_pending_commits.remove(session_id);
                None
            };
            guard.released = true;
            drop(claims);
            if forgot_purged || result.as_ref().is_some_and(|(_, _, cleared)| *cleared) {
                self.reproject_sidebar_parents(&mut sessions, before, Some(session_id));
            }
            result
        };
        if let Some((queue, drafts, _)) = snapshot {
            self.broadcast_pending_snapshot(session_id, &queue, &drafts);
        }
        self.try_drain(session_id);
    }

    /// Take back a continuation's first message while it is the only queued
    /// prompt. `None` once it was dispatched, or while other work is queued.
    pub fn take_sole_queued(&self, session_id: &str, cmid: &str) -> Option<QueuedMessage> {
        let taken = {
            let mut sessions = self.inner.sessions.lock();
            let s = sessions.get_mut(session_id)?;
            if s.queue.len() != 1 || s.queue[0].cmid.as_deref() != Some(cmid) {
                return None;
            }
            if s.editing.as_deref() == Some(s.queue[0].id.as_str()) {
                s.editing = None;
            }
            s.queue.remove(0)
        };
        self.emit_pending(session_id);
        Some(taken)
    }

    /// Look up a non-reserved queued message on `session_id` by row `id`.
    pub fn queued_message(&self, session_id: &str, id: &str) -> Option<QueuedMessage> {
        let sessions = self.inner.sessions.lock();
        let s = sessions.get(session_id)?;
        let reserved = s.steer_reservations.values().any(|r| r.row_id == id);
        if reserved {
            return None;
        }
        s.queue
            .iter()
            .find(|row| {
                row.id == id
                    && row
                        .cmid
                        .as_deref()
                        .is_none_or(|cmid| !s.in_flight_dispatch_cmids.contains(cmid))
            })
            .cloned()
    }

    /// Move all non-reserved drafts and remaining non-in-flight queued messages
    /// from `source` to `destination` when Replace commits.
    ///
    /// If `consume_queued_id` is `Some(qid)`, that row was already admitted as
    /// `destination`'s bootstrap prompt, so it is removed from `source.queue`
    /// without duplicating it onto `destination.queue`. All remaining queued
    /// rows append strictly after `destination`'s bootstrap prompt.
    pub fn transfer_pending_on_replace(
        &self,
        source: &str,
        destination: &str,
        consume_queued_id: Option<&str>,
        caller: &crate::prompt_origin::RequestCaller,
    ) {
        if source == destination || self.is_managed_child(destination) {
            return;
        }
        let mover = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
        let outcome = {
            let mut sessions = self.inner.sessions.lock();
            if !sessions_accept_pending_transfer(&sessions, source, destination) {
                return;
            }
            let (moved_drafts, moved_scheduled) =
                drain_movable_drafts(sessions.get_mut(source).unwrap(), &mover);
            let (consumed_any, moved_queue) =
                drain_movable_queue(sessions.get_mut(source).unwrap(), consume_queued_id);
            let moved_any = !moved_drafts.is_empty() || consumed_any || !moved_queue.is_empty();
            if let Some(dst) = sessions.get_mut(destination) {
                dst.drafts.extend(moved_drafts);
                dst.queue.extend(moved_queue);
            }
            (moved_any, moved_scheduled)
        };
        let (moved_any, moved_scheduled) = outcome;
        self.publish_transferred_pending(source, destination, moved_any, &moved_scheduled);
        self.try_drain(destination);
    }

    /// Move any remaining non-reserved drafts on a cancelled handoff
    /// `destination` back to `source` before `destination` moves to Trash.
    pub fn restore_drafts_on_cancel_handoff(
        &self,
        destination: &str,
        source: &str,
        caller: &crate::prompt_origin::RequestCaller,
    ) {
        if destination == source || self.is_managed_child(source) {
            return;
        }
        let mover = crate::prompt_origin::DeliveryOrigin::from_caller(caller);
        let (moved_any, moved_scheduled) = {
            let mut sessions = self.inner.sessions.lock();
            if !sessions_accept_pending_transfer(&sessions, destination, source) {
                return;
            }
            let (moved_drafts, moved_scheduled) =
                drain_movable_drafts(sessions.get_mut(destination).unwrap(), &mover);
            let moved_any = !moved_drafts.is_empty();
            if let Some(src) = sessions.get_mut(source) {
                src.drafts.extend(moved_drafts);
            }
            (moved_any, moved_scheduled)
        };
        self.publish_transferred_pending(destination, source, moved_any, &moved_scheduled);
    }

    fn publish_transferred_pending(
        &self,
        from: &str,
        to: &str,
        moved_any: bool,
        moved_scheduled: &[(String, i64)],
    ) {
        for (draft_id, fire_at_ms) in moved_scheduled {
            self.cancel_draft_timer(from, draft_id);
            self.arm_draft_timer(to, draft_id, *fire_at_ms);
        }
        if moved_any {
            self.emit_pending(from);
            self.emit_pending(to);
        }
        if !moved_scheduled.is_empty() {
            self.broadcast_session(from);
            self.broadcast_session(to);
        }
    }

    /// Place an admitted fork beside its source, like a continuation, under
    /// the source title marked as a fork.
    pub fn place_fork(
        &self,
        source: &str,
        destination: &str,
        actor: &FolderActor,
    ) -> Result<(), String> {
        let title = self.place_beside(source, destination, true, actor, Beside::Source)?;
        self.rename_session(destination, format!("{title} (fork)"));
        Ok(())
    }

    /// Place an admitted copy (a new agent that reads its source as linked
    /// context) beside its source, under the source title marked as a copy.
    /// Unlike a continuation the source stays the active conversation.
    pub fn place_copy(
        &self,
        source: &str,
        destination: &str,
        actor: &FolderActor,
    ) -> Result<(), String> {
        let title = self.place_beside(source, destination, true, actor, Beside::Source)?;
        let title = if title.ends_with(" (copy)") {
            title
        } else {
            format!("{title} (copy)")
        };
        self.rename_session(destination, title);
        Ok(())
    }

    /// An agent-spawned session, filed beside its creator the way a fork is:
    /// the creator's folder and both sidebar orders, never its settings. A
    /// creator's spawns keep their creation order, each after the previous one.
    /// Returns whether the session moved; `false` leaves it where it was
    /// created, as when the creator is in Trash or gone.
    ///
    /// # Errors
    /// Another owner's creator, or a folder the actor cannot change. Nothing is
    /// recorded in that case; the session stays where it was created.
    pub fn place_spawned(
        &self,
        creator: &str,
        spawned: &str,
        actor: &FolderActor,
    ) -> Result<bool, String> {
        // Trash takes the same gate, so a creator cannot be trashed after this
        // check and before the move.
        let _guard = self.inner.sync_apply_gate.lock();
        let Some(info) = self.session_info(creator) else {
            return Ok(false);
        };
        if info.meta.trashed_at_ms.is_some() || info.meta.closing {
            return Ok(false);
        }
        if self.lifts_language_server_ban(&info.meta, spawned) {
            return Ok(false);
        }
        self.place_beside_locked(creator, spawned, false, actor, Beside::Spawn)?;
        Ok(true)
    }

    /// Folder, both sidebar orders and the review directory; returns the
    /// source title.
    fn place_beside(
        &self,
        source: &str,
        destination: &str,
        inherit_settings: bool,
        actor: &FolderActor,
        mode: Beside,
    ) -> Result<String, String> {
        let _guard = self.inner.sync_apply_gate.lock();
        self.place_beside_locked(source, destination, inherit_settings, actor, mode)
    }

    /// [`Self::place_beside`] for a caller already holding the sync gate.
    fn place_beside_locked(
        &self,
        source: &str,
        destination: &str,
        inherit_settings: bool,
        actor: &FolderActor,
        mode: Beside,
    ) -> Result<String, String> {
        let source_meta = self.session_info(source).ok_or("Source unavailable")?.meta;
        let target = self
            .session_info(destination)
            .ok_or("Destination unavailable")?
            .meta;
        if source == destination
            || source_meta.owner_user_id != target.owner_user_id
            || source_meta.closing
            || target.closing
            || source_meta.system
            || target.system
        {
            return Err("Invalid continuation ownership".into());
        }
        let mut folder = self.continuation_folder(source, actor)?;
        if folder.is_none() && mode == Beside::Spawn && self.files_by_project(destination, actor) {
            // A creator at the top level keeps its spawn there, even when the
            // spawn's own project is bound to a folder that would claim it.
            folder = Some(None);
        }
        if let Some(folder) = folder {
            self.sync_apply_as_locked(
                actor,
                "folders",
                format!("continuation-folder:{destination}"),
                "place",
                &json!({"session_ids":[destination], "folder":folder}),
            )?;
        }

        // The session wire order is oldest-first; both Web sidebars reverse it.
        // Mixed workspace order already uses display order. Work in display order
        // throughout so filling in unranked rows never reverses the user's list.
        let mut display_order: Vec<_> = self.inner.order.lock().iter().rev().cloned().collect();
        // `display_order` is a copy: no order lock is held while settings are read.
        // Rows hidden from the sidebar (deleted or in Trash) never break the
        // creator's run: the workspace order keeps their keys. Spawns are
        // ordered by creation, not by the order they happen to be filed in.
        let spawned = |id: &str| {
            mode == Beside::Spawn
                && (self.hidden(id)
                    || (self.spawned_from(id).as_deref() == Some(source)
                        && self
                            .inner
                            .sessions
                            .lock()
                            .get(id)
                            .is_some_and(|session| created_before(&session.meta, &target))))
        };
        insert_after(&mut display_order, source, destination, &spawned);
        let order: Vec<_> = display_order.iter().rev().cloned().collect();
        self.sync_apply_as_locked(
            actor,
            "order",
            format!("continuation-order:{destination}"),
            "reorder",
            &json!({"order":order}),
        )?;

        let owner = actor.user_id.as_deref().unwrap_or_default();
        let previous = self
            .inner
            .workspace_orders
            .lock()
            .get(owner)
            .cloned()
            .unwrap_or_default();
        // Unranked rows lead in the sidebar. Materialize unranked sessions in
        // their existing order before the explicit order, retaining every draft.
        // Unranked drafts remain unranked and therefore still lead this list.
        let ranked: std::collections::HashSet<_> = previous.iter().map(String::as_str).collect();
        let owned: std::collections::HashSet<_> = self
            .inner
            .sessions
            .lock()
            .iter()
            .filter(|(_, session)| session.meta.owner_user_id == actor.user_id)
            .map(|(id, _)| id.clone())
            .collect();
        let mut mixed: Vec<_> = display_order
            .iter()
            .filter(|id| owned.contains(*id))
            .map(|id| format!("session:{id}"))
            .filter(|key| !ranked.contains(key.as_str()))
            .collect();
        mixed.extend(previous);
        insert_after(
            &mut mixed,
            &format!("session:{source}"),
            &format!("session:{destination}"),
            &|key| key.strip_prefix("session:").is_some_and(spawned),
        );
        self.sync_apply_as_locked(
            actor,
            "workspace-order",
            format!("continuation-workspace:{destination}"),
            "reorder",
            &json!({"order":mixed}),
        )?;
        if inherit_settings {
            let review = self.sync_value(&format!("mobile-review:{source}"));
            // "This session's worktree" means the destination's own worktree;
            // copying the source reference would browse the old files.
            let own = serde_json::json!(format!("session::{source}"));
            if let Some(directory) = review.get("directory").map(|directory| {
                if *directory == own {
                    serde_json::json!(format!("session::{destination}"))
                } else {
                    directory.clone()
                }
            }) {
                self.sync_apply_as_locked(
                    actor,
                    &format!("mobile-review:{destination}"),
                    format!("continuation-review:{destination}"),
                    "setDirectory",
                    &json!({"directory":directory}),
                )?;
            }
        }
        if mode == Beside::Spawn {
            // Inside the gate, so a concurrent spawn sees this one in its run.
            self.set_setting(
                format!(
                    "{}{destination}",
                    settings_keys::SESSION_SPAWNED_FROM_PREFIX
                ),
                json!(source),
            );
        }
        Ok(source_meta.title)
    }

    /// Whether filing `spawned` in the creator's folder would lift a
    /// `language_servers: off` policy that the folder it is filed in now applies
    /// (Review reads the session's folder live). An agent's implicit placement
    /// never widens that trust; only an explicit move by its owner does.
    fn lifts_language_server_ban(&self, creator: &super::SessionMeta, spawned: &str) -> bool {
        let Some(spawned) = self.session_info(spawned).map(|info| info.meta) else {
            return false;
        };
        let actor = FolderActor {
            user_id: spawned.owner_user_id.clone(),
            sees_all: false,
        };
        let folders = self.inner.folders.lock();
        let off = |meta: &super::SessionMeta| {
            folders
                .display_folder(&actor, &meta.id, sidebar_project(meta))
                .is_some_and(|folder| {
                    folders
                        .resolve_defaults(&actor, &folder)
                        .is_ok_and(|resolved| {
                            matches!(
                                resolved.values.get(&DefaultKey::LanguageServers),
                                Some(Some(value)) if value == "off"
                            )
                        })
                })
        };
        off(&spawned) && !off(creator)
    }

    /// Whether the sidebar shows no row for the session: it is deleted or in
    /// Trash.
    fn hidden(&self, session: &str) -> bool {
        self.inner
            .sessions
            .lock()
            .get(session)
            .is_none_or(|session| session.meta.trashed_at_ms.is_some())
    }

    /// The creator a session was filed beside as a spawn, if any.
    fn spawned_from(&self, session: &str) -> Option<String> {
        self.setting(&format!(
            "{}{session}",
            settings_keys::SESSION_SPAWNED_FROM_PREFIX
        ))?
        .as_str()
        .map(str::to_owned)
    }

    /// Whether the sidebar would file the session into a folder bound to its
    /// project while it has no explicit placement.
    fn files_by_project(&self, session: &str, actor: &FolderActor) -> bool {
        let Some(info) = self.session_info(session) else {
            return false;
        };
        self.inner
            .folders
            .lock()
            .display_folder(actor, session, sidebar_project(&info.meta))
            .is_some()
    }
}

/// Where a session is filed relative to the one it belongs beside.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Beside {
    /// Immediately after its source: a continuation, fork or copy.
    Source,
    /// After the creator's earlier spawns, so those keep their creation order.
    Spawn,
}

/// Match sessionProjectLabel in the Web sidebar, including legacy checkouts.
pub(super) fn sidebar_project(meta: &super::SessionMeta) -> Option<&str> {
    meta.workspace_name
        .as_deref()
        .into_iter()
        .chain(meta.workspace_id.as_deref())
        .map(str::trim)
        .find(|value| !value.is_empty())
        .or_else(|| {
            meta.workspace_source_path
                .as_deref()
                .into_iter()
                .chain(Some(meta.cwd.as_str()))
                .filter_map(|path| path.split_once("/columbus/projects/"))
                .filter_map(|(_, path)| path.split('/').next())
                .find(|value| !value.is_empty())
        })
}

impl Hub {
    /// Project persisted continuation marks after settings and sessions load.
    pub fn restore_continuations(&self) {
        let sessions = self.session_list();
        let key = |id: &str| format!("{}{id}", settings_keys::SESSION_CONTINUED_FROM_PREFIX);
        // Continuations created before the mark existed are named by their
        // source's accepted send receipt. Record them once, so a later send
        // from that source cannot erase the relationship.
        for source in &sessions {
            let Some(delivery) = crate::session_context::read(self, &source.id)
                .ok()
                .and_then(|context| context.delivery)
                .filter(|delivery| {
                    delivery.state == "accepted" && delivery.session_id != source.id
                })
            else {
                continue;
            };
            // A handoff taken back is recorded on its destination first.
            let cancelled = crate::session_context::read(self, &delivery.session_id)
                .ok()
                .and_then(|context| context.delivery)
                .is_some_and(|receipt| {
                    receipt.state == "cancelled" && receipt.session_id == delivery.session_id
                });
            if !cancelled
                && sessions.iter().any(|meta| meta.id == delivery.session_id)
                && self.setting(&key(&delivery.session_id)).is_none()
            {
                self.set_setting(key(&delivery.session_id), json!(source.id));
            }
        }
        for meta in &sessions {
            let cancelled = crate::session_context::read(self, &meta.id)
                .ok()
                .and_then(|context| context.delivery)
                .is_some_and(|receipt| {
                    receipt.state == "cancelled" && receipt.session_id == meta.id
                });
            if let Some(source) = self
                .setting(&key(&meta.id))
                .and_then(|value| value.as_str().map(str::to_owned))
            {
                if cancelled {
                    self.set_setting(key(&meta.id), serde_json::Value::Null);
                    self.set_continued_from(&meta.id, None);
                } else {
                    self.set_continued_from(&meta.id, Some(source));
                }
            }
            if self.setting(&resumed_key(&meta.id)) == Some(json!(true)) {
                self.project_handoff_resumed(&meta.id, true);
            }
        }
        self.restore_sidebar_parents(&[]);
    }

    /// Keep working in a handed-off source beside its continuation, or (on a
    /// new handoff from it) return it to history. Only the Web reads this:
    /// the session API never refused writes to a source.
    pub fn set_handoff_resumed(&self, session_id: &str, resumed: bool) {
        if self.session_info(session_id).is_none() {
            return;
        }
        let key = resumed_key(session_id);
        if resumed {
            self.set_setting(key, json!(true));
        } else if self.setting(&key).is_some() {
            self.set_setting(key, serde_json::Value::Null);
        }
        self.project_handoff_resumed(session_id, resumed);
    }

    fn project_handoff_resumed(&self, session_id: &str, resumed: bool) {
        {
            let mut sessions = self.inner.sessions.lock();
            let Some(session) = sessions.get_mut(session_id) else {
                return;
            };
            if session.meta.handoff_resumed == resumed {
                return;
            }
            session.meta.handoff_resumed = resumed;
        }
        self.broadcast_session(session_id);
    }
}

fn resumed_key(session_id: &str) -> String {
    format!(
        "{}{session_id}",
        settings_keys::SESSION_HANDOFF_RESUMED_PREFIX
    )
}

/// Compare creation metadata, not the opaque IDs. Equal timestamp readings
/// (legacy storage could round to whole seconds) keep already-filed spawns
/// ahead of the new placement. An older projection without a stamp precedes
/// a stamped one; if both lack stamps, retain the legacy counter ordering.
fn created_before(earlier: &super::SessionMeta, later: &super::SessionMeta) -> bool {
    match (earlier.created_at_ms, later.created_at_ms) {
        (Some(earlier), Some(later)) => earlier <= later,
        (None, Some(_)) => true,
        (Some(_), None) => false,
        (None, None) => {
            let number = |id: &str| id.strip_prefix("sess-")?.parse::<u64>().ok();
            match (number(&earlier.id), number(&later.id)) {
                (Some(earlier), Some(later)) => earlier < later,
                _ => true,
            }
        }
    }
}

/// Move `destination` right after `source` and the run of `follows` rows
/// that already trails it.
fn insert_after(
    order: &mut Vec<String>,
    source: &str,
    destination: &str,
    follows: &dyn Fn(&str) -> bool,
) {
    order.retain(|id| id != destination);
    let mut at = order
        .iter()
        .position(|id| id == source)
        .map_or(order.len(), |index| index + 1);
    while order.get(at).is_some_and(|id| follows(id)) {
        at += 1;
    }
    order.insert(at, destination.to_owned());
}

fn sessions_accept_pending_transfer(
    sessions: &std::collections::HashMap<String, super::Session>,
    from: &str,
    to: &str,
) -> bool {
    let (Some(src), Some(dst)) = (sessions.get(from), sessions.get(to)) else {
        return false;
    };
    !src.meta.closing
        && !dst.meta.closing
        && !src.trash_pending
        && src.meta.trashed_at_ms.is_none()
        && !dst.trash_pending
        && dst.meta.trashed_at_ms.is_none()
}

fn drain_movable_drafts(
    src: &mut super::Session,
    mover: &crate::prompt_origin::DeliveryOrigin,
) -> (Vec<QueuedMessage>, Vec<(String, i64)>) {
    let mut kept = Vec::with_capacity(src.drafts.len());
    let mut moved = Vec::new();
    let mut scheduled = Vec::new();
    let mut moved_ids = std::collections::HashSet::new();
    for mut draft in src.drafts.drain(..) {
        let reserved = src.activating_recovery_drafts.contains(&draft.id)
            || src
                .steer_reservations
                .values()
                .any(|r| r.row_id == draft.id);
        if reserved {
            kept.push(draft);
            continue;
        }
        moved_ids.insert(draft.id.clone());
        if !mover.is_owner() {
            if draft.origin.as_ref() != Some(mover) {
                draft.cmid = None;
            }
            draft.origin = Some(mover.clone());
        }
        draft.initiator = None;
        if let Some(sc) = &draft.schedule {
            scheduled.push((draft.id.clone(), sc.fire_at_ms));
        }
        moved.push(draft);
    }
    src.drafts = kept;
    if !moved_ids.is_empty() {
        src.deferred_scheduled_drafts
            .retain(|id| !moved_ids.contains(id));
        if src
            .editing
            .as_deref()
            .is_some_and(|id| moved_ids.contains(id))
        {
            src.editing = None;
            src.editing_token = None;
        }
    }
    (moved, scheduled)
}

fn drain_movable_queue(
    src: &mut super::Session,
    consume_queued_id: Option<&str>,
) -> (bool, Vec<QueuedMessage>) {
    src.end_explicit_intent();
    let mut kept = Vec::with_capacity(src.queue.len());
    let mut moved = Vec::new();
    let mut removed_ids = std::collections::HashSet::new();
    let mut consumed = false;
    for mut row in src.queue.drain(..) {
        let reserved = src.steer_reservations.values().any(|r| r.row_id == row.id)
            || row
                .cmid
                .as_deref()
                .is_some_and(|cmid| src.in_flight_dispatch_cmids.contains(cmid));
        if reserved {
            kept.push(row);
            continue;
        }
        removed_ids.insert(row.id.clone());
        if consume_queued_id == Some(row.id.as_str()) {
            consumed = true;
            continue;
        }
        row.explicit = None;
        moved.push(row);
    }
    src.queue = kept;
    if !removed_ids.is_empty()
        && src
            .editing
            .as_deref()
            .is_some_and(|id| removed_ids.contains(id))
    {
        src.editing = None;
        src.editing_token = None;
    }
    (consumed, moved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{SessionOrigin, SessionRegistration};

    fn session(hub: &Hub, id: &str, owner: &str) {
        hub.create_session(SessionRegistration {
            id: id.into(),
            provider: "claude-code".into(),
            provider_account_id: Default::default(),
            provider_version: "fixture".into(),
            provider_generation_digest: "fixture".into(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "hawk".into(),
            workspace_id: Some("suger".into()),
            workspace_name: Some("suger".into()),
            workspace_source_path: None,
            execution_binding: None,
            cwd: format!("/worktrees/{id}"),
            title: format!("Task {id}"),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: Some(owner.into()),
            owner_username: None,
        });
    }

    #[test]
    fn continuation_stays_next_to_its_source_and_preserves_other_rows_and_runtime() {
        let hub = Hub::new();
        for id in ["source", "other", "target", "unranked", "unranked-new"] {
            session(&hub, id, "me");
        }
        session(&hub, "foreign", "them");
        let actor = FolderActor {
            user_id: Some("me".into()),
            sees_all: false,
        };
        hub.sync_apply_as(
            &actor,
            "folders",
            "create".into(),
            "create",
            &json!({"id":"brazil","name":"Brazil 2P"}),
        )
        .unwrap();
        hub.sync_apply_as(
            &actor,
            "folders",
            "place".into(),
            "place",
            &json!({"session_ids":["source"],"folder":"brazil"}),
        )
        .unwrap();
        hub.sync_apply_as(
            &actor,
            "order",
            "order".into(),
            "reorder",
            &json!({"order":["unranked","source","foreign","other","unranked-new","target"]}),
        )
        .unwrap();
        hub.sync_apply_as(
            &actor,
            "workspace-order",
            "mixed".into(),
            "reorder",
            &json!({"order":["session:source","draft:notes","session:other"]}),
        )
        .unwrap();
        hub.sync_apply_as(
            &actor,
            "mobile-review:source",
            "directory".into(),
            "setDirectory",
            &json!({"directory":"project"}),
        )
        .unwrap();
        hub.set_paused("source", true);
        let original = serde_json::to_value(hub.session_info("source").unwrap()).unwrap();
        let target_cwd = hub.session_info("target").unwrap().meta.cwd;
        hub.place_continuation("source", "target", true, &actor)
            .unwrap();
        assert_eq!(hub.sync_value("folders")["placement"]["target"], "brazil");
        assert_eq!(
            hub.sync_value("order"),
            json!([
                "unranked",
                "target",
                "source",
                "foreign",
                "other",
                "unranked-new"
            ])
        );
        assert_eq!(
            hub.sync_value("workspace-order")["me"],
            json!([
                "session:unranked-new",
                "session:unranked",
                "session:source",
                "session:target",
                "draft:notes",
                "session:other"
            ])
        );
        assert_eq!(
            hub.sync_value("mobile-review:target")["directory"],
            "project"
        );
        let target = hub.session_info("target").unwrap();
        assert_eq!(target.meta.title, "Task source");
        assert_eq!(target.meta.cwd, target_cwd);
        assert!(!target.meta.paused);
        assert!(target.meta.agent_session_id.is_none());
        assert_eq!(
            serde_json::to_value(hub.session_info("source").unwrap()).unwrap(),
            original
        );
        let before = hub.sync_value("folders");
        assert!(
            hub.place_continuation("foreign", "target", true, &actor)
                .is_err()
        );
        assert_eq!(hub.sync_value("folders"), before);
    }

    #[test]
    fn a_self_referencing_browse_directory_follows_the_new_worktree() {
        let hub = Hub::new();
        for id in ["source", "target", "pinned", "third", "next"] {
            session(&hub, id, "me");
        }
        let actor = FolderActor {
            user_id: Some("me".into()),
            sees_all: false,
        };
        for (source, directory) in [("source", "session::source"), ("pinned", "session::third")] {
            hub.sync_apply_as(
                &actor,
                &format!("mobile-review:{source}"),
                "directory".into(),
                "setDirectory",
                &json!({ "directory": directory }),
            )
            .unwrap();
        }
        hub.place_continuation("source", "target", true, &actor)
            .unwrap();
        assert_eq!(
            hub.sync_value("mobile-review:target")["directory"],
            "session::target"
        );
        assert_eq!(
            hub.session_info("target")
                .unwrap()
                .meta
                .continued_from
                .as_deref(),
            Some("source")
        );
        // The mark is a persisted setting, projected again after a restart.
        let key = format!(
            "{}target",
            super::super::settings_keys::SESSION_CONTINUED_FROM_PREFIX
        );
        let restored = Hub::new();
        session(&restored, "target", "me");
        restored.load_settings(vec![(key.clone(), hub.setting(&key).unwrap())]);
        restored.restore_continuations();
        assert_eq!(
            restored
                .session_info("target")
                .unwrap()
                .meta
                .continued_from
                .as_deref(),
            Some("source")
        );
        // An explicit choice of another session remains that choice.
        hub.place_continuation("pinned", "next", true, &actor)
            .unwrap();
        assert_eq!(
            hub.sync_value("mobile-review:next")["directory"],
            "session::third"
        );
    }

    #[test]
    fn earlier_continuations_are_marked_from_their_source_receipt() {
        let hub = Hub::new();
        for id in ["source", "target", "linked"] {
            session(&hub, id, "me");
        }
        let receipt = |session: &str| {
            json!({"revision": 3, "applied_revision": 3, "delivery": {
                "operation": "op", "fingerprint": "", "session_id": session,
                "state": "accepted"}})
        };
        hub.load_settings(vec![
            (crate::session_context::key("source"), receipt("target")),
            // Linking context to the same agent is not a continuation.
            (crate::session_context::key("linked"), receipt("linked")),
        ]);
        hub.restore_continuations();
        let mark = |id: &str| hub.session_info(id).unwrap().meta.continued_from;
        assert_eq!(mark("target").as_deref(), Some("source"));
        assert_eq!(mark("linked"), None);
        assert_eq!(mark("source"), None);
        // The recorded mark survives a later send from the same source.
        hub.load_settings(vec![(
            crate::session_context::key("source"),
            receipt("source"),
        )]);
        hub.restore_continuations();
        assert_eq!(mark("target").as_deref(), Some("source"));
    }

    #[test]
    fn a_kept_source_is_restored_and_a_new_handoff_returns_it_to_history() {
        let hub = Hub::new();
        session(&hub, "source", "me");
        let resumed = |hub: &Hub| hub.session_info("source").unwrap().meta.handoff_resumed;
        hub.set_handoff_resumed("source", true);
        assert!(resumed(&hub));
        let key = format!("{}source", settings_keys::SESSION_HANDOFF_RESUMED_PREFIX);
        assert_eq!(hub.setting(&key), Some(json!(true)));

        // A restart projects the persisted choice again.
        let restarted = Hub::new();
        session(&restarted, "source", "me");
        restarted.load_settings(vec![(key.clone(), json!(true))]);
        restarted.restore_continuations();
        assert!(resumed(&restarted));

        // Deleting the session purges the choice with it.
        restarted.set_handoff_resumed("source", true);
        restarted.delete_session("source");
        assert_eq!(restarted.setting(&key), None);
        session(&restarted, "source", "me");

        restarted.set_handoff_resumed("source", false);
        assert!(!resumed(&restarted));
        assert_eq!(restarted.setting(&key), None);
        // Unknown sessions leave no record behind.
        restarted.set_handoff_resumed("missing", true);
        assert_eq!(
            restarted.setting(&format!(
                "{}missing",
                settings_keys::SESSION_HANDOFF_RESUMED_PREFIX
            )),
            None
        );
    }

    #[test]
    fn project_bound_folder_and_explicit_global_survive_new_agent_creation() {
        let hub = Hub::new();
        for id in ["source", "target", "second"] {
            session(&hub, id, "me");
        }
        // Old sessions can still auto-file by their stable checkout path.
        {
            let mut sessions = hub.inner.sessions.lock();
            let meta = &mut sessions.get_mut("source").unwrap().meta;
            meta.workspace_name = Some(" ".into());
            meta.workspace_id = None;
            meta.cwd = "/home/owner/columbus/projects/suger".into();
        }
        let actor = FolderActor {
            user_id: Some("me".into()),
            sees_all: false,
        };
        hub.sync_apply_as(
            &actor,
            "folders",
            "create".into(),
            "create",
            &json!({"id":"suger-folder","name":"Suger","project":"suger"}),
        )
        .unwrap();
        hub.place_continuation("source", "target", false, &actor)
            .unwrap();
        assert_eq!(
            hub.sync_value("workspace-order")["me"],
            json!(["session:second", "session:source", "session:target"])
        );
        assert_eq!(
            hub.sync_value("folders")["placement"]["target"],
            "suger-folder"
        );
        hub.sync_apply_as(
            &actor,
            "folders",
            "global".into(),
            "place",
            &json!({"session_ids":["source"],"folder":null}),
        )
        .unwrap();
        hub.place_continuation("source", "second", false, &actor)
            .unwrap();
        assert_eq!(hub.sync_value("folders")["placement"]["second"], "");
        assert!(
            hub.sync_value("mobile-review:second")
                .get("directory")
                .is_none()
        );
    }

    #[test]
    fn legacy_visible_folder_uses_real_actor_and_unplaced_stays_unplaced() {
        let hub = Hub::new();
        for id in ["source", "target", "unplaced", "empty-target"] {
            session(&hub, id, "me");
        }
        let legacy = FolderActor {
            user_id: None,
            sees_all: true,
        };
        hub.sync_apply_as(
            &legacy,
            "folders",
            "legacy-create".into(),
            "create",
            &json!({"id":"legacy", "name":"Old folder"}),
        )
        .unwrap();
        let owner = FolderActor {
            user_id: Some("me".into()),
            sees_all: true,
        };
        hub.sync_apply_as(
            &owner,
            "folders",
            "legacy-place".into(),
            "place",
            &json!({"session_ids":["source"],"folder":"legacy"}),
        )
        .unwrap();
        let restricted = FolderActor {
            user_id: Some("me".into()),
            sees_all: false,
        };
        assert!(hub.continuation_folder("source", &restricted).is_err());
        hub.place_continuation("source", "target", true, &owner)
            .unwrap();
        assert_eq!(hub.sync_value("folders")["placement"]["target"], "legacy");
        assert_eq!(hub.continuation_folder("unplaced", &owner).unwrap(), None);
        hub.place_continuation("unplaced", "empty-target", true, &owner)
            .unwrap();
        assert!(
            hub.sync_value("folders")["placement"]
                .get("empty-target")
                .is_none()
        );
    }
}

#[cfg(test)]
#[path = "session_spawn_tests.rs"]
mod spawn_tests;

/// RAII guard fencing prompt dispatch on `session_id` while Cancel Switch
/// commits its single database transaction.
pub struct HandoffCancelGuard {
    hub: Hub,
    session_id: String,
    released: bool,
}

impl Drop for HandoffCancelGuard {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        {
            let mut sessions = self.hub.inner.sessions.lock();
            let mut claims = self.hub.inner.notice_claims.lock();
            if let Some(session) = sessions.get_mut(&self.session_id) {
                session.cancel_handoff_pending = false;
                self.hub.finish_in_flight_pending_commit(
                    &self.session_id,
                    &session.queue,
                    &session.drafts,
                    &mut claims,
                );
            } else {
                claims.in_flight_pending_commits.remove(&self.session_id);
            }
        }
        self.hub.try_drain(&self.session_id);
    }
}

#[cfg(test)]
mod cancel_restore_tests {
    use super::*;
    use crate::model::SessionOrigin;

    #[test]
    fn restore_continuations_ignores_stale_mark_on_cancelled_destination() {
        let hub = Hub::new();
        hub.create_local_session(
            "src-c".into(),
            "claude-code".into(),
            "/tmp".into(),
            "Source".into(),
            SessionOrigin::Web,
            false,
        );
        hub.create_local_session(
            "dst-c".into(),
            "claude-code".into(),
            "/tmp".into(),
            "Dest".into(),
            SessionOrigin::Web,
            false,
        );
        hub.set_setting(
            format!("{}dst-c", settings_keys::SESSION_CONTINUED_FROM_PREFIX),
            json!("src-c"),
        );
        hub.set_setting(
            crate::session_context::key("dst-c"),
            json!({
                "revision": 2,
                "applied_revision": 2,
                "sources": [],
                "waiting": [],
                "delivery": {
                    "operation": "op-1",
                    "fingerprint": "fp-1",
                    "session_id": "dst-c",
                    "state": "cancelled"
                }
            }),
        );
        hub.restore_continuations();
        assert_eq!(hub.session_info("dst-c").unwrap().meta.continued_from, None);
        assert_eq!(
            hub.setting(&format!(
                "{}dst-c",
                settings_keys::SESSION_CONTINUED_FROM_PREFIX
            )),
            None
        );
    }

    #[test]
    fn restore_continuations_preserves_valid_mark_when_outgoing_handoff_is_cancelled() {
        let hub = Hub::new();
        for (id, title) in [("root-r", "Root"), ("mid-s", "Mid"), ("dst-d", "Dest")] {
            hub.create_local_session(
                id.into(),
                "claude-code".into(),
                "/tmp".into(),
                title.into(),
                SessionOrigin::Web,
                false,
            );
        }
        // R handed off to S, so S has a valid incoming continued_from = R.
        hub.set_setting(
            format!("{}mid-s", settings_keys::SESSION_CONTINUED_FROM_PREFIX),
            json!("root-r"),
        );
        // Later S handed off to D and the user cancelled that outgoing handoff:
        // S's own context.delivery is cancelled, naming D (not S).
        hub.set_setting(
            crate::session_context::key("mid-s"),
            json!({
                "revision": 3,
                "applied_revision": 3,
                "sources": [],
                "waiting": [],
                "delivery": {
                    "operation": "op-out",
                    "fingerprint": "fp-out",
                    "session_id": "dst-d",
                    "state": "cancelled"
                }
            }),
        );
        hub.restore_continuations();
        assert_eq!(
            hub.session_info("mid-s")
                .unwrap()
                .meta
                .continued_from
                .as_deref(),
            Some("root-r"),
            "cancelling an outgoing handoff must never delete S's valid incoming continuation mark"
        );
        assert_eq!(
            hub.setting(&format!(
                "{}mid-s",
                settings_keys::SESSION_CONTINUED_FROM_PREFIX
            )),
            Some(json!("root-r"))
        );
    }

    #[test]
    fn commit_cancel_handoff_memory_broadcasts_cleared_continued_from() {
        let hub = Hub::new();
        hub.create_local_session(
            "dst-b".into(),
            "claude-code".into(),
            "/tmp".into(),
            "Dest".into(),
            SessionOrigin::Web,
            false,
        );
        hub.set_continued_from("dst-b", Some("src-b".into()));
        hub.submit(
            "dst-b",
            "hello".into(),
            vec![],
            Some("cmid-b".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        let mut rx = hub.subscribe();
        let (_taken, _expected, guard) = hub.begin_cancel_handoff("dst-b", "cmid-b").unwrap();
        hub.commit_cancel_handoff_memory(
            "dst-b",
            "cmid-b",
            crate::session_context::key("dst-b"),
            json!({"revision": 2}),
            guard,
        );
        let mut saw_cleared_meta = false;
        while let Ok(frame) = rx.try_recv() {
            if let super::super::Outbound::SessionUpdated { session } = frame.outbound()
                && session.id == "dst-b"
                && session.continued_from.is_none()
            {
                saw_cleared_meta = true;
            }
        }
        assert!(
            saw_cleared_meta,
            "connected clients must receive a SessionUpdated broadcast with continued_from cleared"
        );
    }

    #[test]
    fn transfer_pending_on_replace_moves_drafts_timers_and_remaining_queue_in_order() {
        let hub = Hub::new();
        let (sched_tx, mut sched_rx) = tokio::sync::mpsc::channel(16);
        hub.set_scheduler_tx(sched_tx);
        for id in ["src", "dst"] {
            hub.create_local_session(
                id.into(),
                "claude-code".into(),
                "/tmp".into(),
                id.into(),
                SessionOrigin::Web,
                false,
            );
        }
        let caller = crate::prompt_origin::RequestCaller::Person;
        let attachment = vec![json!({"type":"image","mimeType":"image/png","data":"AQID"})];
        // Two drafts on source: one plain with attachment, one scheduled with attachment.
        hub.add_draft(
            "src",
            "plain draft".into(),
            attachment.clone(),
            Some("cmid-d1".into()),
            &caller,
        );
        let fire_at_ms = chrono::Utc::now().timestamp_millis() + 60_000;
        hub.schedule_draft(
            "src",
            None,
            Some("cmid-d2".into()),
            "scheduled draft".into(),
            attachment.clone(),
            fire_at_ms,
            crate::core::Delivery::Back,
            &caller,
        );
        // Drain initial arm command from schedule_draft.
        let _ = sched_rx.try_recv();
        let (_, src_drafts) = hub.queue_and_drafts("src", |_| true).unwrap();
        let plain_draft_id = src_drafts[0].id.clone();
        let sched_draft_id = src_drafts[1].id.clone();
        hub.set_queue_editing("src", Some(plain_draft_id.clone()));
        hub.inner
            .sessions
            .lock()
            .get_mut("src")
            .unwrap()
            .deferred_scheduled_drafts
            .push(sched_draft_id.clone());

        // Three queued messages on source (q1 will be consumed as bootstrap).
        hub.submit(
            "src",
            "first queued".into(),
            attachment.clone(),
            Some("cmid-q1".into()),
            &caller,
        );
        hub.submit(
            "src",
            "second queued".into(),
            attachment.clone(),
            Some("cmid-q2".into()),
            &caller,
        );
        hub.submit(
            "src",
            "third queued".into(),
            vec![],
            Some("cmid-q3".into()),
            &caller,
        );
        let (src_queue, _) = hub.queue_and_drafts("src", |_| true).unwrap();
        assert_eq!(src_queue.len(), 3);
        let q1_id = src_queue[0].id.clone();

        // Destination already has its bootstrap prompt at index 0.
        hub.submit_context(
            "dst",
            "first queued".into(),
            attachment.clone(),
            "context-op1".into(),
            &caller,
        );

        // Drain any earlier wakeup/draft scheduler commands emitted during setup.
        while sched_rx.try_recv().is_ok() {}

        hub.transfer_pending_on_replace("src", "dst", Some(&q1_id), &caller);

        let (src_q_after, src_d_after) = hub.queue_and_drafts("src", |_| true).unwrap();
        assert!(src_q_after.is_empty(), "source queue must be emptied");
        assert!(src_d_after.is_empty(), "source drafts must be emptied");
        {
            let sessions = hub.inner.sessions.lock();
            let src = sessions.get("src").unwrap();
            assert!(src.editing.is_none());
            assert!(src.deferred_scheduled_drafts.is_empty());
        }

        let (dst_q_after, dst_d_after) = hub.queue_and_drafts("dst", |_| true).unwrap();
        let dst_q_texts: Vec<&str> = dst_q_after.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(
            dst_q_texts,
            vec!["first queued", "second queued", "third queued"],
            "consumed row must not duplicate; remaining queue appends strictly after bootstrap"
        );
        assert_eq!(dst_q_after[1].cmid.as_deref(), Some("cmid-q2"));
        assert_eq!(dst_q_after[1].content, attachment);
        assert_eq!(dst_q_after[2].cmid.as_deref(), Some("cmid-q3"));

        assert_eq!(dst_d_after.len(), 2);
        assert_eq!(dst_d_after[0].id, plain_draft_id);
        assert_eq!(dst_d_after[0].text, "plain draft");
        assert_eq!(dst_d_after[0].content, attachment);
        assert_eq!(
            dst_d_after[0].origin,
            Some(crate::prompt_origin::DeliveryOrigin::Owner)
        );
        assert_eq!(dst_d_after[1].id, sched_draft_id);
        assert_eq!(dst_d_after[1].text, "scheduled draft");
        assert_eq!(dst_d_after[1].content, attachment);
        assert_eq!(
            dst_d_after[1].schedule.as_ref().unwrap().fire_at_ms,
            fire_at_ms
        );

        // Scheduled timer was cancelled on source and armed on destination.
        let mut cmds = Vec::new();
        while let Ok(cmd) = sched_rx.try_recv() {
            cmds.push(cmd);
        }
        assert!(matches!(
            cmds.as_slice(),
            [
                crate::scheduler::ScheduleCmd::CancelDraft { session_id: s1, draft_id: d1 },
                crate::scheduler::ScheduleCmd::ArmDraft { session_id: s2, draft_id: d2, fire_at_ms: f }
            ] if s1 == "src" && d1 == &sched_draft_id && s2 == "dst" && d2 == &sched_draft_id && *f == fire_at_ms
        ));

        // Now verify restore_drafts_on_cancel_handoff moves drafts & timers back to src.
        hub.restore_drafts_on_cancel_handoff("dst", "src", &caller);
        let (_, dst_d_restored) = hub.queue_and_drafts("dst", |_| true).unwrap();
        let (_, src_d_restored) = hub.queue_and_drafts("src", |_| true).unwrap();
        assert!(dst_d_restored.is_empty());
        assert_eq!(src_d_restored.len(), 2);
        assert_eq!(src_d_restored[0].text, "plain draft");
        assert_eq!(src_d_restored[1].text, "scheduled draft");
        let mut restore_cmds = Vec::new();
        while let Ok(cmd) = sched_rx.try_recv() {
            restore_cmds.push(cmd);
        }
        assert!(matches!(
            restore_cmds.as_slice(),
            [
                crate::scheduler::ScheduleCmd::CancelDraft { session_id: s1, draft_id: d1 },
                crate::scheduler::ScheduleCmd::ArmDraft { session_id: s2, draft_id: d2, fire_at_ms: f }
            ] if s1 == "dst" && d1 == &sched_draft_id && s2 == "src" && d2 == &sched_draft_id && *f == fire_at_ms
        ));
    }

    #[test]
    fn begin_context_edit_allows_staging_next_agent_with_queued_messages() {
        let hub = Hub::new();
        hub.create_local_session(
            "queued-src".into(),
            "claude-code".into(),
            "/tmp".into(),
            "Queued".into(),
            SessionOrigin::Web,
            false,
        );
        hub.submit(
            "queued-src",
            "waiting".into(),
            vec![],
            Some("cmid-1".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        assert_eq!(hub.session_info("queued-src").unwrap().queue_count, 1);
        let guard = hub.begin_context_edit("queued-src", false);
        assert!(
            guard.is_ok(),
            "staging next_agent must succeed even when queue is non-empty"
        );
    }
}
