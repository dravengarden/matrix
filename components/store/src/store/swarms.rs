//! Durable persistence for Stage 3 Cowboy-Hosted Swarm
//! (`swarms`, `swarm_members`, `swarm_read_cursors`, `swarm_messages`,
//! `swarm_tasks`, `swarm_notices`).

mod board_queries;
mod lifecycle_queries;
mod queries;
#[cfg(test)]
mod tests;
pub mod types;

use crate::store::observed_sql as sql;
use std::collections::BTreeMap;

use anyhow::Result;

use super::{StorageBackend, Store};
pub use types::{
    ALL_MENTION_COOLDOWN_MS, AdmitCoordinatorWakeOutcome, AdmitSwarmAdd, AdmitSwarmAddOutcome,
    AdmitSwarmWakeOutcome, BOARD_BODY_MAX_BYTES, COORDINATOR_PARTICIPANT_ID, ClaimSwarmTaskOutcome,
    CompleteSwarmTaskOutcome, DEFAULT_MAX_TOTAL_WAKEUPS, DEFAULT_MAX_TURNS_PER_MEMBER,
    DIGEST_MAX_BYTES, DIGEST_MAX_MESSAGES, DeferredWakeCandidate, ERROR_MAX_BYTES,
    EnsureSwarmRequest, MAX_ACTIVE_WORKERS_PER_SWARM, MAX_CHANNELS_PER_SWARM, MAX_SHARDS_PER_ADD,
    MAX_SWARM_DEPTH, MAX_TOTAL_MEMBERS_PER_SWARM, MAX_TOTAL_WAKEUPS_CEILING,
    MAX_TURNS_PER_MEMBER_CEILING, OWNER_PARTICIPANT_ID, PLAN_JSON_MAX_BYTES, PostSwarmMessage,
    PostSwarmMessageOutcome, ReadSwarmMessagesOutcome, SWARM_TITLE_MAX_BYTES,
    SYSTEM_PARTICIPANT_ID, StartSwarmMemberOutcome, SwarmCleanupState, SwarmMemberRecord,
    SwarmMemberState, SwarmMessageRecord, SwarmNoticeRecord, SwarmOperationLookup,
    SwarmOperationRecord, SwarmReadCursorRecord, SwarmRecord, SwarmSenderKind, SwarmShardSpec,
    SwarmState, SwarmTaskRecord, SwarmTaskStatus, SwarmWorkspaceMode, TASK_BODY_MAX_BYTES,
    TASK_SUMMARY_MAX_BYTES, TASK_TITLE_MAX_BYTES, WAKE_COOLDOWN_MS, completion_id_for_swarm_wake,
};

