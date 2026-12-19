//! Message board, per-channel read/delivery cursors, and capacity-gated wakeup
//! admission queries for Stage 3 Cowboy-Hosted Swarm (PostgreSQL + SQLite parity).

use crate::store::observed_sql as sql;
use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;

use super::types::{
    ALL_MENTION_COOLDOWN_MS, AdmitCoordinatorWakeOutcome, AdmitSwarmWakeOutcome,
    BOARD_BODY_MAX_BYTES, COORDINATOR_PARTICIPANT_ID, DeferredWakeCandidate,
    MAX_ACTIVE_WORKERS_PER_SWARM, PostSwarmMessage, PostSwarmMessageOutcome,
    ReadSwarmMessagesOutcome, SwarmMemberState, SwarmMessageRecord, SwarmSenderKind, SwarmState,
    WAKE_COOLDOWN_MS, completion_id_for_swarm_wake,
};
use crate::store::PostgresStorage;
use crate::store::background_commands::sanitize_store_text;
use crate::store::child_capacity::{
    MachineChildCapRejection, check_account_active_pg, check_account_active_sqlite,
    check_machine_child_caps_pg, check_machine_child_caps_sqlite, lock_runtime_machine_cap_pg,
    lock_runtime_machine_cap_sqlite,
};
use crate::store::sqlite::SqliteStorage;

use super::queries::{
    CURSOR_COLS, CursorRow, MEMBER_COLS, MESSAGE_COLS, MemberRow, MessageRow, NOTICE_COLS,
    NoticeRow, SWARM_COLS, SwarmRow, build_contiguous_digest,
};

fn format_member_wake_notice_text(
    member: &super::types::SwarmMemberRecord,
    digest_text: String,
) -> String {
    // If this worker was parked at start (turn_count == 0), deliver its full
    // persisted Turn-1 spec (<cowboy_swarm_member>, fork snapshot, untruncated
    // brief) ahead of the board digest.
    if member.turn_count == 0
        && let Some(spec) = member
            .initial_prompt
            .as_deref()
            .filter(|s| !s.trim().is_empty())
    {
        format!("{spec}\n\n{digest_text}")
    } else {
        digest_text
    }
}

