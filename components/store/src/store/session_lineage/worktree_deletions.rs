//! Only actual DELETE RETURNING rows produce durable purge evidence. Retain
//! no source path, transcript, account data or execution grants.
use super::{StorageBackend, Store};
use crate::execution_environment::ExecutionBinding;
use crate::store::observed_sql as sql;
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Eq)]
pub enum Evidence {
    LiveOrUnsupported,
    /// It was purged, and it is not certain that its worktree may go.
    Kept,
    /// Nothing is known of it. This database can be an older copy, and the session can
    /// live.
    Missing,
    /// It was purged, and nobody recorded where its worktree is.
    Purged,
    ArchivedPurge,
    Deleted {
        runtime: String,
        execution: String,
        incarnation: String,
    },
}

/// The worktree that belongs to one session alone, and nobody needs after it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Worktree {
    pub runtime: String,
    pub execution: String,
    pub incarnation: String,
}

/// Record it in the transaction that deletes the session. `None` keeps whatever there is:
/// that row has no Machine, so an earlier release keeps it too, and it is asked before the
/// older receipts.
pub(super) async fn put_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    id: &str,
    worktree: Option<&Worktree>,
) -> Result<()> {
    let (runtime, execution, incarnation) = worktree.map_or(("", "", ""), |of| {
        (&of.runtime, &of.execution, &of.incarnation)
    });
    sql::query(PUT_SQLITE)
        .bind(id)
        .bind(runtime)
        .bind(execution)
        .bind(incarnation)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

pub(super) fn placement(
    id: &str,
    runtime: String,
    raw: Option<String>,
    isolated_web: bool,
) -> Option<Evidence> {
    let Some(raw) = raw else {
        return isolated_web.then(|| Evidence::Deleted {
            execution: runtime.clone(),
            runtime,
            incarnation: crate::UNATTESTED_WEB_WORKTREE.into(),
        });
    };
    // An unreadable or in-place binding must never fall back to Web.
    let record: ExecutionBinding = serde_json::from_str(&raw).ok()?;
    let (execution, incarnation) = if let Some(local) = record.colocated() {
        if local.pending.session_id != id
            || local.pending.machine_id != runtime
            || !local.mode.is_worktree()
        {
            return None;
        }
        (runtime.clone(), local.worktree_incarnation)
    } else {
        let binding = record.decode().ok()?;
        if binding.runtime.machine_id != runtime
            || binding.managed.is_some()
            || !binding.workspace.is_isolated_for(id)
        {
            return None;
        }
        (
            binding.environment.machine_id,
            binding.environment.incarnation,
        )
    };
    Some(Evidence::Deleted {
        runtime,
        execution,
        incarnation,
    })
}

// One projection for the live lookup and DELETE RETURNING on both backends.
// The Machine independently proves ownership of a linked checkout.
pub(super) const ISOLATED_WEB: &str = "origin = 'web' AND workspace_source_path IS NOT NULL
    AND workspace_source_path <> '' AND cwd <> workspace_source_path
    AND cwd <> ''";

impl Store {
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn worktree_deletion(&self, id: &str) -> Result<Evidence> {
        // The rows of a session with a mark are old, or contradict the ledger. A purge
        // leaves it alone too. Asked first: with the mark gone, the rows count again.
        if self.has_session_mark(id).await? {
            return Ok(Evidence::LiveOrUnsupported);
        }
        // Absolute deadlines can still be rolled back by plugin uninstall.
        // Wait for the DELETE receipt on those rows.
        let current: Option<(bool, String, Option<String>, bool)> = match &self.backend {
            StorageBackend::Postgres(db) => sql::query_as(&format!("SELECT deleted_at IS NOT NULL AND purge_after_at IS NULL, machine_id, execution_binding::text, {ISOLATED_WEB} FROM sessions WHERE id=$1")).bind(id).fetch_optional(&db.pool).await?,
            StorageBackend::Sqlite(db) => sql::query_as(&format!("SELECT deleted_at_ms IS NOT NULL AND purge_after_at_ms IS NULL, machine_id, execution_binding, {ISOLATED_WEB} FROM sessions WHERE id=?1")).bind(id).fetch_optional(&db.pool).await?,
        };
        if let Some((deleted, runtime, raw, isolated_web)) = current {
            return Ok(if deleted {
                placement(id, runtime, raw, isolated_web).unwrap_or(Evidence::LiveOrUnsupported)
            } else {
                Evidence::LiveOrUnsupported
            });
        }
        let archived: Option<(String, String, String)> = match &self.backend {
            StorageBackend::Postgres(db) => sql::query_as(
                "SELECT runtime,execution,incarnation FROM worktree_deletions WHERE session_id=$1",
            )
            .bind(id)
            .fetch_optional(&db.pool)
            .await?,
            StorageBackend::Sqlite(db) => sql::query_as(
                "SELECT runtime,execution,incarnation FROM worktree_deletions WHERE session_id=?1",
            )
            .bind(id)
            .fetch_optional(&db.pool)
            .await?,
        };
        if let Some((runtime, execution, incarnation)) = archived {
            if execution.is_empty() {
                return Ok(Evidence::Kept);
            }
            return Ok(Evidence::Deleted {
                runtime,
                execution,
                incarnation,
            });
        }
        Ok(if self.says(HISTORICAL, id).await? {
            Evidence::ArchivedPurge
        } else if self.says(NOTED, id).await? {
            Evidence::Purged
        } else {
            Evidence::Missing
        })
    }

    /// The answer of a query that asks one question about a session.
    async fn says(&self, query: &str, id: &str) -> Result<bool> {
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_scalar(query)
                    .bind(id)
                    .fetch_one(&db.pool)
                    .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_scalar(query)
                    .bind(id)
                    .fetch_one(&db.pool)
                    .await?
            }
        })
    }
}

