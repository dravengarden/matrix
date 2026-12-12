//! Only actual DELETE RETURNING rows produce durable purge evidence. Retain
//! no source path, transcript, account data or execution grants.
use super::{StorageBackend, Store};
use crate::execution_environment::ExecutionBinding;
use crate::store::observed_sql as sql;
use anyhow::Result;

#[derive(Debug, PartialEq, Eq)]
pub enum Evidence {
    LiveOrUnsupported,
    Missing,
    ArchivedPurge,
    Deleted {
        runtime: String,
        execution: String,
        incarnation: String,
    },
}

fn placement(id: &str, runtime: String, raw: Option<String>) -> Option<Evidence> {
    let record: ExecutionBinding = serde_json::from_str(&raw?).ok()?;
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

impl Store {
    pub async fn worktree_deletion(&self, id: &str) -> Result<Evidence> {
        // Absolute deadlines can still be rolled back by plugin uninstall.
        // Wait for the DELETE receipt on those rows.
        let current: Option<(bool, String, Option<String>)> = match &self.backend {
            StorageBackend::Postgres(db) => sql::query_as("SELECT deleted_at IS NOT NULL AND purge_after_at IS NULL, machine_id, execution_binding::text FROM sessions WHERE id=$1").bind(id).fetch_optional(&db.pool).await?,
            StorageBackend::Sqlite(db) => sql::query_as("SELECT deleted_at_ms IS NOT NULL AND purge_after_at_ms IS NULL, machine_id, execution_binding FROM sessions WHERE id=?1").bind(id).fetch_optional(&db.pool).await?,
        };
        if let Some((deleted, runtime, raw)) = current {
            return Ok(if deleted {
                placement(id, runtime, raw).unwrap_or(Evidence::LiveOrUnsupported)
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
            return Ok(Evidence::Deleted {
                runtime,
                execution,
                incarnation,
            });
        }
        let purged: bool = match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_scalar(HISTORICAL)
                    .bind(id)
                    .fetch_one(&db.pool)
                    .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_scalar(HISTORICAL)
                    .bind(id)
                    .fetch_one(&db.pool)
                    .await?
            }
        };
        Ok(if purged {
            Evidence::ArchivedPurge
        } else {
            Evidence::Missing
        })
    }
}

type DeletedRow = (String, Option<String>, String, Option<String>);
macro_rules! archive {
    ($name:ident, $database:ty, $query:literal) => {
        pub(super) async fn $name(
            tx: &mut sqlx::Transaction<'_, $database>,
            rows: Vec<DeletedRow>,
        ) -> Result<Vec<(String, Option<String>)>> {
            let mut result = Vec::with_capacity(rows.len());
            for (id, owner, runtime, raw) in rows {
                if let Some(Evidence::Deleted {
                    runtime,
                    execution,
                    incarnation,
                }) = placement(&id, runtime, raw)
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
archive!(
    archive_sqlite,
    sqlx::Sqlite,
    "INSERT INTO worktree_deletions (session_id,runtime,execution,incarnation) VALUES (?1,?2,?3,?4) ON CONFLICT(session_id) DO UPDATE SET runtime=excluded.runtime, execution=excluded.execution, incarnation=excluded.incarnation"
);

// These indexed receipts predate the worktree table. Both record
// terminal decisions. Ordinary lineage, cache facts and missing rows
// carry no such authority.
const HISTORICAL: &str = "SELECT EXISTS (SELECT 1 FROM archived_lineage_segments
    WHERE source_session_id = $1 AND reason = 'purge') OR EXISTS (
    SELECT 1 FROM session_duplicate_receipts WHERE destination_session_id = $1 AND state = 'deleted')";
