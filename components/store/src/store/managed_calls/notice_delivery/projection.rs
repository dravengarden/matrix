//! Live transcript event and transcript-clear projection into `managed_call_notices`.

use super::moved::{Answers, Asks, Queue};
use super::{
    Result, accept_echo_sql, echo_origin_compatible, is_completed_turn_stop_reason, kind_key,
    kind_table, notice_kind_or_call,
};
use crate::agent_model::{Event, NoticeKind, Status, is_tracked_notice_cmid};
use crate::model::Envelope;
use crate::store::{notices::ledger::moves, observed_sql as sql};

/// `(table, unqualified delivery key, table-qualified delivery key)` of every
/// durable notice ledger.
pub(super) fn notice_tables(place: Kinds) -> impl Iterator<Item = (&'static str, String, String)> {
    let here = NoticeKind::ALL
        .into_iter()
        .filter(move |kind| place.has(*kind));
    here.map(|kind| {
        let table = kind_table(kind);
        (table, kind_key(kind, None), kind_key(kind, Some(table)))
    })
}

/// Which kinds the main Store still has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kinds {
    All,
    /// The others are in the ledger, and their actors read the transcript.
    Rest,
}

impl Kinds {
    /// Asked in the transaction that settles, so that a move comes before or after.
    pub(super) async fn sqlite(tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>) -> Result<Self> {
        let moved: bool = sql::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM agent_api_operations \
             WHERE owner_user_id = 'matrix.moved' AND parent_session_id = '' \
               AND operation_id = 'notices')",
        )
        .fetch_one(&mut **tx)
        .await?;
        Ok(if moved { Self::Rest } else { Self::All })
    }

    /// Only a SQLite Store has a ledger beside it.
    #[allow(clippy::unused_async)] // The macro awaits either.
    async fn postgres(_: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> Result<Self> {
        Ok(Self::All)
    }

    fn has(self, kind: NoticeKind) -> bool {
        self == Self::All || !moves(kind)
    }
}

