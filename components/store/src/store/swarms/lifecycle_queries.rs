//! Task queue, `TurnEnd` settlement, member/swarm lifecycle transitions, stall
//! watermark, and reconciler inspection queries (PostgreSQL + SQLite parity).

use crate::store::observed_sql as sql;
use anyhow::Result;

use super::queries::{
    CURSOR_COLS, CursorRow, MEMBER_COLS, MemberRow, NOTICE_COLS, NoticeRow, SWARM_COLS, SwarmRow,
    TASK_COLS, TaskRow,
};
use super::types::{
    COORDINATOR_PARTICIPANT_ID, ClaimSwarmTaskOutcome, CompleteSwarmTaskOutcome, ERROR_MAX_BYTES,
    PLAN_JSON_MAX_BYTES, SWARM_TITLE_MAX_BYTES, SwarmMemberRecord, SwarmMemberState,
    SwarmMessageRecord, SwarmNoticeRecord, SwarmOperationLookup, SwarmOperationRecord,
    SwarmReadCursorRecord, SwarmRecord, SwarmState, SwarmTaskRecord, TASK_BODY_MAX_BYTES,
    TASK_SUMMARY_MAX_BYTES, TASK_TITLE_MAX_BYTES,
};
use crate::store::PostgresStorage;
use crate::store::background_commands::sanitize_store_text;
use crate::store::sqlite::SqliteStorage;

