//! PostgreSQL and SQLite query implementations for `background_commands`
//! and `background_command_notices`.

use crate::store::observed_sql as sql;
use crate::store::session_fence::{HAS_LEFT, HAS_MOVED, NOBODY_HAS_IT, Pass};
use anyhow::Result;

use super::rules::{CWD_MAX_BYTES, Counts, over_limit};
use super::types::{
    AdmitBackgroundCommand, AdmitBackgroundCommandOutcome, BackgroundCleanupState,
    BackgroundCommandNoticeRecord, BackgroundCommandRecord, BackgroundCommandState,
    COMMAND_PREVIEW_MAX_BYTES, NOTICE_TEXT_MAX_BYTES, OUTPUT_PREVIEW_MAX_BYTES, REASON_MAX_BYTES,
    SettleBackgroundCommand, completion_id_for_bg_command, sanitize_store_text,
};
use crate::store::NoticeDeliveryState;
use crate::store::account_controls::ReadHold as _;
use crate::store::provider_accounts::Registry;
use crate::store::{PostgresStorage, SqliteStorage};

const BG_COLS: &str = "command_id, session_id, owner_user_id, provider_account_id, \
    target_machine_id, operation_id, args_hash, clear_generation, command_preview, cwd, \
    state, cleanup_state, exit_code, reason, output_preview, output_total_bytes, \
    output_truncated, created_at_ms, started_at_ms, deadline_ms, finished_at_ms, updated_at_ms";

const NOTICE_COLS: &str = "completion_id, command_id, parent_session_id, clear_generation, \
    state, dispatch_started_at_ms, dispatch_command_id, dispatch_worker_epoch, echo_seq, \
    reason, last_undelivered_key, notice_text, created_at_ms, updated_at_ms";

#[derive(sqlx::FromRow)]
struct BgRow {
    command_id: String,
    session_id: String,
    owner_user_id: String,
    provider_account_id: String,
    target_machine_id: String,
    operation_id: String,
    args_hash: String,
    clear_generation: i64,
    command_preview: String,
    cwd: String,
    state: String,
    cleanup_state: String,
    exit_code: Option<i32>,
    reason: Option<String>,
    output_preview: Option<String>,
    output_total_bytes: i64,
    output_truncated: bool,
    created_at_ms: i64,
    started_at_ms: Option<i64>,
    deadline_ms: i64,
    finished_at_ms: Option<i64>,
    updated_at_ms: i64,
}