/// Archive old Calls on transcript clear while keeping visible any Call whose
/// opted-in completion notice is unconfirmed OR any active Call whose typed
/// `request_notify_parent` column opted into parent completion notices.
pub(in crate::store) async fn clear_calls_on_transcript_clear_pg(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    session_id: &str,
    calls_before_ms: i64,
) -> Result<()> {
    sql::query(
        "UPDATE managed_call_notices \
         SET state = 'unknown', reason = 'transcript_cleared', updated_at_ms = GREATEST(updated_at_ms + 1, $2) \
         WHERE parent_session_id = $1 AND state = 'accepted'",
    )
    .bind(session_id)
    .bind(calls_before_ms)
    .execute(&mut **tx)
    .await?;
    sql::query(
        "UPDATE managed_agent_calls SET dismissed = TRUE \
         WHERE parent_session_id = $1 \
           AND (document::jsonb->>'created_at_ms')::bigint < $2 \
           AND NOT ( \
               state NOT IN ('completed', 'failed', 'cancelled') \
               AND request_notify_parent = TRUE \
           ) \
           AND NOT EXISTS ( \
               SELECT 1 FROM managed_call_notices n \
               WHERE n.call_id = managed_agent_calls.call_id \
                 AND n.state != 'consumed' \
           )",
    )
    .bind(session_id)
    .bind(calls_before_ms)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub(in crate::store) async fn clear_calls_on_transcript_clear_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: &str,
    calls_before_ms: i64,
) -> Result<()> {
    sql::query(
        "UPDATE managed_call_notices \
         SET state = 'unknown', reason = 'transcript_cleared', updated_at_ms = MAX(updated_at_ms + 1, ?2) \
         WHERE parent_session_id = ?1 AND state = 'accepted'",
    )
    .bind(session_id)
    .bind(calls_before_ms)
    .execute(&mut **tx)
    .await?;
    sql::query(
        "UPDATE managed_agent_calls SET dismissed = TRUE \
         WHERE parent_session_id = ?1 \
           AND json_extract(document, '$.created_at_ms') < ?2 \
           AND NOT ( \
               state NOT IN ('completed', 'failed', 'cancelled') \
               AND request_notify_parent = 1 \
           ) \
           AND NOT EXISTS ( \
               SELECT 1 FROM managed_call_notices n \
               WHERE n.call_id = managed_agent_calls.call_id \
                 AND n.state != 'consumed' \
           )",
    )
    .bind(session_id)
    .bind(calls_before_ms)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn event_relevant_for_notices(envelope: &Envelope) -> bool {
    match &envelope.event {
        Event::Update { update } => {
            update
                .get("sessionUpdate")
                .and_then(serde_json::Value::as_str)
                == Some("user_message_chunk")
        }
        Event::TurnEnd { .. }
        | Event::Lifecycle {
            status: Status::Crashed | Status::Interrupted | Status::Exited,
            ..
        } => true,
        _ => false,
    }
}

/// Whether a prompt went into a turn that ran, and began none.
pub(in crate::store) fn joined_a_turn(update: &serde_json::Value) -> bool {
    let delivery = update.pointer("/_meta/cowboyDelivery");
    delivery.and_then(serde_json::Value::as_str) == Some("current_turn")
}

macro_rules! project_events_fn {
    (
        $fn_name:ident,
        $user_fn:ident,
        $turn_end_fn:ident,
        $db:ty,
        $e_cmid:literal,
        $e_kind:literal,
        $e_update:literal,
        $e_delivery:literal,
        $p_cmid:literal,
        $p_kind:literal,
        $p_update:literal,
        $p_delivery:literal,
        $max_fn:literal,
        $is_pg:expr,
        $kinds:path
    ) => {
        #[allow(clippy::too_many_lines)]
        async fn $user_fn(
            tx: &mut sqlx::Transaction<'_, $db>,
            envelope: &Envelope,
            update: &serde_json::Value,
            seq: i64,
            now_ms: i64,
            kinds: Kinds,
            moved: Option<&mut Answers>,
        ) -> Result<()> {
            // Steering injected into the current turn shares the active turn
            // boundary and must not supersede an accepted notice.
            if joined_a_turn(update) {
                return Ok(());
            }
            if let Some(cmid) = envelope
                .cmid
                .as_deref()
                .filter(|id| is_tracked_notice_cmid(id))
            {
                for (table, key, _) in notice_tables(kinds) {
                    let supersede_sql = format!(
                        "UPDATE {table} \
                         SET state = 'unknown', reason = 'superseded_by_user_turn', \
                             updated_at_ms = {}(updated_at_ms + 1, $4) \
                         WHERE parent_session_id = $1 AND state = 'accepted' \
                           AND echo_seq IS NOT NULL AND echo_seq < $2 \
                           AND {key} != $3",
                        $max_fn
                    );
                    sql::query(&supersede_sql)
                        .bind(&envelope.session_id)
                        .bind(seq)
                        .bind(cmid)
                        .bind(now_ms)
                        .execute(&mut **tx)
                        .await?;
                }
                let kind = notice_kind_or_call(cmid);
                let actor = moved.is_some_and(|answers| answers.queue == Queue::Actor);
                let accept_sql = accept_echo_sql(cmid, $max_fn, actor);
                let named = update.get("promptOrigin").is_some_and(|origin| !origin.is_null());
                if kinds.has(kind)
                    && echo_origin_compatible(kind, update)
                    && (named || !actor || !kind.rebindable())
                {
                    sql::query(&accept_sql)
                        .bind(&envelope.session_id)
                        .bind(cmid)
                        .bind(seq)
                        .bind(now_ms)
                        .execute(&mut **tx)
                        .await?;
                }
            } else if envelope.cmid.is_some() {
                for (table, _, _) in notice_tables(kinds) {
                    let sql = format!(
                        "UPDATE {table} \
                         SET state = 'unknown', reason = 'superseded_by_user_turn', \
                             updated_at_ms = {}(updated_at_ms + 1, $3) \
                         WHERE parent_session_id = $1 AND state = 'accepted' \
                           AND echo_seq IS NOT NULL AND echo_seq < $2",
                        $max_fn
                    );
                    sql::query(&sql)
                        .bind(&envelope.session_id)
                        .bind(seq)
                        .bind(now_ms)
                        .execute(&mut **tx)
                        .await?;
                }
            } else if let Some(answers) = moved {
                for (table, key, _) in notice_tables(kinds) {
                    let accepted_sql = format!(
                        "SELECT {key}, echo_seq FROM {table} \
                         WHERE parent_session_id = $1 AND state = 'accepted' \
                           AND echo_seq IS NOT NULL AND echo_seq < $2"
                    );
                    let accepted: Vec<(String, i64)> = sql::query_as(&accepted_sql)
                        .bind(&envelope.session_id)
                        .bind(seq)
                        .fetch_all(&mut **tx)
                        .await?;
                    let supersede_sql = format!(
                        "UPDATE {table} \
                         SET state = 'unknown', reason = 'superseded_by_user_turn', \
                             updated_at_ms = {}(updated_at_ms + 1, $3) \
                         WHERE parent_session_id = $1 AND {key} = $2 AND state = 'accepted'",
                        $max_fn
                    );
                    for (cmid, echo_seq) in accepted {
                        if answers.ended(&cmid, echo_seq, seq, Asks::UntaggedPrompt)? {
                            sql::query(&supersede_sql)
                                .bind(&envelope.session_id)
                                .bind(&cmid)
                                .bind(now_ms)
                                .execute(&mut **tx)
                                .await?;
                        }
                    }
                }
            } else {
                // Contiguous untagged multi-block continuation chunks (such as a
                // rollover preamble followed by the notice text) belong to the
                // same turn and must not supersede their own notice.
                for (table, _, qualified_key) in notice_tables(kinds) {
                    let sql = format!(
                        "UPDATE {table} \
                         SET state = 'unknown', reason = 'superseded_by_user_turn', \
                             updated_at_ms = {}(updated_at_ms + 1, $3) \
                         WHERE parent_session_id = $1 AND state = 'accepted' \
                           AND echo_seq IS NOT NULL AND echo_seq < $2 \
                           AND EXISTS ( \
                               SELECT 1 FROM events AS p \
                               WHERE p.session_id = $1 \
                                 AND p.seq > {table}.echo_seq \
                                 AND p.seq < $2 \
                                 AND NOT ( \
                                     {} = 'update' \
                                     AND {} = 'user_message_chunk' \
                                     AND ({} IS NULL OR {} = {qualified_key}) \
                                     AND COALESCE({}, '') != 'current_turn' \
                                 ) \
                           )",
                        $max_fn, $p_kind, $p_update, $p_cmid, $p_cmid, $p_delivery
                    );
                    sql::query(&sql)
                        .bind(&envelope.session_id)
                        .bind(seq)
                        .bind(now_ms)
                        .execute(&mut **tx)
                        .await?;
                }
            }
            Ok(())
        }

        #[allow(clippy::too_many_lines)]
        async fn $turn_end_fn(
            tx: &mut sqlx::Transaction<'_, $db>,
            session_id: &str,
            seq: i64,
            stop_reason: &str,
            now_ms: i64,
            kinds: Kinds,
            mut moved: Option<&mut Answers>,
        ) -> Result<()> {
            let completed = is_completed_turn_stop_reason(stop_reason);
            let (next_state, reason) = if completed {
                ("consumed", "turn_completed")
            } else {
                ("unknown", "turn_not_completed")
            };
            for (table, _, _) in notice_tables(kinds) {
                    let settle_sql = format!(
                        "UPDATE {table} \
                         SET state = $3, reason = $4, updated_at_ms = {}(updated_at_ms + 1, $5) \
                         WHERE parent_session_id = $1 AND state = 'accepted' \
                           AND echo_seq IS NOT NULL AND echo_seq < $2",
                        $max_fn
                    );
                    sql::query(&settle_sql)
                        .bind(session_id)
                        .bind(seq)
                        .bind(next_state)
                        .bind(reason)
                        .bind(now_ms)
                        .execute(&mut **tx)
                        .await?;
            }
            if !completed {
                return Ok(());
            }
            let check_sql = concat!(
                "SELECT EXISTS(SELECT 1 FROM events AS e WHERE e.session_id = $1 \
                 AND e.seq > $2 AND e.seq < $3 AND (",
                $e_kind,
                " = 'turn_end' OR (",
                $e_kind,
                " = 'update' AND ",
                $e_update,
                " = 'user_message_chunk' AND COALESCE(",
                $e_delivery,
                ", '') != 'current_turn' AND COALESCE(",
                $e_cmid,
                ", '') != $4 AND (",
                $e_cmid,
                " IS NOT NULL OR EXISTS ( \
                    SELECT 1 FROM events AS p WHERE p.session_id = e.session_id \
                    AND p.seq > $2 AND p.seq < e.seq AND NOT ( \
                        ", $p_kind, " = 'update' AND ", $p_update, " = 'user_message_chunk' \
                        AND (", $p_cmid, " IS NULL OR ", $p_cmid, " = $4) \
                        AND COALESCE(", $p_delivery, ", '') != 'current_turn' \
                    ))))))"
            );
            for (table, key, _) in notice_tables(kinds) {
                let candidates_sql = format!(
                    "SELECT {key}, echo_seq FROM {table} \
                     WHERE parent_session_id = $1 AND state = 'unknown' \
                       AND reason IN ('worker_stopped', 'turn_unconfirmed') \
                       AND echo_seq IS NOT NULL AND echo_seq < $2"
                );
                let candidates: Vec<(String, i64)> = sql::query_as(&candidates_sql)
                    .bind(session_id)
                    .bind(seq)
                    .fetch_all(&mut **tx)
                    .await?;
                let promote_sql = format!(
                    "UPDATE {table} \
                     SET state = 'consumed', reason = 'turn_completed', \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE parent_session_id = $1 AND {key} = $2 AND state != 'consumed'",
                    $max_fn
                );
                for (completion_id, echo_seq) in candidates {
                    let intervening = if let Some(answers) = moved.as_deref_mut() {
                        answers.ended(&completion_id, echo_seq, seq, Asks::TurnEnd)?
                    } else {
                        sql::query_scalar(check_sql)
                            .bind(session_id)
                            .bind(echo_seq)
                            .bind(seq)
                            .bind(&completion_id)
                            .fetch_one(&mut **tx)
                            .await?
                    };
                    if !intervening {
                            sql::query(&promote_sql)
                                .bind(session_id)
                                .bind(&completion_id)
                                .bind(now_ms)
                                .execute(&mut **tx)
                                .await?;
                    }
                }
            }
            Ok(())
        }

        /// Settle notices by what the transcript says. `moved` answers for
        /// `events` when the session's rows are in the ledger. An event that
        /// comes twice changes nothing.
        pub(in crate::store) async fn $fn_name(
            tx: &mut sqlx::Transaction<'_, $db>,
            events: &[Envelope],
            now_ms: i64,
            mut moved: Option<&mut Answers>,
        ) -> Result<()> {
            let mut relevant: Vec<&Envelope> = events
                .iter()
                .filter(|envelope| event_relevant_for_notices(envelope))
                .collect();
            if relevant.is_empty() {
                return Ok(());
            }
            relevant.sort_by_key(|envelope| envelope.seq);
            if $is_pg {
                // Serialize with `adopt_legacy_call_notice_atomic` per parent
                // session so a concurrent legacy adoption cannot read `events`
                // before this batch's echoes become visible and insert a fresh
                // `enqueued` row after projection already ran.
                let sessions: std::collections::BTreeSet<&str> = relevant
                    .iter()
                    .map(|envelope| envelope.session_id.as_str())
                    .collect();
                for session_id in sessions {
                    sql::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                        .bind(format!("call-notice-adopt:{session_id}"))
                        .execute(&mut **tx)
                        .await?;
                }
            }
            let kinds = $kinds(tx).await?;
            for envelope in relevant {
                let seq = i64::try_from(envelope.seq)?;
                match &envelope.event {
                    Event::Update { update } => {
                        $user_fn(tx, envelope, update, seq, now_ms, kinds, moved.as_deref_mut()).await?;
                    }
                    Event::TurnEnd { stop_reason, .. } => {
                        let moved = moved.as_deref_mut();
                        $turn_end_fn(tx, &envelope.session_id, seq, stop_reason, now_ms, kinds, moved).await?;
                    }
                    Event::Lifecycle {
                        status: Status::Crashed | Status::Interrupted | Status::Exited,
                        ..
                    } => {
                        for (table, _, _) in notice_tables(kinds) {
                            let stop_sql = format!(
                                "UPDATE {table} \
                                 SET state = 'unknown', reason = 'worker_stopped', \
                                     updated_at_ms = {}(updated_at_ms + 1, $3) \
                                 WHERE parent_session_id = $1 AND state = 'accepted' \
                                   AND echo_seq IS NOT NULL AND echo_seq < $2",
                                $max_fn
                            );
                            sql::query(&stop_sql)
                                .bind(&envelope.session_id)
                                .bind(seq)
                                .bind(now_ms)
                                .execute(&mut **tx)
                                .await?;
                        }
                    }
                    _ => {}
                }
            }
            Ok(())
        }
    };
}

project_events_fn!(
    project_events_pg,
    project_user_chunk_pg,
    project_turn_end_pg,
    sqlx::Postgres,
    "(e.payload ->> 'cmid')",
    "(e.payload ->> 'kind')",
    "(e.payload #>> '{update,sessionUpdate}')",
    "(e.payload #>> '{update,_meta,cowboyDelivery}')",
    "(p.payload ->> 'cmid')",
    "(p.payload ->> 'kind')",
    "(p.payload #>> '{update,sessionUpdate}')",
    "(p.payload #>> '{update,_meta,cowboyDelivery}')",
    "GREATEST",
    true,
    Kinds::postgres
);

project_events_fn!(
    project_events_sqlite,
    project_user_chunk_sqlite,
    project_turn_end_sqlite,
    sqlx::Sqlite,
    "json_extract(e.payload, '$.cmid')",
    "json_extract(e.payload, '$.kind')",
    "json_extract(e.payload, '$.update.sessionUpdate')",
    "json_extract(e.payload, '$.update._meta.cowboyDelivery')",
    "json_extract(p.payload, '$.cmid')",
    "json_extract(p.payload, '$.kind')",
    "json_extract(p.payload, '$.update.sessionUpdate')",
    "json_extract(p.payload, '$.update._meta.cowboyDelivery')",
    "MAX",
    false,
    Kinds::sqlite
);
