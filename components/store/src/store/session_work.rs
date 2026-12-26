//! The single `session_work` view (chg-0hf36e §1) deciding Trash, hard purge,
//! prompt-dispatch purge and startup restore pins, plus the scheduled-wakeup
//! admission that serializes with Trash under the session row lock.
//!
//! Consumers use only these predicates as their work rule; non-work guards
//! such as unfinished Plugin uninstalls stay with each consumer.

use super::{StorageBackend, Store, sql};
use anyhow::{Context as _, Result};
pub(in crate::store) use moved::{MOVED, MovedWork, all_in_ledger, work_here};

mod leases;
mod moved;
#[cfg(test)]
pub(crate) mod tests;

/// `sessions` alias-correlated guard: no session-owned work blocks purge.
/// Work in the ledger is not in it, see [`MovedWork`].
pub(in crate::store) const NO_PURGE_BLOCKING_WORK: &str = concat!(
    " AND NOT EXISTS (SELECT 1 FROM session_work AS work \
     WHERE work.session_id = sessions.id AND work.blocks_purge = 1",
    work_here!(),
    ")"
);

/// Non-work purge guard shared by every purge consumer: a session's Agent
/// Provider Plugin uninstall has not finished on its Machine.
pub(in crate::store) const NO_PENDING_PLUGIN_UNINSTALL: &str = " AND NOT EXISTS (SELECT 1 FROM plugin_uninstall_operations AS operation \
     WHERE operation.machine_id = sessions.machine_id AND (operation.plugin_id = sessions.provider OR EXISTS (SELECT 1 FROM session_agents a WHERE a.session_id=sessions.id AND a.provider=operation.plugin_id)) \
     AND operation.phase NOT IN ('completed', 'compensated', 'aborted'))";

/// The answers of a session go with it. So a purge waits until the library has
/// acted on each one, also on a refusal.
const NO_OPEN_DRAFT_TRANSFER: &str = " AND NOT EXISTS (SELECT 1 FROM session_draft_transfers AS transfer \
     WHERE transfer.session_id = sessions.id AND transfer.ended_at_ms IS NULL)";

/// Every purge guard: no session-owned work blocks purge and no Agent
/// Provider Plugin uninstall is unfinished, no draft is on its way, and no actor
/// may have the session (alias-correlated on `sessions`). The caller leaves out what
/// `moved` keeps. If more has moved since it was read, nothing is purged this time.
#[must_use]
pub(in crate::store) fn work_purge_guards(moved: &MovedWork) -> String {
    let no_mark = super::session_marks::NO_MARK;
    format!("{}{no_mark}", moved_purge_guards(moved))
}

/// The same for a session that its actor has.
pub(in crate::store) fn moved_purge_guards(moved: &MovedWork) -> String {
    let domains = moved.domains;
    format!(
        "{NO_PURGE_BLOCKING_WORK}{NO_PENDING_PLUGIN_UNINSTALL}{NO_OPEN_DRAFT_TRANSFER} \
         AND {MOVED} = {domains}"
    )
}

/// `$1` session id: some session-owned work blocks Trash. That of the ledger was
/// read before; if more has moved since, this says yes.
pub(in crate::store) fn blocks_trash(moved: &MovedWork) -> String {
    format!(
        "SELECT EXISTS (SELECT 1 FROM session_work AS work \
         WHERE work.session_id = $1 AND work.blocks_trash = 1{}) OR {MOVED} <> {}",
        work_here!(),
        moved.domains
    )
}

/// Every session whose durable work needs eager hydration on restore.
pub(in crate::store) const RESTORE_PINS: &str = concat!(
    "SELECT DISTINCT work.session_id FROM session_work AS work WHERE work.pins_restore = 1",
    work_here!()
);

/// One `session_work` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionWorkRow {
    pub session_id: String,
    pub work_kind: String,
    pub work_id: String,
    /// `owner` or `participant`.
    pub role: String,
    /// `active`, `cleanup`, `pre_admission` or `notice`.
    pub stage: String,
    pub blocks_trash: bool,
    pub blocks_purge: bool,
    pub pins_restore: bool,
}

#[derive(sqlx::FromRow)]
struct RawRow {
    session_id: String,
    work_kind: String,
    work_id: String,
    role: String,
    stage: String,
    blocks_trash: i64,
    blocks_purge: i64,
    pins_restore: i64,
}

