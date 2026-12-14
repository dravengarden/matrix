//! Shared PostgreSQL + SQLite query implementations for Cowboy-Hosted Swarm
//! (`docs/antigravity-stage3-swarm-design.md` Revision 5).

use crate::store::observed_sql as sql;
use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;

use super::types::{
    AdmitSwarmAdd, AdmitSwarmAddOutcome, BOARD_BODY_MAX_BYTES, COORDINATOR_PARTICIPANT_ID,
    DEFAULT_MAX_TOTAL_WAKEUPS, DEFAULT_MAX_TURNS_PER_MEMBER, DIGEST_MAX_BYTES, DIGEST_MAX_MESSAGES,
    EnsureSwarmRequest, MAX_ACTIVE_WORKERS_PER_SWARM, MAX_TOTAL_MEMBERS_PER_SWARM,
    SWARM_TITLE_MAX_BYTES, SYSTEM_PARTICIPANT_ID, StartSwarmMemberOutcome, SwarmCleanupState,
    SwarmMemberRecord, SwarmMemberState, SwarmMessageRecord, SwarmNoticeRecord,
    SwarmReadCursorRecord, SwarmRecord, SwarmSenderKind, SwarmState, SwarmTaskRecord,
    SwarmTaskStatus, SwarmWorkspaceMode, TASK_BODY_MAX_BYTES, TASK_TITLE_MAX_BYTES,
    completion_id_for_swarm_wake,
};
use crate::store::background_commands::sanitize_store_text;
use crate::store::child_capacity::{
    MachineChildCapRejection, check_account_active_pg, check_account_active_sqlite,
    check_machine_child_caps_pg, check_machine_child_caps_sqlite, lock_runtime_machine_cap_pg,
    lock_runtime_machine_cap_sqlite,
};
use crate::store::sqlite::SqliteStorage;
use crate::store::{NoticeDeliveryState, PostgresStorage};

pub(super) const SWARM_COLS: &str = "swarm_id, coordinator_session_id, owner_user_id, provider_account_id, \
    runtime_machine_id, target_machine_id, title, state, write_fence, plan_json, \
    next_message_seq, coordinator_last_post_seq, coordinator_wake_generation, \
    coordinator_last_wake_dispatched_at_ms, total_wakeups, max_total_wakeups, \
    max_turns_per_member, budget_notified_at_ms, budget_alert_override_used_at_ms, \
    last_all_mention_at_ms, last_activity_at_ms, last_stall_notified_seq, \
    clear_generation, created_at_ms, updated_at_ms, closed_at_ms";

pub(super) const MEMBER_COLS: &str = "member_id, swarm_id, name, session_id, owner_user_id, \
    provider_account_id, runtime_machine_id, target_machine_id, operation_id, shard_index, \
    args_hash, spawned_by_id, spawned_by_name, depth, workspace_mode, workspace_path, \
    branch_name, model, enable_write_tools, enable_mcp_tools, forked_from_participant_id, \
    forked_from_session_id, forked_before_seq, fork_mode, channels_json, assignment_channel, \
    initial_prompt, state, cleanup_state, \
    held, turn_count, active_turn_seq, turn_start_post_seq, wake_generation, last_post_seq, \
    last_post_at_ms, last_wake_dispatched_at_ms, budget_notified_at_ms, clear_generation, \
    last_error, created_at_ms, updated_at_ms, killed_at_ms";

pub(super) const CURSOR_COLS: &str = "swarm_id, participant_id, channel, last_read_seq, delivered_seq, pending_wake_seq, updated_at_ms";

pub(super) const MESSAGE_COLS: &str = "swarm_id, seq, channel, sender_participant_id, sender_name, \
    sender_kind, body, mentions_json, screenshot_json, operation_id, created_at_ms";

pub(super) const TASK_COLS: &str = "swarm_id, task_id, channel, title, body, status, claimed_by_id, \
    claimed_by_name, result_summary, created_at_ms, updated_at_ms";

pub(super) const NOTICE_COLS: &str = "completion_id, swarm_id, parent_session_id, target_participant_id, \
    target_seq, covered_cursors_json, clear_generation, state, dispatch_started_at_ms, \
    dispatch_command_id, dispatch_worker_epoch, echo_seq, reason, last_undelivered_key, \
    notice_text, created_at_ms, updated_at_ms";

#[derive(sqlx::FromRow)]
pub(super) struct SwarmRow {
    swarm_id: String,
    coordinator_session_id: String,
    owner_user_id: String,
    provider_account_id: String,
    runtime_machine_id: String,
    target_machine_id: String,
    title: String,
    state: String,
    write_fence: bool,
    plan_json: String,
    next_message_seq: i64,
    coordinator_last_post_seq: i64,
    coordinator_wake_generation: i64,
    coordinator_last_wake_dispatched_at_ms: Option<i64>,
    total_wakeups: i64,
    max_total_wakeups: i64,
    max_turns_per_member: i64,
    budget_notified_at_ms: Option<i64>,
    budget_alert_override_used_at_ms: Option<i64>,
    last_all_mention_at_ms: Option<i64>,
    last_activity_at_ms: i64,
    last_stall_notified_seq: i64,
    clear_generation: i64,
    created_at_ms: i64,
    updated_at_ms: i64,
    closed_at_ms: Option<i64>,
}

impl SwarmRow {
    pub(super) fn decode(self) -> Result<SwarmRecord> {
        Ok(SwarmRecord {
            swarm_id: self.swarm_id,
            coordinator_session_id: self.coordinator_session_id,
            owner_user_id: self.owner_user_id,
            provider_account_id: self.provider_account_id,
            runtime_machine_id: self.runtime_machine_id,
            target_machine_id: self.target_machine_id,
            title: self.title,
            state: SwarmState::parse(&self.state)?,
            write_fence: self.write_fence,
            plan_json: self.plan_json,
            next_message_seq: self.next_message_seq,
            coordinator_last_post_seq: self.coordinator_last_post_seq,
            coordinator_wake_generation: self.coordinator_wake_generation,
            coordinator_last_wake_dispatched_at_ms: self.coordinator_last_wake_dispatched_at_ms,
            total_wakeups: self.total_wakeups,
            max_total_wakeups: self.max_total_wakeups,
            max_turns_per_member: self.max_turns_per_member,
            budget_notified_at_ms: self.budget_notified_at_ms,
            budget_alert_override_used_at_ms: self.budget_alert_override_used_at_ms,
            last_all_mention_at_ms: self.last_all_mention_at_ms,
            last_activity_at_ms: self.last_activity_at_ms,
            last_stall_notified_seq: self.last_stall_notified_seq,
            clear_generation: self.clear_generation,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            closed_at_ms: self.closed_at_ms,
        })
    }
}