impl BgRow {
    fn decode(self) -> Result<BackgroundCommandRecord> {
        Ok(BackgroundCommandRecord {
            command_id: self.command_id,
            session_id: self.session_id,
            owner_user_id: self.owner_user_id,
            provider_account_id: self.provider_account_id,
            target_machine_id: self.target_machine_id,
            operation_id: self.operation_id,
            args_hash: self.args_hash,
            clear_generation: self.clear_generation,
            command_preview: self.command_preview,
            cwd: self.cwd,
            state: BackgroundCommandState::parse(&self.state)?,
            cleanup_state: BackgroundCleanupState::parse(&self.cleanup_state)?,
            exit_code: self.exit_code,
            reason: self.reason,
            output_preview: self.output_preview,
            output_total_bytes: self.output_total_bytes,
            output_truncated: self.output_truncated,
            created_at_ms: self.created_at_ms,
            started_at_ms: self.started_at_ms,
            deadline_ms: self.deadline_ms,
            finished_at_ms: self.finished_at_ms,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

#[derive(sqlx::FromRow)]
struct BgNoticeRow {
    completion_id: String,
    command_id: String,
    parent_session_id: String,
    clear_generation: i64,
    state: String,
    dispatch_started_at_ms: Option<i64>,
    dispatch_command_id: Option<String>,
    dispatch_worker_epoch: Option<String>,
    echo_seq: Option<i64>,
    reason: Option<String>,
    last_undelivered_key: Option<String>,
    notice_text: String,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl BgNoticeRow {
    fn decode(self) -> Result<BackgroundCommandNoticeRecord> {
        let state = match self.state.as_str() {
            "enqueued" => NoticeDeliveryState::Enqueued,
            "accepted" => NoticeDeliveryState::Accepted,
            "consumed" => NoticeDeliveryState::Consumed,
            "unknown" => NoticeDeliveryState::Unknown,
            other => anyhow::bail!("unknown background_command_notices state {other:?}"),
        };
        Ok(BackgroundCommandNoticeRecord {
            completion_id: self.completion_id,
            command_id: self.command_id,
            parent_session_id: self.parent_session_id,
            clear_generation: self.clear_generation,
            state,
            dispatch_started_at_ms: self.dispatch_started_at_ms,
            dispatch_command_id: self.dispatch_command_id,
            dispatch_worker_epoch: self.dispatch_worker_epoch,
            echo_seq: self.echo_seq.map(u64::try_from).transpose()?,
            reason: self.reason,
            last_undelivered_key: self.last_undelivered_key,
            notice_text: self.notice_text,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

macro_rules! bg_impl {
    (
        $backend:ty,
        $db:ty,
        $begin_sql:literal,
        $deleted_col:literal,
        $for_update:literal,
        $for_share:literal,
        $max_fn:literal
    ) => {
        impl $backend {
            pub(super) async fn admit_background_command(
                &self,
                req: AdmitBackgroundCommand,
                leased: Option<i64>,
            ) -> Result<AdmitBackgroundCommandOutcome> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_sql, "background_commands::admit_background_command").await?;

                let session_sql = concat!(
                    "SELECT id FROM sessions WHERE id = $1 AND ",
                    $deleted_col,
                    " IS NULL AND trashed_at_ms IS NULL",
                    $for_share
                );
                let session_ok: Option<String> = sql::query_scalar(session_sql)
                    .bind(&req.session_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                if leased.is_none() && session_ok.is_none() {
                    sql::rollback(tx).await?;
                    return Ok(AdmitBackgroundCommandOutcome::Refused {
                        code: "session_unavailable",
                        message: "session does not exist or is deleted".to_owned(),
                    });
                }

                let replay_sql = format!(
                    "SELECT {BG_COLS} FROM background_commands \
                     WHERE session_id = $1 AND operation_id = $2"
                );
                if let Some(existing) = sql::query_as::<_, BgRow>(&replay_sql)
                    .bind(&req.session_id)
                    .bind(&req.operation_id)
                    .fetch_optional(&mut *tx)
                    .await?
                {
                    let record = existing.decode()?;
                    sql::commit(tx).await?;
                    if record.args_hash == req.args_hash {
                        return Ok(AdmitBackgroundCommandOutcome::Replayed(record));
                    }
                    return Ok(AdmitBackgroundCommandOutcome::Refused {
                        code: "operation_conflict",
                        message: "operation ID was already used with different arguments"
                            .to_owned(),
                    });
                }

                let pass = Self::pass_fence(&mut tx, &req.session_id, leased.is_some()).await?;
                if matches!(pass, Pass::Refused) {
                    sql::rollback(tx).await?;
                    return Ok(AdmitBackgroundCommandOutcome::Refused {
                        code: HAS_MOVED,
                        message: NOBODY_HAS_IT.to_owned(),
                    });
                }

                let clear_gen: i64 = sql::query_scalar(
                    "SELECT generation FROM session_widget_clears WHERE session_id = $1",
                )
                .bind(&req.session_id)
                .fetch_optional(&mut *tx)
                .await?
                .unwrap_or(0);
                let clear_gen = leased.unwrap_or(clear_gen);
                if let Some(expected) = req.expected_clear_generation
                    && expected != clear_gen
                {
                    sql::rollback(tx).await?;
                    return Ok(AdmitBackgroundCommandOutcome::Refused {
                        code: "session_cleared",
                        message: "session transcript was cleared".to_owned(),
                    });
                }

                if let Some(refusal) = Self::check_account_admission_tx(
                    &mut tx,
                    &req.owner_user_id,
                    &req.provider_account_id,
                )
                .await?
                {
                    sql::rollback(tx).await?;
                    return Ok(refusal);
                }

                if let Some(refusal) = Self::check_budgets_tx(
                    &mut tx,
                    &req.session_id,
                    &req.owner_user_id,
                    req.now_ms,
                )
                .await?
                {
                    sql::rollback(tx).await?;
                    return Ok(refusal);
                }

                let inserted = Self::insert_admitted_tx(&mut tx, &req, clear_gen).await?;
                Self::fence_again(&mut tx, &req.session_id, pass).await?;
                sql::commit(tx).await?;
                Ok(AdmitBackgroundCommandOutcome::Admitted(inserted))
            }

            async fn insert_admitted_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                req: &AdmitBackgroundCommand,
                clear_gen: i64,
            ) -> Result<BackgroundCommandRecord> {
                let command_preview =
                    sanitize_store_text(&req.command_preview, COMMAND_PREVIEW_MAX_BYTES);
                let cwd = sanitize_store_text(&req.cwd, CWD_MAX_BYTES);
                let insert_sql = format!(
                    "INSERT INTO background_commands \
                     (command_id, session_id, owner_user_id, provider_account_id, \
                      target_machine_id, operation_id, args_hash, clear_generation, \
                      command_preview, cwd, state, cleanup_state, output_total_bytes, \
                      output_truncated, created_at_ms, deadline_ms, updated_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, 'starting', 'pending', \
                             0, FALSE, $11, $12, $11) \
                     RETURNING {BG_COLS}"
                );
                sql::query_as::<_, BgRow>(&insert_sql)
                    .bind(&req.command_id)
                    .bind(&req.session_id)
                    .bind(&req.owner_user_id)
                    .bind(&req.provider_account_id)
                    .bind(&req.target_machine_id)
                    .bind(&req.operation_id)
                    .bind(&req.args_hash)
                    .bind(clear_gen)
                    .bind(&command_preview)
                    .bind(&cwd)
                    .bind(req.now_ms)
                    .bind(req.deadline_ms)
                    .fetch_one(&mut **tx)
                    .await?
                    .decode()
            }

            /// Why the account may not start a command now.
            pub(super) async fn account_refusal(
                &self,
                owner_user_id: &str,
                provider_account_id: &str,
            ) -> Result<Option<(&'static str, String)>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_sql, "background_commands::account_refusal").await?;
                let checked = Self::check_account_admission_tx(
                    &mut tx,
                    owner_user_id,
                    provider_account_id,
                )
                .await?;
                sql::rollback(tx).await?;
                Ok(checked.and_then(|outcome| match outcome {
                    AdmitBackgroundCommandOutcome::Refused { code, message } => {
                        Some((code, message))
                    }
                    _ => None,
                }))
            }

            async fn check_account_admission_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                owner_user_id: &str,
                provider_account_id: &str,
            ) -> Result<Option<AdmitBackgroundCommandOutcome>> {
                if provider_account_id.is_empty() {
                    return Ok(None);
                }
                let locked = sql::query(
                    "UPDATE provider_account_registries SET revision = revision \
                     WHERE owner_user_id = $1",
                )
                .bind(owner_user_id)
                .execute(&mut **tx)
                .await?;
                if locked.rows_affected() != 1 {
                    return Ok(Some(AdmitBackgroundCommandOutcome::Refused {
                        code: "account_unavailable",
                        message: "provider account registry unavailable".to_owned(),
                    }));
                }
                let raw_registry: String = sql::query_scalar(
                    "SELECT value FROM provider_account_registries WHERE owner_user_id = $1",
                )
                .bind(owner_user_id)
                .fetch_one(&mut **tx)
                .await?;
                let registry: Registry = serde_json::from_str(&raw_registry)?;
                let active = registry.accounts.iter().any(|acc| {
                    acc.id.as_str() == provider_account_id && acc.enabled && !acc.revoking
                });
                if !active {
                    return Ok(Some(AdmitBackgroundCommandOutcome::Refused {
                        code: "account_unavailable",
                        message: "provider account is disabled or revoking".to_owned(),
                    }));
                }
                let hold = tx.hold_shared(provider_account_id).await?;
                if let Some(raw_state) = hold.refuses_units() {
                    return Ok(Some(AdmitBackgroundCommandOutcome::Refused {
                        code: "account_suspended",
                        message: format!("provider account control state is {raw_state}"),
                    }));
                }
                Ok(None)
            }

            async fn check_budgets_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                session_id: &str,
                owner_user_id: &str,
                now_ms: i64,
            ) -> Result<Option<AdmitBackgroundCommandOutcome>> {
                let sess_active: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM background_commands \
                     WHERE session_id = $1 AND state IN ('starting', 'running', 'stopping')",
                )
                .bind(session_id)
                .fetch_one(&mut **tx)
                .await?;
                let owner_active: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM background_commands \
                     WHERE owner_user_id = $1 AND state IN ('starting', 'running', 'stopping')",
                )
                .bind(owner_user_id)
                .fetch_one(&mut **tx)
                .await?;
                let hour_ago = now_ms.saturating_sub(3_600_000);
                let hourly: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM background_commands \
                     WHERE session_id = $1 AND created_at_ms >= $2",
                )
                .bind(session_id)
                .bind(hour_ago)
                .fetch_one(&mut **tx)
                .await?;
                let counts = Counts {
                    session_active: sess_active,
                    owner_active,
                    session_hour: hourly,
                };
                Ok(over_limit(counts)
                    .map(|(code, message)| AdmitBackgroundCommandOutcome::Refused { code, message }))
            }

            pub(super) async fn mark_background_command_running(
                &self,
                command_id: &str,
                started_at_ms: i64,
                deadline_ms: i64,
                now_ms: i64,
            ) -> Result<bool> {
                let sql = concat!(
                    "UPDATE background_commands \
                     SET state = 'running', started_at_ms = $2, deadline_ms = $3, \
                         updated_at_ms = ",
                    $max_fn,
                    "(updated_at_ms + 1, $4) \
                     WHERE command_id = $1 AND state = 'starting'"
                );
                let res = sql::query(sql)
                    .bind(command_id)
                    .bind(started_at_ms)
                    .bind(deadline_ms)
                    .bind(now_ms)
                    .execute(&self.pool)
                    .await?;
                Ok(res.rows_affected() == 1)
            }

            pub(super) async fn mark_background_command_stopping(
                &self,
                command_id: &str,
                now_ms: i64,
            ) -> Result<Option<BackgroundCommandRecord>> {
                let sql = format!(
                    "UPDATE background_commands \
                     SET state = 'stopping', updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE command_id = $1 AND state IN ('starting', 'running') \
                     RETURNING {BG_COLS}",
                    $max_fn
                );
                sql::query_as::<_, BgRow>(&sql)
                    .bind(command_id)
                    .bind(now_ms)
                    .fetch_optional(&self.pool)
                    .await?
                    .map(BgRow::decode)
                    .transpose()
            }

            pub(super) async fn settle_background_command(
                &self,
                settle: SettleBackgroundCommand,
            ) -> Result<Option<BackgroundCommandRecord>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin_sql, "background_commands::settle_background_command").await?;
                let select_sql = format!(
                    "SELECT {BG_COLS} FROM background_commands WHERE command_id = $1{}",
                    $for_update
                );
                let Some(existing) = sql::query_as::<_, BgRow>(&select_sql)
                    .bind(&settle.command_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::commit(tx).await?;
                    return Ok(None);
                };
                let existing = existing.decode()?;
                if existing.state.is_terminal() {
                    if existing.cleanup_state != BackgroundCleanupState::Confirmed
                        && settle.cleanup_state == BackgroundCleanupState::Confirmed
                    {
                        let upgrade_sql = format!(
                            "UPDATE background_commands \
                             SET cleanup_state = 'confirmed', \
                                 updated_at_ms = {}(updated_at_ms + 1, $2) \
                             WHERE command_id = $1 \
                             RETURNING {BG_COLS}",
                            $max_fn
                        );
                        let updated = sql::query_as::<_, BgRow>(&upgrade_sql)
                            .bind(&settle.command_id)
                            .bind(settle.now_ms)
                            .fetch_one(&mut *tx)
                            .await?
                            .decode()?;
                        sql::commit(tx).await?;
                        return Ok(Some(updated));
                    }
                    sql::commit(tx).await?;
                    return Ok(Some(existing));
                }

                let updated = Self::write_terminal_tx(&mut tx, &settle).await?;
                if settle.enqueue_notice {
                    Self::enqueue_notice_tx(&mut tx, &updated, &settle).await?;
                }
                sql::commit(tx).await?;
                Ok(Some(updated))
            }

            async fn write_terminal_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                settle: &SettleBackgroundCommand,
            ) -> Result<BackgroundCommandRecord> {
                let reason = settle
                    .reason
                    .as_deref()
                    .map(|r| sanitize_store_text(r, REASON_MAX_BYTES));
                let preview = settle
                    .output_preview
                    .as_deref()
                    .map(|p| sanitize_store_text(p, OUTPUT_PREVIEW_MAX_BYTES));
                let update_sql = format!(
                    "UPDATE background_commands \
                     SET state = $2, cleanup_state = $3, exit_code = $4, reason = $5, \
                         output_preview = COALESCE($6, output_preview), \
                         output_total_bytes = {}(output_total_bytes, $7), \
                         output_truncated = $8, \
                         finished_at_ms = COALESCE(finished_at_ms, $9), \
                         updated_at_ms = {}(updated_at_ms + 1, $10) \
                     WHERE command_id = $1 \
                     RETURNING {BG_COLS}",
                    $max_fn, $max_fn
                );
                sql::query_as::<_, BgRow>(&update_sql)
                    .bind(&settle.command_id)
                    .bind(settle.state.as_str())
                    .bind(settle.cleanup_state.as_str())
                    .bind(settle.exit_code)
                    .bind(reason.as_deref())
                    .bind(preview.as_deref())
                    .bind(settle.output_total_bytes.max(0))
                    .bind(settle.output_truncated)
                    .bind(settle.finished_at_ms)
                    .bind(settle.now_ms)
                    .fetch_one(&mut **tx)
                    .await?
                    .decode()
            }

            async fn enqueue_notice_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                updated: &BackgroundCommandRecord,
                settle: &SettleBackgroundCommand,
            ) -> Result<()> {
                let current_gen: i64 = sql::query_scalar(
                    "SELECT generation FROM session_widget_clears WHERE session_id = $1",
                )
                .bind(&updated.session_id)
                .fetch_optional(&mut **tx)
                .await?
                .unwrap_or(0);
                // A session with an actor counts its own clears, and says itself what it
                // does with the notice.
                let left: bool = sql::query_scalar(HAS_LEFT)
                    .bind(&updated.session_id)
                    .fetch_one(&mut **tx)
                    .await?;
                let same = left || current_gen == updated.clear_generation;
                let (notice_state, notice_reason) = if same {
                    ("enqueued", None)
                } else {
                    ("consumed", Some("session_cleared"))
                };
                let completion_id = completion_id_for_bg_command(&updated.command_id);
                let notice_text = sanitize_store_text(
                    settle.notice_text.as_deref().unwrap_or(""),
                    NOTICE_TEXT_MAX_BYTES,
                );
                sql::query(
                    "INSERT INTO background_command_notices \
                     (completion_id, command_id, parent_session_id, clear_generation, state, \
                      reason, notice_text, created_at_ms, updated_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8) \
                     ON CONFLICT (completion_id) DO NOTHING",
                )
                .bind(&completion_id)
                .bind(&updated.command_id)
                .bind(&updated.session_id)
                .bind(updated.clear_generation)
                .bind(notice_state)
                .bind(notice_reason)
                .bind(&notice_text)
                .bind(settle.now_ms)
                .execute(&mut **tx)
                .await?;
                Ok(())
            }

