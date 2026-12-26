//! Single-transaction atomic session-draft Trash archive & restore staging.
//!
//! Both removal and restore hold `in_flight_pending_commits` (preventing any
//! concurrent `StoreWrite::UpdatePending` for the session) and
//! `activating_recovery_drafts` (preventing concurrent edits, schedules,
//! sends, or steers) while a request-independent task flushes the writer
//! barrier, executes ONE atomic SQL transaction across `sessions` and
//! `draft_documents`, and then commits or aborts Hub memory deterministically.

mod between;

use std::sync::Weak;

use super::*;

/// Drafts that nobody may edit, send or remove now.
#[derive(Default)]
pub(in crate::core) struct LockedDrafts {
    ids: HashSet<String>,
    /// It is not known which one is locked. So all are, new ones too.
    all: bool,
}

impl LockedDrafts {
    pub fn contains(&self, id: &str) -> bool {
        self.all || self.ids.contains(id)
    }

    pub fn locks_any(&self) -> bool {
        self.all || !self.ids.is_empty()
    }

    pub fn insert(&mut self, id: String) {
        self.ids.insert(id);
    }

    pub fn remove(&mut self, id: &str) {
        self.ids.remove(id);
    }
}

/// RAII reservation holding `draft_id` in `activating_recovery_drafts` across
/// an atomic Trash archive transfer. If a scheduled draft's fire timer elapsed
/// while reserved and the transfer aborted (leaving the draft in place), Drop
/// re-triggers `fire_scheduled_draft` so the overdue draft is not stranded.
pub struct DraftTransferReservation {
    hub: Weak<HubInner>,
    session_id: String,
    draft_id: String,
}

impl Drop for DraftTransferReservation {
    fn drop(&mut self) {
        let Some(inner) = self.hub.upgrade() else {
            return;
        };
        let should_refire = {
            let mut sessions = inner.sessions.lock();
            if let Some(s) = sessions.get_mut(&self.session_id) {
                s.activating_recovery_drafts.remove(&self.draft_id);
                s.deferred_scheduled_drafts
                    .iter()
                    .any(|id| id == &self.draft_id)
                    && s.drafts.iter().any(|m| m.id == self.draft_id)
            } else {
                false
            }
        };
        if should_refire {
            let hub = Hub { inner };
            hub.fire_scheduled_draft(&self.session_id, &self.draft_id);
        }
    }
}

enum DraftTransferKind {
    Remove {
        draft_id: String,
        had_schedule: bool,
    },
    Insert(Box<QueuedMessage>),
}

/// Non-mutating commit guard holding `in_flight_pending_commits` for one
/// session across a single-transaction atomic archive or restore.
pub struct PendingDraftTransferCommit {
    hub: Weak<HubInner>,
    active: bool,
    session_id: String,
    kind: DraftTransferKind,
    /// See [`Hub::hold_restored_draft`].
    hold: bool,
}

impl PendingDraftTransferCommit {
    /// Hold the new row from the moment it appears.
    pub const fn hold(&mut self) {
        self.hold = true;
    }
}

impl Drop for PendingDraftTransferCommit {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        if let Some(inner) = self.hub.upgrade() {
            let hub = Hub { inner };
            let sid = self.session_id.clone();
            let mut sessions = hub.inner.sessions.lock();
            let mut claims = hub.inner.notice_claims.lock();
            if let Some(s) = sessions.get_mut(&sid) {
                hub.finish_in_flight_pending_commit(&sid, s, &mut claims);
            } else {
                claims.in_flight_pending_commits.remove(&sid);
            }
        }
    }
}

impl Hub {
    /// Keep a draft that came back from the Trash as it is until the library
    /// has ended the transfer. Everything that would change, send or remove a
    /// draft looks at the same set. `draft` is the `cmid` of the row, or its ID
    /// if it has none. Returns whether the session has it.
    pub fn hold_restored_draft(&self, session_id: &str, draft: &str) -> bool {
        self.with_restored_draft(session_id, draft, |s, id| {
            s.activating_recovery_drafts.insert(id);
        })
    }

