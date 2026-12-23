use crate::store::observed_sql as sql;
use std::collections::BTreeSet;

use anyhow::{Context as _, Result};
use sha2::{Digest as _, Sha256};
use sqlx::{Postgres, Sqlite, Transaction};

use super::{
    MAX_ACTIVE_PINS_PER_SESSION, MAX_REFERENCED_SNAPSHOT_BYTES_PER_OWNER, MAX_SNAPSHOT_BYTES,
    PinnedDocError, PinnedDocInput, PinnedDocPlacementUpdate, PinnedDocRevision, PinnedDocStatus,
    SessionDocSnapshot, SessionPinnedDoc,
};
use crate::model::short_id;
use crate::store::{NullableFieldUpdate, PostgresStorage, SqliteStorage};

struct Snapshot<'a> {
    sha256: String,
    bytes: &'a [u8],
    truncated: bool,
}

impl<'a> Snapshot<'a> {
    fn prepare(content: &'a str, truncated: bool) -> Self {
        let end = content.floor_char_boundary(content.len().min(MAX_SNAPSHOT_BYTES));
        let bytes = &content.as_bytes()[..end];
        Self {
            sha256: format!("{:x}", Sha256::digest(bytes)),
            bytes,
            truncated: truncated || end < content.len(),
        }
    }
}

impl SessionPinnedDoc {
    fn new(owner: &str, session: &str, input: &PinnedDocInput, sha256: &str, now_ms: i64) -> Self {
        Self {
            id: short_id::mint_m("doc"),
            owner_user_id: owner.to_owned(),
            session_id: Some(session.to_owned()),
            presented_by: input.presented_by,
            status: PinnedDocStatus::Active,
            source_kind: input.source_kind,
            title: input.title.clone(),
            title_source: input.title_source,
            summary: input.summary.clone(),
            change_id: input.change_id.clone(),
            workspace_path: input.workspace_path.clone(),
            message_id: input.message_id.clone(),
            draft_id: input.draft_id.clone(),
            resource_plugin_id: input.resource_plugin_id.clone(),
            resource_kind: input.resource_kind.clone(),
            resource_uri: input.resource_uri.clone(),
            resource_key: input.resource_key.clone(),
            machine_id: input.revision.machine_id.clone(),
            branch: input.revision.branch.clone(),
            worktree_head_sha: input.revision.worktree_head_sha.clone(),
            closed_commit_sha: input.revision.closed_commit_sha.clone(),
            revision_label: input.revision.revision_label.clone(),
            spec_digest: input.revision.spec_digest.clone(),
            snapshot_sha: sha256.to_owned(),
            previous_snapshot_sha: None,
            promoted_to_sidebar: false,
            sidebar_folder_id: String::new(),
            trashed_at_ms: None,
            card_id: None,
            card_event_seq: None,
            request_feedback: input.request_feedback,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        }
    }

    fn update_presentation(&mut self, input: &PinnedDocInput, sha256: &str, now_ms: i64) {
        self.presented_by = input.presented_by;
        self.source_kind = input.source_kind;
        self.title.clone_from(&input.title);
        self.title_source = input.title_source;
        self.summary.clone_from(&input.summary);
        self.change_id.clone_from(&input.change_id);
        self.workspace_path.clone_from(&input.workspace_path);
        self.message_id.clone_from(&input.message_id);
        self.draft_id.clone_from(&input.draft_id);
        self.resource_plugin_id
            .clone_from(&input.resource_plugin_id);
        self.resource_kind.clone_from(&input.resource_kind);
        self.resource_uri.clone_from(&input.resource_uri);
        self.resource_key.clone_from(&input.resource_key);
        self.request_feedback = input.request_feedback;
        self.refresh(&input.revision, sha256, now_ms);
    }