#[derive(sqlx::FromRow)]
pub(super) struct MemberRow {
    member_id: String,
    swarm_id: String,
    name: String,
    session_id: String,
    owner_user_id: String,
    provider_account_id: String,
    runtime_machine_id: String,
    target_machine_id: String,
    operation_id: String,
    shard_index: i32,
    args_hash: String,
    spawned_by_id: String,
    spawned_by_name: String,
    depth: i16,
    workspace_mode: String,
    workspace_path: String,
    branch_name: Option<String>,
    model: Option<String>,
    enable_write_tools: bool,
    enable_mcp_tools: bool,
    forked_from_participant_id: Option<String>,
    forked_from_session_id: Option<String>,
    forked_before_seq: Option<i64>,
    fork_mode: Option<String>,
    channels_json: String,
    assignment_channel: String,
    initial_prompt: Option<String>,
    state: String,
    cleanup_state: String,
    held: bool,
    turn_count: i64,
    active_turn_seq: i64,
    turn_start_post_seq: i64,
    wake_generation: i64,
    last_post_seq: i64,
    last_post_at_ms: Option<i64>,
    last_wake_dispatched_at_ms: Option<i64>,
    budget_notified_at_ms: Option<i64>,
    clear_generation: i64,
    last_error: Option<String>,
    created_at_ms: i64,
    updated_at_ms: i64,
    killed_at_ms: Option<i64>,
}

impl MemberRow {
    pub(super) fn decode(self) -> Result<SwarmMemberRecord> {
        let channels: Vec<String> =
            serde_json::from_str(&self.channels_json).unwrap_or_else(|_| vec!["main".to_owned()]);
        Ok(SwarmMemberRecord {
            member_id: self.member_id,
            swarm_id: self.swarm_id,
            name: self.name,
            session_id: self.session_id,
            owner_user_id: self.owner_user_id,
            provider_account_id: self.provider_account_id,
            runtime_machine_id: self.runtime_machine_id,
            target_machine_id: self.target_machine_id,
            operation_id: self.operation_id,
            shard_index: self.shard_index,
            args_hash: self.args_hash,
            spawned_by_id: self.spawned_by_id,
            spawned_by_name: self.spawned_by_name,
            depth: self.depth,
            workspace_mode: SwarmWorkspaceMode::parse(&self.workspace_mode)?,
            workspace_path: self.workspace_path,
            branch_name: self.branch_name,
            model: self.model,
            enable_write_tools: self.enable_write_tools,
            enable_mcp_tools: self.enable_mcp_tools,
            forked_from_participant_id: self.forked_from_participant_id,
            forked_from_session_id: self.forked_from_session_id,
            forked_before_seq: self.forked_before_seq,
            fork_mode: self.fork_mode,
            channels,
            assignment_channel: self.assignment_channel,
            initial_prompt: self.initial_prompt,
            state: SwarmMemberState::parse(&self.state)?,
            cleanup_state: SwarmCleanupState::parse(&self.cleanup_state)?,
            held: self.held,
            turn_count: self.turn_count,
            active_turn_seq: self.active_turn_seq,
            turn_start_post_seq: self.turn_start_post_seq,
            wake_generation: self.wake_generation,
            last_post_seq: self.last_post_seq,
            last_post_at_ms: self.last_post_at_ms,
            last_wake_dispatched_at_ms: self.last_wake_dispatched_at_ms,
            budget_notified_at_ms: self.budget_notified_at_ms,
            clear_generation: self.clear_generation,
            last_error: self.last_error,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            killed_at_ms: self.killed_at_ms,
        })
    }
}

#[derive(sqlx::FromRow)]
pub(super) struct CursorRow {
    pub(super) swarm_id: String,
    pub(super) participant_id: String,
    pub(super) channel: String,
    pub(super) last_read_seq: i64,
    pub(super) delivered_seq: i64,
    pub(super) pending_wake_seq: i64,
    pub(super) updated_at_ms: i64,
}

impl CursorRow {
    pub(super) fn decode(self) -> SwarmReadCursorRecord {
        SwarmReadCursorRecord {
            swarm_id: self.swarm_id,
            participant_id: self.participant_id,
            channel: self.channel,
            last_read_seq: self.last_read_seq,
            delivered_seq: self.delivered_seq,
            pending_wake_seq: self.pending_wake_seq,
            updated_at_ms: self.updated_at_ms,
        }
    }
}

#[derive(sqlx::FromRow)]
pub(super) struct MessageRow {
    pub(super) swarm_id: String,
    pub(super) seq: i64,
    pub(super) channel: String,
    sender_participant_id: String,
    sender_name: String,
    sender_kind: String,
    body: String,
    mentions_json: String,
    screenshot_json: Option<String>,
    operation_id: Option<String>,
    created_at_ms: i64,
}

impl MessageRow {
    pub(super) fn decode(self) -> Result<SwarmMessageRecord> {
        let mentions: Vec<String> = serde_json::from_str(&self.mentions_json).unwrap_or_default();
        Ok(SwarmMessageRecord {
            swarm_id: self.swarm_id,
            seq: self.seq,
            channel: self.channel,
            sender_participant_id: self.sender_participant_id,
            sender_name: self.sender_name,
            sender_kind: SwarmSenderKind::parse(&self.sender_kind)?,
            body: self.body,
            mentions,
            screenshot_json: self.screenshot_json,
            operation_id: self.operation_id,
            created_at_ms: self.created_at_ms,
        })
    }
}

