use crate::store::observed_sql as sql;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::store::subagents::SubagentTurnRecord;
use crate::store::{SqliteStorage, Store};

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SubagentStopTarget {
    pub turn_seq: i64,
    pub delivery_worker_epoch: String,
    pub delivery_turn_id: String,
}

#[must_use]
pub fn cancel_command_id(parent: &str, subagent: &str, turn_seq: i64, operation: &str) -> String {
    let scope = serde_json::json!([parent, subagent, turn_seq, operation]);
    format!("subagent-cancel-{:x}", Sha256::digest(scope.to_string()))
}

impl SubagentTurnRecord {
    #[must_use]
    pub fn stop_target(&self) -> Option<SubagentStopTarget> {
        Some(SubagentStopTarget {
            turn_seq: self.turn_seq,
            delivery_worker_epoch: self.delivery_worker_epoch.clone()?,
            delivery_turn_id: self.delivery_turn_id.clone()?,
        })
    }
}

impl Store {
    pub async fn record_subagent_turn_delivery(
        &self,
        child: &str,
        cmid: &str,
        epoch: &str,
        turn_id: &str,
    ) -> Result<()> {
        let Some((id, seq)) = cmid
            .strip_prefix("subagent-turn:")
            .and_then(|cmid| cmid.rsplit_once(':'))
        else {
            return Ok(());
        };
        let Ok(seq) = seq.parse::<i64>() else {
            return Ok(());
        };
        self.sqlite()
            .record_subagent_turn_delivery(child, id, seq, cmid, epoch, turn_id)
            .await
    }

    pub async fn request_subagent_cancel(
        &self,
        parent: &str,
        id: &str,
        expected: &SubagentStopTarget,
        operation: &str,
        now: i64,
    ) -> Result<Option<String>> {
        self.sqlite()
            .request_subagent_cancel(parent, id, expected, operation, now)
            .await
    }

    pub async fn record_subagent_cancel_outcome(
        &self,
        child: &str,
        command_id: &str,
        outcome: &str,
        error: Option<&str>,
    ) -> Result<()> {
        self.sqlite()
            .record_subagent_cancel_outcome(child, command_id, outcome, error)
            .await
    }
}

impl SqliteStorage {
    async fn record_subagent_turn_delivery(
        &self,
        child: &str,
        id: &str,
        seq: i64,
        cmid: &str,
        epoch: &str,
        turn_id: &str,
    ) -> Result<()> {
        sql::query(
            "UPDATE subagent_turns
                     SET delivery_worker_epoch = $5, delivery_turn_id = $6, delivery_cmid = $4
                     WHERE subagent_id = $2 AND turn_seq = $3 AND state = 'running'
                       AND delivery_cmid IS NULL AND EXISTS (
                         SELECT 1 FROM subagent_sessions s WHERE s.child_session_id = $1
                           AND s.subagent_id = $2 AND s.active_turn_seq = $3 AND s.state = 'running'
                       )",
        )
        .bind(child)
        .bind(id)
        .bind(seq)
        .bind(cmid)
        .bind(epoch)
        .bind(turn_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn request_subagent_cancel(
        &self,
        parent: &str,
        id: &str,
        target: &SubagentStopTarget,
        operation: &str,
        now: i64,
    ) -> Result<Option<String>> {
        let mut tx = sql::labeled_begin(
            &self.pool,
            "BEGIN IMMEDIATE",
            "subagents::request_subagent_cancel",
        )
        .await?;
        let active: Option<i64> = sql::query_scalar(
            "SELECT active_turn_seq FROM subagent_sessions WHERE parent_session_id = $1
                     AND subagent_id = $2 AND state = 'running'",
        )
        .bind(parent)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        if active != Some(target.turn_seq) {
            return Ok(None);
        }
        let status: Option<String> = sql::query_scalar(
            "UPDATE subagent_turns
                     SET cancel_state = COALESCE(cancel_state, 'requested'),
                         cancel_operation_id = $5,
                         cancel_requested_at_ms = COALESCE(cancel_requested_at_ms, $6)
                     WHERE subagent_id = $1 AND turn_seq = $2 AND state = 'running'
                       AND delivery_worker_epoch = $3 AND delivery_turn_id = $4
                       AND (cancel_operation_id IS NULL OR cancel_operation_id = $5)
                     RETURNING cancel_state",
        )
        .bind(id)
        .bind(target.turn_seq)
        .bind(&target.delivery_worker_epoch)
        .bind(&target.delivery_turn_id)
        .bind(operation)
        .bind(now)
        .fetch_optional(&mut *tx)
        .await?;
        sql::commit(tx).await?;
        Ok(status)
    }

    async fn record_subagent_cancel_outcome(
        &self,
        child: &str,
        command_id: &str,
        outcome: &str,
        error: Option<&str>,
    ) -> Result<()> {
        let row: Option<(String, String, i64, String)> = sql::query_as(
            "SELECT s.parent_session_id, s.subagent_id, t.turn_seq, t.cancel_operation_id
                     FROM subagent_sessions s JOIN subagent_turns t
                       ON t.subagent_id = s.subagent_id AND t.turn_seq = s.active_turn_seq
                     WHERE s.child_session_id = $1 AND s.state = 'running'
                       AND t.state = 'running' AND t.cancel_operation_id IS NOT NULL",
        )
        .bind(child)
        .fetch_optional(&self.pool)
        .await?;
        let Some((parent, id, seq, operation)) = row else {
            return Ok(());
        };
        if cancel_command_id(&parent, &id, seq, &operation) != command_id {
            return Ok(());
        }
        sql::query(
            "UPDATE subagent_turns SET cancel_state = $4, cancel_error = $5
                     WHERE subagent_id = $1 AND turn_seq = $2 AND cancel_operation_id = $3
                       AND state = 'running'
                       AND (cancel_state = 'requested'
                         OR (cancel_state IN ('queued', 'not_delivered') AND $4 <> 'queued'))",
        )
        .bind(id)
        .bind(seq)
        .bind(operation)
        .bind(outcome)
        .bind(error)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
