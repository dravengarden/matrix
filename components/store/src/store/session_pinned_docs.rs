//! Durable, owner-scoped Markdown pins and their current/previous snapshots.
//!
//! The Controller authorizes the source and derives its provenance. This
//! layer owns atomic persistence, admission limits, and snapshot reachability;
//! it does not read a worktree or infer Vasco status.

use std::ops::ControlFlow;

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use self::{
    home::{PinTables, count_of, doc_of},
    rules::{Command, Snapshot},
};
use super::session_presence::Presence;
use super::transcripts::{Find, Kind};
use super::{NullableFieldUpdate, StorageBackend, Store};
use crate::model::short_id;

pub mod home;
mod queries;
pub mod rules;
#[cfg(any(test, feature = "test-support"))]
#[allow(clippy::unwrap_used)]
pub mod sequence;

pub(super) use queries::{purge_session_pins_pg, purge_session_pins_sqlite};

pub const MAX_SNAPSHOT_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_ACTIVE_PINS_PER_SESSION: i64 = 24;
pub const MAX_REFERENCED_SNAPSHOT_BYTES_PER_OWNER: i64 = 32 * 1024 * 1024;
pub const UNPINNED_RETENTION_MS: i64 = 7 * 86_400_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum PinnedDocPresentedBy {
    Human,
    Agent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum PinnedDocStatus {
    Active,
    Unpinned,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum PinnedDocSourceKind {
    VascoSpec,
    WorkspaceFile,
    SessionMessage,
    DraftRef,
    PluginResource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum PinnedDocTitleSource {
    Controller,
    Agent,
    Human,
}

/// Metadata only: listing pins never loads their potentially large snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct SessionPinnedDoc {
    pub id: String,
    pub owner_user_id: String,
    pub session_id: Option<String>,
    pub presented_by: PinnedDocPresentedBy,
    pub status: PinnedDocStatus,
    pub source_kind: PinnedDocSourceKind,
    pub title: String,
    pub title_source: PinnedDocTitleSource,
    pub summary: Option<String>,
    pub change_id: Option<String>,
    pub workspace_path: Option<String>,
    pub message_id: Option<String>,
    pub draft_id: Option<String>,
    pub resource_plugin_id: Option<String>,
    pub resource_kind: Option<String>,
    pub resource_uri: Option<String>,
    pub resource_key: Option<String>,
    pub machine_id: Option<String>,
    pub branch: Option<String>,
    pub worktree_head_sha: Option<String>,
    pub closed_commit_sha: Option<String>,
    pub revision_label: String,
    pub spec_digest: Option<String>,
    pub snapshot_sha: String,
    pub previous_snapshot_sha: Option<String>,
    pub promoted_to_sidebar: bool,
    pub sidebar_folder_id: String,
    pub trashed_at_ms: Option<i64>,
    pub card_id: Option<String>,
    pub card_event_seq: Option<i64>,
    #[serde(default)]
    pub request_feedback: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct SessionDocSnapshot {
    pub owner_user_id: String,
    pub sha256: String,
    pub content_bytes: Vec<u8>,
    pub byte_len: i32,
    pub truncated: bool,
    pub created_at_ms: i64,
}

/// Authoritative provenance of a live read. Refresh and Approve replace these
/// fields together with the snapshot. The first known closing commit is sticky.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PinnedDocRevision {
    pub machine_id: Option<String>,
    pub branch: Option<String>,
    pub worktree_head_sha: Option<String>,
    pub closed_commit_sha: Option<String>,
    pub revision_label: String,
    pub spec_digest: Option<String>,
}

/// Source and display metadata for a new presentation or an explicit update
/// of an existing doc. Identity, origin session, placement and card linkage
/// are managed separately from a presentation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PinnedDocInput {
    pub presented_by: PinnedDocPresentedBy,
    pub source_kind: PinnedDocSourceKind,
    pub title: String,
    pub title_source: PinnedDocTitleSource,
    pub summary: Option<String>,
    pub change_id: Option<String>,
    pub workspace_path: Option<String>,
    pub message_id: Option<String>,
    pub draft_id: Option<String>,
    pub resource_plugin_id: Option<String>,
    pub resource_kind: Option<String>,
    pub resource_uri: Option<String>,
    pub resource_key: Option<String>,
    pub request_feedback: bool,
    pub revision: PinnedDocRevision,
}

/// None (or Unchanged for nullable fields) leaves the existing value intact.
/// A closing commit can be recorded, but a later patch cannot erase it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PinnedDocPlacementUpdate {
    pub status: Option<PinnedDocStatus>,
    pub promoted_to_sidebar: Option<bool>,
    pub sidebar_folder_id: Option<String>,
    pub trashed_at_ms: NullableFieldUpdate<i64>,
    pub closed_commit_sha: Option<String>,
    pub card_id: NullableFieldUpdate<String>,
    pub card_event_seq: NullableFieldUpdate<i64>,
}