const SELECT_ROWS: &str = concat!(
    "SELECT session_id, work_kind, work_id, role, stage, \
    CAST(blocks_trash AS BIGINT) AS blocks_trash, CAST(blocks_purge AS BIGINT) AS blocks_purge, \
    CAST(pins_restore AS BIGINT) AS pins_restore FROM session_work AS work \
    WHERE session_id = $1",
    work_here!()
);

impl Store {
    /// Every `session_work` row of one session, ordered by kind, id and role.
    pub async fn session_work(&self, session_id: &str) -> Result<Vec<SessionWorkRow>> {
        let rows: Vec<RawRow> = match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_as(SELECT_ROWS)
                    .bind(session_id)
                    .fetch_all(&db.pool)
                    .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_as(SELECT_ROWS)
                    .bind(session_id)
                    .fetch_all(&db.pool)
                    .await?
            }
        };
        let rows = rows.into_iter().map(|row| SessionWorkRow {
            session_id: row.session_id,
            work_kind: row.work_kind,
            work_id: row.work_id,
            role: row.role,
            stage: row.stage,
            blocks_trash: row.blocks_trash != 0,
            blocks_purge: row.blocks_purge != 0,
            pins_restore: row.pins_restore != 0,
        });
        // Also an approval that nobody has let run out yet, like the view.
        let mut all = self.moved_work(Some(session_id), i64::MIN).await?.rows;
        all.extend(rows);
        all.sort_by(|a, b| {
            let key = |row: &SessionWorkRow| (row.work_kind.clone(), row.work_id.clone());
            key(a).cmp(&key(b)).then_with(|| a.role.cmp(&b.role))
        });
        Ok(all)
    }

    /// Whether any session-owned work currently blocks moving `session_id`
    /// to Trash (an unlocked advisory read; Trash rechecks under its lock).
    pub async fn session_work_blocks_trash(&self, session_id: &str) -> Result<bool> {
        Ok(self
            .session_work(session_id)
            .await?
            .iter()
            .any(|row| row.blocks_trash))
    }

    /// Upsert a session's pending `ScheduleWakeup` from the durable baseline
    /// under the session row lock (`FOR UPDATE` / `BEGIN IMMEDIATE`), which
    /// serializes with Trash. Returns `Ok(false)` without writing when the
    /// session is missing, trashed or soft-deleted.
    ///
    /// # Errors
    /// If the query fails.
    pub async fn upsert_wakeup(
        &self,
        session_id: &str,
        fire_at_ms: i64,
        prompt: &str,
    ) -> Result<bool> {
        macro_rules! upsert {
            ($pool:expr, $begin:literal, $for_update:literal, $deleted:literal) => {{
                let mut tx = sql::labeled_begin($pool, $begin, "session_work::upsert_wakeup").await?;
                let admitted: Option<i64> = sql::query_scalar(concat!(
                    "SELECT CAST(CASE WHEN trashed_at_ms IS NULL AND ",
                    $deleted,
                    " IS NULL THEN 1 ELSE 0 END AS BIGINT) FROM sessions WHERE id = $1",
                    $for_update
                ))
                .bind(session_id)
                .fetch_optional(&mut *tx)
                .await?;
                if admitted != Some(1) {
                    sql::rollback(tx).await?;
                    return Ok(false);
                }
                sql::query(
                    "INSERT INTO scheduled_wakeups (session_id, fire_at_ms, prompt) VALUES ($1, $2, $3) \
                     ON CONFLICT (session_id) DO UPDATE SET fire_at_ms = excluded.fire_at_ms, \
                     prompt = excluded.prompt",
                )
                .bind(session_id)
                .bind(fire_at_ms)
                .bind(prompt)
                .execute(&mut *tx)
                .await
                .with_context(|| format!("UPSERT wakeup {session_id}"))?;
                sql::commit(tx).await?;
                Ok(true)
            }};
        }
        match &self.backend {
            StorageBackend::Postgres(db) => upsert!(&db.pool, "BEGIN", " FOR UPDATE", "deleted_at"),
            StorageBackend::Sqlite(db) => upsert!(&db.pool, "BEGIN IMMEDIATE", "", "deleted_at_ms"),
        }
    }
}