            pub(super) async fn confirm_background_command_cleanup(
                &self,
                command_id: &str,
                now_ms: i64,
            ) -> Result<bool> {
                let sql = concat!(
                    "UPDATE background_commands \
                     SET cleanup_state = 'confirmed', updated_at_ms = ",
                    $max_fn,
                    "(updated_at_ms + 1, $2) \
                     WHERE command_id = $1 AND cleanup_state <> 'confirmed'"
                );
                let res = sql::query(sql)
                    .bind(command_id)
                    .bind(now_ms)
                    .execute(&self.pool)
                    .await?;
                Ok(res.rows_affected() == 1)
            }

            pub(super) async fn background_command(
                &self,
                session_id: &str,
                command_id: &str,
            ) -> Result<Option<BackgroundCommandRecord>> {
                let sql = format!(
                    "SELECT {BG_COLS} FROM background_commands \
                     WHERE session_id = $1 AND command_id = $2"
                );
                sql::query_as::<_, BgRow>(&sql)
                    .bind(session_id)
                    .bind(command_id)
                    .fetch_optional(&self.pool)
                    .await?
                    .map(BgRow::decode)
                    .transpose()
            }

            pub(super) async fn background_command_by_id(
                &self,
                command_id: &str,
            ) -> Result<Option<BackgroundCommandRecord>> {
                let sql = format!(
                    "SELECT {BG_COLS} FROM background_commands WHERE command_id = $1"
                );
                sql::query_as::<_, BgRow>(&sql)
                    .bind(command_id)
                    .fetch_optional(&self.pool)
                    .await?
                    .map(BgRow::decode)
                    .transpose()
            }