    fn refresh(&mut self, revision: &PinnedDocRevision, sha256: &str, now_ms: i64) {
        // Re-reading identical bytes must not erase the useful previous diff.
        if self.snapshot_sha != sha256 {
            self.previous_snapshot_sha =
                Some(std::mem::replace(&mut self.snapshot_sha, sha256.to_owned()));
        }
        self.machine_id.clone_from(&revision.machine_id);
        self.branch.clone_from(&revision.branch);
        self.worktree_head_sha
            .clone_from(&revision.worktree_head_sha);
        if self.closed_commit_sha.is_none() {
            self.closed_commit_sha
                .clone_from(&revision.closed_commit_sha);
        }
        self.revision_label.clone_from(&revision.revision_label);
        self.spec_digest.clone_from(&revision.spec_digest);
        self.updated_at_ms = now_ms;
    }

    fn update_placement(&mut self, update: &PinnedDocPlacementUpdate) {
        if let Some(status) = update.status {
            self.status = status;
        }
        if let Some(promoted) = update.promoted_to_sidebar {
            self.promoted_to_sidebar = promoted;
        }
        if let Some(folder) = &update.sidebar_folder_id {
            self.sidebar_folder_id.clone_from(folder);
        }
        if let NullableFieldUpdate::Set(trashed) = update.trashed_at_ms {
            self.trashed_at_ms = trashed;
        }
        if self.closed_commit_sha.is_none() {
            self.closed_commit_sha.clone_from(&update.closed_commit_sha);
        }
        if let NullableFieldUpdate::Set(card_id) = &update.card_id {
            self.card_id.clone_from(card_id);
        }
        if let NullableFieldUpdate::Set(seq) = update.card_event_seq {
            self.card_event_seq = seq;
        }
    }
}

// PG writers serialize per owner for budget admission, deduplication, and
// snapshot reachability. Readers need not take this lock. New presentations
// first lock their live session row, in the same order as session purge; every
// other doc writer takes only the owner lock and never locks a session row.
// Sweeps taking multiple owner locks do so in sorted owner order.
async fn lock_owner_pg(tx: &mut Transaction<'_, Postgres>, owner: &str) -> Result<()> {
    sql::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("session-pinned-docs:{owner}"))
        .execute(&mut **tx)
        .await
        .context("lock pinned doc owner")?;
    Ok(())
}

// SQLite's BEGIN IMMEDIATE already serializes every write transaction.
fn lock_owner_sqlite(
    _tx: &mut Transaction<'_, Sqlite>,
    _owner: &str,
) -> std::future::Ready<Result<()>> {
    std::future::ready(Ok(()))
}

const SELECT_DOC: &str = "SELECT * FROM session_pinned_docs WHERE owner_user_id = $1 AND id = $2";
const INSERT_DOC: &str = "INSERT INTO session_pinned_docs (
    id, owner_user_id, presented_by, source_kind, title, title_source, summary,
    change_id, workspace_path, message_id, draft_id, machine_id, branch,
    worktree_head_sha, closed_commit_sha, revision_label, spec_digest, snapshot_sha,
    previous_snapshot_sha, request_feedback, updated_at_ms,
    resource_plugin_id, resource_kind, resource_uri, resource_key, session_id, created_at_ms
) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11,
          $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23, $24, $25, $26, $27)";
const UPDATE_DOC: &str = "UPDATE session_pinned_docs SET
    presented_by = $3, source_kind = $4, title = $5, title_source = $6,
    summary = $7, change_id = $8, workspace_path = $9, message_id = $10,
    draft_id = $11, machine_id = $12, branch = $13, worktree_head_sha = $14,
    closed_commit_sha = $15, revision_label = $16, spec_digest = $17,
    snapshot_sha = $18, previous_snapshot_sha = $19, request_feedback = $20, updated_at_ms = $21,
    resource_plugin_id = $22, resource_kind = $23, resource_uri = $24, resource_key = $25
    WHERE id = $1 AND owner_user_id = $2";

const REFERENCED_SNAPSHOTS: &str = "EXISTS (
    SELECT 1 FROM session_pinned_docs p
    WHERE p.owner_user_id = $1
      AND (p.snapshot_sha = session_doc_snapshots.sha256
           OR p.previous_snapshot_sha = session_doc_snapshots.sha256)
)";