    /// Hold every draft of a session until the next start, because it cannot be
    /// read which one the library still has. Returns whether the session is
    /// loaded.
    pub fn hold_all_drafts(&self, session_id: &str) -> bool {
        let mut sessions = self.inner.sessions.lock();
        let found = sessions.get_mut(session_id);
        found.is_some_and(|s| {
            s.activating_recovery_drafts.all = true;
            true
        })
    }

    /// The library has ended the transfer.
    pub fn release_restored_draft(&self, session_id: &str, draft: &str) {
        self.with_restored_draft(session_id, draft, |s, id| {
            s.activating_recovery_drafts.remove(&id);
        });
    }

    fn with_restored_draft(
        &self,
        session_id: &str,
        draft: &str,
        change: impl FnOnce(&mut Session, String),
    ) -> bool {
        if self.refuses_actor(session_id, None) {
            return false;
        }
        let mut sessions = self.inner.sessions.lock();
        let Some(s) = sessions.get_mut(session_id) else {
            return false;
        };
        let is_it = |row: &&QueuedMessage| row.cmid.as_ref().unwrap_or(&row.id) == draft;
        let Some(id) = s.drafts.iter().find(is_it).map(|row| row.id.clone()) else {
            return false;
        };
        change(s, id);
        true
    }

    /// Reserve one authoritative session draft in `activating_recovery_drafts`
    /// after verifying full ordinary session mutability (live, non-trashed,
    /// non-closing, non-system, non-managed-child) so no concurrent edit,
    /// schedule, move, send, or steer can mutate or dispatch it during transfer.
    pub fn reserve_draft_for_transfer(
        &self,
        session_id: &str,
        identity: &str,
    ) -> Result<Option<(QueuedMessage, DraftTransferReservation)>, &'static str> {
        if self.refuses_actor(session_id, None) {
            return Err(ACTOR_REFUSAL);
        }
        if self.is_managed_child(session_id) {
            return Err("Managed child sessions cannot modify drafts");
        }
        let mut sessions = self.inner.sessions.lock();
        let Some(session) = sessions.get_mut(session_id) else {
            return Ok(None);
        };
        if session.meta.closing {
            return Err("Session is being deleted");
        }
        if session.trash_pending || session.meta.trashed_at_ms.is_some() {
            return Err("This session is in Trash. Restore it to continue.");
        }
        if session.meta.system {
            return Err("System sessions cannot modify drafts");
        }
        let Some(row) = session
            .drafts
            .iter()
            .find(|row| row.id == identity || row.cmid.as_deref() == Some(identity))
            .cloned()
        else {
            return Ok(None);
        };
        if session.activating_recovery_drafts.contains(&row.id)
            || session
                .steer_reservations
                .values()
                .any(|r| r.row_id == row.id)
        {
            return Err("This draft is currently sending or moving; try again");
        }
        session.activating_recovery_drafts.insert(row.id.clone());
        Ok(Some((
            row.clone(),
            DraftTransferReservation {
                hub: Arc::downgrade(&self.inner),
                session_id: session_id.to_owned(),
                draft_id: row.id,
            },
        )))
    }

    /// Install `in_flight_pending_commits` and build the post-removal
    /// `(queue, drafts)` preview for an atomic SQL transaction without mutating
    /// Hub memory or enqueueing a separate write-behind `UpdatePending`.
    pub fn stage_atomic_draft_removal(
        &self,
        session_id: &str,
        draft_id: &str,
    ) -> Result<
        (
            Vec<QueuedMessage>,
            Vec<QueuedMessage>,
            PendingDraftTransferCommit,
        ),
        &'static str,
    > {
        if self.refuses_actor(session_id, None) {
            return Err(ACTOR_REFUSAL);
        }
        let mut sessions = self.inner.sessions.lock();
        let Some(s) = sessions.get_mut(session_id) else {
            return Err("Session no longer exists");
        };
        if s.meta.closing || s.trash_pending || s.meta.trashed_at_ms.is_some() || s.meta.system {
            return Err("Session is not mutable");
        }
        let Some(pos) = s.drafts.iter().position(|m| m.id == draft_id) else {
            return Err("Draft no longer exists");
        };
        let had_schedule = s.drafts[pos].schedule.is_some();
        let mut claims = self.inner.notice_claims.lock();
        if claims.in_flight_pending_commits.contains_key(session_id) {
            return Err("Another pending queue update is in progress; try again");
        }
        let preview_queue = Self::durable_queue_snapshot(s);
        let mut preview_drafts = s.drafts.clone();
        preview_drafts.remove(pos);
        claims
            .in_flight_pending_commits
            .insert(session_id.to_owned(), Default::default());
        Ok((
            preview_queue,
            preview_drafts,
            PendingDraftTransferCommit {
                hub: Arc::downgrade(&self.inner),
                active: true,
                session_id: session_id.to_owned(),
                kind: DraftTransferKind::Remove {
                    draft_id: draft_id.to_owned(),
                    had_schedule,
                },
                hold: false,
            },
        ))
    }

    /// Install `in_flight_pending_commits` and build the post-restore
    /// `(row_id, queue, drafts)` preview for an atomic SQL transaction without
    /// mutating Hub memory. Preserves `origin` verbatim (including `None`) and
    /// `recovery-*` classification (R3-4, R3-14, R3-17).
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    pub fn stage_atomic_draft_restore(
        &self,
        session_id: &str,
        text: String,
        content: Vec<serde_json::Value>,
        cmid: String,
        origin: Option<crate::prompt_origin::DeliveryOrigin>,
        is_recovery: bool,
    ) -> Result<
        (
            String,
            Vec<QueuedMessage>,
            Vec<QueuedMessage>,
            PendingDraftTransferCommit,
        ),
        String,
    > {
        if self.refuses_actor(session_id, None) {
            return Err(ACTOR_REFUSAL.into());
        }
        if self.reject_reserved_notice_cmid(session_id, Some(&cmid)) {
            return Err("Invalid restore operation id".into());
        }
        if self.is_managed_child(session_id) {
            return Err("Managed child sessions cannot receive restored drafts".into());
        }
        let mut sessions = self.inner.sessions.lock();
        let Some(s) = sessions.get_mut(session_id) else {
            return Err("Source session no longer exists".into());
        };
        if s.meta.closing {
            return Err("Source session is being deleted".into());
        }
        if s.trash_pending || s.meta.trashed_at_ms.is_some() {
            return Err("Source session is in Trash. Restore it first.".into());
        }
        if s.meta.system {
            return Err("System sessions cannot receive restored drafts".into());
        }
        let mut claims = self.inner.notice_claims.lock();
        if claims.in_flight_pending_commits.contains_key(session_id) {
            return Err("Another pending queue update is in progress; try again".into());
        }
        let id = if is_recovery {
            crate::model::short_id::mint_m("recovery")
        } else {
            crate::model::short_id::mint_m("draft")
        };
        let row = QueuedMessage {
            id: id.clone(),
            text,
            content,
            cmid: Some(cmid),
            schedule: None,
            origin,
            initiator: None,
            explicit: None,
        };
        let preview_queue = Self::durable_queue_snapshot(s);
        let mut preview_drafts = s.drafts.clone();
        preview_drafts.push(row.clone());
        claims
            .in_flight_pending_commits
            .insert(session_id.to_owned(), Default::default());
        Ok((
            id,
            preview_queue,
            preview_drafts,
            PendingDraftTransferCommit {
                hub: Arc::downgrade(&self.inner),
                active: true,
                session_id: session_id.to_owned(),
                kind: DraftTransferKind::Insert(Box::new(row)),
                hold: false,
            },
        ))
    }

    /// Snapshot the current post-barrier `(queue, drafts)` under the held
    /// `in_flight_pending_commits` fence right before entering the atomic SQL tx.
    pub fn snapshot_for_staged_transfer(
        &self,
        commit: &PendingDraftTransferCommit,
    ) -> Result<(Vec<QueuedMessage>, Vec<QueuedMessage>), &'static str> {
        if self.refuses_actor(&commit.session_id, None) {
            return Err(ACTOR_REFUSAL);
        }
        let sessions = self.inner.sessions.lock();
        let Some(s) = sessions.get(&commit.session_id) else {
            return Err("Session no longer exists");
        };
        if s.meta.closing || s.trash_pending || s.meta.trashed_at_ms.is_some() || s.meta.system {
            return Err("Session is no longer mutable");
        }
        let queue = Self::durable_queue_snapshot(s);
        let mut drafts = s.drafts.clone();
        match &commit.kind {
            DraftTransferKind::Remove { draft_id, .. } => {
                let Some(pos) = drafts.iter().position(|m| m.id == *draft_id) else {
                    return Err("Draft no longer exists");
                };
                drafts.remove(pos);
            }
            DraftTransferKind::Insert(row) => {
                if !drafts.iter().any(|m| m.id == row.id) {
                    drafts.push((**row).clone());
                }
            }
        }
        Ok((queue, drafts))
    }

    pub fn commit_durable_draft_transfer(&self, commit: &mut PendingDraftTransferCommit) {
        if !commit.active {
            return;
        }
        commit.active = false;
        let sid = commit.session_id.clone();
        let (snapshot, cancel_timer) = {
            let mut sessions = self.inner.sessions.lock();
            let mut claims = self.inner.notice_claims.lock();
            if let Some(s) = sessions.get_mut(&sid) {
                let mut cancel_timer = None;
                match &commit.kind {
                    DraftTransferKind::Remove {
                        draft_id,
                        had_schedule,
                    } => {
                        s.drafts.retain(|m| m.id != *draft_id);
                        s.deferred_scheduled_drafts.retain(|d| d != draft_id);
                        if s.editing.as_deref() == Some(draft_id.as_str()) {
                            s.editing = None;
                            s.editing_token = None;
                        }
                        if *had_schedule {
                            cancel_timer = Some(draft_id.clone());
                        }
                    }
                    DraftTransferKind::Insert(row) => {
                        if !s.drafts.iter().any(|m| m.id == row.id) {
                            s.drafts.push((**row).clone());
                        }
                        if commit.hold {
                            s.activating_recovery_drafts.insert(row.id.clone());
                        }
                    }
                }
                let snap = (s.queue.clone(), s.drafts.clone());
                self.finish_in_flight_pending_commit(&sid, s, &mut claims);
                (Some(snap), cancel_timer)
            } else {
                claims.in_flight_pending_commits.remove(&sid);
                (None, None)
            }
        };
        if let Some((q, d)) = snapshot {
            self.broadcast_pending_snapshot(&sid, &q, &d);
            if let Some(draft_id) = cancel_timer {
                self.cancel_draft_timer(&sid, &draft_id);
                self.broadcast_session(&sid);
            }
        }
    }

    pub fn abort_durable_draft_transfer(&self, commit: &mut PendingDraftTransferCommit) {
        if !commit.active {
            return;
        }
        commit.active = false;
        let sid = commit.session_id.clone();
        let mut sessions = self.inner.sessions.lock();
        let mut claims = self.inner.notice_claims.lock();
        if let Some(s) = sessions.get_mut(&sid) {
            self.finish_in_flight_pending_commit(&sid, s, &mut claims);
        } else {
            claims.in_flight_pending_commits.remove(&sid);
        }
    }
}
