use crate::model::settings_keys::{SESSION_TRASH_KEPT_PREFIX, SESSION_TRASHED_WITH_PREFIX};
use crate::restored_queue::keep_automatic;
use crate::store::observed_sql as sql;
use anyhow::Result;
use std::collections::HashMap;

use super::{
    PostgresStorage, SqliteStorage, StorageBackend, Store,
    library::moves::IntoTrash,
    session_work::{MovedWork, blocks_trash},
};

mod marks;
pub mod reservations;

/// Exact pending-work / history snapshot captured by the Hub's automatic
/// Trash reservation. Recheck under the existing SQL session-row lock after
/// the write-behind barrier, rather than trusting a stale sidebar snapshot.
#[derive(Clone)]
pub struct StartupFailureTrashCheck {
    next_seq: u64,
    queue: serde_json::Value,
}

impl StartupFailureTrashCheck {
    pub fn new(next_seq: u64, queue: &[crate::model::QueuedMessage]) -> Self {
        let mut queue = serde_json::to_value(queue).expect("queue serializes");
        super::strip_nul(&mut queue);
        Self { next_seq, queue }
    }

    fn matches(
        &self,
        status: &str,
        next_seq: i64,
        queue: &serde_json::Value,
        drafts: &serde_json::Value,
    ) -> bool {
        status == "crashed"
            && u64::try_from(next_seq).ok() == Some(self.next_seq)
            && queue == &self.queue
            && drafts.as_array().is_some_and(Vec::is_empty)
    }
}

/// Which part of the atomic idle-only Trash transaction refused the move.
#[derive(Debug, PartialEq, Eq)]
pub enum TrashIdleResult {
    Moved,
    SessionRefused(String),
    FolderChanged,
}

impl Store {
    /// Commit the entire reversible move with the same session locks that
    /// protect durable task admission.
    pub async fn trash_idle_sessions(
        &self,
        sessions: &[String],
        folders: &[String],
        pins: &[(String, Option<String>)],
        now: i64,
    ) -> Result<bool> {
        self.trash_idle_sessions_checked(sessions, folders, pins, now, None)
            .await
    }

    pub async fn trash_idle_sessions_checked(
        &self,
        sessions: &[String],
        folders: &[String],
        pins: &[(String, Option<String>)],
        now: i64,
        startup_failure: Option<&StartupFailureTrashCheck>,
    ) -> Result<bool> {
        Ok(self
            .trash_idle_sessions_with_cascade(sessions, folders, pins, now, startup_failure, &[])
            .await?
            == TrashIdleResult::Moved)
    }

    pub async fn trash_idle_sessions_with_cascade(
        &self,
        sessions: &[String],
        folders: &[String],
        pins: &[(String, Option<String>)],
        now: i64,
        startup_failure: Option<&StartupFailureTrashCheck>,
        cascade: &[(String, String)],
    ) -> Result<TrashIdleResult> {
        let mut sessions = sessions.to_vec();
        sessions.sort_unstable();
        sessions.dedup();
        if let Some(home) = self.library_writer().await? {
            let items = IntoTrash {
                sessions,
                folders: folders.to_vec(),
                pins: pins.iter().cloned().collect(),
                at_ms: now,
                startup_failure: startup_failure.cloned(),
                cascade: cascade.to_vec(),
            };
            return self.trash_beside_library(home, items).await;
        }
        let moved = self.moved_work(None, now).await?;
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.trash_idle_sessions(
                    &sessions,
                    folders,
                    pins,
                    now,
                    startup_failure,
                    (cascade, &moved),
                )
                .await
            }
            StorageBackend::Sqlite(db) => {
                db.trash_idle_sessions(
                    &sessions,
                    folders,
                    pins,
                    now,
                    startup_failure,
                    (cascade, &moved),
                )
                .await
            }
        }
    }

    /// Record a whole Trash/restore batch and its membership in one SQL
    /// transaction. Restore removes membership even when only a child is
    /// restored, so later purge of the original root cannot reach it.
    pub async fn set_sessions_trashed_with_cascade(
        &self,
        sessions: &[String],
        trashed_at_ms: Option<i64>,
        cascade: &[(String, String)],
    ) -> Result<()> {
        let mut sessions = sessions.to_vec();
        sessions.sort_unstable();
        sessions.dedup();
        // The library first: a crash in between leaves them in the Trash, where
        // nothing deletes them. If the library is lost, no deletion happens
        // before both have been compared.
        let home = self.library_home().await.unwrap_or_default();
        let _turn = match &home {
            Some(home) => Some(home.mark(&sessions, trashed_at_ms).await?),
            None => None,
        };
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.set_sessions_trashed(&sessions, trashed_at_ms, cascade)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.set_sessions_trashed(&sessions, trashed_at_ms, cascade)
                    .await
            }
        }
    }
}

