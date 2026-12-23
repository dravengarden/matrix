//! Workspace navigation metadata. Document bodies remain in their owned replicas.
use super::draft_documents::{DraftDocument, DraftKind};
use super::{StorageBackend, Store};
use crate::store::observed_sql as sql;
use anyhow::Result;

impl Store {
    /// Import legacy Draft directories once, before the Hub's startup restore.
    /// Stable owner-scoped IDs preserve duplicate names and isolate principals.
    pub async fn integrate_draft_folders(&self) -> Result<()> {
        macro_rules! integrate { ($db:expr, $insert:expr) => {{
            let mut tx = sql::begin(&$db.pool).await?;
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
                db,
                "INSERT INTO session_folders (id,owner_user_id,name,parent_id,position,created_at,updated_at) VALUES ($1,$2,$3,$4,$5,to_timestamp($6::bigint::double precision/1000),to_timestamp($6::bigint::double precision/1000))"
            ),
            StorageBackend::Sqlite(db) => integrate!(
                db,
                "INSERT INTO session_folders (id,owner_user_id,name,parent_id,position,created_at_ms,updated_at_ms) VALUES ($1,$2,$3,$4,$5,$6,$6)"
            ),
        }
        Ok(())
    }
}

// Called within the same transaction that removes shared folders. Acquire the
// same per-owner writer lock as content mutations before loading document values.
macro_rules! reparent_workspace_documents {
    ($tx:expr, $owner:expr, $folders:expr) => {{
        let old: Vec<(String, Option<String>, Option<i64>)> = sql::query_as(
            "SELECT id,parent_id,trashed_at_ms FROM session_folders WHERE owner_user_id IS NOT DISTINCT FROM $1"
        ).bind($owner).fetch_all(&mut *$tx).await?;
        // A trashed folder leaves the set only when its Trash retention ends;
        // the Drafts it still holds go to Draft Trash instead of resurfacing.
        let purged: std::collections::HashMap<String, i64> = old.iter()
            .filter_map(|(id, _, trashed)| {
                trashed
                    .filter(|_| !$folders.iter().any(|folder| &folder.id == id))
                    .map(|at| (id.clone(), at))
            })
            .collect();
        let removed: std::collections::HashMap<String, Option<String>> = old.into_iter()
            .filter(|(id, _, _)| !$folders.iter().any(|folder| &folder.id == id))
            .map(|(id, parent, _)| (id, parent)).collect();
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
                    let mut parent = metadata.parent_id.clone();
                    let mut seen = std::collections::HashSet::new();
                    let mut trashed_at: Option<i64> = None;
                    while let Some(id) = parent.as_ref().filter(|id| removed.contains_key(*id)) {
                        if !seen.insert(id.clone()) { parent = None; break; }
                        if let Some(&at) = purged.get(id) {
                            trashed_at.get_or_insert(at);
                        }
                        parent = removed.get(id).cloned().flatten();
                    }
                    let trash = trashed_at.is_some();
                    // A Draft of a purged folder lands at the nearest live
                    // ancestor, walking on through ancestors still in Trash.
                    while trash {
                        let Some(id) = parent.clone() else { break; };
                        let Some(folder) = $folders.iter().find(|folder| folder.id == id) else { parent = None; break; };
                        if folder.trashed_at_ms.is_none() || !seen.insert(id) { break; }
                        parent = folder.parent.clone();
                    }
                    if parent == metadata.parent_id { continue; }
                    let value: String = sql::query_scalar("SELECT value FROM draft_documents WHERE owner_user_id=$1 AND id=$2")
                        .bind(&owner).bind(&metadata.id).fetch_one(&mut *$tx).await?;
                    let mut document: $crate::store::draft_documents::DraftDocument = serde_json::from_str(&value)?;
                    let prev_revision = document.revision;
                    document.parent_id = parent;
                    document.deleted |= trash;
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
