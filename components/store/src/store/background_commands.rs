//! Durable persistence for Controller-owned Target Machine background commands
//! (`background_commands` and `background_command_notices`).

mod queries;
pub mod rules;
#[cfg(test)]
mod tests;
pub mod types;

use crate::store::observed_sql as sql;
use anyhow::{Result, ensure};

use super::{StorageBackend, Store};
pub use types::{
    AdmitBackgroundCommand, AdmitBackgroundCommandOutcome, BackgroundCleanupState,
    BackgroundCommandNoticeRecord, BackgroundCommandRecord, BackgroundCommandState,
    COMMAND_PREVIEW_MAX_BYTES, MAX_CONCURRENT_PER_OWNER, MAX_CONCURRENT_PER_SESSION,
    MAX_STARTS_PER_SESSION_HOUR, NOTICE_TEXT_MAX_BYTES, OUTPUT_PREVIEW_MAX_BYTES, REASON_MAX_BYTES,
    SettleBackgroundCommand, completion_id_for_bg_command, sanitize_store_text,
};

/// Clear background command notices and mark active background commands `stopping`
/// atomically inside the session transcript-clear transaction (PostgreSQL).
pub(in crate::store) async fn clear_on_transcript_clear_pg(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    session_id: &str,
    now_ms: i64,
) -> Result<()> {
    sql::query(
        "UPDATE background_command_notices \
         SET state = 'consumed', reason = 'session_cleared', \
             dispatch_started_at_ms = NULL, dispatch_command_id = NULL, \
             dispatch_worker_epoch = NULL, \
             updated_at_ms = GREATEST(updated_at_ms + 1, $2) \
         WHERE parent_session_id = $1 AND state = 'enqueued'",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    sql::query(
        "UPDATE background_command_notices \
         SET state = 'unknown', reason = 'transcript_cleared', \
             updated_at_ms = GREATEST(updated_at_ms + 1, $2) \
         WHERE parent_session_id = $1 AND state = 'accepted'",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    sql::query(
        "UPDATE background_commands \
         SET state = 'stopping', updated_at_ms = GREATEST(updated_at_ms + 1, $2) \
         WHERE session_id = $1 AND state IN ('starting', 'running')",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Clear background command notices and mark active background commands `stopping`
/// atomically inside the session transcript-clear transaction (SQLite).
pub(in crate::store) async fn clear_on_transcript_clear_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: &str,
    now_ms: i64,
) -> Result<()> {
    sql::query(
        "UPDATE background_command_notices \
         SET state = 'consumed', reason = 'session_cleared', \
             dispatch_started_at_ms = NULL, dispatch_command_id = NULL, \
             dispatch_worker_epoch = NULL, \
             updated_at_ms = MAX(updated_at_ms + 1, ?2) \
         WHERE parent_session_id = ?1 AND state = 'enqueued'",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    sql::query(
        "UPDATE background_command_notices \
         SET state = 'unknown', reason = 'transcript_cleared', \
             updated_at_ms = MAX(updated_at_ms + 1, ?2) \
         WHERE parent_session_id = ?1 AND state = 'accepted'",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    sql::query(
        "UPDATE background_commands \
         SET state = 'stopping', updated_at_ms = MAX(updated_at_ms + 1, ?2) \
         WHERE session_id = ?1 AND state IN ('starting', 'running')",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

macro_rules! dispatch {
    ($store:expr, $method:ident($($arg:expr),* $(,)?)) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => db.$method($($arg),*).await,
            StorageBackend::Sqlite(db) => db.$method($($arg),*).await,
        }
    };
}

impl Store {
    pub async fn admit_background_command(
        &self,
        req: AdmitBackgroundCommand,
    ) -> Result<AdmitBackgroundCommandOutcome> {
        dispatch!(self, admit_background_command(req, None))
    }

    /// The same for a session that has moved. It has granted a lease in this
    /// clear generation, so its old row is not asked.
    pub async fn admit_leased_background_command(
        &self,
        req: AdmitBackgroundCommand,
        clear_generation: i64,
    ) -> Result<AdmitBackgroundCommandOutcome> {
        dispatch!(self, admit_background_command(req, Some(clear_generation)))
    }

    pub async fn mark_background_command_running(
        &self,
        command_id: &str,
        started_at_ms: i64,
        deadline_ms: i64,
        now_ms: i64,
    ) -> Result<bool> {
        dispatch!(
            self,
            mark_background_command_running(command_id, started_at_ms, deadline_ms, now_ms)
        )
    }

    pub async fn mark_background_command_stopping(
        &self,
        command_id: &str,
        now_ms: i64,
    ) -> Result<Option<BackgroundCommandRecord>> {
        dispatch!(self, mark_background_command_stopping(command_id, now_ms))
    }

    pub async fn settle_background_command(
        &self,
        settle: SettleBackgroundCommand,
    ) -> Result<Option<BackgroundCommandRecord>> {
        ensure!(
            settle.state.is_terminal(),
            "settle_background_command requires a terminal state"
        );
        dispatch!(self, settle_background_command(settle))
    }

    pub async fn confirm_background_command_cleanup(
        &self,
        command_id: &str,
        now_ms: i64,
    ) -> Result<bool> {
        dispatch!(self, confirm_background_command_cleanup(command_id, now_ms))
    }

    pub async fn background_command(
        &self,
        session_id: &str,
        command_id: &str,
    ) -> Result<Option<BackgroundCommandRecord>> {
        dispatch!(self, background_command(session_id, command_id))
    }

    pub async fn background_command_by_id(
        &self,
        command_id: &str,
    ) -> Result<Option<BackgroundCommandRecord>> {
        dispatch!(self, background_command_by_id(command_id))
    }

    pub async fn background_command_by_operation(
        &self,
        session_id: &str,
        operation_id: &str,
    ) -> Result<Option<BackgroundCommandRecord>> {
        dispatch!(
            self,
            background_command_by_operation(session_id, operation_id)
        )
    }

    pub async fn list_background_commands(
        &self,
        session_id: &str,
        state_filter: Option<BackgroundCommandState>,
        limit: i64,
    ) -> Result<Vec<BackgroundCommandRecord>> {
        let clamped = limit.clamp(1, 200);
        dispatch!(
            self,
            list_background_commands(session_id, state_filter, clamped)
        )
    }

    pub async fn active_or_unconfirmed_background_commands_for_machine(
        &self,
        machine_id: &str,
    ) -> Result<Vec<BackgroundCommandRecord>> {
        dispatch!(
            self,
            active_or_unconfirmed_background_commands_for_machine(machine_id)
        )
    }

    pub async fn active_or_unconfirmed_background_commands_for_session(
        &self,
        session_id: &str,
    ) -> Result<Vec<BackgroundCommandRecord>> {
        dispatch!(
            self,
            active_or_unconfirmed_background_commands_for_session(session_id)
        )
    }

    pub async fn active_or_unconfirmed_background_commands_for_account(
        &self,
        account_id: &str,
    ) -> Result<Vec<BackgroundCommandRecord>> {
        dispatch!(
            self,
            active_or_unconfirmed_background_commands_for_account(account_id)
        )
    }

    pub async fn active_or_unconfirmed_background_command_sessions(&self) -> Result<Vec<String>> {
        dispatch!(self, active_or_unconfirmed_background_command_sessions())
    }

    pub async fn background_command_notice(
        &self,
        parent_session_id: &str,
        completion_id: &str,
    ) -> Result<Option<BackgroundCommandNoticeRecord>> {
        dispatch!(
            self,
            background_command_notice(parent_session_id, completion_id)
        )
    }

    pub async fn unsettled_background_command_notices_page(
        &self,
        after: Option<(i64, &str)>,
        limit: i64,
    ) -> Result<Vec<BackgroundCommandNoticeRecord>> {
        ensure!(
            limit > 0 && limit <= 1000,
            "invalid unsettled bg notice page limit"
        );
        dispatch!(
            self,
            unsettled_background_command_notices_page(after, limit)
        )
    }
}