/// Advance `swarm_read_cursors.delivered_seq` strictly when a `swarm_notices`
/// row transitions to `state = 'consumed'` with `reason = 'turn_completed'`
/// (PostgreSQL). Never call for `accepted`, withdrawals, or cancellations!
pub(in crate::store) async fn advance_delivered_seq_from_covered_pg(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    swarm_id: &str,
    participant_id: &str,
    covered_cursors_json: &str,
    now_ms: i64,
) -> Result<()> {
    let covered: BTreeMap<String, i64> =
        serde_json::from_str(covered_cursors_json).unwrap_or_default();
    for (channel, seq) in covered {
        if seq <= 0 {
            continue;
        }
        sql::query(
            "INSERT INTO swarm_read_cursors \
             (swarm_id, participant_id, channel, last_read_seq, delivered_seq, pending_wake_seq, updated_at_ms) \
             VALUES ($1, $2, $3, 0, $4, 0, $5) \
             ON CONFLICT (swarm_id, participant_id, channel) DO UPDATE SET \
              delivered_seq = GREATEST(swarm_read_cursors.delivered_seq, excluded.delivered_seq), \
              updated_at_ms = GREATEST(swarm_read_cursors.updated_at_ms + 1, excluded.updated_at_ms)",
        )
        .bind(swarm_id)
        .bind(participant_id)
        .bind(&channel)
        .bind(seq)
        .bind(now_ms)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Advance `swarm_read_cursors.delivered_seq` strictly on `turn_completed` (SQLite).
pub(in crate::store) async fn advance_delivered_seq_from_covered_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    swarm_id: &str,
    participant_id: &str,
    covered_cursors_json: &str,
    now_ms: i64,
) -> Result<()> {
    let covered: BTreeMap<String, i64> =
        serde_json::from_str(covered_cursors_json).unwrap_or_default();
    for (channel, seq) in covered {
        if seq <= 0 {
            continue;
        }
        sql::query(
            "INSERT INTO swarm_read_cursors \
             (swarm_id, participant_id, channel, last_read_seq, delivered_seq, pending_wake_seq, updated_at_ms) \
             VALUES (?1, ?2, ?3, 0, ?4, 0, ?5) \
             ON CONFLICT (swarm_id, participant_id, channel) DO UPDATE SET \
              delivered_seq = MAX(swarm_read_cursors.delivered_seq, excluded.delivered_seq), \
              updated_at_ms = MAX(swarm_read_cursors.updated_at_ms + 1, excluded.updated_at_ms)",
        )
        .bind(swarm_id)
        .bind(participant_id)
        .bind(&channel)
        .bind(seq)
        .bind(now_ms)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

/// Fast DB-only Clear under `order_session_clear` (PostgreSQL):
/// - Marks any non-closed Swarm owned by `session_id` as `closing` and bumps `clear_generation`.
/// - Marks all non-confirmed members `stopping` and requeues `in_progress` tasks.
/// - Withdraws unstamped `enqueued` `swarm_notices` (`consumed`, `session_cleared`)
///   and marks `accepted` notices `unknown` (`transcript_cleared`), never advancing `delivered_seq`.
pub(in crate::store) async fn clear_on_transcript_clear_pg(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    session_id: &str,
    now_ms: i64,
) -> Result<()> {
    let active_swarms: Vec<String> = sql::query_scalar(
        "UPDATE swarms \
         SET state = 'closing', clear_generation = clear_generation + 1, \
             updated_at_ms = GREATEST(updated_at_ms + 1, $2) \
         WHERE coordinator_session_id = $1 AND state <> 'closed' \
         RETURNING swarm_id",
    )
    .bind(session_id)
    .bind(now_ms)
    .fetch_all(&mut **tx)
    .await?;
    for swarm_id in &active_swarms {
        sql::query(
            "UPDATE swarm_members \
             SET state = 'stopping', updated_at_ms = GREATEST(updated_at_ms + 1, $2) \
             WHERE swarm_id = $1 \
               AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
        )
        .bind(swarm_id)
        .bind(now_ms)
        .execute(&mut **tx)
        .await?;
        sql::query(
            "UPDATE swarm_tasks \
             SET status = 'pending', claimed_by_id = NULL, claimed_by_name = NULL, \
                 updated_at_ms = GREATEST(updated_at_ms + 1, $2) \
             WHERE swarm_id = $1 AND status = 'in_progress'",
        )
        .bind(swarm_id)
        .bind(now_ms)
        .execute(&mut **tx)
        .await?;
        sql::query(
            "UPDATE swarm_notices \
             SET state = 'consumed', reason = 'session_cleared', \
                 updated_at_ms = GREATEST(updated_at_ms + 1, $2) \
             WHERE swarm_id = $1 AND state = 'enqueued' AND dispatch_started_at_ms IS NULL",
        )
        .bind(swarm_id)
        .bind(now_ms)
        .execute(&mut **tx)
        .await?;
    }
    sql::query(
        "UPDATE swarm_notices \
         SET state = 'consumed', reason = 'session_cleared', \
             updated_at_ms = GREATEST(updated_at_ms + 1, $2) \
         WHERE parent_session_id = $1 AND state = 'enqueued' AND dispatch_started_at_ms IS NULL",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    sql::query(
        "UPDATE swarm_notices \
         SET state = 'unknown', reason = 'transcript_cleared', \
             updated_at_ms = GREATEST(updated_at_ms + 1, $2) \
         WHERE parent_session_id = $1 AND state = 'accepted'",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Fast DB-only Clear under `order_session_clear` (SQLite).
pub(in crate::store) async fn clear_on_transcript_clear_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: &str,
    now_ms: i64,
) -> Result<()> {
    let active_swarms: Vec<String> = sql::query_scalar(
        "UPDATE swarms \
         SET state = 'closing', clear_generation = clear_generation + 1, \
             updated_at_ms = MAX(updated_at_ms + 1, ?2) \
         WHERE coordinator_session_id = ?1 AND state <> 'closed' \
         RETURNING swarm_id",
    )
    .bind(session_id)
    .bind(now_ms)
    .fetch_all(&mut **tx)
    .await?;
    for swarm_id in &active_swarms {
        sql::query(
            "UPDATE swarm_members \
             SET state = 'stopping', updated_at_ms = MAX(updated_at_ms + 1, ?2) \
             WHERE swarm_id = ?1 \
               AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
        )
        .bind(swarm_id)
        .bind(now_ms)
        .execute(&mut **tx)
        .await?;
        sql::query(
            "UPDATE swarm_tasks \
             SET status = 'pending', claimed_by_id = NULL, claimed_by_name = NULL, \
                 updated_at_ms = MAX(updated_at_ms + 1, ?2) \
             WHERE swarm_id = ?1 AND status = 'in_progress'",
        )
        .bind(swarm_id)
        .bind(now_ms)
        .execute(&mut **tx)
        .await?;
        sql::query(
            "UPDATE swarm_notices \
             SET state = 'consumed', reason = 'session_cleared', \
                 updated_at_ms = MAX(updated_at_ms + 1, ?2) \
             WHERE swarm_id = ?1 AND state = 'enqueued' AND dispatch_started_at_ms IS NULL",
        )
        .bind(swarm_id)
        .bind(now_ms)
        .execute(&mut **tx)
        .await?;
    }
    sql::query(
        "UPDATE swarm_notices \
         SET state = 'consumed', reason = 'session_cleared', \
             updated_at_ms = MAX(updated_at_ms + 1, ?2) \
         WHERE parent_session_id = ?1 AND state = 'enqueued' AND dispatch_started_at_ms IS NULL",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    sql::query(
        "UPDATE swarm_notices \
         SET state = 'unknown', reason = 'transcript_cleared', \
             updated_at_ms = MAX(updated_at_ms + 1, ?2) \
         WHERE parent_session_id = ?1 AND state = 'accepted'",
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
    pub async fn ensure_active_swarm(&self, req: EnsureSwarmRequest) -> Result<SwarmRecord> {
        dispatch!(self, ensure_active_swarm(req))
    }

    pub async fn active_swarm_for_coordinator(
        &self,
        coordinator_session_id: &str,
    ) -> Result<Option<SwarmRecord>> {
        dispatch!(self, active_swarm_for_coordinator(coordinator_session_id))
    }

    pub async fn latest_swarm_for_coordinator(
        &self,
        coordinator_session_id: &str,
    ) -> Result<Option<SwarmRecord>> {
        dispatch!(self, latest_swarm_for_coordinator(coordinator_session_id))
    }

    pub async fn swarm_by_id(&self, swarm_id: &str) -> Result<Option<SwarmRecord>> {
        dispatch!(self, swarm_by_id(swarm_id))
    }

    pub async fn admit_swarm_add(&self, req: AdmitSwarmAdd) -> Result<AdmitSwarmAddOutcome> {
        dispatch!(self, admit_swarm_add(req))
    }

    pub async fn mark_swarm_member_started(
        &self,
        member_id: &str,
        workspace_path: &str,
        branch_name: Option<&str>,
        brief_for_park: &str,
        now_ms: i64,
    ) -> Result<StartSwarmMemberOutcome> {
        dispatch!(
            self,
            mark_swarm_member_started(
                member_id,
                workspace_path,
                branch_name,
                brief_for_park,
                now_ms
            )
        )
    }

    pub async fn post_swarm_message(
        &self,
        req: PostSwarmMessage,
    ) -> Result<PostSwarmMessageOutcome> {
        dispatch!(self, post_swarm_message(req))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn read_swarm_messages(
        &self,
        swarm_id: &str,
        participant_id: &str,
        visible_channels: &[String],
        channel_filter: Option<&str>,
        since: Option<i64>,
        limit: i64,
        advance_cursors: bool,
        now_ms: i64,
    ) -> Result<ReadSwarmMessagesOutcome> {
        dispatch!(
            self,
            read_swarm_messages(
                swarm_id,
                participant_id,
                visible_channels,
                channel_filter,
                since,
                limit,
                advance_cursors,
                now_ms
            )
        )
    }

    pub async fn admit_swarm_wake(
        &self,
        swarm_id: &str,
        member_id: &str,
        now_ms: i64,
    ) -> Result<AdmitSwarmWakeOutcome> {
        dispatch!(self, admit_swarm_wake(swarm_id, member_id, now_ms))
    }

    pub async fn admit_coordinator_wake(
        &self,
        swarm_id: &str,
        now_ms: i64,
    ) -> Result<AdmitCoordinatorWakeOutcome> {
        dispatch!(self, admit_coordinator_wake(swarm_id, now_ms))
    }

    pub async fn withdraw_unstamped_swarm_notice(
        &self,
        parent_session_id: &str,
        completion_id: &str,
        reason: &str,
        revert_member_to_waiting: bool,
        now_ms: i64,
    ) -> Result<bool> {
        dispatch!(
            self,
            withdraw_unstamped_swarm_notice(
                parent_session_id,
                completion_id,
                reason,
                revert_member_to_waiting,
                now_ms
            )
        )
    }

    pub async fn list_deferred_wake_candidates(
        &self,
        runtime_machine_id: &str,
    ) -> Result<Vec<DeferredWakeCandidate>> {
        dispatch!(self, list_deferred_wake_candidates(runtime_machine_id))
    }

    pub async fn settle_swarm_member_turn(
        &self,
        member_id: &str,
        expected_turn_seq: i64,
        reply_preview: Option<&str>,
        now_ms: i64,
    ) -> Result<Option<(SwarmMemberRecord, Option<SwarmMessageRecord>)>> {
        dispatch!(
            self,
            settle_swarm_member_turn(member_id, expected_turn_seq, reply_preview, now_ms)
        )
    }

    pub async fn revert_swarm_member_working_to_waiting(
        &self,
        member_id: &str,
        now_ms: i64,
    ) -> Result<bool> {
        dispatch!(
            self,
            revert_swarm_member_working_to_waiting(member_id, now_ms)
        )
    }

    pub async fn set_swarm_write_fence(
        &self,
        coordinator_session_id: &str,
        fenced: bool,
        now_ms: i64,
    ) -> Result<Option<SwarmRecord>> {
        dispatch!(
            self,
            set_swarm_write_fence(coordinator_session_id, fenced, now_ms)
        )
    }

    pub async fn set_swarm_member_held(
        &self,
        swarm_id: &str,
        member_id: &str,
        held: bool,
        now_ms: i64,
    ) -> Result<Option<SwarmMemberRecord>> {
        dispatch!(
            self,
            set_swarm_member_held(swarm_id, member_id, held, now_ms)
        )
    }

    pub async fn set_swarm_title(
        &self,
        swarm_id: &str,
        title: &str,
        now_ms: i64,
    ) -> Result<Option<SwarmRecord>> {
        dispatch!(self, set_swarm_title(swarm_id, title, now_ms))
    }

    pub async fn set_swarm_plan(
        &self,
        swarm_id: &str,
        plan_json: &str,
        tasks_to_upsert: &[(String, String, String, String)],
        now_ms: i64,
    ) -> Result<Option<SwarmRecord>> {
        dispatch!(
            self,
            set_swarm_plan(swarm_id, plan_json, tasks_to_upsert, now_ms)
        )
    }

    pub async fn update_swarm_member_model(
        &self,
        swarm_id: &str,
        member_id: &str,
        model: &str,
        require_waiting: bool,
        now_ms: i64,
    ) -> Result<Option<SwarmMemberRecord>> {
        dispatch!(
            self,
            update_swarm_member_model(swarm_id, member_id, model, require_waiting, now_ms)
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn claim_next_swarm_task(
        &self,
        swarm_id: &str,
        member_id: &str,
        member_name: &str,
        visible_channels: &[String],
        channel_filter: Option<&str>,
        op: Option<(&str, &str, &str)>,
        now_ms: i64,
    ) -> Result<ClaimSwarmTaskOutcome> {
        dispatch!(
            self,
            claim_next_swarm_task(
                swarm_id,
                member_id,
                member_name,
                visible_channels,
                channel_filter,
                op,
                now_ms
            )
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn complete_swarm_task(
        &self,
        swarm_id: &str,
        task_id: &str,
        actor_participant_id: &str,
        actor_name: &str,
        summary: &str,
        op: Option<(&str, &str, &str)>,
        now_ms: i64,
    ) -> Result<CompleteSwarmTaskOutcome> {
        dispatch!(
            self,
            complete_swarm_task(
                swarm_id,
                task_id,
                actor_participant_id,
                actor_name,
                summary,
                op,
                now_ms
            )
        )
    }

    pub async fn mark_swarm_member_stopping(
        &self,
        swarm_id: &str,
        member_id: &str,
        error: Option<&str>,
        now_ms: i64,
    ) -> Result<Option<SwarmMemberRecord>> {
        dispatch!(
            self,
            mark_swarm_member_stopping(swarm_id, member_id, error, now_ms)
        )
    }

    pub async fn confirm_swarm_member_killed(
        &self,
        member_id: &str,
        now_ms: i64,
    ) -> Result<Option<SwarmMemberRecord>> {
        dispatch!(self, confirm_swarm_member_killed(member_id, now_ms))
    }

    pub async fn confirm_swarm_member_failed(
        &self,
        member_id: &str,
        error: &str,
        now_ms: i64,
    ) -> Result<Option<SwarmMemberRecord>> {
        dispatch!(self, confirm_swarm_member_failed(member_id, error, now_ms))
    }

    pub async fn mark_swarm_closing(
        &self,
        swarm_id: &str,
        now_ms: i64,
    ) -> Result<Option<SwarmRecord>> {
        dispatch!(self, mark_swarm_closing(swarm_id, now_ms))
    }

    pub async fn mark_swarm_closing_for_coordinator(
        &self,
        coordinator_session_id: &str,
        now_ms: i64,
    ) -> Result<Option<SwarmRecord>> {
        dispatch!(
            self,
            mark_swarm_closing_for_coordinator(coordinator_session_id, now_ms)
        )
    }

    pub async fn try_mark_swarm_closed(&self, swarm_id: &str, now_ms: i64) -> Result<bool> {
        dispatch!(self, try_mark_swarm_closed(swarm_id, now_ms))
    }

    pub async fn try_record_stall_and_post(
        &self,
        swarm_id: &str,
        expected_latest_seq: i64,
        body: &str,
        now_ms: i64,
    ) -> Result<Option<SwarmMessageRecord>> {
        dispatch!(
            self,
            try_record_stall_and_post(swarm_id, expected_latest_seq, body, now_ms)
        )
    }

    pub async fn soft_delete_swarm_member_session(
        &self,
        session_id: &str,
        now_ms: i64,
    ) -> Result<()> {
        dispatch!(self, soft_delete_swarm_member_session(session_id, now_ms))
    }

    pub async fn list_swarm_members(&self, swarm_id: &str) -> Result<Vec<SwarmMemberRecord>> {
        dispatch!(self, list_swarm_members(swarm_id))
    }

    pub async fn swarm_member_by_id(&self, member_id: &str) -> Result<Option<SwarmMemberRecord>> {
        dispatch!(self, swarm_member_by_id(member_id))
    }

    pub async fn swarm_member_by_session_id(
        &self,
        session_id: &str,
    ) -> Result<Option<SwarmMemberRecord>> {
        dispatch!(self, swarm_member_by_session_id(session_id))
    }

    pub async fn swarm_member_by_active_name(
        &self,
        swarm_id: &str,
        name: &str,
    ) -> Result<Option<SwarmMemberRecord>> {
        dispatch!(self, swarm_member_by_active_name(swarm_id, name))
    }

    pub async fn list_swarm_tasks(&self, swarm_id: &str) -> Result<Vec<SwarmTaskRecord>> {
        dispatch!(self, list_swarm_tasks(swarm_id))
    }

    pub async fn list_swarm_cursors(
        &self,
        swarm_id: &str,
        participant_id: Option<&str>,
    ) -> Result<Vec<SwarmReadCursorRecord>> {
        dispatch!(self, list_swarm_cursors(swarm_id, participant_id))
    }

    pub async fn swarm_notice(
        &self,
        parent_session_id: &str,
        completion_id: &str,
    ) -> Result<Option<SwarmNoticeRecord>> {
        dispatch!(self, swarm_notice(parent_session_id, completion_id))
    }

    pub async fn active_swarm_notice_for_participant(
        &self,
        swarm_id: &str,
        participant_id: &str,
    ) -> Result<Option<SwarmNoticeRecord>> {
        dispatch!(
            self,
            active_swarm_notice_for_participant(swarm_id, participant_id)
        )
    }

    pub async fn unsettled_swarm_notices_page(
        &self,
        after: Option<(i64, &str)>,
        limit: i64,
    ) -> Result<Vec<SwarmNoticeRecord>> {
        dispatch!(
            self,
            unsettled_swarm_notices_page(after, limit.clamp(1, 200))
        )
    }

    pub async fn non_terminal_or_unconfirmed_swarm_members(
        &self,
    ) -> Result<Vec<SwarmMemberRecord>> {
        dispatch!(self, non_terminal_or_unconfirmed_swarm_members())
    }

    pub async fn active_or_unconfirmed_swarm_members_for_account(
        &self,
        provider_account_id: &str,
    ) -> Result<Vec<SwarmMemberRecord>> {
        dispatch!(
            self,
            active_or_unconfirmed_swarm_members_for_account(provider_account_id)
        )
    }

    pub async fn non_closed_swarms(&self) -> Result<Vec<SwarmRecord>> {
        dispatch!(self, non_closed_swarms())
    }

    pub async fn list_swarm_channels(&self, swarm_id: &str) -> Result<Vec<String>> {
        dispatch!(self, list_swarm_channels(swarm_id))
    }

    pub async fn read_swarm_messages_tail(
        &self,
        swarm_id: &str,
        channel_filter: Option<&str>,
        limit: i64,
    ) -> Result<ReadSwarmMessagesOutcome> {
        dispatch!(
            self,
            read_swarm_messages_tail(swarm_id, channel_filter, limit)
        )
    }

    pub async fn release_stuck_swarm_notice(
        &self,
        swarm_id: &str,
        completion_id: &str,
        revert_member_to_waiting: bool,
        reason: &str,
        now_ms: i64,
    ) -> Result<bool> {
        dispatch!(
            self,
            release_stuck_swarm_notice(
                swarm_id,
                completion_id,
                revert_member_to_waiting,
                reason,
                now_ms
            )
        )
    }

    pub async fn all_swarm_member_policies(
        &self,
    ) -> Result<Vec<(String, matrix_wire::runtime_wire::SwarmLaunchPolicy)>> {
        dispatch!(self, all_swarm_member_policies())
    }

    pub async fn lookup_swarm_operation(
        &self,
        caller_session_id: &str,
        operation_id: &str,
        action: &str,
        args_hash: &str,
    ) -> Result<SwarmOperationLookup> {
        dispatch!(
            self,
            lookup_swarm_operation(caller_session_id, operation_id, action, args_hash)
        )
    }

    pub async fn record_swarm_operation(&self, rec: SwarmOperationRecord) -> Result<()> {
        dispatch!(self, record_swarm_operation(rec))
    }

    pub async fn get_swarm_receipt(
        &self,
        caller_session_id: &str,
        operation_id: &str,
    ) -> Result<Option<serde_json::Value>> {
        dispatch!(self, get_swarm_receipt(caller_session_id, operation_id))
    }
}