            pub(super) async fn background_command_by_operation(
                &self,
                session_id: &str,
                operation_id: &str,
            ) -> Result<Option<BackgroundCommandRecord>> {
                let sql = format!(
                    "SELECT {BG_COLS} FROM background_commands \
                     WHERE session_id = $1 AND operation_id = $2"
                );
                sql::query_as::<_, BgRow>(&sql)
                    .bind(session_id)
                    .bind(operation_id)
                    .fetch_optional(&self.pool)
                    .await?
                    .map(BgRow::decode)
                    .transpose()
            }

            pub(super) async fn list_background_commands(
                &self,
                session_id: &str,
                state_filter: Option<BackgroundCommandState>,
                limit: i64,
            ) -> Result<Vec<BackgroundCommandRecord>> {
                let rows = if let Some(state) = state_filter {
                    let sql = format!(
                        "SELECT {BG_COLS} FROM background_commands \
                         WHERE session_id = $1 AND state = $2 \
                         ORDER BY created_at_ms DESC, command_id DESC LIMIT $3"
                    );
                    sql::query_as::<_, BgRow>(&sql)
                        .bind(session_id)
                        .bind(state.as_str())
                        .bind(limit)
                        .fetch_all(&self.pool)
                        .await?
                } else {
                    let sql = format!(
                        "SELECT {BG_COLS} FROM background_commands \
                         WHERE session_id = $1 \
                         ORDER BY created_at_ms DESC, command_id DESC LIMIT $2"
                    );
                    sql::query_as::<_, BgRow>(&sql)
                        .bind(session_id)
                        .bind(limit)
                        .fetch_all(&self.pool)
                        .await?
                };
                rows.into_iter().map(BgRow::decode).collect()
            }