// Both backends use the exact same reachability, cap, and mutation queries.
// Only transaction acquisition, owner locking and the live-session check
// differ. In particular we never depend on a session FK cascade here.
macro_rules! implementation {
    ($storage:ty, $db:ty, $begin:literal, $lock_owner:ident, $live_session:literal, $deleted_session:literal) => {
        impl $storage {
            #[allow(clippy::too_many_arguments)]
            pub(super) async fn create_or_update_pinned_doc(
                &self,
                owner: &str,
                session: &str,
                update_doc_id: Option<&str>,
                input: &PinnedDocInput,
                content: &str,
                truncated: bool,
                now_ms: i64,
            ) -> Result<SessionPinnedDoc> {
                let snapshot = Snapshot::prepare(content, truncated);
                let mut tx = sql::labeled_begin(&self.pool, $begin, "session_pinned_docs::create_or_update_pinned_doc").await?;
                if sql::query_scalar::<_, String>($live_session)
                    .bind(session)
                    .bind(owner)
                    .fetch_optional(&mut *tx)
                    .await?
                    .is_none()
                {
                    return Err(PinnedDocError::SessionNotFound.into());
                }
                $lock_owner(&mut tx, owner).await?;

                let is_new = update_doc_id.is_none();
                let doc = if let Some(id) = update_doc_id {
                    let mut doc = Self::read_doc_tx(&mut tx, owner, id).await?;
                    if doc.session_id.as_deref() != Some(session) {
                        return Err(PinnedDocError::NotFound.into());
                    }
                    doc.update_presentation(input, &snapshot.sha256, now_ms);
                    doc
                } else {
                    Self::check_active_slot_tx(&mut tx, owner, session).await?;
                    SessionPinnedDoc::new(owner, session, input, &snapshot.sha256, now_ms)
                };
                Self::put_snapshot_tx(&mut tx, owner, &snapshot, now_ms).await?;
                Self::save_doc_tx(&mut tx, &doc, is_new).await?;
                // Decide admission from the actual prospective referenced set,
                // including previous versions, but not legacy/orphaned bytes.
                // Rejections roll back both the pin and snapshot insert.
                if is_new && Self::referenced_bytes_tx(&mut tx, owner).await?
                    > MAX_REFERENCED_SNAPSHOT_BYTES_PER_OWNER
                {
                    sql::rollback(tx).await?;
                    return Err(PinnedDocError::SnapshotBudgetExceeded.into());
                }
                Self::gc_snapshots_tx(&mut tx, owner).await?;
                sql::commit(tx).await?;
                Ok(doc)
            }

            pub(super) async fn refresh_pinned_doc_snapshot(
                &self,
                owner: &str,
                id: &str,
                revision: &PinnedDocRevision,
                content: &str,
                truncated: bool,
                now_ms: i64,
            ) -> Result<SessionPinnedDoc> {
                let snapshot = Snapshot::prepare(content, truncated);
                let mut tx = sql::labeled_begin(&self.pool, $begin, "session_pinned_docs::refresh_pinned_doc_snapshot").await?;
                $lock_owner(&mut tx, owner).await?;
                let mut doc = Self::read_doc_tx(&mut tx, owner, id).await?;
                if doc.session_id.is_none() {
                    return Err(PinnedDocError::Detached.into());
                }
                Self::put_snapshot_tx(&mut tx, owner, &snapshot, now_ms).await?;
                doc.refresh(revision, &snapshot.sha256, now_ms);
                Self::save_doc_tx(&mut tx, &doc, false).await?;
                Self::gc_snapshots_tx(&mut tx, owner).await?;
                sql::commit(tx).await?;
                Ok(doc)
            }

            pub(super) async fn pinned_doc_origin_deleted(
                &self,
                owner: &str,
                session: &str,
            ) -> Result<bool> {
                sql::query_scalar($deleted_session)
                    .bind(session)
                    .bind(owner)
                    .fetch_one(&self.pool)
                    .await
                    .context("authorize retained pinned doc origin")
            }

            pub(super) async fn get_pinned_doc(
                &self,
                owner: &str,
                id: &str,
            ) -> Result<Option<SessionPinnedDoc>> {
                sql::query_as(SELECT_DOC)
                    .bind(owner)
                    .bind(id)
                    .fetch_optional(&self.pool)
                    .await
                    .context("read pinned doc")
            }

            pub(super) async fn get_pinned_doc_snapshot(
                &self,
                owner: &str,
                sha256: &str,
            ) -> Result<Option<SessionDocSnapshot>> {
                sql::query_as(
                    "SELECT * FROM session_doc_snapshots WHERE owner_user_id = $1 AND sha256 = $2",
                )
                .bind(owner)
                .bind(sha256)
                .fetch_optional(&self.pool)
                .await
                .context("read pinned doc snapshot")
            }

            pub(super) async fn list_session_pinned_docs(
                &self,
                owner: &str,
                session: &str,
            ) -> Result<Vec<SessionPinnedDoc>> {
                sql::query_as(
                    "SELECT * FROM session_pinned_docs WHERE owner_user_id = $1 AND session_id = $2 \
                      AND status = 'active' ORDER BY updated_at_ms DESC, id",
                )
                .bind(owner)
                .bind(session)
                .fetch_all(&self.pool)
                .await
                .context("list active session pinned docs")
            }

            pub(super) async fn list_session_pending_feedback_docs(
                &self,
                owner: &str,
                session: &str,
            ) -> Result<Vec<SessionPinnedDoc>> {
                sql::query_as(
                    "SELECT * FROM session_pinned_docs WHERE owner_user_id = $1 AND session_id = $2 \
                      AND status = 'active' AND presented_by = 'agent' AND request_feedback \
                      ORDER BY updated_at_ms DESC, id",
                )
                .bind(owner)
                .bind(session)
                .fetch_all(&self.pool)
                .await
                .context("list pending feedback session pinned docs")
            }

            pub(super) async fn list_sidebar_pinned_docs(
                &self,
                owner: &str,
            ) -> Result<Vec<SessionPinnedDoc>> {
                sql::query_as(
                    "SELECT * FROM session_pinned_docs WHERE owner_user_id = $1 AND promoted_to_sidebar \
                      ORDER BY sidebar_folder_id, updated_at_ms DESC, id",
                )
                .bind(owner)
                .fetch_all(&self.pool)
                .await
                .context("list sidebar pinned docs")
            }

            pub(super) async fn update_pinned_doc_placement(
                &self,
                owner: &str,
                id: &str,
                update: &PinnedDocPlacementUpdate,
                now_ms: i64,
            ) -> Result<SessionPinnedDoc> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "session_pinned_docs::update_pinned_doc_placement").await?;
                $lock_owner(&mut tx, owner).await?;
                let mut doc = Self::read_doc_tx(&mut tx, owner, id).await?;
                if doc.status == PinnedDocStatus::Unpinned
                    && update.status == Some(PinnedDocStatus::Active)
                    && let Some(session) = &doc.session_id
                {
                    Self::check_active_slot_tx(&mut tx, owner, session).await?;
                }

                let before = doc.clone();
                doc.update_placement(update);
                if doc.session_id.is_none() && !doc.promoted_to_sidebar {
                    return Err(PinnedDocError::Detached.into());
                }
                if doc != before {
                    doc.updated_at_ms = now_ms;
                    Self::save_placement_tx(&mut tx, &doc).await?;
                }
                sql::commit(tx).await?;
                Ok(doc)
            }

            pub(super) async fn delete_pinned_doc(&self, owner: &str, id: &str) -> Result<bool> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "session_pinned_docs::delete_pinned_doc").await?;
                $lock_owner(&mut tx, owner).await?;
                let count = sql::query(
                    "DELETE FROM session_pinned_docs WHERE owner_user_id = $1 AND id = $2",
                )
                .bind(owner)
                .bind(id)
                .execute(&mut *tx)
                .await?
                .rows_affected();
                Self::gc_snapshots_tx(&mut tx, owner).await?;
                sql::commit(tx).await?;
                Ok(count != 0)
            }

            pub(super) async fn purge_expired_unpinned_docs(&self, cutoff: i64) -> Result<u64> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "session_pinned_docs::purge_expired_unpinned_docs").await?;
                let mut owners: Vec<String> = sql::query_scalar(
                    "SELECT DISTINCT owner_user_id FROM session_pinned_docs \
                      WHERE status = 'unpinned' AND NOT promoted_to_sidebar AND updated_at_ms <= $1",
                )
                .bind(cutoff)
                .fetch_all(&mut *tx)
                .await?;
                owners.sort_unstable();
                let mut count = 0_u64;
                for owner in owners {
                    $lock_owner(&mut tx, &owner).await?;
                    // Recheck the cutoff, status, and sidebar promotion after taking the owner
                    // lock: a concurrent re-pin, promotion, or refresh may have won the race.
                    count += sql::query(
                        "DELETE FROM session_pinned_docs WHERE owner_user_id = $1 \
                          AND status = 'unpinned' AND NOT promoted_to_sidebar AND updated_at_ms <= $2",
                    )
                    .bind(&owner)
                    .bind(cutoff)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected();
                    Self::gc_snapshots_tx(&mut tx, &owner).await?;
                }
                sql::commit(tx).await?;
                Ok(count)
            }

            pub(super) async fn clear_sidebar_folder_for_pinned_docs(
                &self,
                owner: &str,
                folder: &str,
                now_ms: i64,
            ) -> Result<u64> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "session_pinned_docs::clear_sidebar_folder_for_pinned_docs").await?;
                $lock_owner(&mut tx, owner).await?;
                let count = sql::query(
                    "UPDATE session_pinned_docs SET sidebar_folder_id = '', updated_at_ms = $3 \
                      WHERE owner_user_id = $1 AND sidebar_folder_id = $2",
                )
                .bind(owner)
                .bind(folder)
                .bind(now_ms)
                .execute(&mut *tx)
                .await?
                .rows_affected();
                sql::commit(tx).await?;
                Ok(count)
            }

            async fn read_doc_tx(
                tx: &mut Transaction<'_, $db>,
                owner: &str,
                id: &str,
            ) -> Result<SessionPinnedDoc> {
                sql::query_as(SELECT_DOC)
                    .bind(owner)
                    .bind(id)
                    .fetch_optional(&mut **tx)
                    .await?
                    .ok_or_else(|| PinnedDocError::NotFound.into())
            }

            async fn check_active_slot_tx(
                tx: &mut Transaction<'_, $db>,
                owner: &str,
                session: &str,
            ) -> Result<()> {
                let count: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM session_pinned_docs WHERE owner_user_id = $1 \
                      AND session_id = $2 AND status = 'active'",
                )
                .bind(owner)
                .bind(session)
                .fetch_one(&mut **tx)
                .await?;
                if count >= MAX_ACTIVE_PINS_PER_SESSION {
                    return Err(PinnedDocError::ActiveLimit.into());
                }
                Ok(())
            }

            async fn put_snapshot_tx(
                tx: &mut Transaction<'_, $db>,
                owner: &str,
                snapshot: &Snapshot<'_>,
                now_ms: i64,
            ) -> Result<()> {
                // An exact-size doc and a truncated longer doc can share
                // stored bytes. Latch truncation conservatively while either
                // reference survives, never turning a truncated fallback
                // into an approvable full read by deduplicating the bytes.
                sql::query(
                    "INSERT INTO session_doc_snapshots \
                      (owner_user_id, sha256, content_bytes, byte_len, truncated, created_at_ms) \
                      VALUES ($1, $2, $3, $4, $5, $6) \
                      ON CONFLICT (owner_user_id, sha256) DO UPDATE SET truncated = TRUE \
                      WHERE excluded.truncated AND NOT session_doc_snapshots.truncated",
                )
                .bind(owner)
                .bind(&snapshot.sha256)
                .bind(snapshot.bytes)
                .bind(i32::try_from(snapshot.bytes.len())?)
                .bind(snapshot.truncated)
                .bind(now_ms)
                .execute(&mut **tx)
                .await
                .context("store pinned doc snapshot")?;
                Ok(())
            }

            // The owner lock covers the preceding read and all fields below.
            // Updating a presentation preserves origin, placement, and card linkage.
            // Use plain INSERT for new ids: a short-id collision must never
            // accidentally update an unrelated doc.
            async fn save_doc_tx(
                tx: &mut Transaction<'_, $db>,
                doc: &SessionPinnedDoc,
                is_new: bool,
            ) -> Result<()> {
                let query = sql::query(if is_new { INSERT_DOC } else { UPDATE_DOC })
                    .bind(&doc.id)
                    .bind(&doc.owner_user_id)
                    .bind(doc.presented_by)
                    .bind(doc.source_kind)
                    .bind(&doc.title)
                    .bind(doc.title_source)
                    .bind(&doc.summary)
                    .bind(&doc.change_id)
                    .bind(&doc.workspace_path)
                    .bind(&doc.message_id)
                    .bind(&doc.draft_id)
                    .bind(&doc.machine_id)
                    .bind(&doc.branch)
                    .bind(&doc.worktree_head_sha)
                    .bind(&doc.closed_commit_sha)
                    .bind(&doc.revision_label)
                    .bind(&doc.spec_digest)
                    .bind(&doc.snapshot_sha)
                    .bind(&doc.previous_snapshot_sha)
                    .bind(doc.request_feedback)
                    .bind(doc.updated_at_ms)
                    .bind(&doc.resource_plugin_id)
                    .bind(&doc.resource_kind)
                    .bind(&doc.resource_uri)
                    .bind(&doc.resource_key);
                let query = if is_new {
                    query.bind(&doc.session_id).bind(doc.created_at_ms)
                } else {
                    query
                };
                let changed = query
                    .execute(&mut **tx)
                    .await
                    .context("write pinned doc")?
                    .rows_affected();
                if changed != 1 {
                    return Err(PinnedDocError::NotFound.into());
                }
                Ok(())
            }

            async fn save_placement_tx(
                tx: &mut Transaction<'_, $db>,
                doc: &SessionPinnedDoc,
            ) -> Result<()> {
                // This patch never writes snapshot references or the origin session.
                let changed = sql::query(
                    "UPDATE session_pinned_docs SET status = $3, promoted_to_sidebar = $4, \
                     sidebar_folder_id = $5, trashed_at_ms = $6, closed_commit_sha = $7, \
                     card_id = $8, card_event_seq = $9, updated_at_ms = $10 \
                     WHERE id = $1 AND owner_user_id = $2",
                )
                .bind(&doc.id)
                .bind(&doc.owner_user_id)
                .bind(doc.status)
                .bind(doc.promoted_to_sidebar)
                .bind(&doc.sidebar_folder_id)
                .bind(doc.trashed_at_ms)
                .bind(&doc.closed_commit_sha)
                .bind(&doc.card_id)
                .bind(doc.card_event_seq)
                .bind(doc.updated_at_ms)
                .execute(&mut **tx)
                .await
                .context("write pinned doc placement")?
                .rows_affected();
                if changed != 1 {
                    return Err(PinnedDocError::NotFound.into());
                }
                Ok(())
            }

            async fn referenced_bytes_tx(tx: &mut Transaction<'_, $db>, owner: &str) -> Result<i64> {
                sql::query_scalar(&format!(
                    "SELECT COALESCE(SUM(byte_len), 0) FROM session_doc_snapshots \
                      WHERE owner_user_id = $1 AND {REFERENCED_SNAPSHOTS}",
                ))
                .bind(owner)
                .fetch_one(&mut **tx)
                .await
                .context("count referenced pinned doc snapshot bytes")
            }

            async fn gc_snapshots_tx(tx: &mut Transaction<'_, $db>, owner: &str) -> Result<()> {
                sql::query(&format!(
                    "DELETE FROM session_doc_snapshots WHERE owner_user_id = $1 \
                      AND NOT {REFERENCED_SNAPSHOTS}",
                ))
                .bind(owner)
                .execute(&mut **tx)
                .await
                .context("GC unreferenced pinned doc snapshots")?;
                Ok(())
            }
        }
    };
}