/// Admission/lookup failures are distinguishable from storage failures via
/// `anyhow::Error::downcast_ref::<PinnedDocError>()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinnedDocError {
    /// Missing, deleted, or owned by another user.
    SessionNotFound,
    /// Unknown doc or outside the requested owner/session.
    NotFound,
    /// The originating session has been purged; the snapshot is read-only.
    Detached,
    ActiveLimit,
    SnapshotBudgetExceeded,
}

impl std::fmt::Display for PinnedDocError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SessionNotFound => f.write_str("pinned doc session not found"),
            Self::NotFound => f.write_str("pinned doc not found"),
            Self::Detached => f.write_str("detached pinned doc snapshot is read-only"),
            Self::ActiveLimit => write!(
                f,
                "session already has {MAX_ACTIVE_PINS_PER_SESSION} active pinned docs"
            ),
            Self::SnapshotBudgetExceeded => write!(
                f,
                "new pin would exceed the {MAX_REFERENCED_SNAPSHOT_BYTES_PER_OWNER}-byte owner snapshot budget"
            ),
        }
    }
}

impl std::error::Error for PinnedDocError {}

macro_rules! dispatch {
    ($store:expr, $method:ident($($arg:expr),* $(,)?)) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => db.$method($($arg),*).await,
            StorageBackend::Sqlite(db) => db.$method($($arg),*).await,
        }
    };
}

impl Store {
    /// Admit a new session pin, or update the explicit existing pin from that
    /// same session. Only new pins consume a slot and undergo budget admission.
    /// An unknown update id is never re-created. Keep placement, card linkage
    /// and the previous revision of an updated pin.
    pub async fn create_or_update_pinned_doc(
        &self,
        owner_user_id: &str,
        session_id: &str,
        update_doc_id: Option<&str>,
        input: &PinnedDocInput,
        content: &str,
        now_ms: i64,
    ) -> Result<SessionPinnedDoc> {
        self.create_or_update_pinned_doc_preview(
            owner_user_id,
            session_id,
            update_doc_id,
            input,
            content,
            false,
            now_ms,
        )
        .await
    }

    /// Same atomic writer, with explicit truncation evidence from a bounded
    /// physical reader (which may not have the bytes beyond the snapshot cap).
    #[allow(clippy::too_many_arguments)]
    pub async fn create_or_update_pinned_doc_preview(
        &self,
        owner_user_id: &str,
        session_id: &str,
        update_doc_id: Option<&str>,
        input: &PinnedDocInput,
        content: &str,
        truncated: bool,
        now_ms: i64,
    ) -> Result<SessionPinnedDoc> {
        let place = self.stay::<PinTables>().await?;
        if let Some(home) = place.home() {
            if self.session_presence(owner_user_id, session_id).await? != Presence::Live {
                return Err(PinnedDocError::SessionNotFound.into());
            }
            let text = Snapshot::prepare(content, truncated);
            let snapshot = text.meta(now_ms)?;
            let present = |pins: &rules::Pins| {
                let id = if let Some(id) = update_doc_id {
                    id.to_owned()
                } else {
                    pins.check_active_slot(session_id)?;
                    short_id::mint_m("doc")
                };
                Ok(Command::PinPresent {
                    id,
                    is_new: update_doc_id.is_none(),
                    session: session_id.to_owned(),
                    input: Box::new(input.clone()),
                    snapshot,
                    now_ms,
                })
            };
            let reply = self.change_pins(home, owner_user_id, Some(&text), present);
            return doc_of(reply.await?);
        }
        dispatch!(
            self,
            create_or_update_pinned_doc(
                owner_user_id,
                session_id,
                update_doc_id,
                input,
                content,
                truncated,
                now_ms,
            )
        )
    }

