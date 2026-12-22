//! Compare the terminal Call ledger and the receiver's durable prompt echo.
//! The echo precedes native acceptance. A missing echo can reflect a queue
//! hold, transcript clear, or write-behind gap.
use super::{Record, Result, StorageBackend, Store};
use crate::agent_model::CALL_NOTICE_PREFIX;
use crate::store::observed_sql as sql;
use crate::store::transcript_steps::PROMPT;
use crate::store::transcripts::Find;
use anyhow::Context as _;
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

const SCAN_LIMIT: i64 = 10_000;
const EXECUTION_BUDGET: Duration = Duration::from_secs(2);

pub struct NoticeReconciliation {
    pub terminal_calls: u64,
    pub durable_echoes: u64,
    pub truncated: bool,
}

pub(super) fn notice_finished_at(record: &Record) -> Option<i64> {
    (record.state.terminal()
        && record
            .labels
            .get(crate::managed_calls::review::NOTIFY)
            .is_some_and(|value| value == "parent"))
    .then(|| record.finished_at_ms.unwrap_or(record.updated_at_ms))
}

const CALLS: &str = "SELECT parent_session_id, call_id FROM managed_agent_calls \
     WHERE notice_parent AND notice_finished_at_ms IS NOT NULL \
     AND notice_finished_at_ms >= $1 AND notice_finished_at_ms < $2 \
     ORDER BY notice_finished_at_ms, call_id LIMIT $3";

impl Store {
    pub async fn reconcile_call_notice_echoes(
        &self,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<NoticeReconciliation> {
        tokio::time::timeout(EXECUTION_BUDGET, self.count_call_notices(from_ms, to_ms))
            .await
            .context("the notice reconciliation took too long")?
    }

    async fn count_call_notices(&self, from_ms: i64, to_ms: i64) -> Result<NoticeReconciliation> {
        macro_rules! calls {
            ($db:expr) => {
                sql::query_as(CALLS)
                    .bind(from_ms)
                    .bind(to_ms)
                    .bind(SCAN_LIMIT + 1)
                    .fetch_all(&$db.pool)
                    .await?
            };
        }
        let calls: Vec<(String, String)> = match &self.backend {
            StorageBackend::Postgres(db) => calls!(db),
            StorageBackend::Sqlite(db) => calls!(db),
        };
        let terminal_calls = u64::try_from(calls.len())?;
        let mut notices: BTreeMap<String, HashSet<String>> = BTreeMap::new();
        for (parent, call) in calls {
            let notice = format!("{CALL_NOTICE_PREFIX}{call}");
            notices.entry(parent).or_default().insert(notice);
        }
        let mut durable_echoes = 0;
        for (parent, mut missing) in notices {
            // One read per parent, however many calls it has.
            let prompts = Find {
                kinds: &[PROMPT],
                ..Find::default()
            };
            let rows = self.transcript(&parent).await?.outline(&prompts).await?;
            for cmid in rows.into_iter().filter_map(|row| row.cmid) {
                durable_echoes += u64::from(missing.remove(&cmid));
            }
        }
        Ok(NoticeReconciliation {
            terminal_calls,
            durable_echoes,
            truncated: terminal_calls > u64::try_from(SCAN_LIMIT)?,
        })
    }
}