#[derive(sqlx::FromRow)]
pub(super) struct TaskRow {
    swarm_id: String,
    task_id: String,
    channel: String,
    title: String,
    body: String,
    status: String,
    claimed_by_id: Option<String>,
    claimed_by_name: Option<String>,
    result_summary: Option<String>,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl TaskRow {
    pub(super) fn decode(self) -> Result<SwarmTaskRecord> {
        Ok(SwarmTaskRecord {
            swarm_id: self.swarm_id,
            task_id: self.task_id,
            channel: self.channel,
            title: self.title,
            body: self.body,
            status: SwarmTaskStatus::parse(&self.status)?,
            claimed_by_id: self.claimed_by_id,
            claimed_by_name: self.claimed_by_name,
            result_summary: self.result_summary,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

#[derive(sqlx::FromRow)]
pub(super) struct NoticeRow {
    completion_id: String,
    swarm_id: String,
    parent_session_id: String,
    target_participant_id: String,
    target_seq: i64,
    covered_cursors_json: String,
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

impl NoticeRow {
    pub(super) fn decode(self) -> Result<SwarmNoticeRecord> {
        let state = match self.state.as_str() {
            "enqueued" => NoticeDeliveryState::Enqueued,
            "accepted" => NoticeDeliveryState::Accepted,
            "consumed" => NoticeDeliveryState::Consumed,
            "unknown" => NoticeDeliveryState::Unknown,
            other => anyhow::bail!("unknown swarm_notices state {other:?}"),
        };
        let covered_cursors: BTreeMap<String, i64> =
            serde_json::from_str(&self.covered_cursors_json).unwrap_or_default();
        Ok(SwarmNoticeRecord {
            completion_id: self.completion_id,
            swarm_id: self.swarm_id,
            parent_session_id: self.parent_session_id,
            target_participant_id: self.target_participant_id,
            target_seq: self.target_seq,
            covered_cursors,
            clear_generation: self.clear_generation,
            state,
            dispatch_started_at_ms: self.dispatch_started_at_ms,
            dispatch_command_id: self.dispatch_command_id,
            dispatch_worker_epoch: self.dispatch_worker_epoch,
            echo_seq: self.echo_seq,
            reason: self.reason,
            last_undelivered_key: self.last_undelivered_key,
            notice_text: self.notice_text,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

/// Build an oldest-first (`seq ASC`) contiguous prefix digest of undelivered
/// board messages capped at `DIGEST_MAX_MESSAGES` and `DIGEST_MAX_BYTES`.
/// Returns `(notice_text, target_seq, covered_cursors)` where each channel's
/// covered seq is strictly the last included message seq in that prefix (never
/// skipping omitted messages).
pub(super) fn build_contiguous_digest(
    swarm_id: &str,
    recipient_label: &str,
    candidates: &[SwarmMessageRecord],
) -> Option<(String, i64, BTreeMap<String, i64>)> {
    const FOOTER_RESERVE: usize = 160;
    if candidates.is_empty() {
        return None;
    }
    let header = format!(
        "[Swarm {swarm_id}] Board updates for {recipient_label} (do not poll; post replies with SwarmBoard and end your turn):\n"
    );
    let mut text = header;
    let mut covered: BTreeMap<String, i64> = BTreeMap::new();
    let mut target_seq = 0_i64;
    let mut included = 0_usize;
    let body_cap = DIGEST_MAX_BYTES.saturating_sub(FOOTER_RESERVE);
    for msg in candidates {
        if included >= DIGEST_MAX_MESSAGES {
            break;
        }
        let line = format!(
            "#{} [{}] {} ({}): {}\n",
            msg.seq,
            msg.channel,
            msg.sender_name,
            msg.sender_kind.as_str(),
            msg.body
        );
        if included > 0 && text.len() + line.len() > body_cap {
            break;
        }
        let clipped = if text.len() + line.len() > body_cap {
            let suffix = format!(
                "... [truncated; call SwarmBoard(action=\"read\", channel=\"{}\", since={}) for full text]\n",
                msg.channel,
                msg.seq.saturating_sub(1)
            );
            let prefix = format!(
                "#{} [{}] {} ({}): ",
                msg.seq,
                msg.channel,
                msg.sender_name,
                msg.sender_kind.as_str(),
            );
            let budget = body_cap.saturating_sub(text.len() + prefix.len() + suffix.len());
            format!(
                "{prefix}{}{suffix}",
                sanitize_store_text(&msg.body, budget.max(64))
            )
        } else {
            line
        };
        text.push_str(&clipped);
        covered
            .entry(msg.channel.clone())
            .and_modify(|s| *s = (*s).max(msg.seq))
            .or_insert(msg.seq);
        target_seq = target_seq.max(msg.seq);
        included += 1;
    }
    let omitted = candidates.len().saturating_sub(included);
    if omitted > 0 {
        use std::fmt::Write as _;
        let _ = write!(
            text,
            "({omitted} newer undelivered messages remain; call SwarmBoard(action=\"read\") or end your turn to receive the next batch.)"
        );
    }
    if text.len() > DIGEST_MAX_BYTES {
        text = sanitize_store_text(&text, DIGEST_MAX_BYTES);
    }
    Some((text, target_seq, covered))
}

macro_rules! swarms_impl {
    (
        $backend:ty,
        $db:ty,
        $begin:literal,
        $for_update:literal,
        $max_fn:literal,
        $deleted_col:literal,
        $lock_cap:ident,
        $check_account:ident,
        $check_caps:ident,
        $claim_next_sql:literal
    ) => {
        impl $backend {
            pub(super) async fn seed_cursor_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                swarm_id: &str,
                participant_id: &str,
                channel: &str,
                now_ms: i64,
            ) -> Result<()> {
                sql::query(
                    "INSERT INTO swarm_read_cursors \
                     (swarm_id, participant_id, channel, last_read_seq, delivered_seq, pending_wake_seq, updated_at_ms) \
                     VALUES ($1, $2, $3, 0, 0, 0, $4) \
                     ON CONFLICT (swarm_id, participant_id, channel) DO NOTHING",
                )
                .bind(swarm_id)
                .bind(participant_id)
                .bind(channel)
                .bind(now_ms)
                .execute(&mut **tx)
                .await?;
                Ok(())
            }

            pub(super) async fn bump_pending_wake_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                swarm_id: &str,
                participant_id: &str,
                channel: &str,
                seq: i64,
                now_ms: i64,
            ) -> Result<()> {
                let sql = format!(
                    "INSERT INTO swarm_read_cursors \
                     (swarm_id, participant_id, channel, last_read_seq, delivered_seq, pending_wake_seq, updated_at_ms) \
                     VALUES ($1, $2, $3, 0, 0, $4, $5) \
                     ON CONFLICT (swarm_id, participant_id, channel) DO UPDATE SET \
                      pending_wake_seq = {}(swarm_read_cursors.pending_wake_seq, excluded.pending_wake_seq), \
                      updated_at_ms = {}(swarm_read_cursors.updated_at_ms + 1, excluded.updated_at_ms)",
                    $max_fn, $max_fn
                );
                sql::query(&sql)
                    .bind(swarm_id)
                    .bind(participant_id)
                    .bind(channel)
                    .bind(seq)
                    .bind(now_ms)
                    .execute(&mut **tx)
                    .await?;
                Ok(())
            }

            pub(super) async fn append_system_message_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                swarm_id: &str,
                channel: &str,
                body: &str,
                target_participant_ids: &[String],
                mentions: &[String],
                now_ms: i64,
            ) -> Result<SwarmMessageRecord> {
                let seq_sql = format!(
                    "UPDATE swarms \
                     SET next_message_seq = next_message_seq + 1, \
                         last_activity_at_ms = {}(last_activity_at_ms, $2), \
                         updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE swarm_id = $1 \
                     RETURNING next_message_seq",
                    $max_fn, $max_fn
                );
                let seq: i64 = sql::query_scalar(&seq_sql)
                    .bind(swarm_id)
                    .bind(now_ms)
                    .fetch_one(&mut **tx)
                    .await?;
                let safe_body = sanitize_store_text(body, BOARD_BODY_MAX_BYTES);
                let mentions_json = serde_json::to_string(mentions)?;
                let ins_sql = format!(
                    "INSERT INTO swarm_messages \
                     (swarm_id, seq, channel, sender_participant_id, sender_name, sender_kind, \
                      body, mentions_json, screenshot_json, operation_id, created_at_ms) \
                     VALUES ($1, $2, $3, $4, $4, 'system', $5, $6, NULL, NULL, $7) \
                     RETURNING {MESSAGE_COLS}"
                );
                let row = sql::query_as::<_, MessageRow>(&ins_sql)
                    .bind(swarm_id)
                    .bind(seq)
                    .bind(channel)
                    .bind(SYSTEM_PARTICIPANT_ID)
                    .bind(&safe_body)
                    .bind(&mentions_json)
                    .bind(now_ms)
                    .fetch_one(&mut **tx)
                    .await?;
                for target in target_participant_ids {
                    Self::bump_pending_wake_tx(tx, swarm_id, target, channel, seq, now_ms).await?;
                }
                row.decode()
            }

            pub(super) async fn requeue_claimed_tasks_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                swarm_id: &str,
                member_id: &str,
                member_name: &str,
                now_ms: i64,
            ) -> Result<u64> {
                let sql = format!(
                    "UPDATE swarm_tasks \
                     SET status = 'pending', claimed_by_id = NULL, claimed_by_name = NULL, \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE swarm_id = $1 AND claimed_by_id = $2 AND status = 'in_progress'",
                    $max_fn
                );
                let res = sql::query(&sql)
                    .bind(swarm_id)
                    .bind(member_id)
                    .bind(now_ms)
                    .execute(&mut **tx)
                    .await?;
                let count = res.rows_affected();
                if count > 0 {
                    let body = format!(
                        "Requeued {count} in-progress task(s) previously claimed by @{member_name}."
                    );
                    let _ = Self::append_system_message_tx(
                        tx,
                        swarm_id,
                        "main",
                        &body,
                        &[],
                        &[],
                        now_ms,
                    )
                    .await?;
                }
                Ok(count)
            }

            pub(super) async fn ensure_active_swarm(
                &self,
                req: EnsureSwarmRequest,
            ) -> Result<SwarmRecord> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "swarms::ensure_active_swarm").await?;
                // Canonical lock order: the coordinator session row before
                // `swarms`, refusing a trashed or deleted coordinator.
                let live_sql = concat!(
                    "SELECT id FROM sessions WHERE id = $1 AND trashed_at_ms IS NULL AND ",
                    $deleted_col,
                    " IS NULL",
                    $for_update
                );
                let coordinator: Option<String> = sql::query_scalar(live_sql)
                    .bind(&req.coordinator_session_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                if coordinator.is_none() {
                    sql::rollback(tx).await?;
                    anyhow::bail!("swarm coordinator session is trashed, deleted or missing");
                }
                let existing_sql = format!(
                    "SELECT {SWARM_COLS} FROM swarms \
                     WHERE coordinator_session_id = $1 AND state <> 'closed'{}",
                    $for_update
                );
                if let Some(row) = sql::query_as::<_, SwarmRow>(&existing_sql)
                    .bind(&req.coordinator_session_id)
                    .fetch_optional(&mut *tx)
                    .await?
                {
                    sql::commit(tx).await?;
                    return row.decode();
                }
                let title = sanitize_store_text(&req.title, SWARM_TITLE_MAX_BYTES);
                let ins_sql = format!(
                    "INSERT INTO swarms \
                     (swarm_id, coordinator_session_id, owner_user_id, provider_account_id, \
                      runtime_machine_id, target_machine_id, title, state, write_fence, plan_json, \
                      next_message_seq, coordinator_last_post_seq, coordinator_wake_generation, \
                      total_wakeups, max_total_wakeups, max_turns_per_member, last_activity_at_ms, \
                      last_stall_notified_seq, clear_generation, created_at_ms, updated_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, 'active', $8, '{{}}', 0, 0, 0, 0, $9, $10, $11, 0, $12, $11, $11) \
                     RETURNING {SWARM_COLS}"
                );
                let row = sql::query_as::<_, SwarmRow>(&ins_sql)
                    .bind(&req.swarm_id)
                    .bind(&req.coordinator_session_id)
                    .bind(&req.owner_user_id)
                    .bind(&req.provider_account_id)
                    .bind(&req.runtime_machine_id)
                    .bind(&req.target_machine_id)
                    .bind(&title)
                    .bind(false)
                    .bind(DEFAULT_MAX_TOTAL_WAKEUPS)
                    .bind(DEFAULT_MAX_TURNS_PER_MEMBER)
                    .bind(req.now_ms)
                    .bind(req.clear_generation)
                    .fetch_one(&mut *tx)
                    .await?;
                Self::seed_cursor_tx(&mut tx, &req.swarm_id, COORDINATOR_PARTICIPANT_ID, "main", req.now_ms).await?;
                sql::commit(tx).await?;
                row.decode()
            }

            pub(super) async fn active_swarm_for_coordinator(
                &self,
                coordinator_session_id: &str,
            ) -> Result<Option<SwarmRecord>> {
                let sql = format!(
                    "SELECT {SWARM_COLS} FROM swarms \
                     WHERE coordinator_session_id = $1 AND state <> 'closed'"
                );
                let row = sql::query_as::<_, SwarmRow>(&sql)
                    .bind(coordinator_session_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(SwarmRow::decode).transpose()
            }

            pub(super) async fn latest_swarm_for_coordinator(
                &self,
                coordinator_session_id: &str,
            ) -> Result<Option<SwarmRecord>> {
                let sql = format!(
                    "SELECT {SWARM_COLS} FROM swarms \
                     WHERE coordinator_session_id = $1 \
                     ORDER BY created_at_ms DESC LIMIT 1"
                );
                let row = sql::query_as::<_, SwarmRow>(&sql)
                    .bind(coordinator_session_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(SwarmRow::decode).transpose()
            }

            pub(super) async fn swarm_by_id(&self, swarm_id: &str) -> Result<Option<SwarmRecord>> {
                let sql = format!("SELECT {SWARM_COLS} FROM swarms WHERE swarm_id = $1");
                let row = sql::query_as::<_, SwarmRow>(&sql)
                    .bind(swarm_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(SwarmRow::decode).transpose()
            }

            async fn ensure_or_load_swarm_for_add_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                req: &AdmitSwarmAdd,
            ) -> Result<Option<SwarmRecord>> {
                if let Some(title) = req.ensure_swarm_title.as_deref() {
                    let existing_sql = format!(
                        "SELECT {SWARM_COLS} FROM swarms \
                         WHERE coordinator_session_id = $1 AND state <> 'closed'{}",
                        $for_update
                    );
                    if let Some(row) = sql::query_as::<_, SwarmRow>(&existing_sql)
                        .bind(&req.coordinator_session_id)
                        .fetch_optional(&mut **tx)
                        .await?
                    {
                        return Ok(Some(row.decode()?));
                    }
                    let safe_title = sanitize_store_text(title, SWARM_TITLE_MAX_BYTES);
                    let ins_sql = format!(
                        "INSERT INTO swarms \
                         (swarm_id, coordinator_session_id, owner_user_id, provider_account_id, \
                          runtime_machine_id, target_machine_id, title, state, write_fence, plan_json, \
                          next_message_seq, coordinator_last_post_seq, coordinator_wake_generation, \
                          total_wakeups, max_total_wakeups, max_turns_per_member, last_activity_at_ms, \
                          last_stall_notified_seq, clear_generation, created_at_ms, updated_at_ms) \
                         VALUES ($1, $2, $3, $4, $5, $6, $7, 'active', $8, '{{}}', 0, 0, 0, 0, $9, $10, $11, 0, $12, $11, $11) \
                         RETURNING {SWARM_COLS}"
                    );
                    let row = sql::query_as::<_, SwarmRow>(&ins_sql)
                        .bind(&req.swarm_id)
                        .bind(&req.coordinator_session_id)
                        .bind(&req.owner_user_id)
                        .bind(&req.provider_account_id)
                        .bind(&req.runtime_machine_id)
                        .bind(&req.target_machine_id)
                        .bind(&safe_title)
                        .bind(false)
                        .bind(DEFAULT_MAX_TOTAL_WAKEUPS)
                        .bind(DEFAULT_MAX_TURNS_PER_MEMBER)
                        .bind(req.now_ms)
                        .bind(req.clear_generation)
                        .fetch_one(&mut **tx)
                        .await?;
                    Self::seed_cursor_tx(
                        tx,
                        &req.swarm_id,
                        COORDINATOR_PARTICIPANT_ID,
                        "main",
                        req.now_ms,
                    )
                    .await?;
                    return Ok(Some(row.decode()?));
                }
                let swarm_sql = format!(
                    "SELECT {SWARM_COLS} FROM swarms WHERE swarm_id = $1{}",
                    $for_update
                );
                let row = sql::query_as::<_, SwarmRow>(&swarm_sql)
                    .bind(&req.swarm_id)
                    .fetch_optional(&mut **tx)
                    .await?;
                row.map(SwarmRow::decode).transpose()
            }

            async fn verify_spawner_ceiling_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                swarm_id: &str,
                req: &AdmitSwarmAdd,
            ) -> Result<bool> {
                if req.spawned_by_id == COORDINATOR_PARTICIPANT_ID {
                    return Ok(true);
                }
                let sp_sql = format!(
                    "SELECT {MEMBER_COLS} FROM swarm_members \
                     WHERE swarm_id = $1 AND member_id = $2{}",
                    $for_update
                );
                let Some(row) = sql::query_as::<_, MemberRow>(&sp_sql)
                    .bind(swarm_id)
                    .bind(&req.spawned_by_id)
                    .fetch_optional(&mut **tx)
                    .await?
                else {
                    return Ok(false);
                };
                let spawner = row.decode()?;
                if spawner.state.is_terminal_or_stopping() || spawner.held || spawner.depth >= 2 {
                    return Ok(false);
                }
                if req.enable_write_tools && !spawner.enable_write_tools {
                    return Ok(false);
                }
                if req.enable_mcp_tools && !spawner.enable_mcp_tools {
                    return Ok(false);
                }
                Ok(true)
            }

            #[allow(clippy::too_many_lines)]
            pub(super) async fn admit_swarm_add(
                &self,
                req: AdmitSwarmAdd,
            ) -> Result<AdmitSwarmAddOutcome> {
                if req.shards.is_empty() {
                    anyhow::bail!("admit_swarm_add requires at least one shard");
                }
                let mut tx = sql::labeled_begin(&self.pool, $begin, "swarms::admit_swarm_add").await?;
                // Global lock order step 1: runtime_machine_id advisory lock.
                $lock_cap(&mut tx, &req.runtime_machine_id).await?;
                // Global lock order step 2: provider_account_registries lock.
                if !$check_account(&mut tx, &req.owner_user_id, &req.provider_account_id).await? {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSwarmAddOutcome::AccountUnavailable);
                }
                // Global lock order step 3: sessions + Clear epoch + swarms row lock.
                let coord_sql = concat!(
                    "SELECT id FROM sessions WHERE id = $1 AND trashed_at_ms IS NULL AND ",
                    $deleted_col,
                    " IS NULL",
                    $for_update
                );
                let coord_ok: Option<String> = sql::query_scalar(coord_sql)
                    .bind(&req.coordinator_session_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                if coord_ok.is_none() {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSwarmAddOutcome::SwarmNotActive);
                }
                let live_clear_gen: i64 = sql::query_scalar(
                    "INSERT INTO session_widget_clears (session_id, generation) \
                     VALUES ($1, 0) \
                     ON CONFLICT (session_id) DO UPDATE SET generation = session_widget_clears.generation \
                     RETURNING generation",
                )
                .bind(&req.coordinator_session_id)
                .fetch_one(&mut *tx)
                .await?;
                if live_clear_gen != req.clear_generation {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSwarmAddOutcome::ClearGenerationMismatch);
                }
                let Some(swarm) = Self::ensure_or_load_swarm_for_add_tx(&mut tx, &req).await? else {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSwarmAddOutcome::SwarmNotActive);
                };
                if swarm.state != SwarmState::Active {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSwarmAddOutcome::SwarmNotActive);
                }
                let effective_swarm_id = swarm.swarm_id.clone();
                // Idempotent replay check on (swarm_id, operation_id).
                let replay_sql = format!(
                    "SELECT {MEMBER_COLS} FROM swarm_members \
                     WHERE swarm_id = $1 AND operation_id = $2 \
                     ORDER BY shard_index ASC"
                );
                let existing: Vec<MemberRow> = sql::query_as(&replay_sql)
                    .bind(&effective_swarm_id)
                    .bind(&req.operation_id)
                    .fetch_all(&mut *tx)
                    .await?;
                if !existing.is_empty() {
                    let decoded: Result<Vec<_>> = existing.into_iter().map(MemberRow::decode).collect();
                    let decoded = decoded?;
                    let matches = decoded.len() == req.shards.len()
                        && decoded.iter().all(|m| m.args_hash == req.args_hash);
                    sql::commit(tx).await?;
                    return Ok(if matches {
                        AdmitSwarmAddOutcome::Replayed(decoded)
                    } else {
                        AdmitSwarmAddOutcome::OperationConflict
                    });
                }
                if !Self::verify_spawner_ceiling_tx(&mut tx, &effective_swarm_id, &req).await? {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSwarmAddOutcome::CallerIneligible);
                }
                if req.enable_write_tools && swarm.write_fence {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSwarmAddOutcome::WriteFenced);
                }
                if let Some(rej) =
                    Self::check_swarm_add_caps_tx(&mut tx, &effective_swarm_id, &req).await?
                {
                    sql::rollback(tx).await?;
                    return Ok(rej);
                }
                let admitted =
                    Self::insert_swarm_shards_tx(&mut tx, &effective_swarm_id, &req).await?;
                let touch_sql = format!(
                    "UPDATE swarms SET last_activity_at_ms = {}(last_activity_at_ms, $2), \
                     updated_at_ms = {}(updated_at_ms + 1, $2) WHERE swarm_id = $1",
                    $max_fn, $max_fn
                );
                sql::query(&touch_sql)
                    .bind(&effective_swarm_id)
                    .bind(req.now_ms)
                    .execute(&mut *tx)
                    .await?;
                sql::commit(tx).await?;
                Ok(AdmitSwarmAddOutcome::Admitted(admitted))
            }

            async fn check_swarm_add_caps_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                swarm_id: &str,
                req: &AdmitSwarmAdd,
            ) -> Result<Option<AdmitSwarmAddOutcome>> {
                for shard in &req.shards {
                    let exists: Option<i32> = sql::query_scalar(
                        "SELECT 1 FROM swarm_members \
                         WHERE swarm_id = $1 AND name = $2 \
                           AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
                    )
                    .bind(swarm_id)
                    .bind(&shard.name)
                    .fetch_optional(&mut **tx)
                    .await?;
                    if exists.is_some() {
                        return Ok(Some(AdmitSwarmAddOutcome::NameConflict(shard.name.clone())));
                    }
                }
                let shard_count = i64::try_from(req.shards.len())?;
                let swarm_active: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM swarm_members \
                     WHERE swarm_id = $1 AND state IN ('starting', 'working')",
                )
                .bind(swarm_id)
                .fetch_one(&mut **tx)
                .await?;
                if swarm_active + shard_count > MAX_ACTIVE_WORKERS_PER_SWARM {
                    return Ok(Some(AdmitSwarmAddOutcome::SwarmActiveLimit));
                }
                let swarm_total: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM swarm_members \
                     WHERE swarm_id = $1 \
                       AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
                )
                .bind(swarm_id)
                .fetch_one(&mut **tx)
                .await?;
                if swarm_total + shard_count > MAX_TOTAL_MEMBERS_PER_SWARM {
                    return Ok(Some(AdmitSwarmAddOutcome::SwarmTotalLimit));
                }
                if let Some(rej) =
                    $check_caps(tx, &req.runtime_machine_id, shard_count, shard_count).await?
                {
                    return Ok(Some(match rej {
                        MachineChildCapRejection::ActiveLimit => {
                            AdmitSwarmAddOutcome::MachineActiveLimit
                        }
                        MachineChildCapRejection::TotalLimit => {
                            AdmitSwarmAddOutcome::MachineTotalLimit
                        }
                    }));
                }
                Ok(None)
            }

            async fn insert_swarm_shards_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                swarm_id: &str,
                req: &AdmitSwarmAdd,
            ) -> Result<Vec<SwarmMemberRecord>> {
                let ins_sql = format!(
                    "INSERT INTO swarm_members \
                     (member_id, swarm_id, name, session_id, owner_user_id, provider_account_id, \
                      runtime_machine_id, target_machine_id, operation_id, shard_index, args_hash, \
                      spawned_by_id, spawned_by_name, depth, workspace_mode, workspace_path, \
                      branch_name, model, enable_write_tools, enable_mcp_tools, \
                      forked_from_participant_id, forked_from_session_id, forked_before_seq, \
                      fork_mode, channels_json, assignment_channel, initial_prompt, state, cleanup_state, held, turn_count, \
                      active_turn_seq, turn_start_post_seq, wake_generation, last_post_seq, \
                      clear_generation, created_at_ms, updated_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, \
                             '', NULL, $16, $17, $18, $19, $20, $21, $22, $23, $24, $25, 'starting', \
                             'unconfirmed', $26, 1, 1, 0, 0, 0, $27, $28, $28) \
                     RETURNING {MEMBER_COLS}"
                );
                let mut admitted = Vec::with_capacity(req.shards.len());
                for shard in &req.shards {
                    let assign_ch = if shard.channel.is_empty() {
                        "main"
                    } else {
                        shard.channel.as_str()
                    };
                    let mut ch_set = BTreeSet::new();
                    ch_set.insert("main".to_owned());
                    ch_set.insert(assign_ch.to_owned());
                    let channels: Vec<String> = ch_set.into_iter().collect();
                    let channels_json = serde_json::to_string(&channels)?;
                    let row = sql::query_as::<_, MemberRow>(&ins_sql)
                        .bind(&shard.member_id)
                        .bind(swarm_id)
                        .bind(&shard.name)
                        .bind(&shard.session_id)
                        .bind(&req.owner_user_id)
                        .bind(&req.provider_account_id)
                        .bind(&req.runtime_machine_id)
                        .bind(&req.target_machine_id)
                        .bind(&req.operation_id)
                        .bind(shard.shard_index)
                        .bind(&req.args_hash)
                        .bind(&req.spawned_by_id)
                        .bind(&req.spawned_by_name)
                        .bind(req.depth)
                        .bind(req.workspace_mode.as_str())
                        .bind(req.model.as_deref())
                        .bind(req.enable_write_tools)
                        .bind(req.enable_mcp_tools)
                        .bind(req.forked_from_participant_id.as_deref())
                        .bind(req.forked_from_session_id.as_deref())
                        .bind(req.forked_before_seq)
                        .bind(req.fork_mode.as_deref())
                        .bind(&channels_json)
                        .bind(assign_ch)
                        .bind(shard.initial_prompt.as_deref())
                        .bind(false)
                        .bind(req.clear_generation)
                        .bind(req.now_ms)
                        .fetch_one(&mut **tx)
                        .await?;
                    for ch in &channels {
                        Self::seed_cursor_tx(tx, swarm_id, &shard.member_id, ch, req.now_ms).await?;
                    }
                    if let (Some(task_id), Some(title)) = (&shard.task_id, &shard.task_title) {
                        let safe_title = sanitize_store_text(title, TASK_TITLE_MAX_BYTES);
                        let safe_body = sanitize_store_text(
                            shard.task_body.as_deref().unwrap_or(""),
                            TASK_BODY_MAX_BYTES,
                        );
                        sql::query(
                            "INSERT INTO swarm_tasks \
                             (swarm_id, task_id, channel, title, body, status, claimed_by_id, \
                              claimed_by_name, created_at_ms, updated_at_ms) \
                             VALUES ($1, $2, $3, $4, $5, 'in_progress', $6, $7, $8, $8) \
                             ON CONFLICT (swarm_id, task_id) DO NOTHING",
                        )
                        .bind(swarm_id)
                        .bind(task_id)
                        .bind(assign_ch)
                        .bind(&safe_title)
                        .bind(&safe_body)
                        .bind(&shard.member_id)
                        .bind(&shard.name)
                        .bind(req.now_ms)
                        .execute(&mut **tx)
                        .await?;
                    }
                    admitted.push(row.decode()?);
                }
                Ok(admitted)
            }

            /// Conditional `starting -> working` CAS after `Action::Prepare` under
            /// the global lock order (`sessions` -> `swarms` -> `swarm_members`).
            /// If `write_fence` (for writable members) or `held` arrived while
            /// `Action::Prepare` was in flight, parks the member in `waiting`
            /// (preserving its prepared worktree) and posts the Turn-1 brief to
            /// `member.assignment_channel` for later drain/Resume.
            /// Otherwise atomically inserts the Turn-1 `swarm_notices` row so
            /// Turn 1 uses the exact same fenced dispatch & crash-recovery path as
            /// subsequent wakeups.
            #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
            pub(super) async fn mark_swarm_member_started(
                &self,
                member_id: &str,
                workspace_path: &str,
                branch_name: Option<&str>,
                brief_for_park: &str,
                now_ms: i64,
            ) -> Result<StartSwarmMemberOutcome> {
                // Pre-read routing keys outside tx to lock strictly in global order.
                let pre: Option<(String, String)> = sql::query_as(
                    "SELECT m.swarm_id, s.coordinator_session_id \
                     FROM swarm_members AS m \
                     JOIN swarms AS s ON s.swarm_id = m.swarm_id \
                     WHERE m.member_id = $1",
                )
                .bind(member_id)
                .fetch_optional(&self.pool)
                .await?;
                let Some((swarm_id, coordinator_session_id)) = pre else {
                    return Ok(StartSwarmMemberOutcome::NotStarting);
                };
                let mut tx = sql::labeled_begin(&self.pool, $begin, "swarms::mark_swarm_member_started").await?;
                let coord_sql = concat!(
                    "SELECT id FROM sessions WHERE id = $1 AND ",
                    $deleted_col,
                    " IS NULL",
                    $for_update
                );
                let coord_ok: Option<String> = sql::query_scalar(coord_sql)
                    .bind(&coordinator_session_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                if coord_ok.is_none() {
                    sql::rollback(tx).await?;
                    return Ok(StartSwarmMemberOutcome::NotStarting);
                }
                let sw_sql = format!(
                    "SELECT {SWARM_COLS} FROM swarms WHERE swarm_id = $1{}",
                    $for_update
                );
                let Some(sw_row) = sql::query_as::<_, SwarmRow>(&sw_sql)
                    .bind(&swarm_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(StartSwarmMemberOutcome::NotStarting);
                };
                let swarm = sw_row.decode()?;
                if swarm.state != SwarmState::Active {
                    sql::rollback(tx).await?;
                    return Ok(StartSwarmMemberOutcome::NotStarting);
                }
                let sel_sql = format!(
                    "SELECT {MEMBER_COLS} FROM swarm_members WHERE member_id = $1{}",
                    $for_update
                );
                let Some(m_row) = sql::query_as::<_, MemberRow>(&sel_sql)
                    .bind(member_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(StartSwarmMemberOutcome::NotStarting);
                };
                let member = m_row.decode()?;
                if member.state != SwarmMemberState::Starting {
                    sql::rollback(tx).await?;
                    return Ok(StartSwarmMemberOutcome::NotStarting);
                }
                let fenced = (member.enable_write_tools && swarm.write_fence) || member.held;
                if fenced {
                    let (updated, brief_msg) = Self::park_started_member_tx(
                        &mut tx,
                        &member,
                        workspace_path,
                        branch_name,
                        brief_for_park,
                        now_ms,
                    )
                    .await?;
                    sql::commit(tx).await?;
                    return Ok(StartSwarmMemberOutcome::ParkedWaiting {
                        member: Box::new(updated),
                        brief_message: Box::new(brief_msg),
                    });
                }
                let run_sql = format!(
                    "UPDATE swarm_members \
                     SET state = 'working', workspace_path = $2, branch_name = COALESCE($3, branch_name), \
                         updated_at_ms = {}(updated_at_ms + 1, $4) \
                     WHERE member_id = $1 AND state = 'starting' \
                     RETURNING {MEMBER_COLS}",
                    $max_fn
                );
                let updated = sql::query_as::<_, MemberRow>(&run_sql)
                    .bind(member_id)
                    .bind(workspace_path)
                    .bind(branch_name)
                    .bind(now_ms)
                    .fetch_one(&mut *tx)
                    .await?
                    .decode()?;
                let cid = completion_id_for_swarm_wake(&swarm.swarm_id, &updated.member_id, 0);
                let prompt_text = updated
                    .initial_prompt
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(brief_for_park);
                let notice = Self::insert_swarm_notice_tx(
                    &mut tx,
                    &cid,
                    &swarm.swarm_id,
                    &updated.session_id,
                    &updated.member_id,
                    0,
                    "{}",
                    swarm.clear_generation,
                    prompt_text,
                    now_ms,
                )
                .await?;
                sql::commit(tx).await?;
                Ok(StartSwarmMemberOutcome::Running {
                    member: Box::new(updated),
                    notice: Box::new(notice),
                })
            }
            #[allow(clippy::too_many_arguments)]
            async fn park_started_member_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                member: &SwarmMemberRecord,
                workspace_path: &str,
                branch_name: Option<&str>,
                _brief_for_park: &str,
                now_ms: i64,
            ) -> Result<(SwarmMemberRecord, SwarmMessageRecord)> {
                let park_sql = format!(
                    "UPDATE swarm_members \
                     SET state = 'waiting', workspace_path = $2, branch_name = COALESCE($3, branch_name), \
                         turn_count = 0, active_turn_seq = 0, \
                         updated_at_ms = {}(updated_at_ms + 1, $4) \
                     WHERE member_id = $1 AND state = 'starting' \
                     RETURNING {MEMBER_COLS}",
                    $max_fn
                );
                let updated = sql::query_as::<_, MemberRow>(&park_sql)
                    .bind(&member.member_id)
                    .bind(workspace_path)
                    .bind(branch_name)
                    .bind(now_ms)
                    .fetch_one(&mut **tx)
                    .await?
                    .decode()?;
                let park_channel = if member.assignment_channel.is_empty() {
                    "main"
                } else {
                    member.assignment_channel.as_str()
                };
                // Bump pending_wake_seq with a concise park note; full initial_prompt
                // (including <cowboy_swarm_member>, fork snapshot, and full brief) is
                // prepended automatically on the member's first admitted wake (turn_count == 0).
                let brief_msg = Self::append_system_message_tx(
                    tx,
                    &member.swarm_id,
                    park_channel,
                    &format!(
                        "Worker @{} parked in waiting while fenced/held; initial assignment will be delivered on resume.",
                        member.name
                    ),
                    std::slice::from_ref(&member.member_id),
                    std::slice::from_ref(&member.name),
                    now_ms,
                )
                .await?;
                Ok((updated, brief_msg))
            }
        }
    };
}

swarms_impl!(
    PostgresStorage,
    sqlx::Postgres,
    "BEGIN",
    " FOR UPDATE",
    "GREATEST",
    "deleted_at",
    lock_runtime_machine_cap_pg,
    check_account_active_pg,
    check_machine_child_caps_pg,
    ""
);

swarms_impl!(
    SqliteStorage,
    sqlx::Sqlite,
    "BEGIN IMMEDIATE",
    "",
    "MAX",
    "deleted_at_ms",
    lock_runtime_machine_cap_sqlite,
    check_account_active_sqlite,
    check_machine_child_caps_sqlite,
    ""
);
