//! What Evals reads of the cache events.
use anyhow::Result;

use super::super::eval_facts::{EvalLedger, read_ledger};
use super::{Store, sql};

#[derive(sqlx::FromRow)]
pub struct CacheObservation {
    pub session_id: String,
    pub event_id: String,
    pub agent_no: Option<i32>,
    pub owner_user_id: String,
    pub provider: String,
    pub account_id: String,
    pub at_ms: i64,
    pub kind: String,
    pub(in crate::store) payload: String,
}

impl Store {
    /// Events of a time range after the last one of the page before, which is
    /// named by time, session, event and kind.
    pub async fn cache_observations(
        &self,
        requests: bool,
        since: i64,
        through: i64,
        after: (i64, &str, &str, &str),
        limit: i64,
    ) -> Result<Vec<CacheObservation>> {
        Ok(read_ledger!(self.cache_events().await?, |pool| {
            sql::query_as(
                "SELECT session_id, event_id, agent_no, owner_user_id, provider, account_id, at_ms, kind,
                        payload
                 FROM session_cache_events WHERE at_ms >= $1 AND at_ms <= $2
                   AND (at_ms, session_id, event_id, kind) > ($3, $4, $5, $6)
                   AND ((kind = 'request_observed') = $7)
                 ORDER BY at_ms, session_id, event_id, kind LIMIT $8",
            )
            .bind(since).bind(through).bind(after.0).bind(after.1).bind(after.2)
            .bind(after.3).bind(requests).bind(limit).fetch_all(pool).await
        })?)
    }
}
