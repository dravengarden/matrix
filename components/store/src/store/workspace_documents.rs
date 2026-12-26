//! Workspace navigation metadata. Document bodies remain in their owned replicas.
use super::draft_documents::{DraftDocument, DraftKind};
use super::{StorageBackend, Store};
use crate::session_folders::SessionFolder;
use crate::store::observed_sql as sql;
use anyhow::Result;
use std::collections::{HashMap, HashSet};

impl Store {
    /// Import legacy Draft directories once, before the Hub's startup restore.
    /// Stable owner-scoped IDs preserve duplicate names and isolate principals.
    ///
    /// Only while the main Store has the library. The `library` actor does it
    /// once the Home is open, and a start that ends a way back leaves it to the
    /// next one.
    pub async fn integrate_draft_folders(&self) -> Result<()> {
        if !matches!(self.library_writer().await, Ok(None)) {
            return Ok(());
        }
        macro_rules! integrate { ($begin:expr, $insert:expr) => {{
            let mut tx = $begin.await?;
            let rows: Vec<(String, String)> = sql::query_as("SELECT owner_user_id, metadata FROM draft_documents ORDER BY owner_user_id, id").fetch_all(&mut *tx).await?;
            let mut imports = std::collections::HashMap::new();
            for (owner, value) in &rows {
                let document: DraftDocument = serde_json::from_str(value)?;
                if document.kind != DraftKind::Folder || document.deleted { continue; }
                let id = format!("f-draft-{}", crate::digest::hex_sha256(&serde_json::to_vec(&(owner, &document.id))?));
                imports.insert((owner.clone(), document.id.clone()), id);
            }
            let mut position: i64 = sql::query_scalar("SELECT COALESCE(MAX(position), 0) FROM session_folders").fetch_one(&mut *tx).await?;
            for (owner, value) in &rows {
                let document: DraftDocument = serde_json::from_str(value)?;
                let Some(id) = imports.get(&(owner.clone(), document.id.clone())) else { continue; };
                let already: Option<String> = sql::query_scalar("SELECT folder_id FROM draft_workspace_folder_imports WHERE owner_user_id = $1 AND document_id = $2").bind(owner).bind(&document.id).fetch_optional(&mut *tx).await?;
                if already.is_some() { continue; }
                position += 1;
                let parent = document.parent_id.as_ref().and_then(|parent| imports.get(&(owner.clone(), parent.clone())));
                sql::query($insert).bind(id).bind(owner).bind(&document.title).bind(parent).bind(position).bind(chrono::Utc::now().timestamp_millis()).execute(&mut *tx).await?;
                sql::query("INSERT INTO draft_workspace_folder_imports (owner_user_id, document_id, folder_id) VALUES ($1,$2,$3)").bind(owner).bind(&document.id).bind(id).execute(&mut *tx).await?;
            }
            // Only affected full values are loaded; the library scan above is metadata-only.
            for (owner, value) in &rows {
                let metadata: DraftDocument = serde_json::from_str(value)?;
                if metadata.kind != DraftKind::Document { continue; }
                let Some(parent) = metadata.parent_id.as_ref().and_then(|parent| imports.get(&(owner.clone(), parent.clone()))) else { continue; };
                let full: String = sql::query_scalar("SELECT value FROM draft_documents WHERE owner_user_id = $1 AND id = $2").bind(owner).bind(&metadata.id).fetch_one(&mut *tx).await?;
                let mut document: DraftDocument = serde_json::from_str(&full)?;
                document.parent_id = Some(parent.clone());
                document.revision += 1;
                document.metadata_revision += 1;
                let mut metadata = document.clone(); metadata.body.clear(); metadata.attachments.clear();
                sql::query("UPDATE draft_documents SET value=$3, metadata=$4 WHERE owner_user_id=$1 AND id=$2").bind(owner).bind(&document.id).bind(serde_json::to_string(&document)?).bind(serde_json::to_string(&metadata)?).execute(&mut *tx).await?;
            }
            sql::commit(tx).await?;
        }}; }
        match &self.backend {
            StorageBackend::Postgres(db) => integrate!(
                sql::begin(&db.pool),
                "INSERT INTO session_folders (id,owner_user_id,name,parent_id,position,created_at,updated_at) VALUES ($1,$2,$3,$4,$5,to_timestamp($6::bigint::double precision/1000),to_timestamp($6::bigint::double precision/1000))"
            ),
            // It reads before it writes, so it has the write lock from its start.
            StorageBackend::Sqlite(db) => integrate!(
                sql::immediate(&db.pool, "workspace_documents::draft_folders"),
                "INSERT INTO session_folders (id,owner_user_id,name,parent_id,position,created_at_ms,updated_at_ms) VALUES ($1,$2,$3,$4,$5,$6,$6)"
            ),
        }
        Ok(())
    }
}

/// Folders that a change removes, with their parent and Trash time.
///
/// A trashed folder leaves the set only when its Trash retention ends; the
/// Drafts it still holds go to Draft Trash instead of resurfacing.
pub(in crate::store) struct Removed<'a> {
    gone: HashMap<String, (Option<String>, Option<i64>)>,
    left: &'a [SessionFolder],
}

impl<'a> Removed<'a> {
    pub(in crate::store) fn new(
        before: impl IntoIterator<Item = (String, Option<String>, Option<i64>)>,
        left: &'a [SessionFolder],
    ) -> Self {
        let gone = before
            .into_iter()
            .filter(|(id, ..)| !left.iter().any(|folder| folder.id == *id))
            .map(|(id, parent, trashed_at)| (id, (parent, trashed_at)))
            .collect();
        Self { gone, left }
    }

    pub(in crate::store) fn is_empty(&self) -> bool {
        self.gone.is_empty()
    }