macro_rules! swarm_board_impl {
    (
        $backend:ty,
        $db:ty,
        $begin:literal,
        $for_update:literal,
        $max_fn:literal,
        $lock_cap:ident,
        $check_account:ident,
        $check_caps:ident
    ) => {
        impl $backend {
            async fn add_channel_to_member_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                swarm_id: &str,
                member_id: &str,
                channel: &str,
                now_ms: i64,
            ) -> Result<()> {
                let raw: Option<String> = sql::query_scalar(
                    "SELECT channels_json FROM swarm_members \
                     WHERE swarm_id = $1 AND member_id = $2",
                )
                .bind(swarm_id)
                .bind(member_id)
                .fetch_optional(&mut **tx)
                .await?;
                let Some(raw) = raw else {
                    return Ok(());
                };
                let mut channels: BTreeSet<String> = serde_json::from_str::<Vec<String>>(&raw)
                    .unwrap_or_else(|_| vec!["main".to_owned()])
                    .into_iter()
                    .collect();
                if channels.insert(channel.to_owned()) {
                    let updated: Vec<String> = channels.into_iter().collect();
                    let json = serde_json::to_string(&updated)?;
                    let sql = format!(
                        "UPDATE swarm_members SET channels_json = $3, \
                         updated_at_ms = {}(updated_at_ms + 1, $4) \
                         WHERE swarm_id = $1 AND member_id = $2",
                        $max_fn
                    );
                    sql::query(&sql)
                        .bind(swarm_id)
                        .bind(member_id)
                        .bind(&json)
                        .bind(now_ms)
                        .execute(&mut **tx)
                        .await?;
                }
                Self::seed_cursor_tx(tx, swarm_id, member_id, channel, now_ms).await?;
                Ok(())
            }

            #[allow(clippy::too_many_lines)]
            pub(super) async fn post_swarm_message(
                &self,
                req: PostSwarmMessage,
            ) -> Result<PostSwarmMessageOutcome> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "swarms::post_swarm_message").await?;
                let sw_sql = format!(
                    "SELECT {SWARM_COLS} FROM swarms WHERE swarm_id = $1{}",
                    $for_update
                );
                let swarm = sql::query_as::<_, SwarmRow>(&sw_sql)
                    .bind(&req.swarm_id)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("swarm not found"))?
                    .decode()?;
                if swarm.state != SwarmState::Active {
                    anyhow::bail!("swarm is not active");
                }
                if let Some(op_id) = req.operation_id.as_deref() {
                    let replay_sql = format!(
                        "SELECT {MESSAGE_COLS} FROM swarm_messages \
                         WHERE swarm_id = $1 AND sender_participant_id = $2 AND operation_id = $3"
                    );
                    if let Some(row) = sql::query_as::<_, MessageRow>(&replay_sql)
                        .bind(&req.swarm_id)
                        .bind(&req.sender_participant_id)
                        .bind(op_id)
                        .fetch_optional(&mut *tx)
                        .await?
                    {
                        sql::commit(tx).await?;
                        return Ok(PostSwarmMessageOutcome {
                            message: row.decode()?,
                            replayed: true,
                            all_mention_throttled: false,
                        });
                    }
                }
                let all_mention_throttled = req.is_non_coordinator_all_mention
                    && swarm
                        .last_all_mention_at_ms
                        .is_some_and(|prev| req.now_ms.saturating_sub(prev) < ALL_MENTION_COOLDOWN_MS);
                let next_seq = swarm.next_message_seq + 1;
                let update_coord_post =
                    req.sender_participant_id == COORDINATOR_PARTICIPANT_ID;
                let upd_sw = format!(
                    "UPDATE swarms \
                     SET next_message_seq = $2, \
                         coordinator_last_post_seq = CASE WHEN $3 THEN $2 ELSE coordinator_last_post_seq END, \
                         last_all_mention_at_ms = CASE WHEN $4 THEN $5 ELSE last_all_mention_at_ms END, \
                         last_activity_at_ms = {}(last_activity_at_ms, $5), \
                         updated_at_ms = {}(updated_at_ms + 1, $5) \
                     WHERE swarm_id = $1",
                    $max_fn, $max_fn
                );
                sql::query(&upd_sw)
                    .bind(&req.swarm_id)
                    .bind(next_seq)
                    .bind(update_coord_post)
                    .bind(req.is_non_coordinator_all_mention && !all_mention_throttled)
                    .bind(req.now_ms)
                    .execute(&mut *tx)
                    .await?;
                let safe_body = sanitize_store_text(&req.body, BOARD_BODY_MAX_BYTES);
                let mentions_json = serde_json::to_string(&req.mentions)?;
                let ins_sql = format!(
                    "INSERT INTO swarm_messages \
                     (swarm_id, seq, channel, sender_participant_id, sender_name, sender_kind, \
                      body, mentions_json, screenshot_json, operation_id, created_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
                     RETURNING {MESSAGE_COLS}"
                );
                let msg = sql::query_as::<_, MessageRow>(&ins_sql)
                    .bind(&req.swarm_id)
                    .bind(next_seq)
                    .bind(&req.channel)
                    .bind(&req.sender_participant_id)
                    .bind(&req.sender_name)
                    .bind(req.sender_kind.as_str())
                    .bind(&safe_body)
                    .bind(&mentions_json)
                    .bind(req.screenshot_json.as_deref())
                    .bind(req.operation_id.as_deref())
                    .bind(req.now_ms)
                    .fetch_one(&mut *tx)
                    .await?
                    .decode()?;
                // Posting NEVER advances last_read_seq or delivered_seq!
                // Update only sender's last_post_seq / last_post_at_ms and channel membership.
                if req.sender_kind == SwarmSenderKind::Worker {
                    let upd_sender = format!(
                        "UPDATE swarm_members \
                         SET last_post_seq = $2, last_post_at_ms = $3, \
                             updated_at_ms = {}(updated_at_ms + 1, $3) \
                         WHERE swarm_id = $1 AND member_id = $4",
                        $max_fn
                    );
                    sql::query(&upd_sender)
                        .bind(&req.swarm_id)
                        .bind(next_seq)
                        .bind(req.now_ms)
                        .bind(&req.sender_participant_id)
                        .execute(&mut *tx)
                        .await?;
                    if req.channel != "main" {
                        Self::add_channel_to_member_tx(
                            &mut tx,
                            &req.swarm_id,
                            &req.sender_participant_id,
                            &req.channel,
                            req.now_ms,
                        )
                        .await?;
                    }
                }
                if !all_mention_throttled {
                    Self::notify_post_targets_tx(&mut tx, &req, next_seq).await?;
                }
                sql::commit(tx).await?;
                Ok(PostSwarmMessageOutcome {
                    message: msg,
                    replayed: false,
                    all_mention_throttled,
                })
            }

            async fn notify_post_targets_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                req: &PostSwarmMessage,
                next_seq: i64,
            ) -> Result<()> {
                for target_id in &req.target_participant_ids {
                    if target_id == &req.sender_participant_id {
                        continue;
                    }
                    if target_id != COORDINATOR_PARTICIPANT_ID && req.channel != "main" {
                        Self::add_channel_to_member_tx(
                            tx,
                            &req.swarm_id,
                            target_id,
                            &req.channel,
                            req.now_ms,
                        )
                        .await?;
                    }
                    Self::bump_pending_wake_tx(
                        tx,
                        &req.swarm_id,
                        target_id,
                        &req.channel,
                        next_seq,
                        req.now_ms,
                    )
                    .await?;
                    if target_id != COORDINATOR_PARTICIPANT_ID
                        && req
                            .clear_held_target_ids
                            .iter()
                            .any(|id| id == target_id)
                    {
                        let unhold = format!(
                            "UPDATE swarm_members SET held = $3, \
                             updated_at_ms = {}(updated_at_ms + 1, $4) \
                             WHERE swarm_id = $1 AND member_id = $2 AND held = $5",
                            $max_fn
                        );
                        sql::query(&unhold)
                            .bind(&req.swarm_id)
                            .bind(target_id)
                            .bind(false)
                            .bind(req.now_ms)
                            .bind(true)
                            .execute(&mut **tx)
                            .await?;
                    }
                }
                Ok(())
            }

            /// Read board messages with contiguous-only cursor UPSERT:
            /// - `since` defaults to `MIN(last_read_seq)` across queried visible channels (0 if missing).
            /// - Each queried channel `c` UPSERTs `last_read_seq` and `delivered_seq`
            ///   ONLY IF `effective_since <= existing_last_read_seq` (caller jump/peek never skips unread mentions).
            #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
            pub(super) async fn read_swarm_messages(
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
                let bounded_limit = limit.clamp(1, 100);
                let mut tx = sql::labeled_begin(&self.pool, $begin, "swarms::read_swarm_messages").await?;
                let queried_channels: Vec<String> = match channel_filter {
                    Some(ch) => vec![ch.to_owned()],
                    None => {
                        if visible_channels.is_empty() {
                            // Coordinator reads all channels present in messages + "main".
                            let mut all: BTreeSet<String> = BTreeSet::new();
                            all.insert("main".to_owned());
                            let msg_chs: Vec<String> = sql::query_scalar(
                                "SELECT DISTINCT channel FROM swarm_messages WHERE swarm_id = $1",
                            )
                            .bind(swarm_id)
                            .fetch_all(&mut *tx)
                            .await?;
                            for c in msg_chs {
                                all.insert(c);
                            }
                            let cur_chs: Vec<String> = sql::query_scalar(
                                "SELECT channel FROM swarm_read_cursors \
                                 WHERE swarm_id = $1 AND participant_id = $2",
                            )
                            .bind(swarm_id)
                            .bind(participant_id)
                            .fetch_all(&mut *tx)
                            .await?;
                            for c in cur_chs {
                                all.insert(c);
                            }
                            all.into_iter().collect()
                        } else {
                            visible_channels.to_vec()
                        }
                    }
                };
                let existing_rows: Vec<CursorRow> = sql::query_as(&format!(
                    "SELECT {CURSOR_COLS} FROM swarm_read_cursors \
                     WHERE swarm_id = $1 AND participant_id = $2"
                ))
                .bind(swarm_id)
                .bind(participant_id)
                .fetch_all(&mut *tx)
                .await?;
                let existing_map: BTreeMap<String, i64> = existing_rows
                    .into_iter()
                    .map(|r| (r.channel, r.last_read_seq))
                    .collect();
                let effective_since = since.unwrap_or_else(|| {
                    queried_channels
                        .iter()
                        .map(|ch| existing_map.get(ch).copied().unwrap_or(0))
                        .min()
                        .unwrap_or(0)
                });
                let messages: Vec<SwarmMessageRecord> = if let Some(ch) = channel_filter {
                    let sql = format!(
                        "SELECT {MESSAGE_COLS} FROM swarm_messages \
                         WHERE swarm_id = $1 AND channel = $2 AND seq > $3 \
                         ORDER BY seq ASC LIMIT $4"
                    );
                    sql::query_as::<_, MessageRow>(&sql)
                        .bind(swarm_id)
                        .bind(ch)
                        .bind(effective_since)
                        .bind(bounded_limit)
                        .fetch_all(&mut *tx)
                        .await?
                        .into_iter()
                        .map(MessageRow::decode)
                        .collect::<Result<Vec<_>>>()?
                } else if visible_channels.is_empty() {
                    let sql = format!(
                        "SELECT {MESSAGE_COLS} FROM swarm_messages \
                         WHERE swarm_id = $1 AND seq > $2 \
                         ORDER BY seq ASC LIMIT $3"
                    );
                    sql::query_as::<_, MessageRow>(&sql)
                        .bind(swarm_id)
                        .bind(effective_since)
                        .bind(bounded_limit)
                        .fetch_all(&mut *tx)
                        .await?
                        .into_iter()
                        .map(MessageRow::decode)
                        .collect::<Result<Vec<_>>>()?
                } else {
                    // Push visible channel filter + LIMIT directly into SQL so long-lived
                    // boards never materialize full history into memory.
                    let mut qb = sqlx::QueryBuilder::<$db>::new(format!(
                        "SELECT {MESSAGE_COLS} FROM swarm_messages WHERE swarm_id = "
                    ));
                    qb.push_bind(swarm_id)
                        .push(" AND seq > ")
                        .push_bind(effective_since)
                        .push(" AND channel IN (");
                    let mut sep = qb.separated(", ");
                    for ch in visible_channels {
                        sep.push_bind(ch.as_str());
                    }
                    sep.push_unseparated(") ORDER BY seq ASC LIMIT ");
                    qb.push_bind(bounded_limit);
                    sql::wrap(qb.build_query_as::<MessageRow>())
                        .fetch_all(&mut *tx)
                        .await?
                        .into_iter()
                        .map(MessageRow::decode)
                        .collect::<Result<Vec<_>>>()?
                };
                let highest_returned_seq = messages.last().map_or(effective_since, |m| m.seq);
                let cursors_advanced = advance_cursors
                    && !messages.is_empty()
                    && Self::advance_read_cursors_tx(
                        &mut tx,
                        swarm_id,
                        participant_id,
                        &queried_channels,
                        &existing_map,
                        effective_since,
                        highest_returned_seq,
                        now_ms,
                    )
                    .await?;
                if cursors_advanced && participant_id == COORDINATOR_PARTICIPANT_ID {
                    Self::withdraw_fully_covered_coordinator_notice_tx(&mut tx, swarm_id, now_ms)
                        .await?;
                }
                sql::commit(tx).await?;
                Ok(ReadSwarmMessagesOutcome {
                    messages,
                    effective_since,
                    highest_returned_seq,
                    cursors_advanced,
                })
            }

            /// Withdraw an unstamped `enqueued` Coordinator notice ONLY when EVERY
            /// channel entry in `covered_cursors_json` is covered by the Coordinator's
            /// updated `last_read_seq` inside the same transaction.
            async fn withdraw_fully_covered_coordinator_notice_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                swarm_id: &str,
                now_ms: i64,
            ) -> Result<bool> {
                let notice_row: Option<(String, String)> = sql::query_as(
                    "SELECT completion_id, covered_cursors_json FROM swarm_notices \
                     WHERE swarm_id = $1 AND target_participant_id = $2 \
                       AND state = 'enqueued' AND dispatch_started_at_ms IS NULL \
                     LIMIT 1",
                )
                .bind(swarm_id)
                .bind(COORDINATOR_PARTICIPANT_ID)
                .fetch_optional(&mut **tx)
                .await?;
                let Some((completion_id, covered_json)) = notice_row else {
                    return Ok(false);
                };
                let covered: BTreeMap<String, i64> =
                    serde_json::from_str(&covered_json).unwrap_or_default();
                if covered.is_empty() {
                    return Ok(false);
                }
                let updated_rows: Vec<(String, i64)> = sql::query_as(
                    "SELECT channel, last_read_seq FROM swarm_read_cursors \
                     WHERE swarm_id = $1 AND participant_id = $2",
                )
                .bind(swarm_id)
                .bind(COORDINATOR_PARTICIPANT_ID)
                .fetch_all(&mut **tx)
                .await?;
                let updated_map: BTreeMap<String, i64> = updated_rows.into_iter().collect();
                let all_covered = covered
                    .iter()
                    .all(|(ch, &cov_seq)| updated_map.get(ch).copied().unwrap_or(0) >= cov_seq);
                if !all_covered {
                    return Ok(false);
                }
                let sql = format!(
                    "UPDATE swarm_notices \
                     SET state = 'consumed', reason = 'already_read', \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE swarm_id = $1 AND completion_id = $2 \
                       AND state = 'enqueued' AND dispatch_started_at_ms IS NULL",
                    $max_fn
                );
                let res = sql::query(&sql)
                    .bind(swarm_id)
                    .bind(&completion_id)
                    .bind(now_ms)
                    .execute(&mut **tx)
                    .await?;
                Ok(res.rows_affected() > 0)
            }

            /// Read the latest `limit` board messages in chronological order
            /// (read-only tail view for the Owner Tasks Pane UI; never advances cursors).
            pub(super) async fn read_swarm_messages_tail(
                &self,
                swarm_id: &str,
                channel_filter: Option<&str>,
                limit: i64,
            ) -> Result<ReadSwarmMessagesOutcome> {
                let bounded_limit = limit.clamp(1, 100);
                let mut rows: Vec<SwarmMessageRecord> = if let Some(ch) = channel_filter {
                    let sql = format!(
                        "SELECT {MESSAGE_COLS} FROM swarm_messages \
                         WHERE swarm_id = $1 AND channel = $2 \
                         ORDER BY seq DESC LIMIT $3"
                    );
                    sql::query_as::<_, MessageRow>(&sql)
                        .bind(swarm_id)
                        .bind(ch)
                        .bind(bounded_limit)
                        .fetch_all(&self.pool)
                        .await?
                        .into_iter()
                        .map(MessageRow::decode)
                        .collect::<Result<Vec<_>>>()?
                } else {
                    let sql = format!(
                        "SELECT {MESSAGE_COLS} FROM swarm_messages \
                         WHERE swarm_id = $1 \
                         ORDER BY seq DESC LIMIT $2"
                    );
                    sql::query_as::<_, MessageRow>(&sql)
                        .bind(swarm_id)
                        .bind(bounded_limit)
                        .fetch_all(&self.pool)
                        .await?
                        .into_iter()
                        .map(MessageRow::decode)
                        .collect::<Result<Vec<_>>>()?
                };
                rows.reverse();
                let effective_since = rows.first().map_or(0, |m| m.seq.saturating_sub(1));
                let highest_returned_seq = rows.last().map_or(0, |m| m.seq);
                Ok(ReadSwarmMessagesOutcome {
                    messages: rows,
                    effective_since,
                    highest_returned_seq,
                    cursors_advanced: false,
                })
            }

            #[allow(clippy::too_many_arguments)]
            async fn advance_read_cursors_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                swarm_id: &str,
                participant_id: &str,
                queried_channels: &[String],
                existing_map: &BTreeMap<String, i64>,
                effective_since: i64,
                highest_returned_seq: i64,
                now_ms: i64,
            ) -> Result<bool> {
                let mut cursors_advanced = false;
                let upsert_sql = format!(
                    "INSERT INTO swarm_read_cursors \
                     (swarm_id, participant_id, channel, last_read_seq, delivered_seq, pending_wake_seq, updated_at_ms) \
                     VALUES ($1, $2, $3, $4, $4, 0, $5) \
                     ON CONFLICT (swarm_id, participant_id, channel) DO UPDATE SET \
                      last_read_seq = {}(swarm_read_cursors.last_read_seq, excluded.last_read_seq), \
                      delivered_seq = {}(swarm_read_cursors.delivered_seq, excluded.delivered_seq), \
                      updated_at_ms = {}(swarm_read_cursors.updated_at_ms + 1, excluded.updated_at_ms)",
                    $max_fn, $max_fn, $max_fn
                );
                for ch in queried_channels {
                    let existing_seq = existing_map.get(ch).copied().unwrap_or(0);
                    if effective_since <= existing_seq && highest_returned_seq > existing_seq {
                        sql::query(&upsert_sql)
                            .bind(swarm_id)
                            .bind(participant_id)
                            .bind(ch)
                            .bind(highest_returned_seq)
                            .bind(now_ms)
                            .execute(&mut **tx)
                            .await?;
                        cursors_advanced = true;
                    }
                }
                Ok(cursors_advanced)
            }

            async fn collect_undelivered_messages_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                swarm_id: &str,
                participant_id: &str,
                visible_channels: Option<&[String]>,
            ) -> Result<Vec<SwarmMessageRecord>> {
                let cursors: Vec<CursorRow> = sql::query_as(&format!(
                    "SELECT {CURSOR_COLS} FROM swarm_read_cursors \
                     WHERE swarm_id = $1 AND participant_id = $2 \
                       AND pending_wake_seq > last_read_seq \
                       AND pending_wake_seq > delivered_seq"
                ))
                .bind(swarm_id)
                .bind(participant_id)
                .fetch_all(&mut **tx)
                .await?;
                if cursors.is_empty() {
                    return Ok(Vec::new());
                }
                let vis_set: Option<BTreeSet<&str>> = visible_channels
                    .map(|chs| chs.iter().map(String::as_str).collect());
                let mut per_ch_floor: BTreeMap<String, i64> = BTreeMap::new();
                for c in cursors {
                    if let Some(vis) = &vis_set
                        && !vis.contains(c.channel.as_str())
                    {
                        continue;
                    }
                    let floor = c.last_read_seq.max(c.delivered_seq);
                    if c.pending_wake_seq > floor {
                        per_ch_floor.insert(c.channel, floor);
                    }
                }
                if per_ch_floor.is_empty() {
                    return Ok(Vec::new());
                }
                // Push exact per-channel seq predicates + bounded LIMIT directly into SQL
                // so wakeup digest construction never scans full board history.
                let mut qb = sqlx::QueryBuilder::<$db>::new(format!(
                    "SELECT {MESSAGE_COLS} FROM swarm_messages WHERE swarm_id = "
                ));
                qb.push_bind(swarm_id).push(" AND (");
                for (idx, (ch, floor)) in per_ch_floor.iter().enumerate() {
                    if idx > 0 {
                        qb.push(" OR ");
                    }
                    qb.push("(channel = ")
                        .push_bind(ch.as_str())
                        .push(" AND seq > ")
                        .push_bind(*floor)
                        .push(")");
                }
                qb.push(") ORDER BY seq ASC LIMIT ")
                    .push_bind(64_i64);
                let rows: Vec<MessageRow> = sql::wrap(qb.build_query_as::<MessageRow>())
                    .fetch_all(&mut **tx)
                    .await?;
                rows.into_iter().map(MessageRow::decode).collect()
            }

            async fn has_active_swarm_notice_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                swarm_id: &str,
                participant_id: &str,
            ) -> Result<bool> {
                let active: Option<i32> = sql::query_scalar(
                    "SELECT 1 FROM swarm_notices \
                     WHERE swarm_id = $1 AND target_participant_id = $2 \
                       AND (state IN ('enqueued', 'accepted') \
                            OR (state = 'unknown' AND reason IN ('worker_stopped', 'turn_unconfirmed', 'dispatch_unconfirmed')))",
                )
                .bind(swarm_id)
                .bind(participant_id)
                .fetch_optional(&mut **tx)
                .await?;
                Ok(active.is_some())
            }

            async fn notify_member_budget_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                swarm_id: &str,
                member: &super::types::SwarmMemberRecord,
                max_turns: i64,
                now_ms: i64,
            ) -> Result<bool> {
                if member.budget_notified_at_ms.is_some() {
                    return Ok(false);
                }
                sql::query(
                    "UPDATE swarm_members SET budget_notified_at_ms = $3 \
                     WHERE swarm_id = $1 AND member_id = $2",
                )
                .bind(swarm_id)
                .bind(&member.member_id)
                .bind(now_ms)
                .execute(&mut **tx)
                .await?;
                let _ = Self::append_system_message_tx(
                    tx,
                    swarm_id,
                    "main",
                    &format!(
                        "[Swarm Budget] Worker @{} reached its turn limit ({}/{}). Automatic wakeups paused for this worker.",
                        member.name, member.turn_count, max_turns
                    ),
                    &[COORDINATOR_PARTICIPANT_ID.to_owned()],
                    &[COORDINATOR_PARTICIPANT_ID.to_owned()],
                    now_ms,
                )
                .await?;
                Ok(true)
            }

            async fn notify_swarm_budget_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                swarm: &super::types::SwarmRecord,
                now_ms: i64,
            ) -> Result<Option<SwarmMessageRecord>> {
                if swarm.budget_notified_at_ms.is_some() {
                    return Ok(None);
                }
                sql::query("UPDATE swarms SET budget_notified_at_ms = $2 WHERE swarm_id = $1")
                    .bind(&swarm.swarm_id)
                    .bind(now_ms)
                    .execute(&mut **tx)
                    .await?;
                let msg = Self::append_system_message_tx(
                    tx,
                    &swarm.swarm_id,
                    "main",
                    &format!(
                        "[Swarm Budget] Swarm reached its total wakeup budget ({}/{}). Automatic wakeups paused.",
                        swarm.total_wakeups, swarm.max_total_wakeups
                    ),
                    &[COORDINATOR_PARTICIPANT_ID.to_owned()],
                    &[COORDINATOR_PARTICIPANT_ID.to_owned()],
                    now_ms,
                )
                .await?;
                Ok(Some(msg))
            }

            #[allow(clippy::too_many_arguments)]
            pub(super) async fn insert_swarm_notice_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                completion_id: &str,
                swarm_id: &str,
                parent_session_id: &str,
                target_participant_id: &str,
                target_seq: i64,
                covered_json: &str,
                clear_generation: i64,
                notice_text: &str,
                now_ms: i64,
            ) -> Result<super::types::SwarmNoticeRecord> {
                let ins_notice = format!(
                    "INSERT INTO swarm_notices \
                     (completion_id, swarm_id, parent_session_id, target_participant_id, \
                      target_seq, covered_cursors_json, clear_generation, state, notice_text, \
                      created_at_ms, updated_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, 'enqueued', $8, $9, $9) \
                     RETURNING {NOTICE_COLS}"
                );
                sql::query_as::<_, NoticeRow>(&ins_notice)
                    .bind(completion_id)
                    .bind(swarm_id)
                    .bind(parent_session_id)
                    .bind(target_participant_id)
                    .bind(target_seq)
                    .bind(covered_json)
                    .bind(clear_generation)
                    .bind(notice_text)
                    .bind(now_ms)
                    .fetch_one(&mut **tx)
                    .await?
                    .decode()
            }

            /// Capacity-gated worker wake admission (`waiting -> working`) under
            /// the global lock order: advisory machine lock -> account registry ->
            /// swarm & member rows -> cap counts + immutable notice insert.
            #[allow(clippy::too_many_lines)]
            pub(super) async fn admit_swarm_wake(
                &self,
                swarm_id: &str,
                member_id: &str,
                now_ms: i64,
            ) -> Result<AdmitSwarmWakeOutcome> {
                // Pre-read routing keys outside the advisory lock so we lock in exact global order.
                let pre: Option<(String, String, String)> = sql::query_as(
                    "SELECT runtime_machine_id, owner_user_id, provider_account_id \
                     FROM swarm_members WHERE swarm_id = $1 AND member_id = $2",
                )
                .bind(swarm_id)
                .bind(member_id)
                .fetch_optional(&self.pool)
                .await?;
                let Some((runtime_machine_id, owner_user_id, provider_account_id)) = pre else {
                    return Ok(AdmitSwarmWakeOutcome::NotWaiting);
                };
                let mut tx = sql::labeled_begin(&self.pool, $begin, "swarms::admit_swarm_wake").await?;
                // Step 1: advisory lock on runtime_machine_id.
                $lock_cap(&mut tx, &runtime_machine_id).await?;
                // Step 2: account registry row lock.
                if !$check_account(&mut tx, &owner_user_id, &provider_account_id).await? {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSwarmWakeOutcome::AccountUnavailable);
                }
                // Step 3: swarm & member row locks.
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
                    return Ok(AdmitSwarmWakeOutcome::SwarmNotActive);
                };
                let swarm = sw_row.decode()?;
                if swarm.state != SwarmState::Active {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSwarmWakeOutcome::SwarmNotActive);
                }
                let m_sql = format!(
                    "SELECT {MEMBER_COLS} FROM swarm_members WHERE swarm_id = $1 AND member_id = $2{}",
                    $for_update
                );
                let Some(m_row) = sql::query_as::<_, MemberRow>(&m_sql)
                    .bind(swarm_id)
                    .bind(member_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSwarmWakeOutcome::NotWaiting);
                };
                let member = m_row.decode()?;
                if member.state != SwarmMemberState::Waiting {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSwarmWakeOutcome::NotWaiting);
                }
                if member.held {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSwarmWakeOutcome::Held);
                }
                if member.enable_write_tools && swarm.write_fence {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSwarmWakeOutcome::WriteFenced);
                }
                if Self::has_active_swarm_notice_tx(&mut tx, swarm_id, member_id).await? {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSwarmWakeOutcome::ActiveNoticeInFlight);
                }
                let candidates = Self::collect_undelivered_messages_tx(
                    &mut tx,
                    swarm_id,
                    member_id,
                    Some(&member.channels),
                )
                .await?;
                let Some((digest_text, target_seq, covered)) =
                    build_contiguous_digest(swarm_id, &format!("@{}", member.name), &candidates)
                else {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSwarmWakeOutcome::NothingUndelivered);
                };
                let notice_text = format_member_wake_notice_text(&member, digest_text);
                if member
                    .last_wake_dispatched_at_ms
                    .is_some_and(|prev| now_ms.saturating_sub(prev) < WAKE_COOLDOWN_MS)
                {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSwarmWakeOutcome::Cooldown);
                }
                // Budget checks with persisted dedupe (system board message, zero notice collision).
                if member.turn_count >= swarm.max_turns_per_member {
                    let alert_posted = Self::notify_member_budget_tx(
                        &mut tx,
                        swarm_id,
                        &member,
                        swarm.max_turns_per_member,
                        now_ms,
                    )
                    .await?;
                    sql::commit(tx).await?;
                    return Ok(AdmitSwarmWakeOutcome::MemberBudgetExhausted { alert_posted });
                }
                if swarm.total_wakeups >= swarm.max_total_wakeups {
                    let alert_posted =
                        Self::notify_swarm_budget_tx(&mut tx, &swarm, now_ms).await?.is_some();
                    sql::commit(tx).await?;
                    return Ok(AdmitSwarmWakeOutcome::SwarmBudgetExhausted { alert_posted });
                }
                // Step 4: per-swarm & unified machine active caps.
                let swarm_active: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM swarm_members \
                     WHERE swarm_id = $1 AND state IN ('starting', 'working')",
                )
                .bind(swarm_id)
                .fetch_one(&mut *tx)
                .await?;
                if swarm_active >= MAX_ACTIVE_WORKERS_PER_SWARM {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSwarmWakeOutcome::SwarmActiveLimit);
                }
                if let Some(MachineChildCapRejection::ActiveLimit) =
                    $check_caps(&mut tx, &runtime_machine_id, 1, 0).await?
                {
                    sql::rollback(tx).await?;
                    return Ok(AdmitSwarmWakeOutcome::MachineActiveLimit);
                }
                let (updated_member, notice) = Self::commit_member_wake_tx(
                    &mut tx,
                    &swarm,
                    &member,
                    target_seq,
                    &covered,
                    &notice_text,
                    now_ms,
                )
                .await?;
                sql::commit(tx).await?;
                Ok(AdmitSwarmWakeOutcome::Admitted {
                    member: Box::new(updated_member),
                    notice: Box::new(notice),
                })
            }

            async fn commit_member_wake_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                swarm: &super::types::SwarmRecord,
                member: &super::types::SwarmMemberRecord,
                target_seq: i64,
                covered: &BTreeMap<String, i64>,
                notice_text: &str,
                now_ms: i64,
            ) -> Result<(super::types::SwarmMemberRecord, super::types::SwarmNoticeRecord)> {
                let next_gen = member.wake_generation + 1;
                let completion_id =
                    completion_id_for_swarm_wake(&swarm.swarm_id, &member.member_id, next_gen);
                let covered_json = serde_json::to_string(covered)?;
                let upd_member = format!(
                    "UPDATE swarm_members \
                     SET state = 'working', turn_count = turn_count + 1, \
                         active_turn_seq = active_turn_seq + 1, \
                         turn_start_post_seq = last_post_seq, \
                         wake_generation = $3, last_wake_dispatched_at_ms = $4, \
                         updated_at_ms = {}(updated_at_ms + 1, $4) \
                     WHERE swarm_id = $1 AND member_id = $2 AND state = 'waiting' \
                     RETURNING {MEMBER_COLS}",
                    $max_fn
                );
                let updated_member = sql::query_as::<_, MemberRow>(&upd_member)
                    .bind(&swarm.swarm_id)
                    .bind(&member.member_id)
                    .bind(next_gen)
                    .bind(now_ms)
                    .fetch_one(&mut **tx)
                    .await?
                    .decode()?;
                let upd_swarm = format!(
                    "UPDATE swarms \
                     SET total_wakeups = total_wakeups + 1, \
                         updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE swarm_id = $1",
                    $max_fn
                );
                sql::query(&upd_swarm)
                    .bind(&swarm.swarm_id)
                    .bind(now_ms)
                    .execute(&mut **tx)
                    .await?;
                let notice = Self::insert_swarm_notice_tx(
                    tx,
                    &completion_id,
                    &swarm.swarm_id,
                    &updated_member.session_id,
                    &member.member_id,
                    target_seq,
                    &covered_json,
                    swarm.clear_generation,
                    notice_text,
                    now_ms,
                )
                .await?;
                Ok((updated_member, notice))
            }

            /// Coordinator wake admission: enforces 2 s cooldown, `total_wakeups`
            /// budget, persisted budget-alert dedupe, and exact one-shot
            /// `budget_alert_override_used_at_ms` override (set only when admitted).
            #[allow(clippy::too_many_lines)]
            pub(super) async fn admit_coordinator_wake(
                &self,
                swarm_id: &str,
                now_ms: i64,
            ) -> Result<AdmitCoordinatorWakeOutcome> {
                let pre: Option<(String, String, String)> = sql::query_as(
                    "SELECT runtime_machine_id, owner_user_id, provider_account_id \
                     FROM swarms WHERE swarm_id = $1",
                )
                .bind(swarm_id)
                .fetch_optional(&self.pool)
                .await?;
                let Some((runtime_machine_id, owner_user_id, provider_account_id)) = pre else {
                    return Ok(AdmitCoordinatorWakeOutcome::SwarmNotActive);
                };
                let mut tx = sql::labeled_begin(&self.pool, $begin, "swarms::admit_coordinator_wake").await?;
                $lock_cap(&mut tx, &runtime_machine_id).await?;
                if !$check_account(&mut tx, &owner_user_id, &provider_account_id).await? {
                    sql::rollback(tx).await?;
                    return Ok(AdmitCoordinatorWakeOutcome::AccountUnavailable);
                }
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
                    return Ok(AdmitCoordinatorWakeOutcome::SwarmNotActive);
                };
                let swarm = sw_row.decode()?;
                if swarm.state != SwarmState::Active {
                    sql::rollback(tx).await?;
                    return Ok(AdmitCoordinatorWakeOutcome::SwarmNotActive);
                }
                if Self::has_active_swarm_notice_tx(&mut tx, swarm_id, COORDINATOR_PARTICIPANT_ID).await? {
                    sql::rollback(tx).await?;
                    return Ok(AdmitCoordinatorWakeOutcome::ActiveNoticeInFlight);
                }
                let mut candidates = Self::collect_undelivered_messages_tx(
                    &mut tx,
                    swarm_id,
                    COORDINATOR_PARTICIPANT_ID,
                    None,
                )
                .await?;
                if candidates.is_empty() {
                    sql::rollback(tx).await?;
                    return Ok(AdmitCoordinatorWakeOutcome::NothingUndelivered);
                }
                if swarm
                    .coordinator_last_wake_dispatched_at_ms
                    .is_some_and(|prev| now_ms.saturating_sub(prev) < WAKE_COOLDOWN_MS)
                {
                    sql::rollback(tx).await?;
                    return Ok(AdmitCoordinatorWakeOutcome::Cooldown);
                }
                let mut using_budget_override = false;
                if swarm.total_wakeups >= swarm.max_total_wakeups {
                    if let Some(alert) = Self::notify_swarm_budget_tx(&mut tx, &swarm, now_ms).await? {
                        candidates.push(alert);
                    }
                    if swarm.budget_alert_override_used_at_ms.is_some() {
                        sql::commit(tx).await?;
                        return Ok(AdmitCoordinatorWakeOutcome::SwarmBudgetExhausted {
                            alert_posted: false,
                        });
                    }
                    using_budget_override = true;
                }
                let Some((notice_text, target_seq, covered)) =
                    build_contiguous_digest(swarm_id, "@coordinator", &candidates)
                else {
                    sql::rollback(tx).await?;
                    return Ok(AdmitCoordinatorWakeOutcome::NothingUndelivered);
                };
                let next_gen = swarm.coordinator_wake_generation + 1;
                let completion_id =
                    completion_id_for_swarm_wake(swarm_id, COORDINATOR_PARTICIPANT_ID, next_gen);
                let covered_json = serde_json::to_string(&covered)?;
                let upd_swarm = format!(
                    "UPDATE swarms \
                     SET coordinator_wake_generation = $2, \
                         coordinator_last_wake_dispatched_at_ms = $3, \
                         total_wakeups = total_wakeups + 1, \
                         budget_alert_override_used_at_ms = CASE WHEN $4 THEN $3 ELSE budget_alert_override_used_at_ms END, \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE swarm_id = $1",
                    $max_fn
                );
                sql::query(&upd_swarm)
                    .bind(swarm_id)
                    .bind(next_gen)
                    .bind(now_ms)
                    .bind(using_budget_override)
                    .execute(&mut *tx)
                    .await?;
                let notice = Self::insert_swarm_notice_tx(
                    &mut tx,
                    &completion_id,
                    swarm_id,
                    &swarm.coordinator_session_id,
                    COORDINATOR_PARTICIPANT_ID,
                    target_seq,
                    &covered_json,
                    swarm.clear_generation,
                    &notice_text,
                    now_ms,
                )
                .await?;
                sql::commit(tx).await?;
                Ok(AdmitCoordinatorWakeOutcome::Admitted {
                    notice: Box::new(notice),
                })
            }

            /// Withdraw an unstamped (`dispatch_started_at_ms IS NULL`) enqueued
            /// swarm notice (`state = 'consumed', reason = <explicit_reason>`),
            /// NEVER advancing `delivered_seq`. When `revert_member_to_waiting`
            /// is true (Owner Stop / Plan-Mode sweep), also CASes `working -> waiting`.
            pub(super) async fn withdraw_unstamped_swarm_notice(
                &self,
                parent_session_id: &str,
                completion_id: &str,
                reason: &str,
                revert_member_to_waiting: bool,
                now_ms: i64,
            ) -> Result<bool> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "swarms::withdraw_unstamped_swarm_notice").await?;
                let upd = format!(
                    "UPDATE swarm_notices \
                     SET state = 'consumed', reason = $3, \
                         updated_at_ms = {}(updated_at_ms + 1, $4) \
                     WHERE parent_session_id = $1 AND completion_id = $2 \
                       AND state = 'enqueued' AND dispatch_started_at_ms IS NULL \
                     RETURNING swarm_id, target_participant_id",
                    $max_fn
                );
                let withdrawn: Option<(String, String)> = sql::query_as(&upd)
                    .bind(parent_session_id)
                    .bind(completion_id)
                    .bind(reason)
                    .bind(now_ms)
                    .fetch_optional(&mut *tx)
                    .await?;
                let Some((swarm_id, target_pid)) = withdrawn else {
                    sql::rollback(tx).await?;
                    return Ok(false);
                };
                if revert_member_to_waiting && target_pid != COORDINATOR_PARTICIPANT_ID {
                    let rev = format!(
                        "UPDATE swarm_members \
                         SET state = 'waiting', updated_at_ms = {}(updated_at_ms + 1, $3) \
                         WHERE swarm_id = $1 AND member_id = $2 AND state = 'working'",
                        $max_fn
                    );
                    sql::query(&rev)
                        .bind(&swarm_id)
                        .bind(&target_pid)
                        .bind(now_ms)
                        .execute(&mut *tx)
                        .await?;
                }
                sql::commit(tx).await?;
                Ok(true)
            }

            /// Return FIFO waiting members on `runtime_machine_id` that have
            /// undelivered mentions and no active notice in flight.
            pub(super) async fn list_deferred_wake_candidates(
                &self,
                runtime_machine_id: &str,
            ) -> Result<Vec<DeferredWakeCandidate>> {
                let rows: Vec<(String, String, i64)> = sql::query_as(
                    "SELECT m.swarm_id, m.member_id, MIN(c.pending_wake_seq) AS earliest \
                     FROM swarm_members AS m \
                     JOIN swarms AS s ON s.swarm_id = m.swarm_id \
                     JOIN swarm_read_cursors AS c \
                       ON c.swarm_id = m.swarm_id AND c.participant_id = m.member_id \
                     WHERE m.runtime_machine_id = $1 \
                       AND s.state = 'active' \
                       AND m.state = 'waiting' \
                       AND c.pending_wake_seq > c.last_read_seq \
                       AND c.pending_wake_seq > c.delivered_seq \
                       AND NOT EXISTS ( \
                           SELECT 1 FROM swarm_notices AS n \
                           WHERE n.swarm_id = m.swarm_id \
                             AND n.target_participant_id = m.member_id \
                             AND (n.state IN ('enqueued', 'accepted') \
                                  OR (n.state = 'unknown' AND n.reason IN ('worker_stopped', 'turn_unconfirmed', 'dispatch_unconfirmed'))) \
                       ) \
                     GROUP BY m.swarm_id, m.member_id \
                     ORDER BY earliest ASC, m.member_id ASC",
                )
                .bind(runtime_machine_id)
                .fetch_all(&self.pool)
                .await?;
                Ok(rows
                    .into_iter()
                    .map(|(swarm_id, member_id, earliest_pending_seq)| DeferredWakeCandidate {
                        swarm_id,
                        member_id,
                        earliest_pending_seq,
                    })
                    .collect())
            }

            /// Return all channels known to this swarm (`main`, message channels,
            /// task channels, and member subscribed/assignment channels).
            pub(super) async fn list_swarm_channels(&self, swarm_id: &str) -> Result<Vec<String>> {
                let mut all: BTreeSet<String> = BTreeSet::new();
                all.insert("main".to_owned());
                let msg_chs: Vec<String> = sql::query_scalar(
                    "SELECT DISTINCT channel FROM swarm_messages WHERE swarm_id = $1",
                )
                .bind(swarm_id)
                .fetch_all(&self.pool)
                .await?;
                for c in msg_chs {
                    all.insert(c);
                }
                let task_chs: Vec<String> = sql::query_scalar(
                    "SELECT DISTINCT channel FROM swarm_tasks WHERE swarm_id = $1",
                )
                .bind(swarm_id)
                .fetch_all(&self.pool)
                .await?;
                for c in task_chs {
                    all.insert(c);
                }
                let member_chs: Vec<(String, String)> = sql::query_as(
                    "SELECT channels_json, assignment_channel FROM swarm_members WHERE swarm_id = $1",
                )
                .bind(swarm_id)
                .fetch_all(&self.pool)
                .await?;
                for (raw_json, assign_ch) in member_chs {
                    if !assign_ch.is_empty() {
                        all.insert(assign_ch);
                    }
                    if let Ok(list) = serde_json::from_str::<Vec<String>>(&raw_json) {
                        for c in list {
                            if !c.is_empty() {
                                all.insert(c);
                            }
                        }
                    }
                }
                Ok(all.into_iter().collect())
            }

            /// Release a stuck/absent `enqueued` or `accepted` Swarm notice by
            /// marking it `unknown` with `reason` (NEVER advancing `delivered_seq`)
            /// and optionally reverting `swarm_members.state` from `working` to
            /// `waiting` so the unique active-notice index cannot wedge future wakes.
            pub(super) async fn release_stuck_swarm_notice(
                &self,
                swarm_id: &str,
                completion_id: &str,
                revert_member_to_waiting: bool,
                reason: &str,
                now_ms: i64,
            ) -> Result<bool> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "swarms::release_stuck_swarm_notice").await?;
                let upd = format!(
                    "UPDATE swarm_notices \
                     SET state = 'unknown', reason = $3, \
                         updated_at_ms = {}(updated_at_ms + 1, $4) \
                     WHERE swarm_id = $1 AND completion_id = $2 \
                       AND (state IN ('enqueued', 'accepted') \
                            OR (state = 'unknown' AND reason IN ('worker_stopped', 'turn_unconfirmed', 'dispatch_unconfirmed'))) \
                     RETURNING target_participant_id",
                    $max_fn
                );
                let target_pid: Option<String> = sql::query_scalar(&upd)
                    .bind(swarm_id)
                    .bind(completion_id)
                    .bind(reason)
                    .bind(now_ms)
                    .fetch_optional(&mut *tx)
                    .await?;
                let Some(target_pid) = target_pid else {
                    sql::rollback(tx).await?;
                    return Ok(false);
                };
                if revert_member_to_waiting && target_pid != COORDINATOR_PARTICIPANT_ID {
                    let rev = format!(
                        "UPDATE swarm_members \
                         SET state = 'waiting', updated_at_ms = {}(updated_at_ms + 1, $3) \
                         WHERE swarm_id = $1 AND member_id = $2 AND state = 'working'",
                        $max_fn
                    );
                    sql::query(&rev)
                        .bind(swarm_id)
                        .bind(&target_pid)
                        .bind(now_ms)
                        .execute(&mut *tx)
                        .await?;
                }
                sql::commit(tx).await?;
                Ok(true)
            }
        }
    };
}

swarm_board_impl!(
    PostgresStorage,
    sqlx::Postgres,
    "BEGIN",
    " FOR UPDATE",
    "GREATEST",
    lock_runtime_machine_cap_pg,
    check_account_active_pg,
    check_machine_child_caps_pg
);

swarm_board_impl!(
    SqliteStorage,
    sqlx::Sqlite,
    "BEGIN IMMEDIATE",
    "",
    "MAX",
    lock_runtime_machine_cap_sqlite,
    check_account_active_sqlite,
    check_machine_child_caps_sqlite
);