    /// Reload or approve a live doc, retaining its preceding distinct stored
    /// snapshot. Existing pins can refresh even above the new-pin byte budget.
    pub async fn refresh_pinned_doc_snapshot(
        &self,
        owner_user_id: &str,
        doc_id: &str,
        revision: &PinnedDocRevision,
        content: &str,
        now_ms: i64,
    ) -> Result<SessionPinnedDoc> {
        self.refresh_pinned_doc_snapshot_preview(
            owner_user_id,
            doc_id,
            revision,
            content,
            false,
            now_ms,
        )
        .await
    }

    pub async fn refresh_pinned_doc_snapshot_preview(
        &self,
        owner_user_id: &str,
        doc_id: &str,
        revision: &PinnedDocRevision,
        content: &str,
        truncated: bool,
        now_ms: i64,
    ) -> Result<SessionPinnedDoc> {
        let place = self.stay::<PinTables>().await?;
        if let Some(home) = place.home() {
            let text = Snapshot::prepare(content, truncated);
            let command = Command::PinRefresh {
                id: doc_id.to_owned(),
                revision: revision.clone(),
                snapshot: text.meta(now_ms)?,
                now_ms,
            };
            let reply = self.change_pins(home, owner_user_id, Some(&text), |_| Ok(command));
            return doc_of(reply.await?);
        }
        dispatch!(
            self,
            refresh_pinned_doc_snapshot(
                owner_user_id,
                doc_id,
                revision,
                content,
                truncated,
                now_ms
            )
        )
    }

    /// The session may have left the live Hub before its durable purge
    /// detaches sidebar pins. Prove the retained row is still owned by this
    /// user without treating an arbitrary unknown Session as deleted.
    pub async fn pinned_doc_origin_deleted(&self, owner: &str, session: &str) -> Result<bool> {
        Ok(self.session_presence(owner, session).await? == Presence::Deleted)
    }

    /// Find a root assistant message's first durable chunk by its native ID.
    /// Clients without native IDs use the Session-qualified event sequence.
    pub async fn pinned_doc_message_anchor(
        &self,
        owner: &str,
        session: &str,
        message_id: &str,
    ) -> Result<Option<i64>> {
        if self.session_presence(owner, session).await? != Presence::Live {
            return Ok(None);
        }
        let mut anchor = None;
        let chunks = Find {
            kinds: &[Kind::Update("agent_message_chunk")],
            ..Find::default()
        };
        let mut rows = self.transcript(session).await?;
        rows.each(chunks, |row| {
            let subagent = row.payload.pointer("/update/_cowboy/subagent");
            if row.text("/update/messageId") != Some(message_id)
                || subagent.is_some_and(|value| !value.is_null())
            {
                return ControlFlow::Continue(());
            }
            anchor = Some(row.seq);
            ControlFlow::Break(())
        })
        .await
        .context("read pinned assistant message anchor")?;
        Ok(anchor.map(i64::try_from).transpose()?)
    }

    pub async fn get_pinned_doc(
        &self,
        owner_user_id: &str,
        doc_id: &str,
    ) -> Result<Option<SessionPinnedDoc>> {
        let place = self.stay::<PinTables>().await?;
        if let Some(home) = place.home() {
            return home::document(home, owner_user_id, doc_id).await;
        }
        dispatch!(self, get_pinned_doc(owner_user_id, doc_id))
    }

    pub async fn get_pinned_doc_snapshot(
        &self,
        owner_user_id: &str,
        sha256: &str,
    ) -> Result<Option<SessionDocSnapshot>> {
        let place = self.stay::<PinTables>().await?;
        if let Some(home) = place.home() {
            return home::snapshot(home, owner_user_id, sha256).await;
        }
        dispatch!(self, get_pinned_doc_snapshot(owner_user_id, sha256))
    }

    /// Active session pins, newest update first; retained unpinned rows are
    /// accessible by id but do not show up as tabs.
    pub async fn list_session_pinned_docs(
        &self,
        owner_user_id: &str,
        session_id: &str,
    ) -> Result<Vec<SessionPinnedDoc>> {
        let place = self.stay::<PinTables>().await?;
        if let Some(home) = place.home() {
            let active = |doc: &SessionPinnedDoc| doc.status == PinnedDocStatus::Active;
            return home::list(home, owner_user_id, Some(session_id), active).await;
        }
        dispatch!(self, list_session_pinned_docs(owner_user_id, session_id))
    }