            pub(super) async fn active_or_unconfirmed_background_commands_for_machine(
                &self,
                machine_id: &str,
            ) -> Result<Vec<BackgroundCommandRecord>> {
                let sql = format!(
                    "SELECT {BG_COLS} FROM background_commands \
                     WHERE target_machine_id = $1 \
                       AND (state IN ('starting', 'running', 'stopping') \
                            OR cleanup_state <> 'confirmed') \
                     ORDER BY created_at_ms ASC, command_id ASC"
                );
                sql::query_as::<_, BgRow>(&sql)
                    .bind(machine_id)
                    .fetch_all(&self.pool)
                    .await?
                    .into_iter()
                    .map(BgRow::decode)
                    .collect()
            }

            pub(super) async fn active_or_unconfirmed_background_commands_for_session(
                &self,
                session_id: &str,
            ) -> Result<Vec<BackgroundCommandRecord>> {
                let sql = format!(
                    "SELECT {BG_COLS} FROM background_commands \
                     WHERE session_id = $1 \
                       AND (state IN ('starting', 'running', 'stopping') \
                            OR cleanup_state <> 'confirmed') \
                     ORDER BY created_at_ms ASC, command_id ASC"
                );
                sql::query_as::<_, BgRow>(&sql)
                    .bind(session_id)
                    .fetch_all(&self.pool)
                    .await?
                    .into_iter()
                    .map(BgRow::decode)
                    .collect()
            }