    /// Where a Draft goes, and since when it is in the Trash if the folder was.
    /// None if it stays.
    pub(in crate::store) fn leave(
        &self,
        folder: Option<&str>,
    ) -> Option<(Option<String>, Option<i64>)> {
        let mut parent = folder.map(str::to_owned);
        let mut seen = HashSet::new();
        let mut trashed_at = None;
        while let Some(id) = parent.clone() {
            let Some((above, trashed)) = self.gone.get(&id) else {
                break;
            };
            if !seen.insert(id) {
                parent = None;
                break;
            }
            trashed_at = trashed_at.or(*trashed);
            parent.clone_from(above);
        }
        // A Draft of a purged folder lands at the nearest live ancestor,
        // walking on through ancestors still in Trash.
        while trashed_at.is_some() {
            let Some(id) = parent.clone() else { break };
            let Some(folder) = self.left.iter().find(|folder| folder.id == id) else {
                parent = None;
                break;
            };
            if folder.trashed_at_ms.is_none() || !seen.insert(id) {
                break;
            }
            parent.clone_from(&folder.parent);
        }
        (parent.as_deref() != folder).then_some((parent, trashed_at))
    }
}

// Called within the same transaction that removes shared folders. Acquire the
// same per-owner writer lock as content mutations before loading document values.
macro_rules! reparent_workspace_documents {
    ($tx:expr, $owner:expr, $folders:expr) => {{
        let old: Vec<(String, Option<String>, Option<i64>)> = sql::query_as(
            "SELECT id,parent_id,trashed_at_ms FROM session_folders WHERE owner_user_id IS NOT DISTINCT FROM $1"
        ).bind($owner).fetch_all(&mut *$tx).await?;
        let removed = $crate::store::workspace_documents::Removed::new(old, $folders);
        if !removed.is_empty() {
            let owners: Vec<String> = sql::query_scalar("SELECT owner_user_id FROM draft_document_owners ORDER BY owner_user_id")
                .fetch_all(&mut *$tx).await?;
            for owner in owners {
                if $owner.is_some_and(|scope| scope != owner) { continue; }
                sql::query("UPDATE draft_document_owners SET revision=revision+1 WHERE owner_user_id=$1")
                    .bind(&owner).execute(&mut *$tx).await?;
                let metadata: Vec<String> = sql::query_scalar("SELECT metadata FROM draft_documents WHERE owner_user_id=$1")
                    .bind(&owner).fetch_all(&mut *$tx).await?;
                for value in metadata {
                    let metadata: $crate::store::draft_documents::DraftDocument = serde_json::from_str(&value)?;
                    if metadata.kind != $crate::store::draft_documents::DraftKind::Document { continue; }
                    let Some((parent, trashed_at)) = removed.leave(metadata.parent_id.as_deref()) else { continue; };
                    let value: String = sql::query_scalar("SELECT value FROM draft_documents WHERE owner_user_id=$1 AND id=$2")
                        .bind(&owner).bind(&metadata.id).fetch_one(&mut *$tx).await?;
                    let mut document: $crate::store::draft_documents::DraftDocument = serde_json::from_str(&value)?;
                    let prev_revision = document.revision;
                    document.parent_id = parent;
                    document.deleted |= trashed_at.is_some();
                    document.trashed_at_ms = None;
                    document.source_session_id = None;
                    document.revision += 1;
                    document.metadata_revision += 1;
                    let mut metadata = document.clone(); metadata.body.clear(); metadata.attachments.clear();
                    sql::query("UPDATE draft_documents SET value=$3,metadata=$4 WHERE owner_user_id=$1 AND id=$2")
                        .bind(&owner).bind(&document.id).bind(serde_json::to_string(&document)?)
                        .bind(serde_json::to_string(&metadata)?).execute(&mut *$tx).await?;
                    if let Some(at) = trashed_at {
                        sql::query(
                            "INSERT INTO draft_document_trash_meta (owner_user_id, document_id, revision, trashed_at_ms) \
                             VALUES ($1, $2, $3, $4) ON CONFLICT (owner_user_id, document_id) DO UPDATE SET \
                               revision = excluded.revision, \
                               trashed_at_ms = CASE WHEN draft_document_trash_meta.revision = $5 \
                                 THEN draft_document_trash_meta.trashed_at_ms ELSE excluded.trashed_at_ms END, \
                               source_session_id = CASE WHEN draft_document_trash_meta.revision = $5 \
                                 THEN draft_document_trash_meta.source_session_id ELSE NULL END, \
                               raw_content_json = CASE WHEN draft_document_trash_meta.revision = $5 \
                                 THEN draft_document_trash_meta.raw_content_json ELSE NULL END, \
                               source_origin_json = CASE WHEN draft_document_trash_meta.revision = $5 \
                                 THEN draft_document_trash_meta.source_origin_json ELSE NULL END, \
                               source_is_recovery = CASE WHEN draft_document_trash_meta.revision = $5 \
                                 THEN draft_document_trash_meta.source_is_recovery ELSE 0 END",
                        )
                        .bind(&owner)
                        .bind(&document.id)
                        .bind(document.revision)
                        .bind(at)
                        .bind(prev_revision)
                        .execute(&mut *$tx)
                        .await?;
                    } else if document.deleted {
                        sql::query(
                            "UPDATE draft_document_trash_meta SET revision = $3 \
                             WHERE owner_user_id = $1 AND document_id = $2 AND revision = $4",
                        )
                        .bind(&owner)
                        .bind(&document.id)
                        .bind(document.revision)
                        .bind(prev_revision)
                        .execute(&mut *$tx)
                        .await?;
                    }
                }
            }
        }
    }};
}
pub(crate) use reparent_workspace_documents;