    /// Active agent-presented pins requesting human review/feedback for one
    /// session, ordered newest first. Pure DB query; no worktree I/O.
    pub async fn list_session_pending_feedback_docs(
        &self,
        owner_user_id: &str,
        session_id: &str,
    ) -> Result<Vec<SessionPinnedDoc>> {
        let place = self.stay::<PinTables>().await?;
        if let Some(home) = place.home() {
            let pending = |doc: &SessionPinnedDoc| {
                doc.status == PinnedDocStatus::Active
                    && doc.presented_by == PinnedDocPresentedBy::Agent
                    && doc.request_feedback
            };
            return home::list(home, owner_user_id, Some(session_id), pending).await;
        }
        dispatch!(
            self,
            list_session_pending_feedback_docs(owner_user_id, session_id)
        )
    }

    /// All promoted rows, including detached and trashed docs. Sidebar and
    /// Trash projections can filter this metadata without loading snapshots.
    pub async fn list_sidebar_pinned_docs(
        &self,
        owner_user_id: &str,
    ) -> Result<Vec<SessionPinnedDoc>> {
        let place = self.stay::<PinTables>().await?;
        if let Some(home) = place.home() {
            let promoted = |doc: &SessionPinnedDoc| doc.promoted_to_sidebar;
            let mut docs = home::list(home, owner_user_id, None, promoted).await?;
            docs.sort_by(|a, b| a.sidebar_folder_id.cmp(&b.sidebar_folder_id));
            return Ok(docs);
        }
        dispatch!(self, list_sidebar_pinned_docs(owner_user_id))
    }

    /// Placement and notice linkage do not consume snapshot budget. Re-pinning
    /// an unpinned row does need a free active slot in its originating session.
    pub async fn update_pinned_doc_placement(
        &self,
        owner_user_id: &str,
        doc_id: &str,
        update: &PinnedDocPlacementUpdate,
        now_ms: i64,
    ) -> Result<SessionPinnedDoc> {
        let place = self.stay::<PinTables>().await?;
        if let Some(home) = place.home() {
            let command = Command::PinPlace {
                id: doc_id.to_owned(),
                update: update.clone(),
                now_ms,
            };
            let reply = self.change_pins(home, owner_user_id, None, |_| Ok(command));
            return doc_of(reply.await?);
        }
        dispatch!(
            self,
            update_pinned_doc_placement(owner_user_id, doc_id, update, now_ms)
        )
    }

    /// Permanently delete a doc and collect its now-unreferenced snapshots.
    /// Returns false if the owner has no such doc.
    pub async fn delete_pinned_doc(&self, owner_user_id: &str, doc_id: &str) -> Result<bool> {
        let place = self.stay::<PinTables>().await?;
        if let Some(home) = place.home() {
            let id = doc_id.to_owned();
            let delete = |_: &rules::Pins| Ok(Command::PinDelete { id });
            let reply = self.change_pins(home, owner_user_id, None, delete);
            return Ok(count_of(&reply.await?)? != 0);
        }
        dispatch!(self, delete_pinned_doc(owner_user_id, doc_id))
    }

    /// Hard-delete unpinned non-sidebar rows (`promoted_to_sidebar = FALSE`) at
    /// or before the supplied retention cutoff, leaving sidebar docs intact.
    pub async fn purge_expired_unpinned_docs(&self, retention_cutoff_ms: i64) -> Result<u64> {
        let place = self.stay::<PinTables>().await?;
        if let Some(home) = place.home() {
            return self.expire_pins(home, retention_cutoff_ms).await;
        }
        dispatch!(self, purge_expired_unpinned_docs(retention_cutoff_ms))
    }

    /// Move docs from a removed folder to explicit Top level. Preserve Trash
    /// timestamps so already-trashed docs stay in Trash rather than resurfacing.
    pub async fn clear_sidebar_folder_for_pinned_docs(
        &self,
        owner_user_id: &str,
        folder_id: &str,
        now_ms: i64,
    ) -> Result<u64> {
        if folder_id.is_empty() {
            return Ok(0);
        }
        let place = self.stay::<PinTables>().await?;
        if let Some(home) = place.home() {
            let command = Command::PinClearFolder {
                folder: folder_id.to_owned(),
                now_ms,
            };
            let reply = self.change_pins(home, owner_user_id, None, |_| Ok(command));
            return count_of(&reply.await?);
        }
        dispatch!(
            self,
            clear_sidebar_folder_for_pinned_docs(owner_user_id, folder_id, now_ms)
        )
    }
}

#[cfg(test)]
mod tests;