macro_rules! swarm_lifecycle_impl {
    (
        $backend:ty,
        $db:ty,
        $begin:literal,
        $for_update:literal,
        $max_fn:literal,
        $soft_delete_sql:literal,
        $skip_locked:literal
    ) => {
        impl $backend {
            /// Settle a Swarm worker's completed/stopped turn (`working -> waiting`
            /// CAS on `active_turn_seq`). Follows global lock order (`swarms` ->
            /// `swarm_members`). If the worker did not post to the board during
            /// this turn (`last_post_seq <= turn_start_post_seq`), appends a system
            /// board note on `member.assignment_channel` targeting ONLY
            /// `member.spawned_by_id` (falling back to `"coordinator"` if the
            /// spawner is no longer active).
            #[allow(clippy::too_many_lines)]
            pub(super) async fn settle_swarm_member_turn(
                &self,
                member_id: &str,
                expected_turn_seq: i64,
                reply_preview: Option<&str>,
                now_ms: i64,
            ) -> Result<Option<(SwarmMemberRecord, Option<SwarmMessageRecord>)>> {
                let pre_swarm_id: Option<String> = sql::query_scalar(
                    "SELECT swarm_id FROM swarm_members WHERE member_id = $1",
                )
                .bind(member_id)
                .fetch_optional(&self.pool)
                .await?;
                let Some(swarm_id) = pre_swarm_id else {
                    return Ok(None);
                };
                let mut tx = sql::labeled_begin(&self.pool, $begin, "swarms::settle_swarm_member_turn").await?;
                // Global lock order: lock swarms row BEFORE swarm_members.
                let sw_lock = format!(
                    "SELECT swarm_id FROM swarms WHERE swarm_id = $1{}",
                    $for_update
                );
                let _: Option<String> = sql::query_scalar(&sw_lock)
                    .bind(&swarm_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                let sel = format!(
                    "SELECT {MEMBER_COLS} FROM swarm_members WHERE member_id = $1{}",
                    $for_update
                );
                let Some(row) = sql::query_as::<_, MemberRow>(&sel)
                    .bind(member_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(None);
                };
                let member = row.decode()?;
                if member.state != SwarmMemberState::Working
                    || member.active_turn_seq != expected_turn_seq
                {
                    sql::rollback(tx).await?;
                    return Ok(None);
                }
                let upd = format!(
                    "UPDATE swarm_members \
                     SET state = 'waiting', updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE member_id = $1 AND state = 'working' AND active_turn_seq = $2 \
                     RETURNING {MEMBER_COLS}",
                    $max_fn
                );
                let settled = sql::query_as::<_, MemberRow>(&upd)
                    .bind(member_id)
                    .bind(expected_turn_seq)
                    .bind(now_ms)
                    .fetch_one(&mut *tx)
                    .await?
                    .decode()?;
                let mut silent_msg = None;
                if settled.last_post_seq <= settled.turn_start_post_seq {
                    // Target spawned_by_id directly by immutable participant_id;
                    // fall back to "coordinator" if that member is no longer active.
                    let target_pid = if settled.spawned_by_id == COORDINATOR_PARTICIPANT_ID {
                        COORDINATOR_PARTICIPANT_ID.to_owned()
                    } else {
                        let spawner_active: Option<i32> = sql::query_scalar(
                            "SELECT 1 FROM swarm_members \
                             WHERE swarm_id = $1 AND member_id = $2 \
                               AND state NOT IN ('stopping', 'failed', 'killed')",
                        )
                        .bind(&settled.swarm_id)
                        .bind(&settled.spawned_by_id)
                        .fetch_optional(&mut *tx)
                        .await?;
                        if spawner_active.is_some() {
                            settled.spawned_by_id.clone()
                        } else {
                            COORDINATOR_PARTICIPANT_ID.to_owned()
                        }
                    };
                    let preview = reply_preview
                        .map(|p| sanitize_store_text(p.trim(), 512))
                        .filter(|p| !p.is_empty());
                    let body = match preview {
                        Some(p) => format!(
                            "@{} finished turn {} without posting to the board. Last reply preview: {}",
                            settled.name, settled.active_turn_seq, p
                        ),
                        None => format!(
                            "@{} finished turn {} without posting to the board.",
                            settled.name, settled.active_turn_seq
                        ),
                    };
                    let mention_label = if target_pid == COORDINATOR_PARTICIPANT_ID {
                        COORDINATOR_PARTICIPANT_ID.to_owned()
                    } else {
                        settled.spawned_by_name.clone()
                    };
                    let note_channel = if settled.assignment_channel.is_empty() {
                        "main"
                    } else {
                        settled.assignment_channel.as_str()
                    };
                    let msg = Self::append_system_message_tx(
                        &mut tx,
                        &settled.swarm_id,
                        note_channel,
                        &body,
                        &[target_pid],
                        &[mention_label],
                        now_ms,
                    )
                    .await?;
                    silent_msg = Some(msg);
                }
                sql::commit(tx).await?;
                Ok(Some((settled, silent_msg)))
            }

            pub(super) async fn revert_swarm_member_working_to_waiting(
                &self,
                member_id: &str,
                now_ms: i64,
            ) -> Result<bool> {
                let sql = format!(
                    "UPDATE swarm_members \
                     SET state = 'waiting', updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE member_id = $1 AND state = 'working'",
                    $max_fn
                );
                let res = sql::query(&sql)
                    .bind(member_id)
                    .bind(now_ms)
                    .execute(&self.pool)
                    .await?;
                Ok(res.rows_affected() == 1)
            }

            pub(super) async fn set_swarm_write_fence(
                &self,
                coordinator_session_id: &str,
                fenced: bool,
                now_ms: i64,
            ) -> Result<Option<SwarmRecord>> {
                let sql = format!(
                    "UPDATE swarms \
                     SET write_fence = $2, updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE coordinator_session_id = $1 AND state = 'active' \
                     RETURNING {SWARM_COLS}",
                    $max_fn
                );
                let row = sql::query_as::<_, SwarmRow>(&sql)
                    .bind(coordinator_session_id)
                    .bind(fenced)
                    .bind(now_ms)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(SwarmRow::decode).transpose()
            }

            pub(super) async fn set_swarm_member_held(
                &self,
                swarm_id: &str,
                member_id: &str,
                held: bool,
                now_ms: i64,
            ) -> Result<Option<SwarmMemberRecord>> {
                let sql = format!(
                    "UPDATE swarm_members \
                     SET held = $3, updated_at_ms = {}(updated_at_ms + 1, $4) \
                     WHERE swarm_id = $1 AND member_id = $2 \
                       AND state NOT IN ('stopping', 'failed', 'killed') \
                     RETURNING {MEMBER_COLS}",
                    $max_fn
                );
                let row = sql::query_as::<_, MemberRow>(&sql)
                    .bind(swarm_id)
                    .bind(member_id)
                    .bind(held)
                    .bind(now_ms)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(MemberRow::decode).transpose()
            }

            pub(super) async fn set_swarm_title(
                &self,
                swarm_id: &str,
                title: &str,
                now_ms: i64,
            ) -> Result<Option<SwarmRecord>> {
                let safe = sanitize_store_text(title, SWARM_TITLE_MAX_BYTES);
                let sql = format!(
                    "UPDATE swarms \
                     SET title = $2, updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE swarm_id = $1 AND state = 'active' \
                     RETURNING {SWARM_COLS}",
                    $max_fn
                );
                let row = sql::query_as::<_, SwarmRow>(&sql)
                    .bind(swarm_id)
                    .bind(&safe)
                    .bind(now_ms)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(SwarmRow::decode).transpose()
            }

            pub(super) async fn set_swarm_plan(
                &self,
                swarm_id: &str,
                plan_json: &str,
                tasks_to_upsert: &[(String, String, String, String)],
                now_ms: i64,
            ) -> Result<Option<SwarmRecord>> {
                let safe_plan = sanitize_store_text(plan_json, PLAN_JSON_MAX_BYTES);
                let mut tx = sql::labeled_begin(&self.pool, $begin, "swarms::set_swarm_plan").await?;
                let sql = format!(
                    "UPDATE swarms \
                     SET plan_json = $2, last_activity_at_ms = {}(last_activity_at_ms, $3), \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE swarm_id = $1 AND state = 'active' \
                     RETURNING {SWARM_COLS}",
                    $max_fn, $max_fn
                );
                let Some(sw_row) = sql::query_as::<_, SwarmRow>(&sql)
                    .bind(swarm_id)
                    .bind(&safe_plan)
                    .bind(now_ms)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(None);
                };
                for (task_id, channel, title, body) in tasks_to_upsert {
                    let safe_title = sanitize_store_text(title, TASK_TITLE_MAX_BYTES);
                    let safe_body = sanitize_store_text(body, TASK_BODY_MAX_BYTES);
                    let up = format!(
                        "INSERT INTO swarm_tasks \
                         (swarm_id, task_id, channel, title, body, status, created_at_ms, updated_at_ms) \
                         VALUES ($1, $2, $3, $4, $5, 'pending', $6, $6) \
                         ON CONFLICT (swarm_id, task_id) DO UPDATE SET \
                          title = excluded.title, body = excluded.body, \
                          updated_at_ms = {}(swarm_tasks.updated_at_ms + 1, excluded.updated_at_ms) \
                         WHERE swarm_tasks.status = 'pending'",
                        $max_fn
                    );
                    sql::query(&up)
                        .bind(swarm_id)
                        .bind(task_id)
                        .bind(channel)
                        .bind(&safe_title)
                        .bind(&safe_body)
                        .bind(now_ms)
                        .execute(&mut *tx)
                        .await?;
                }
                sql::commit(tx).await?;
                Ok(Some(sw_row.decode()?))
            }

            pub(super) async fn update_swarm_member_model(
                &self,
                swarm_id: &str,
                member_id: &str,
                model: &str,
                require_waiting: bool,
                now_ms: i64,
            ) -> Result<Option<SwarmMemberRecord>> {
                let sql = if require_waiting {
                    format!(
                        "UPDATE swarm_members \
                         SET model = $3, updated_at_ms = {}(updated_at_ms + 1, $4) \
                         WHERE swarm_id = $1 AND member_id = $2 AND state = 'waiting' \
                         RETURNING {MEMBER_COLS}",
                        $max_fn
                    )
                } else {
                    format!(
                        "UPDATE swarm_members \
                         SET model = $3, updated_at_ms = {}(updated_at_ms + 1, $4) \
                         WHERE swarm_id = $1 AND member_id = $2 \
                           AND state NOT IN ('stopping', 'failed', 'killed') \
                         RETURNING {MEMBER_COLS}",
                        $max_fn
                    )
                };
                let row = sql::query_as::<_, MemberRow>(&sql)
                    .bind(swarm_id)
                    .bind(member_id)
                    .bind(model)
                    .bind(now_ms)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(MemberRow::decode).transpose()
            }

            async fn check_swarm_op_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                caller_session_id: &str,
                operation_id: &str,
                action: &str,
                args_hash: &str,
            ) -> Result<SwarmOperationLookup> {
                #[derive(sqlx::FromRow)]
                struct OpRow {
                    action: String,
                    args_hash: String,
                    resolved_target_id: Option<String>,
                    result_json: String,
                    created_at_ms: i64,
                }
                let sql = format!(
                    "SELECT action, args_hash, resolved_target_id, result_json, created_at_ms \
                     FROM swarm_operations \
                     WHERE caller_session_id = $1 AND operation_id = $2{}",
                    $for_update
                );
                let row: Option<OpRow> = sql::query_as(&sql)
                    .bind(caller_session_id)
                    .bind(operation_id)
                    .fetch_optional(&mut **tx)
                    .await?;
                let Some(row) = row else {
                    return Ok(SwarmOperationLookup::Missing);
                };
                if row.action != action || row.args_hash != args_hash {
                    return Ok(SwarmOperationLookup::Conflict);
                }
                Ok(SwarmOperationLookup::Found(SwarmOperationRecord {
                    caller_session_id: caller_session_id.to_owned(),
                    operation_id: operation_id.to_owned(),
                    action: row.action,
                    args_hash: row.args_hash,
                    resolved_target_id: row.resolved_target_id,
                    result_json: row.result_json,
                    created_at_ms: row.created_at_ms,
                }))
            }

            #[allow(clippy::too_many_arguments)]
            async fn insert_swarm_op_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                caller_session_id: &str,
                operation_id: &str,
                action: &str,
                args_hash: &str,
                resolved_target_id: Option<&str>,
                result_json: &str,
                now_ms: i64,
            ) -> Result<()> {
                sql::query(
                    "INSERT INTO swarm_operations \
                     (caller_session_id, operation_id, action, args_hash, resolved_target_id, result_json, created_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7)",
                )
                .bind(caller_session_id)
                .bind(operation_id)
                .bind(action)
                .bind(args_hash)
                .bind(resolved_target_id)
                .bind(result_json)
                .bind(now_ms)
                .execute(&mut **tx)
                .await?;
                Ok(())
            }

            #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
            pub(super) async fn claim_next_swarm_task(
                &self,
                swarm_id: &str,
                member_id: &str,
                member_name: &str,
                visible_channels: &[String],
                channel_filter: Option<&str>,
                op: Option<(&str, &str, &str)>,
                now_ms: i64,
            ) -> Result<ClaimSwarmTaskOutcome> {
                if let Some(ch) = channel_filter
                    && !visible_channels.is_empty()
                    && !visible_channels.iter().any(|v| v == ch)
                {
                    return Ok(ClaimSwarmTaskOutcome::NoTask);
                }
                let mut tx = sql::labeled_begin(&self.pool, $begin, "swarms::claim_next_swarm_task").await?;
                let sw_sql = format!(
                    "SELECT {SWARM_COLS} FROM swarms WHERE swarm_id = $1{}",
                    $for_update
                );
                let Some(sw_row) = sql::query_as::<_, SwarmRow>(&sw_sql)
                    .bind(swarm_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(ClaimSwarmTaskOutcome::NoTask);
                };
                if sw_row.decode()?.state != SwarmState::Active {
                    sql::rollback(tx).await?;
                    return Ok(ClaimSwarmTaskOutcome::NoTask);
                }
                if let Some((caller_sid, op_id, args_hash)) = op {
                    match Self::check_swarm_op_tx(
                        &mut tx,
                        caller_sid,
                        op_id,
                        "swarm.claim",
                        args_hash,
                    )
                    .await?
                    {
                        SwarmOperationLookup::Conflict => {
                            sql::rollback(tx).await?;
                            return Ok(ClaimSwarmTaskOutcome::Conflict);
                        }
                        SwarmOperationLookup::Found(rec) => {
                            let val: serde_json::Value = serde_json::from_str(&rec.result_json)
                                .unwrap_or_else(|_| serde_json::json!({}));
                            let task: Option<SwarmTaskRecord> =
                                serde_json::from_value(val["task"].clone()).ok().flatten();
                            sql::commit(tx).await?;
                            return Ok(ClaimSwarmTaskOutcome::Replayed(task));
                        }
                        SwarmOperationLookup::Missing => {}
                    }
                }
                if member_id != COORDINATOR_PARTICIPANT_ID {
                    let m_sql = format!(
                        "SELECT {MEMBER_COLS} FROM swarm_members \
                         WHERE swarm_id = $1 AND member_id = $2{}",
                        $for_update
                    );
                    let Some(m_row) = sql::query_as::<_, MemberRow>(&m_sql)
                        .bind(swarm_id)
                        .bind(member_id)
                        .fetch_optional(&mut *tx)
                        .await?
                    else {
                        sql::rollback(tx).await?;
                        return Ok(ClaimSwarmTaskOutcome::NoTask);
                    };
                    let member = m_row.decode()?;
                    if member.state.is_terminal_or_stopping() || member.held {
                        sql::rollback(tx).await?;
                        return Ok(ClaimSwarmTaskOutcome::NoTask);
                    }
                }
                let mut qb = sqlx::QueryBuilder::<$db>::new(
                    "SELECT task_id FROM swarm_tasks WHERE swarm_id = ",
                );
                qb.push_bind(swarm_id).push(" AND status = 'pending'");
                if let Some(ch) = channel_filter {
                    qb.push(" AND channel = ").push_bind(ch);
                } else if !visible_channels.is_empty() {
                    qb.push(" AND channel IN (");
                    let mut sep = qb.separated(", ");
                    for ch in visible_channels {
                        sep.push_bind(ch.as_str());
                    }
                    sep.push_unseparated(")");
                }
                qb.push(" ORDER BY created_at_ms ASC, task_id ASC LIMIT 1")
                    .push($skip_locked);
                let next_task_id: Option<String> = sql::wrap(qb.build_query_scalar::<String>())
                    .fetch_optional(&mut *tx)
                    .await?;
                let claimed = if let Some(task_id) = next_task_id {
                    let upd = format!(
                        "UPDATE swarm_tasks \
                         SET status = 'in_progress', claimed_by_id = $3, claimed_by_name = $4, \
                             updated_at_ms = {}(updated_at_ms + 1, $5) \
                         WHERE swarm_id = $1 AND task_id = $2 AND status = 'pending' \
                         RETURNING {TASK_COLS}",
                        $max_fn
                    );
                    sql::query_as::<_, TaskRow>(&upd)
                        .bind(swarm_id)
                        .bind(&task_id)
                        .bind(member_id)
                        .bind(member_name)
                        .bind(now_ms)
                        .fetch_optional(&mut *tx)
                        .await?
                        .map(TaskRow::decode)
                        .transpose()?
                } else {
                    None
                };
                if let Some((caller_sid, op_id, args_hash)) = op {
                    let result_json = serde_json::to_string(&serde_json::json!({
                        "task": &claimed,
                    }))?;
                    Self::insert_swarm_op_tx(
                        &mut tx,
                        caller_sid,
                        op_id,
                        "swarm.claim",
                        args_hash,
                        claimed.as_ref().map(|t| t.task_id.as_str()),
                        &result_json,
                        now_ms,
                    )
                    .await?;
                }
                sql::commit(tx).await?;
                Ok(match claimed {
                    Some(task) => ClaimSwarmTaskOutcome::Claimed(task),
                    None => ClaimSwarmTaskOutcome::NoTask,
                })
            }

            #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
            pub(super) async fn complete_swarm_task(
                &self,
                swarm_id: &str,
                task_id: &str,
                actor_participant_id: &str,
                actor_name: &str,
                summary: &str,
                op: Option<(&str, &str, &str)>,
                now_ms: i64,
            ) -> Result<CompleteSwarmTaskOutcome> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "swarms::complete_swarm_task").await?;
                // Global lock order: lock swarms row BEFORE swarm_tasks.
                let sw_sql = format!(
                    "SELECT {SWARM_COLS} FROM swarms WHERE swarm_id = $1{}",
                    $for_update
                );
                let Some(sw_row) = sql::query_as::<_, SwarmRow>(&sw_sql)
                    .bind(swarm_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(CompleteSwarmTaskOutcome::NotCompletable);
                };
                if sw_row.decode()?.state != SwarmState::Active {
                    sql::rollback(tx).await?;
                    return Ok(CompleteSwarmTaskOutcome::NotCompletable);
                }
                if let Some((caller_sid, op_id, args_hash)) = op {
                    match Self::check_swarm_op_tx(
                        &mut tx,
                        caller_sid,
                        op_id,
                        "swarm.complete_task",
                        args_hash,
                    )
                    .await?
                    {
                        SwarmOperationLookup::Conflict => {
                            sql::rollback(tx).await?;
                            return Ok(CompleteSwarmTaskOutcome::Conflict);
                        }
                        SwarmOperationLookup::Found(rec) => {
                            let val: serde_json::Value = serde_json::from_str(&rec.result_json)
                                .unwrap_or_else(|_| serde_json::json!({}));
                            if let (Ok(task), Ok(message)) = (
                                serde_json::from_value::<SwarmTaskRecord>(val["task"].clone()),
                                serde_json::from_value::<SwarmMessageRecord>(
                                    val["message"].clone(),
                                ),
                            ) {
                                sql::commit(tx).await?;
                                return Ok(CompleteSwarmTaskOutcome::Replayed { task, message });
                            }
                            sql::rollback(tx).await?;
                            return Ok(CompleteSwarmTaskOutcome::NotCompletable);
                        }
                        SwarmOperationLookup::Missing => {}
                    }
                }
                let safe_summary = sanitize_store_text(summary, TASK_SUMMARY_MAX_BYTES);
                let is_coord = actor_participant_id == COORDINATOR_PARTICIPANT_ID;
                let sql = format!(
                    "UPDATE swarm_tasks \
                     SET status = 'completed', result_summary = $4, \
                         updated_at_ms = {}(updated_at_ms + 1, $5) \
                     WHERE swarm_id = $1 AND task_id = $2 \
                       AND status IN ('pending', 'in_progress') \
                       AND ($3 OR claimed_by_id = $6) \
                     RETURNING {TASK_COLS}",
                    $max_fn
                );
                let Some(row) = sql::query_as::<_, TaskRow>(&sql)
                    .bind(swarm_id)
                    .bind(task_id)
                    .bind(is_coord)
                    .bind(&safe_summary)
                    .bind(now_ms)
                    .bind(actor_participant_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(CompleteSwarmTaskOutcome::NotCompletable);
                };
                let task = row.decode()?;
                let body = format!(
                    "Task `{}` ({}) completed by @{}: {}",
                    task.task_id, task.title, actor_name, safe_summary
                );
                let message = Self::append_system_message_tx(
                    &mut tx,
                    swarm_id,
                    &task.channel,
                    &body,
                    &[COORDINATOR_PARTICIPANT_ID.to_owned()],
                    &[COORDINATOR_PARTICIPANT_ID.to_owned()],
                    now_ms,
                )
                .await?;
                if let Some((caller_sid, op_id, args_hash)) = op {
                    let result_json = serde_json::to_string(&serde_json::json!({
                        "task": &task,
                        "message": &message,
                    }))?;
                    Self::insert_swarm_op_tx(
                        &mut tx,
                        caller_sid,
                        op_id,
                        "swarm.complete_task",
                        args_hash,
                        Some(task.task_id.as_str()),
                        &result_json,
                        now_ms,
                    )
                    .await?;
                }
                sql::commit(tx).await?;
                Ok(CompleteSwarmTaskOutcome::Completed { task, message })
            }

            /// Mark one member `stopping` (destructive teardown) and requeue any
            /// `in_progress` tasks claimed by `member_id`.
            pub(super) async fn mark_swarm_member_stopping(
                &self,
                swarm_id: &str,
                member_id: &str,
                error: Option<&str>,
                now_ms: i64,
            ) -> Result<Option<SwarmMemberRecord>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "swarms::mark_swarm_member_stopping").await?;
                let sw_lock = format!(
                    "SELECT swarm_id FROM swarms WHERE swarm_id = $1{}",
                    $for_update
                );
                let _: Option<String> = sql::query_scalar(&sw_lock)
                    .bind(swarm_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                let safe_err = error.map(|e| sanitize_store_text(e, ERROR_MAX_BYTES));
                let sql = format!(
                    "UPDATE swarm_members \
                     SET state = 'stopping', last_error = COALESCE($3, last_error), \
                         updated_at_ms = {}(updated_at_ms + 1, $4) \
                     WHERE swarm_id = $1 AND member_id = $2 \
                       AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed') \
                     RETURNING {MEMBER_COLS}",
                    $max_fn
                );
                let Some(row) = sql::query_as::<_, MemberRow>(&sql)
                    .bind(swarm_id)
                    .bind(member_id)
                    .bind(safe_err.as_deref())
                    .bind(now_ms)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(None);
                };
                let member = row.decode()?;
                Self::requeue_claimed_tasks_tx(&mut tx, swarm_id, member_id, &member.name, now_ms)
                    .await?;
                sql::commit(tx).await?;
                Ok(Some(member))
            }

            pub(super) async fn confirm_swarm_member_killed(
                &self,
                member_id: &str,
                now_ms: i64,
            ) -> Result<Option<SwarmMemberRecord>> {
                let pre_swarm_id: Option<String> = sql::query_scalar(
                    "SELECT swarm_id FROM swarm_members WHERE member_id = $1",
                )
                .bind(member_id)
                .fetch_optional(&self.pool)
                .await?;
                let Some(swarm_id) = pre_swarm_id else {
                    return Ok(None);
                };
                let mut tx = sql::labeled_begin(&self.pool, $begin, "swarms::confirm_swarm_member_killed").await?;
                let sw_lock = format!(
                    "SELECT swarm_id FROM swarms WHERE swarm_id = $1{}",
                    $for_update
                );
                let _: Option<String> = sql::query_scalar(&sw_lock)
                    .bind(&swarm_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                let sql = format!(
                    "UPDATE swarm_members \
                     SET state = 'killed', cleanup_state = 'confirmed', \
                         killed_at_ms = COALESCE(killed_at_ms, $2), \
                         updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE member_id = $1 \
                     RETURNING {MEMBER_COLS}",
                    $max_fn
                );
                let Some(row) = sql::query_as::<_, MemberRow>(&sql)
                    .bind(member_id)
                    .bind(now_ms)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(None);
                };
                let member = row.decode()?;
                Self::requeue_claimed_tasks_tx(
                    &mut tx,
                    &member.swarm_id,
                    &member.member_id,
                    &member.name,
                    now_ms,
                )
                .await?;
                sql::commit(tx).await?;
                Ok(Some(member))
            }

            pub(super) async fn confirm_swarm_member_failed(
                &self,
                member_id: &str,
                error: &str,
                now_ms: i64,
            ) -> Result<Option<SwarmMemberRecord>> {
                let pre_swarm_id: Option<String> = sql::query_scalar(
                    "SELECT swarm_id FROM swarm_members WHERE member_id = $1",
                )
                .bind(member_id)
                .fetch_optional(&self.pool)
                .await?;
                let Some(swarm_id) = pre_swarm_id else {
                    return Ok(None);
                };
                let mut tx = sql::labeled_begin(&self.pool, $begin, "swarms::confirm_swarm_member_failed").await?;
                let sw_lock = format!(
                    "SELECT swarm_id FROM swarms WHERE swarm_id = $1{}",
                    $for_update
                );
                let _: Option<String> = sql::query_scalar(&sw_lock)
                    .bind(&swarm_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                let safe_err = sanitize_store_text(error, ERROR_MAX_BYTES);
                let sql = format!(
                    "UPDATE swarm_members \
                     SET state = 'failed', cleanup_state = 'confirmed', \
                         last_error = $2, killed_at_ms = COALESCE(killed_at_ms, $3), \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE member_id = $1 \
                     RETURNING {MEMBER_COLS}",
                    $max_fn
                );
                let Some(row) = sql::query_as::<_, MemberRow>(&sql)
                    .bind(member_id)
                    .bind(&safe_err)
                    .bind(now_ms)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(None);
                };
                let member = row.decode()?;
                Self::requeue_claimed_tasks_tx(
                    &mut tx,
                    &member.swarm_id,
                    &member.member_id,
                    &member.name,
                    now_ms,
                )
                .await?;
                sql::commit(tx).await?;
                Ok(Some(member))
            }

            pub(super) async fn mark_swarm_closing(
                &self,
                swarm_id: &str,
                now_ms: i64,
            ) -> Result<Option<SwarmRecord>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "swarms::mark_swarm_closing").await?;
                let sw_sql = format!(
                    "UPDATE swarms \
                     SET state = 'closing', updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE swarm_id = $1 AND state <> 'closed' \
                     RETURNING {SWARM_COLS}",
                    $max_fn
                );
                let Some(sw_row) = sql::query_as::<_, SwarmRow>(&sw_sql)
                    .bind(swarm_id)
                    .bind(now_ms)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(None);
                };
                let m_sql = format!(
                    "UPDATE swarm_members \
                     SET state = 'stopping', updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE swarm_id = $1 \
                       AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
                    $max_fn
                );
                sql::query(&m_sql)
                    .bind(swarm_id)
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?;
                let n_sql = format!(
                    "UPDATE swarm_notices \
                     SET state = 'consumed', reason = 'swarm_closed', \
                         updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE swarm_id = $1 AND state = 'enqueued' AND dispatch_started_at_ms IS NULL",
                    $max_fn
                );
                sql::query(&n_sql)
                    .bind(swarm_id)
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?;
                let t_sql = format!(
                    "UPDATE swarm_tasks \
                     SET status = 'cancelled', updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE swarm_id = $1 AND status IN ('pending', 'in_progress')",
                    $max_fn
                );
                sql::query(&t_sql)
                    .bind(swarm_id)
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?;
                sql::commit(tx).await?;
                Ok(Some(sw_row.decode()?))
            }

            pub(super) async fn mark_swarm_closing_for_coordinator(
                &self,
                coordinator_session_id: &str,
                now_ms: i64,
            ) -> Result<Option<SwarmRecord>> {
                let active: Option<String> = sql::query_scalar(
                    "SELECT swarm_id FROM swarms \
                     WHERE coordinator_session_id = $1 AND state <> 'closed'",
                )
                .bind(coordinator_session_id)
                .fetch_optional(&self.pool)
                .await?;
                let Some(swarm_id) = active else {
                    return Ok(None);
                };
                self.mark_swarm_closing(&swarm_id, now_ms).await
            }

            /// Transition a `closing` swarm to `closed` once all its members have
            /// reached `state IN ('killed', 'failed') AND cleanup_state = 'confirmed'`.
            pub(super) async fn try_mark_swarm_closed(
                &self,
                swarm_id: &str,
                now_ms: i64,
            ) -> Result<bool> {
                let sql = format!(
                    "UPDATE swarms \
                     SET state = 'closed', closed_at_ms = COALESCE(closed_at_ms, $2), \
                         updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE swarm_id = $1 AND state = 'closing' \
                       AND NOT EXISTS ( \
                           SELECT 1 FROM swarm_members \
                           WHERE swarm_id = $1 \
                             AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed') \
                       )",
                    $max_fn
                );
                let res = sql::query(&sql)
                    .bind(swarm_id)
                    .bind(now_ms)
                    .execute(&self.pool)
                    .await?;
                Ok(res.rows_affected() == 1)
            }

            /// Atomically bump `swarms.last_stall_notified_seq` (only when `< latest_seq`)
            /// and post a `[Swarm Stall]` system board message targeting `"coordinator"`.
            pub(super) async fn try_record_stall_and_post(
                &self,
                swarm_id: &str,
                expected_latest_seq: i64,
                body: &str,
                now_ms: i64,
            ) -> Result<Option<SwarmMessageRecord>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "swarms::try_record_stall_and_post").await?;
                let upd = format!(
                    "UPDATE swarms \
                     SET last_stall_notified_seq = $2, \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE swarm_id = $1 AND state = 'active' \
                       AND next_message_seq = $2 \
                       AND last_stall_notified_seq < $2 \
                       AND NOT EXISTS ( \
                           SELECT 1 FROM swarm_members \
                           WHERE swarm_id = $1 AND state IN ('starting', 'working') \
                       )",
                    $max_fn
                );
                let res = sql::query(&upd)
                    .bind(swarm_id)
                    .bind(expected_latest_seq)
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?;
                if res.rows_affected() != 1 {
                    sql::rollback(tx).await?;
                    return Ok(None);
                }
                let msg = Self::append_system_message_tx(
                    &mut tx,
                    swarm_id,
                    "main",
                    body,
                    &[COORDINATOR_PARTICIPANT_ID.to_owned()],
                    &[COORDINATOR_PARTICIPANT_ID.to_owned()],
                    now_ms,
                )
                .await?;
                // Also advance last_stall_notified_seq to cover the stall message itself
                // so the stall message never re-triggers another stall notification!
                sql::query(
                    "UPDATE swarms SET last_stall_notified_seq = $2 WHERE swarm_id = $1",
                )
                .bind(swarm_id)
                .bind(msg.seq)
                .execute(&mut *tx)
                .await?;
                sql::commit(tx).await?;
                Ok(Some(msg))
            }

            pub(super) async fn soft_delete_swarm_member_session(
                &self,
                session_id: &str,
                now_ms: i64,
            ) -> Result<()> {
                sql::query($soft_delete_sql)
                    .bind(session_id)
                    .bind(now_ms)
                    .execute(&self.pool)
                    .await?;
                Ok(())
            }

            pub(super) async fn list_swarm_members(
                &self,
                swarm_id: &str,
            ) -> Result<Vec<SwarmMemberRecord>> {
                let sql = format!(
                    "SELECT {MEMBER_COLS} FROM swarm_members \
                     WHERE swarm_id = $1 ORDER BY created_at_ms ASC, member_id ASC"
                );
                sql::query_as::<_, MemberRow>(&sql)
                    .bind(swarm_id)
                    .fetch_all(&self.pool)
                    .await?
                    .into_iter()
                    .map(MemberRow::decode)
                    .collect()
            }

            pub(super) async fn swarm_member_by_id(
                &self,
                member_id: &str,
            ) -> Result<Option<SwarmMemberRecord>> {
                let sql = format!("SELECT {MEMBER_COLS} FROM swarm_members WHERE member_id = $1");
                sql::query_as::<_, MemberRow>(&sql)
                    .bind(member_id)
                    .fetch_optional(&self.pool)
                    .await?
                    .map(MemberRow::decode)
                    .transpose()
            }

            pub(super) async fn swarm_member_by_session_id(
                &self,
                session_id: &str,
            ) -> Result<Option<SwarmMemberRecord>> {
                let sql = format!("SELECT {MEMBER_COLS} FROM swarm_members WHERE session_id = $1");
                sql::query_as::<_, MemberRow>(&sql)
                    .bind(session_id)
                    .fetch_optional(&self.pool)
                    .await?
                    .map(MemberRow::decode)
                    .transpose()
            }

            pub(super) async fn swarm_member_by_active_name(
                &self,
                swarm_id: &str,
                name: &str,
            ) -> Result<Option<SwarmMemberRecord>> {
                let sql = format!(
                    "SELECT {MEMBER_COLS} FROM swarm_members \
                     WHERE swarm_id = $1 AND name = $2 \
                       AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')"
                );
                sql::query_as::<_, MemberRow>(&sql)
                    .bind(swarm_id)
                    .bind(name)
                    .fetch_optional(&self.pool)
                    .await?
                    .map(MemberRow::decode)
                    .transpose()
            }

            pub(super) async fn list_swarm_tasks(
                &self,
                swarm_id: &str,
            ) -> Result<Vec<SwarmTaskRecord>> {
                let sql = format!(
                    "SELECT {TASK_COLS} FROM swarm_tasks \
                     WHERE swarm_id = $1 ORDER BY created_at_ms ASC, task_id ASC"
                );
                sql::query_as::<_, TaskRow>(&sql)
                    .bind(swarm_id)
                    .fetch_all(&self.pool)
                    .await?
                    .into_iter()
                    .map(TaskRow::decode)
                    .collect()
            }

            pub(super) async fn list_swarm_cursors(
                &self,
                swarm_id: &str,
                participant_id: Option<&str>,
            ) -> Result<Vec<SwarmReadCursorRecord>> {
                let rows: Vec<CursorRow> = if let Some(pid) = participant_id {
                    sql::query_as(&format!(
                        "SELECT {CURSOR_COLS} FROM swarm_read_cursors \
                         WHERE swarm_id = $1 AND participant_id = $2 ORDER BY channel ASC"
                    ))
                    .bind(swarm_id)
                    .bind(pid)
                    .fetch_all(&self.pool)
                    .await?
                } else {
                    sql::query_as(&format!(
                        "SELECT {CURSOR_COLS} FROM swarm_read_cursors \
                         WHERE swarm_id = $1 ORDER BY participant_id ASC, channel ASC"
                    ))
                    .bind(swarm_id)
                    .fetch_all(&self.pool)
                    .await?
                };
                Ok(rows.into_iter().map(CursorRow::decode).collect())
            }

            pub(super) async fn swarm_notice(
                &self,
                parent_session_id: &str,
                completion_id: &str,
            ) -> Result<Option<SwarmNoticeRecord>> {
                let sql = format!(
                    "SELECT {NOTICE_COLS} FROM swarm_notices \
                     WHERE parent_session_id = $1 AND completion_id = $2"
                );
                sql::query_as::<_, NoticeRow>(&sql)
                    .bind(parent_session_id)
                    .bind(completion_id)
                    .fetch_optional(&self.pool)
                    .await?
                    .map(NoticeRow::decode)
                    .transpose()
            }

            pub(super) async fn active_swarm_notice_for_participant(
                &self,
                swarm_id: &str,
                participant_id: &str,
            ) -> Result<Option<SwarmNoticeRecord>> {
                let sql = format!(
                    "SELECT {NOTICE_COLS} FROM swarm_notices \
                     WHERE swarm_id = $1 AND target_participant_id = $2 \
                       AND (state IN ('enqueued', 'accepted') \
                            OR (state = 'unknown' AND reason IN ('worker_stopped', 'turn_unconfirmed', 'dispatch_unconfirmed'))) \
                     ORDER BY created_at_ms DESC LIMIT 1"
                );
                sql::query_as::<_, NoticeRow>(&sql)
                    .bind(swarm_id)
                    .bind(participant_id)
                    .fetch_optional(&self.pool)
                    .await?
                    .map(NoticeRow::decode)
                    .transpose()
            }

            pub(super) async fn unsettled_swarm_notices_page(
                &self,
                after: Option<(i64, &str)>,
                limit: i64,
            ) -> Result<Vec<SwarmNoticeRecord>> {
                let rows = if let Some((ts, cid)) = after {
                    let sql = format!(
                        "SELECT {NOTICE_COLS} FROM swarm_notices \
                         WHERE (state IN ('enqueued', 'accepted') \
                             OR (state = 'unknown' AND reason IN ('worker_stopped', 'turn_unconfirmed') AND echo_seq IS NOT NULL) \
                             OR (state = 'unknown' AND reason = 'dispatch_unconfirmed')) \
                           AND (created_at_ms > $1 OR (created_at_ms = $1 AND completion_id > $2)) \
                         ORDER BY created_at_ms ASC, completion_id ASC LIMIT $3"
                    );
                    sql::query_as::<_, NoticeRow>(&sql)
                        .bind(ts)
                        .bind(cid)
                        .bind(limit)
                        .fetch_all(&self.pool)
                        .await?
                } else {
                    let sql = format!(
                        "SELECT {NOTICE_COLS} FROM swarm_notices \
                         WHERE state IN ('enqueued', 'accepted') \
                            OR (state = 'unknown' AND reason IN ('worker_stopped', 'turn_unconfirmed') AND echo_seq IS NOT NULL) \
                            OR (state = 'unknown' AND reason = 'dispatch_unconfirmed') \
                         ORDER BY created_at_ms ASC, completion_id ASC LIMIT $1"
                    );
                    sql::query_as::<_, NoticeRow>(&sql)
                        .bind(limit)
                        .fetch_all(&self.pool)
                        .await?
                };
                rows.into_iter().map(NoticeRow::decode).collect()
            }

            pub(super) async fn non_terminal_or_unconfirmed_swarm_members(
                &self,
            ) -> Result<Vec<SwarmMemberRecord>> {
                let sql = format!(
                    "SELECT {MEMBER_COLS} FROM swarm_members \
                     WHERE NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed') \
                     ORDER BY updated_at_ms ASC"
                );
                sql::query_as::<_, MemberRow>(&sql)
                    .fetch_all(&self.pool)
                    .await?
                    .into_iter()
                    .map(MemberRow::decode)
                    .collect()
            }

            pub(super) async fn active_or_unconfirmed_swarm_members_for_account(
                &self,
                provider_account_id: &str,
            ) -> Result<Vec<SwarmMemberRecord>> {
                let sql = format!(
                    "SELECT {MEMBER_COLS} FROM swarm_members \
                     WHERE provider_account_id = $1 \
                       AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed') \
                     ORDER BY updated_at_ms ASC"
                );
                sql::query_as::<_, MemberRow>(&sql)
                    .bind(provider_account_id)
                    .fetch_all(&self.pool)
                    .await?
                    .into_iter()
                    .map(MemberRow::decode)
                    .collect()
            }

            pub(super) async fn non_closed_swarms(&self) -> Result<Vec<SwarmRecord>> {
                let sql = format!(
                    "SELECT {SWARM_COLS} FROM swarms \
                     WHERE state <> 'closed' ORDER BY updated_at_ms ASC"
                );
                sql::query_as::<_, SwarmRow>(&sql)
                    .fetch_all(&self.pool)
                    .await?
                    .into_iter()
                    .map(SwarmRow::decode)
                    .collect()
            }

            /// Authoritative durable `SwarmLaunchPolicy` table for every member
            /// session in `swarm_members`, used by `startup_restore` to reconcile
            /// Hub session identities fail-closed against DB truth.
            pub(super) async fn all_swarm_member_policies(
                &self,
            ) -> Result<Vec<(String, matrix_wire::runtime_wire::SwarmLaunchPolicy)>> {
                #[derive(sqlx::FromRow)]
                struct PolicyRow {
                    session_id: String,
                    swarm_id: String,
                    coordinator_session_id: String,
                    member_id: String,
                    name: String,
                    depth: i64,
                    enable_write_tools: bool,
                    enable_mcp_tools: bool,
                }
                let rows: Vec<PolicyRow> = sql::query_as(
                    "SELECT m.session_id, m.swarm_id, s.coordinator_session_id, \
                            m.member_id, m.name, m.depth, m.enable_write_tools, m.enable_mcp_tools \
                     FROM swarm_members AS m \
                     JOIN swarms AS s ON s.swarm_id = m.swarm_id",
                )
                .fetch_all(&self.pool)
                .await?;
                let mut out = Vec::with_capacity(rows.len());
                for r in rows {
                    let depth = u8::try_from(r.depth).unwrap_or(2);
                    out.push((
                        r.session_id,
                        matrix_wire::runtime_wire::SwarmLaunchPolicy {
                            swarm_id: r.swarm_id,
                            coordinator_session_id: r.coordinator_session_id,
                            member_id: r.member_id,
                            member_name: r.name,
                            depth,
                            enable_write_tools: r.enable_write_tools,
                            enable_mcp_tools: r.enable_mcp_tools,
                        },
                    ));
                }
                Ok(out)
            }

            pub(super) async fn lookup_swarm_operation(
                &self,
                caller_session_id: &str,
                operation_id: &str,
                action: &str,
                args_hash: &str,
            ) -> Result<SwarmOperationLookup> {
                #[derive(sqlx::FromRow)]
                struct OpRow {
                    action: String,
                    args_hash: String,
                    resolved_target_id: Option<String>,
                    result_json: String,
                    created_at_ms: i64,
                }
                let row: Option<OpRow> = sql::query_as(
                    "SELECT action, args_hash, resolved_target_id, result_json, created_at_ms \
                     FROM swarm_operations \
                     WHERE caller_session_id = $1 AND operation_id = $2",
                )
                .bind(caller_session_id)
                .bind(operation_id)
                .fetch_optional(&self.pool)
                .await?;
                let Some(row) = row else {
                    return Ok(SwarmOperationLookup::Missing);
                };
                if row.action != action || row.args_hash != args_hash {
                    return Ok(SwarmOperationLookup::Conflict);
                }
                Ok(SwarmOperationLookup::Found(SwarmOperationRecord {
                    caller_session_id: caller_session_id.to_owned(),
                    operation_id: operation_id.to_owned(),
                    action: row.action,
                    args_hash: row.args_hash,
                    resolved_target_id: row.resolved_target_id,
                    result_json: row.result_json,
                    created_at_ms: row.created_at_ms,
                }))
            }

            pub(super) async fn record_swarm_operation(
                &self,
                rec: SwarmOperationRecord,
            ) -> Result<()> {
                sql::query(
                    "INSERT INTO swarm_operations \
                     (caller_session_id, operation_id, action, args_hash, resolved_target_id, result_json, created_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7) \
                     ON CONFLICT (caller_session_id, operation_id) DO NOTHING",
                )
                .bind(&rec.caller_session_id)
                .bind(&rec.operation_id)
                .bind(&rec.action)
                .bind(&rec.args_hash)
                .bind(rec.resolved_target_id.as_deref())
                .bind(&rec.result_json)
                .bind(rec.created_at_ms)
                .execute(&self.pool)
                .await?;
                Ok(())
            }

            /// Resolve a `cowboy_receipt(domain: "swarm", operation)` lookup scoped
            /// strictly to `caller_session_id` (checks `swarm_operations`, then
            /// `swarm_members` by `operation_id`, then `swarm_messages` by `operation_id`).
            pub(super) async fn get_swarm_receipt(
                &self,
                caller_session_id: &str,
                operation_id: &str,
            ) -> Result<Option<serde_json::Value>> {
                let op_row: Option<(String, Option<String>, String, i64)> = sql::query_as(
                    "SELECT action, resolved_target_id, result_json, created_at_ms \
                     FROM swarm_operations \
                     WHERE caller_session_id = $1 AND operation_id = $2",
                )
                .bind(caller_session_id)
                .bind(operation_id)
                .fetch_optional(&self.pool)
                .await?;
                if let Some((action, resolved_target_id, result_json, created_at_ms)) = op_row {
                    let result: serde_json::Value = serde_json::from_str(&result_json)
                        .unwrap_or_else(|_| serde_json::Value::String(result_json));
                    return Ok(Some(serde_json::json!({
                        "status": "committed",
                        "domain": "swarm",
                        "operation": operation_id,
                        "action": action,
                        "resolved_target_id": resolved_target_id,
                        "created_at_ms": created_at_ms,
                        "result": result,
                    })));
                }
                // Check swarm_members (swarm.add) scoped to caller as coordinator or spawner.
                let member_rows: Vec<MemberRow> = sql::query_as(
                    "SELECT m.member_id, m.swarm_id, m.name, m.session_id, m.owner_user_id, \
                            m.provider_account_id, m.runtime_machine_id, m.target_machine_id, \
                            m.operation_id, m.shard_index, m.args_hash, m.spawned_by_id, \
                            m.spawned_by_name, m.depth, m.workspace_mode, m.workspace_path, \
                            m.branch_name, m.model, m.enable_write_tools, m.enable_mcp_tools, \
                            m.forked_from_participant_id, m.forked_from_session_id, \
                            m.forked_before_seq, m.fork_mode, m.channels_json, m.assignment_channel, \
                            m.initial_prompt, m.state, m.cleanup_state, m.held, m.turn_count, \
                            m.active_turn_seq, m.turn_start_post_seq, m.wake_generation, \
                            m.last_post_seq, m.last_post_at_ms, m.last_wake_dispatched_at_ms, \
                            m.budget_notified_at_ms, m.clear_generation, m.last_error, \
                            m.created_at_ms, m.updated_at_ms, m.killed_at_ms \
                     FROM swarm_members AS m \
                     JOIN swarms AS s ON s.swarm_id = m.swarm_id \
                     LEFT JOIN swarm_members AS sp \
                       ON sp.swarm_id = m.swarm_id AND sp.member_id = m.spawned_by_id \
                     WHERE m.operation_id = $1 \
                       AND ((m.spawned_by_id = 'coordinator' AND s.coordinator_session_id = $2) \
                            OR sp.session_id = $2) \
                     ORDER BY m.shard_index ASC",
                )
                .bind(operation_id)
                .bind(caller_session_id)
                .fetch_all(&self.pool)
                .await?;
                if !member_rows.is_empty() {
                    let members: Vec<SwarmMemberRecord> = member_rows
                        .into_iter()
                        .map(MemberRow::decode)
                        .collect::<Result<Vec<_>>>()?;
                    return Ok(Some(serde_json::json!({
                        "status": "committed",
                        "domain": "swarm",
                        "operation": operation_id,
                        "action": "swarm.add",
                        "members": members,
                    })));
                }
                // Check swarm_messages (swarm.post) scoped to caller as sender.
                let msg_row: Option<super::queries::MessageRow> = sql::query_as(
                    "SELECT msg.swarm_id, msg.seq, msg.channel, msg.sender_participant_id, \
                            msg.sender_name, msg.sender_kind, msg.body, msg.mentions_json, \
                            msg.screenshot_json, msg.operation_id, msg.created_at_ms \
                     FROM swarm_messages AS msg \
                     JOIN swarms AS s ON s.swarm_id = msg.swarm_id \
                     LEFT JOIN swarm_members AS sm \
                       ON sm.swarm_id = msg.swarm_id AND sm.member_id = msg.sender_participant_id \
                     WHERE msg.operation_id = $1 \
                       AND ((msg.sender_participant_id = 'coordinator' AND s.coordinator_session_id = $2) \
                            OR sm.session_id = $2) \
                     LIMIT 1",
                )
                .bind(operation_id)
                .bind(caller_session_id)
                .fetch_optional(&self.pool)
                .await?;
                if let Some(row) = msg_row {
                    let message = row.decode()?;
                    return Ok(Some(serde_json::json!({
                        "status": "committed",
                        "domain": "swarm",
                        "operation": operation_id,
                        "action": "swarm.post",
                        "message": message,
                    })));
                }
                Ok(None)
            }
        }
    };
}

swarm_lifecycle_impl!(
    PostgresStorage,
    sqlx::Postgres,
    "BEGIN",
    " FOR UPDATE",
    "GREATEST",
    "UPDATE sessions SET deleted_at = COALESCE(deleted_at, to_timestamp($2 / 1000.0)), updated_at = now() WHERE id = $1",
    " FOR UPDATE SKIP LOCKED"
);

swarm_lifecycle_impl!(
    SqliteStorage,
    sqlx::Sqlite,
    "BEGIN IMMEDIATE",
    "",
    "MAX",
    "UPDATE sessions SET deleted_at_ms = COALESCE(deleted_at_ms, ?2), updated_at_ms = MAX(updated_at_ms + 1, ?2) WHERE id = ?1",
    ""
);
