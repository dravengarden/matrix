//! Facts in the order they were written, for a copy in another store.

use std::collections::BTreeMap;

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ledger::EvalProjectorState;
use super::{EvalLedger, canonical_json, is_token48, now_ms, read_ledger, write_ledger};
use crate::store::{Store, observed_sql as sql};

/// The last fact that was copied.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalCopyCursor {
    pub ingested_at_ms: i64,
    pub fact_id: String,
}

/// A fact as stored. Its family can be one that this release does not know.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct EvalStoredFact {
    pub fact_id: String,
    pub family: String,
    pub schema_version: i32,
    pub observed_at_ms: i64,
    pub ingested_at_ms: i64,
    pub lane: String,
    pub owner_user_id: Option<String>,
    pub session_id: Option<String>,
    pub session_created_at_ms: Option<i64>,
    pub agent_no: Option<i32>,
    pub session_origin: Option<String>,
    pub eval_trial_id: Option<String>,
    pub task_episode_id: Option<String>,
    pub turn_seq: Option<i64>,
    pub provider: Option<String>,
    pub provider_version: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub account_id: Option<String>,
    pub machine_id: Option<String>,
    pub execution_mode: Option<String>,
    pub workspace_key: Option<String>,
    pub release_set_digest: Option<String>,
    pub config_digest: Option<String>,
    pub dims: String,
    pub measures: String,
}

impl EvalStoredFact {
    #[must_use]
    pub fn cursor(&self) -> EvalCopyCursor {
        EvalCopyCursor {
            ingested_at_ms: self.ingested_at_ms,
            fact_id: self.fact_id.clone(),
        }
    }

    pub fn dims(&self) -> Result<BTreeMap<String, Value>> {
        serde_json::from_str(&self.dims).context("decoding eval dimensions")
    }

    pub fn measures(&self) -> Result<BTreeMap<String, i64>> {
        serde_json::from_str(&self.measures).context("decoding eval measures")
    }
}

impl Store {
    /// The next facts after `after` that were written before `until_ms`. A
    /// transaction stamps its facts while it writes them, so `until_ms` must be
    /// further back than the longest one takes.
    pub async fn eval_facts_after(
        &self,
        after: &EvalCopyCursor,
        until_ms: i64,
        limit: i64,
    ) -> Result<Vec<EvalStoredFact>> {
        Ok(read_ledger!(self.eval_ledger()?, |pool| sql::query_as(
            "SELECT * FROM eval_facts
             WHERE ingested_at_ms >= $1 AND ingested_at_ms < $2
                AND (ingested_at_ms > $1 OR fact_id > $3)
             ORDER BY ingested_at_ms, fact_id LIMIT $4"
        )
        .bind(after.ingested_at_ms)
        .bind(until_ms)
        .bind(&after.fact_id)
        .bind(limit)
        .fetch_all(pool)
        .await)?)
    }

    pub async fn eval_copy_cursor(&self, lane: &str) -> Result<EvalCopyCursor> {
        match self.eval_projector_cursor(lane).await? {
            Some(EvalProjectorState { cursor, .. }) if !cursor.is_null() => {
                serde_json::from_value(cursor).context("decoding eval copy cursor")
            }
            _ => Ok(EvalCopyCursor::default()),
        }
    }

    /// Records that the copy has all facts up to `cursor`.
    pub async fn advance_eval_copy(
        &self,
        lane: &str,
        cursor: &EvalCopyCursor,
        facts: i64,
    ) -> Result<()> {
        ensure!(is_token48(lane), "invalid eval copy key");
        let cursor = canonical_json(serde_json::to_value(cursor)?)?;
        write_ledger!(self, |tx| {
            sql::query(
                "INSERT INTO eval_projector_state (family, cursor, rows_projected, last_error_code, updated_at_ms)
                 VALUES ($1, $2, $3, NULL, $4)
                 ON CONFLICT (family) DO UPDATE SET
                    cursor = excluded.cursor,
                    rows_projected = eval_projector_state.rows_projected + excluded.rows_projected,
                    last_error_code = NULL,
                    updated_at_ms = excluded.updated_at_ms",
            )
            .bind(lane)
            .bind(&cursor)
            .bind(facts)
            .bind(now_ms())
            .execute(&mut *tx)
            .await?;
        });
        Ok(())
    }
}