implementation!(
    PostgresStorage,
    Postgres,
    "BEGIN",
    lock_owner_pg,
    "SELECT id FROM sessions WHERE id = $1 AND owner_user_id = $2 AND deleted_at IS NULL FOR UPDATE",
    "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = $1 AND owner_user_id = $2 AND deleted_at IS NOT NULL)"
);
implementation!(
    SqliteStorage,
    Sqlite,
    "BEGIN IMMEDIATE",
    lock_owner_sqlite,
    "SELECT id FROM sessions WHERE id = $1 AND owner_user_id = $2 AND deleted_at_ms IS NULL",
    "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = $1 AND owner_user_id = $2 AND deleted_at_ms IS NOT NULL)"
);

// Only run for sessions actually removed by DELETE ... RETURNING, not the
// earlier purge-candidate list (the deletion guards are rechecked). At this
// point the session rows are locked/deleted, so no new pin can attach to them.
macro_rules! purge_sessions {
    ($tx:ident, $purged:ident, $ids:ident, $filter:literal, $storage:ty, $lock_owner:ident, $now_ms:ident) => {{
        let owners: Vec<String> = sql::query_scalar(concat!(
            "SELECT DISTINCT owner_user_id FROM session_pinned_docs WHERE ",
            $filter
        ))
        .bind(&$ids)
        .fetch_all(&mut **$tx)
        .await?;
        // Include actual pin owners (even if a legacy session lost its
        // owner stamp) and the purged session owners, to sweep both scopes.
        let owners: BTreeSet<_> = owners
            .into_iter()
            .chain($purged.iter().filter_map(|(_, owner)| owner.clone()))
            .collect();
        for owner in &owners {
            $lock_owner($tx, owner).await?;
        }
        sql::query(concat!(
            "DELETE FROM session_pinned_docs WHERE ",
            $filter,
            " AND NOT promoted_to_sidebar"
        ))
        .bind(&$ids)
        .execute(&mut **$tx)
        .await
        .context("delete session-only pinned docs on purge")?;
        sql::query(concat!(
            "UPDATE session_pinned_docs SET session_id = NULL, updated_at_ms = $2 WHERE ",
            $filter,
            " AND promoted_to_sidebar"
        ))
        .bind(&$ids)
        .bind($now_ms)
        .execute(&mut **$tx)
        .await
        .context("detach sidebar pinned docs on session purge")?;
        for owner in owners {
            <$storage>::gc_snapshots_tx($tx, &owner).await?;
        }
        Ok(())
    }};
}

pub(in crate::store) async fn purge_session_pins_pg(
    tx: &mut Transaction<'_, Postgres>,
    purged: &[(String, Option<String>)],
    now_ms: i64,
) -> Result<()> {
    if purged.is_empty() {
        return Ok(());
    }
    let ids: Vec<_> = purged.iter().map(|(id, _)| id.clone()).collect();
    purge_sessions!(
        tx,
        purged,
        ids,
        "session_id = ANY($1::text[])",
        PostgresStorage,
        lock_owner_pg,
        now_ms
    )
}

pub(in crate::store) async fn purge_session_pins_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    purged: &[(String, Option<String>)],
    now_ms: i64,
) -> Result<()> {
    if purged.is_empty() {
        return Ok(());
    }
    let ids = serde_json::to_string(&purged.iter().map(|(id, _)| id).collect::<Vec<_>>())?;
    purge_sessions!(
        tx,
        purged,
        ids,
        "session_id IN (SELECT value FROM json_each($1))",
        SqliteStorage,
        lock_owner_sqlite,
        now_ms
    )
}