            pub(super) async fn active_or_unconfirmed_background_commands_for_account(
                &self,
                account_id: &str,
            ) -> Result<Vec<BackgroundCommandRecord>> {
                let sql = format!(
                    "SELECT {BG_COLS} FROM background_commands \
                     WHERE provider_account_id = $1 \
                       AND (state IN ('starting', 'running', 'stopping') \
                            OR cleanup_state <> 'confirmed') \
                     ORDER BY created_at_ms ASC, command_id ASC"
                );
                sql::query_as::<_, BgRow>(&sql)
                    .bind(account_id)
                    .fetch_all(&self.pool)
                    .await?
                    .into_iter()
                    .map(BgRow::decode)
                    .collect()
            }

            pub(super) async fn active_or_unconfirmed_background_command_sessions(
                &self,
            ) -> Result<Vec<String>> {
                Ok(sql::query_scalar(
                    "SELECT DISTINCT session_id FROM background_commands \
                     WHERE state IN ('starting', 'running', 'stopping') \
                        OR cleanup_state <> 'confirmed'",
                )
                .fetch_all(&self.pool)
                .await?)
            }

            pub(super) async fn background_command_notice(
                &self,
                parent_session_id: &str,
                completion_id: &str,
            ) -> Result<Option<BackgroundCommandNoticeRecord>> {
                let sql = format!(
                    "SELECT {NOTICE_COLS} FROM background_command_notices \
                     WHERE parent_session_id = $1 AND completion_id = $2"
                );
                sql::query_as::<_, BgNoticeRow>(&sql)
                    .bind(parent_session_id)
                    .bind(completion_id)
                    .fetch_optional(&self.pool)
                    .await?
                    .map(BgNoticeRow::decode)
                    .transpose()
            }