const PUT_SQLITE: &str = "INSERT INTO worktree_deletions \
    (session_id,runtime,execution,incarnation) VALUES (?1,?2,?3,?4) \
    ON CONFLICT(session_id) DO UPDATE SET runtime=excluded.runtime, \
    execution=excluded.execution, incarnation=excluded.incarnation";

/// Written with every purge. A row that is only missing says nothing.
const NOTED: &str = "SELECT EXISTS (SELECT 1 FROM session_purges WHERE session_id = $1)";

type DeletedRow = (String, Option<String>, String, Option<String>, bool);
macro_rules! archive {
    ($name:ident, $database:ty, $query:expr) => {
        pub(super) async fn $name(
            tx: &mut sqlx::Transaction<'_, $database>,
            rows: Vec<DeletedRow>,
        ) -> Result<Vec<(String, Option<String>)>> {
            let mut result = Vec::with_capacity(rows.len());
            for (id, owner, runtime, raw, isolated_web) in rows {
                if let Some(Evidence::Deleted {
                    runtime,
                    execution,
                    incarnation,
                }) = placement(&id, runtime, raw, isolated_web)
                {
                    sql::query($query)
                        .bind(&id)
                        .bind(runtime)
                        .bind(execution)
                        .bind(incarnation)
                        .execute(&mut **tx)
                        .await?;
                }
                result.push((id, owner));
            }
            Ok(result)
        }
    };
}
archive!(
    archive_pg,
    sqlx::Postgres,
    "INSERT INTO worktree_deletions (session_id,runtime,execution,incarnation) VALUES ($1,$2,$3,$4) ON CONFLICT(session_id) DO UPDATE SET runtime=excluded.runtime, execution=excluded.execution, incarnation=excluded.incarnation"
);
archive!(archive_sqlite, sqlx::Sqlite, PUT_SQLITE);

// These indexed receipts predate the worktree table. Both record
// terminal decisions. Ordinary lineage, cache facts and missing rows
// carry no such authority.
const HISTORICAL: &str = "SELECT EXISTS (SELECT 1 FROM archived_lineage_segments
    WHERE source_session_id = $1 AND reason IN ('delete', 'purge')) OR EXISTS (
    SELECT 1 FROM session_duplicate_receipts WHERE destination_session_id = $1 AND state = 'deleted')";
