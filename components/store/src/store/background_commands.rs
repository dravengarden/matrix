//! Durable persistence for Controller-owned Target Machine background commands
//! (`background_commands` and `background_command_notices`).

mod queries;
pub mod rules;
#[cfg(test)]
mod tests;
pub mod types;

use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result, ensure};

use super::{
    StorageBackend, Store,
    ledger_place::from_place,
    notices::{ledger::NoticeTables, reads as notices},
    tasks::{TaskTables, commands as rows, steps::Step},
};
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

macro_rules! ask {
    ($store:expr, $method:ident($($arg:expr),*), $read:expr $(,)?) => {
        from_place!($store, TaskTables, dispatch!($store, $method($($arg),*)), $read)
    };
}

impl Store {
    pub async fn admit_background_command(
        &self,
        req: AdmitBackgroundCommand,
    ) -> Result<AdmitBackgroundCommandOutcome> {
        if self.stay::<TaskTables>().await?.home().is_some() {
            let refused = self
                .background_command_account_refusal(&req.owner_user_id, &req.provider_account_id)
                .await?;
            return self.moved.new_work.get()?.command(req, refused).await;
        }
        let _here = self.change_in_main::<TaskTables>().await?;
        dispatch!(self, admit_background_command(req, None))
    }

    /// Why this account may not start a command now, as a code and a text.
    pub async fn background_command_account_refusal(
        &self,
        owner: &str,
        account: &str,
    ) -> Result<Option<(&'static str, String)>> {
        dispatch!(self, account_refusal(owner, account))
    }

    /// Whether the actors have the commands.
    ///
    /// # Errors
    /// While nobody may ask for them.
    pub async fn background_commands_have_moved(&self) -> Result<bool> {
        Ok(self.stay::<TaskTables>().await?.home().is_some())
    }

    /// Let the actor of a command that has moved start it, once. False: it was stopped
    /// before, and never starts.
    ///
    /// # Errors
    /// When nobody knows whether the actor heard it.
    pub async fn start_moved_background_command(&self, command_id: &str) -> Result<bool> {
        let there = self.moved_command(command_id, Step::Start).await?;
        let (record, _) = there.flatten().context("the actors have no such command")?;
        Ok(record.state == BackgroundCommandState::Starting)
    }

    /// The caller knows that the start was refused, so nobody has to be told. False:
    /// the actor has not heard of the refusal yet, so this has to be said again.
    pub async fn moved_background_command_heard(&self, command_id: &str) -> Result<bool> {
        let there = self.moved_command(command_id, Step::Heard).await?;
        let state = there.flatten().map(|(record, _)| record.state);
        Ok(state != Some(BackgroundCommandState::Starting))
    }

    /// The same for a session that has moved. It has granted a lease in this
    /// clear generation, so its old row is not asked.
    pub async fn admit_leased_background_command(
        &self,
        req: AdmitBackgroundCommand,
        clear_generation: i64,
    ) -> Result<AdmitBackgroundCommandOutcome> {
        let _here = self.change_in_main::<TaskTables>().await?;
        dispatch!(self, admit_background_command(req, Some(clear_generation)))
    }

    pub async fn mark_background_command_running(
        &self,
        command_id: &str,
        started_at_ms: i64,
        deadline_ms: i64,
        now_ms: i64,
    ) -> Result<bool> {
        if self.stay::<TaskTables>().await?.home().is_some() {
            // The caller has checked who says so.
            let Some(record) = self.background_command_by_id(command_id).await? else {
                return Ok(false);
            };
            let step = Step::Running {
                machine: record.target_machine_id,
                started_at_ms,
                deadline_ms,
            };
            let there = self.moved_command(command_id, step).await?;
            return Ok(there.flatten().is_some_and(|(_, changed)| changed));
        }
        let _here = self.change_in_main::<TaskTables>().await?;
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
        if let Some(there) = self.moved_command(command_id, Step::Stop).await? {
            return Ok(there.and_then(|(record, changed)| changed.then_some(record)));
        }
        let _here = self.change_in_main::<TaskTables>().await?;
        dispatch!(self, mark_background_command_stopping(command_id, now_ms))
    }

    pub async fn settle_background_command(
        &self,
        settle: SettleBackgroundCommand,
    ) -> Result<Option<BackgroundCommandRecord>> {
        if self.stay::<TaskTables>().await?.home().is_some() {
            ensure!(settle.state.is_terminal(), "this is not an end");
            let id = settle.command_id.clone();
            let step = Step::Settle(Box::new(settle));
            let there = self.moved_command(&id, step).await?;
            return Ok(there.flatten().map(|(record, _)| record));
        }
        let _here = self.change_in_main::<TaskTables>().await?;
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
        if let Some(there) = self.moved_command(command_id, Step::Clean).await? {
            return Ok(there.is_some_and(|(_, changed)| changed));
        }
        let _here = self.change_in_main::<TaskTables>().await?;
        dispatch!(self, confirm_background_command_cleanup(command_id, now_ms))
    }