            pub(super) async fn unsettled_background_command_notices_page(
                &self,
                after: Option<(i64, &str)>,
                limit: i64,
            ) -> Result<Vec<BackgroundCommandNoticeRecord>> {
                let rows = if let Some((after_ms, after_id)) = after {
                    let sql = format!(
                        "SELECT {NOTICE_COLS} FROM background_command_notices \
                         WHERE (state IN ('enqueued', 'accepted') \
                            OR (state = 'unknown' AND reason IN ('worker_stopped', 'turn_unconfirmed') AND echo_seq IS NOT NULL)) \
                           AND (created_at_ms > $1 OR (created_at_ms = $1 AND completion_id > $2)) \
                         ORDER BY created_at_ms ASC, completion_id ASC LIMIT $3"
                    );
                    sql::query_as::<_, BgNoticeRow>(&sql)
                        .bind(after_ms)
                        .bind(after_id)
                        .bind(limit)
                        .fetch_all(&self.pool)
                        .await?
                } else {
                    let sql = format!(
                        "SELECT {NOTICE_COLS} FROM background_command_notices \
                         WHERE (state IN ('enqueued', 'accepted') \
                            OR (state = 'unknown' AND reason IN ('worker_stopped', 'turn_unconfirmed') AND echo_seq IS NOT NULL)) \
                         ORDER BY created_at_ms ASC, completion_id ASC LIMIT $1"
                    );
                    sql::query_as::<_, BgNoticeRow>(&sql)
                        .bind(limit)
                        .fetch_all(&self.pool)
                        .await?
                };
                rows.into_iter().map(BgNoticeRow::decode).collect()
            }
        }
    };
}

bg_impl!(
    PostgresStorage,
    sqlx::Postgres,
    "BEGIN",
    "deleted_at",
    " FOR UPDATE",
    " FOR SHARE",
    "GREATEST"
);

bg_impl!(
    SqliteStorage,
    sqlx::Sqlite,
    "BEGIN IMMEDIATE",
    "deleted_at_ms",
    "",
    "",
    "MAX"
);

impl SqliteStorage {
    /// All commands by ID, and whether each has a notice.
    pub(in crate::store) async fn all_background_commands(
        &self,
    ) -> Result<Vec<(BackgroundCommandRecord, bool)>> {
        let told: Vec<String> =
            sql::query_scalar("SELECT command_id FROM background_command_notices")
                .fetch_all(&self.pool)
                .await?;
        let told: std::collections::HashSet<_> = told.into_iter().collect();
        let all = format!("SELECT {BG_COLS} FROM background_commands ORDER BY command_id");
        let rows = sql::query_as::<_, BgRow>(&all)
            .fetch_all(&self.pool)
            .await?;
        let rows = rows.into_iter().map(|row| {
            let record = row.decode()?;
            let told = told.contains(&record.command_id);
            Ok((record, told))
        });
        rows.collect()
    }
}
