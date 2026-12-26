//! Where the facts of turns and of the MCP calls of experiments are: with the
//! facts of Evals, in `evals.sqlite`. It shares no commit with the main database.
use anyhow::{Context as _, Result};
use sqlx::SqlitePool;

use super::DEFAULT_RETENTION_DAYS;
use crate::store::eval_facts::EvalLedger;
use crate::store::{Store, observed_sql as sql};

const COPY_ROWS: i64 = 1_000;

const TURNS: (&str, &str) = (
    "turn_cache_facts",
    "session_id,session_created_at_ms,turn_end_seq,occurred_at_ms,owner_user_id,provider,\
     provider_account_id,provider_version,provider_generation_digest,model,stop_reason,\
     prompt_origin,prev_turn_end_ms,idle_gap_ms,renewed,compacted,usage_observed,total_tokens,\
     inclusive_input_tokens,cached_read_tokens,cache_write_tokens,other_uncached_input_tokens,\
     output_tokens,reasoning_tokens,accounting_source,agent_session_id,resume_cause,agent_no,\
     agent_id,agent_revision",
);
const CALLS: (&str, &str) = (
    "experiment_mcp_call_facts",
    "session_id,session_created_at_ms,producer_kind,event_id,subagent_id,occurred_at_ms,\
     ingested_at_ms,provider,model_bucket,server,tool_name,mode,inner_op,inner_call_bucket,\
     help_topic,is_repeat_help,is_paginated,discovery_source,status,error_code,truncated,\
     response_bytes,duration_ms,safety_flag,agent_no",
);

/// Run `$body` with the backend and the pool of the facts: `$read` in the first
/// form, the one that writes in the second.
macro_rules! with_facts {
    ($store:expr, $pool:ident: $side:ident, |$db:ident| $body:expr) => {
        match &$store.backend {
            $crate::store::StorageBackend::Postgres($db) => {
                let $pool = &$db.pool;
                $body
            }
            $crate::store::StorageBackend::Sqlite($db) => {
                let $pool = $store.turn_facts().await?.$side();
                $body
            }
        }
    };
}
pub(in crate::store) use with_facts;

impl Store {
    /// The place of the facts, with everything retained that the main database
    /// still has. After an error rows may be missing, so nobody may read then. The
    /// next call tries again.
    pub(in crate::store) async fn turn_facts(&self) -> Result<&EvalLedger> {
        let ledger = self.eval_ledger()?;
        self.turn_facts_copied()
            .get_or_try_init(|| self.copy_turn_facts(ledger))
            .await
            .context("copy the turn facts of the main database")?;
        Ok(ledger)
    }

    /// Each process does this once: a release from before the move may have
    /// written to the main database in between. The rows there stay as they are.
    async fn copy_turn_facts(&self, ledger: &EvalLedger) -> Result<()> {
        let since = chrono::Utc::now().timestamp_millis() - DEFAULT_RETENTION_DAYS * 86_400_000;
        for table in [TURNS, CALLS] {
            let copied = copy(&self.sqlite().pool, ledger.writer(), table, since).await?;
            if copied > 0 {
                tracing::info!(rows = copied, table = table.0, "copied to evals.sqlite");
            }
        }
        Ok(())
    }
}

/// A row that is there already stays: it can be newer than the old one.
async fn copy(
    main: &SqlitePool,
    evals: &SqlitePool,
    (table, columns): (&str, &str),
    since: i64,
) -> Result<u64> {
    let read = format!(
        "SELECT max(id), json_group_array(json(facts)) FROM (
             SELECT rowid AS id, json_array({columns}) AS facts FROM {table}
             WHERE rowid > $1 AND occurred_at_ms >= $2 ORDER BY rowid LIMIT $3)"
    );
    let values: Vec<_> = (0..columns.split(',').count())
        .map(|column| format!("value ->> {column}"))
        .collect();
    let write = format!(
        "INSERT INTO {table}({columns}) SELECT {} FROM json_each($1) WHERE true
         ON CONFLICT DO NOTHING",
        values.join(",")
    );
    let (mut after, mut copied) = (i64::MIN, 0);
    loop {
        let (last, rows): (Option<i64>, String) = sql::query_as(&read)
            .bind(after)
            .bind(since)
            .bind(COPY_ROWS)
            .fetch_one(main)
            .await?;
        let Some(last) = last else {
            return Ok(copied);
        };
        after = last;
        let mut tx = sql::immediate(evals, "copy_turn_facts").await?;
        let done = sql::query(&write).bind(rows).execute(&mut *tx).await?;
        sql::commit(tx).await?;
        copied += done.rows_affected();
    }
}