    pub async fn background_command(
        &self,
        session_id: &str,
        command_id: &str,
    ) -> Result<Option<BackgroundCommandRecord>> {
        let of = (session_id.to_owned(), command_id.to_owned());
        ask!(
            self,
            background_command(session_id, command_id),
            move |db| {
                let found = rows::one(db, &of.1)?.map(|entry| entry.record);
                Ok(found.filter(|record| record.session_id == of.0))
            }
        )
    }

    pub async fn background_command_by_id(
        &self,
        command_id: &str,
    ) -> Result<Option<BackgroundCommandRecord>> {
        let command = command_id.to_owned();
        ask!(self, background_command_by_id(command_id), move |db| {
            Ok(rows::one(db, &command)?.map(|entry| entry.record))
        })
    }

    pub async fn background_command_by_operation(
        &self,
        session_id: &str,
        operation_id: &str,
    ) -> Result<Option<BackgroundCommandRecord>> {
        let of = (session_id.to_owned(), operation_id.to_owned());
        ask!(
            self,
            background_command_by_operation(session_id, operation_id),
            move |db| Ok(rows::by_operation(db, &of.0, &of.1)?.map(|entry| entry.record))
        )
    }

    pub async fn list_background_commands(
        &self,
        session_id: &str,
        state_filter: Option<BackgroundCommandState>,
        limit: i64,
    ) -> Result<Vec<BackgroundCommandRecord>> {
        let clamped = limit.clamp(1, 200);
        let session = session_id.to_owned();
        ask!(
            self,
            list_background_commands(session_id, state_filter, clamped),
            move |db| rows::newest(db, &session, state_filter, usize::try_from(clamped)?)
        )
    }

    pub async fn active_or_unconfirmed_background_commands_for_machine(
        &self,
        machine_id: &str,
    ) -> Result<Vec<BackgroundCommandRecord>> {
        let id = machine_id.to_owned();
        ask!(
            self,
            active_or_unconfirmed_background_commands_for_machine(machine_id),
            move |db| rows::held(db, rows::Of::Machine(&id))
        )
    }

    pub async fn active_or_unconfirmed_background_commands_for_session(
        &self,
        session_id: &str,
    ) -> Result<Vec<BackgroundCommandRecord>> {
        let id = session_id.to_owned();
        ask!(
            self,
            active_or_unconfirmed_background_commands_for_session(session_id),
            move |db| rows::held(db, rows::Of::Session(&id))
        )
    }

    pub async fn active_or_unconfirmed_background_commands_for_account(
        &self,
        account_id: &str,
    ) -> Result<Vec<BackgroundCommandRecord>> {
        let id = account_id.to_owned();
        ask!(
            self,
            active_or_unconfirmed_background_commands_for_account(account_id),
            move |db| rows::held(db, rows::Of::Account(&id))
        )
    }

    pub async fn active_or_unconfirmed_background_command_sessions(&self) -> Result<Vec<String>> {
        ask!(
            self,
            active_or_unconfirmed_background_command_sessions(),
            rows::held_sessions
        )
    }

    pub async fn background_command_notice(
        &self,
        parent_session_id: &str,
        completion_id: &str,
    ) -> Result<Option<BackgroundCommandNoticeRecord>> {
        let of = (parent_session_id.to_owned(), completion_id.to_owned());
        from_place!(
            self,
            NoticeTables,
            dispatch!(
                self,
                background_command_notice(parent_session_id, completion_id)
            ),
            move |db| notices::of_command(db, &of.0, &of.1)
        )
    }

    /// The notices of commands in the main Store that wait for an end, the oldest
    /// first, as session and command.
    pub async fn open_background_command_notices(&self) -> Result<Vec<(String, String)>> {
        let _here = self.change_in_main::<NoticeTables>().await?;
        const OPEN: &str = "SELECT parent_session_id, command_id FROM background_command_notices \
             WHERE state IN ('enqueued', 'accepted') ORDER BY created_at_ms, completion_id";
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => sql::query_as(OPEN).fetch_all(&db.pool).await?,
            StorageBackend::Sqlite(db) => sql::query_as(OPEN).fetch_all(&db.pool).await?,
        })
    }

    pub async fn unsettled_background_command_notices_page(
        &self,
        after: Option<(i64, &str)>,
        limit: i64,
    ) -> Result<Vec<BackgroundCommandNoticeRecord>> {
        let _here = self.change_in_main::<NoticeTables>().await?;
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