macro_rules! queries {
    ($backend:ty, $database:ty, $begin:literal, $for_update:literal, $deleted:literal, $updated:literal, $time_column:literal, $time:literal, $expire:path) => {
        impl $backend {
            async fn trash_idle_sessions(
                &self, sessions: &[String], folders: &[String], pins: &[(String, Option<String>)], now: i64,
                startup_failure: Option<&StartupFailureTrashCheck>,
                (cascade, moved): (&[(String, String)], &MovedWork),
            ) -> Result<TrashIdleResult> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "session_trash::trash_idle_sessions").await?;
                if let Some(id) = Self::first_busy(&mut tx, sessions, now, startup_failure, moved).await? {
                    return Ok(TrashIdleResult::SessionRefused(id));
                }
                Self::write_trash_state(&mut tx, sessions, Some(now), cascade).await?;
                for (id, folder) in pins {
                    sql::query(concat!(
                        "UPDATE sessions SET folder_id = $2, ", $updated, " WHERE id = $1"
                    )).bind(id).bind(folder).execute(&mut *tx).await?;
                }
                for folder in folders {
                    let updated = sql::query(concat!(
                        "UPDATE session_folders SET trashed_at_ms = $2, ", $updated,
                        " WHERE id = $1 AND trashed_at_ms IS NULL"
                    )).bind(folder).bind(now).execute(&mut *tx).await?;
                    if updated.rows_affected() != 1 { return Ok(TrashIdleResult::FolderChanged); }
                }
                sql::commit(tx).await?;
                Ok(TrashIdleResult::Moved)
            }

            /// Lock these sorted sessions and name the first that cannot move
            /// to the Trash now.
            async fn first_busy(
                tx: &mut sqlx::Transaction<'_, $database>, sessions: &[String], now: i64,
                startup_failure: Option<&StartupFailureTrashCheck>, moved: &MovedWork,
            ) -> Result<Option<String>> {
                for id in sessions {
                    let found: Option<String> = sql::query_scalar(concat!(
                        "SELECT id FROM sessions WHERE id = $1 AND trashed_at_ms IS NULL AND ",
                        $deleted, " IS NULL", $for_update,
                    )).bind(id).fetch_optional(&mut **tx).await?;
                    if found.is_none() { return Ok(Some(id.clone())); }
                    if let Some(check) = startup_failure {
                        let (status, next_seq, queue, drafts): (String, i64, serde_json::Value, serde_json::Value) =
                            sql::query_as("SELECT status, next_seq, queue, drafts FROM sessions WHERE id = $1")
                                .bind(id).fetch_one(&mut **tx).await?;
                        if !check.matches(&status, next_seq, &queue, &drafts) {
                            return Ok(Some(id.clone()));
                        }
                    }
                }
                // Canonical lock order: the sorted session rows above, then
                // the elapsed approvals they own. PG takes fresh snapshots for
                // these reads after the row lock waits. SQLite serializes all
                // writers via BEGIN IMMEDIATE.
                $expire(tx, sessions, now).await?;
                let blocks_trash = blocks_trash(moved);
                for id in sessions {
                    let active: bool = sql::query_scalar(&blocks_trash)
                        .bind(id).fetch_one(&mut **tx).await?;
                    if active || moved.blocks_trash(id) { return Ok(Some(id.clone())); }
                }
                Ok(None)
            }

            async fn set_sessions_trashed(
                &self, sessions: &[String], trashed_at_ms: Option<i64>, cascade: &[(String, String)],
            ) -> Result<()> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "session_trash::set_sessions_trashed").await?;
                Self::write_trash_state(&mut tx, sessions, trashed_at_ms, cascade).await?;
                sql::commit(tx).await?;
                Ok(())
            }

            /// The Hub saves this before the restore. Were that save lost, a start would
            /// still find the prompts in the queue, and send them.
            async fn keep_automatic(
                tx: &mut sqlx::Transaction<'_, $database>, id: &str,
            ) -> Result<()> {
                let stored: Option<(serde_json::Value, serde_json::Value)> = sql::query_as(concat!(
                    "SELECT queue, drafts FROM sessions WHERE id = $1 AND trashed_at_ms IS NOT NULL",
                    $for_update,
                )).bind(id).fetch_optional(&mut **tx).await?;
                let Some((queue, drafts)) = stored else { return Ok(()); };
                let (Ok(mut queue), Ok(mut drafts)) =
                    (serde_json::from_value(queue), serde_json::from_value(drafts))
                else {
                    return Ok(());
                };
                if keep_automatic(&mut queue, &mut drafts).is_empty() { return Ok(()); }
                sql::query("UPDATE sessions SET queue = $2, drafts = $3 WHERE id = $1")
                    .bind(id).bind(serde_json::to_value(queue)?).bind(serde_json::to_value(drafts)?)
                    .execute(&mut **tx).await?;
                Ok(())
            }

            async fn write_trash_state(
                tx: &mut sqlx::Transaction<'_, $database>, sessions: &[String],
                trashed_at_ms: Option<i64>, cascade: &[(String, String)],
            ) -> Result<()> {
                let memberships: HashMap<_, _> = cascade.iter().map(|(child, root)| (child.as_str(), root)).collect();
                for id in sessions {
                    if trashed_at_ms.is_none() {
                        Self::keep_automatic(tx, id).await?;
                    }
                    let updated = sql::query(concat!(
                        "UPDATE sessions SET trashed_at_ms = $2, ", $updated,
                        " WHERE id = $1 AND ", $deleted, " IS NULL",
                    )).bind(id).bind(trashed_at_ms).execute(&mut **tx).await?;
                    sql::query("DELETE FROM settings WHERE key = $1")
                        .bind(format!("{SESSION_TRASH_KEPT_PREFIX}{id}"))
                        .execute(&mut **tx).await?;
                    let key = format!("{SESSION_TRASHED_WITH_PREFIX}{id}");
                    if let Some(root) = memberships.get(id.as_str())
                        && trashed_at_ms.is_some()
                        && updated.rows_affected() == 1
                    {
                        let value = serde_json::json!({"root": root, "trashed_at_ms": trashed_at_ms});
                        sql::query(concat!(
                            "INSERT INTO settings(key, value, ", $time_column, ") VALUES ($1, $2, ", $time, ") ",
                            "ON CONFLICT (key) DO UPDATE SET value = excluded.value, ", $updated,
                        )).bind(&key).bind(value).execute(&mut **tx).await?;
                    } else {
                        sql::query("DELETE FROM settings WHERE key = $1").bind(&key).execute(&mut **tx).await?;
                    }
                }
                Ok(())
            }
        }
    };
}
queries!(
    PostgresStorage,
    sqlx::Postgres,
    "BEGIN",
    " FOR UPDATE",
    "deleted_at",
    "updated_at = now()",
    "updated_at",
    "now()",
    super::managed_calls::expire_approvals_for_locked_pg
);
queries!(
    SqliteStorage,
    sqlx::Sqlite,
    "BEGIN IMMEDIATE",
    "",
    "deleted_at_ms",
    "updated_at_ms = CAST(unixepoch('subsec') * 1000 AS INTEGER)",
    "updated_at_ms",
    "CAST(unixepoch('subsec') * 1000 AS INTEGER)",
    super::managed_calls::expire_approvals_for_locked_sqlite
);
