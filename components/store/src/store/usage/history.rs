//! What Evals reads of the usage that producers on the Machines report.
use anyhow::Result;

use super::super::eval_sources::{millis, read_source};
use super::super::{Store, observed_sql as sql};

#[derive(sqlx::FromRow)]
pub struct GatewayRequest {
    pub sequence: i64,
    pub(in crate::store) at_ms: i64,
    pub(in crate::store) account_fingerprint: String,
    pub(in crate::store) provider: String,
    pub(in crate::store) model: Option<String>,
    pub(in crate::store) reasoning_effort: String,
    pub(in crate::store) input_tokens: Option<i64>,
    pub(in crate::store) output_tokens: Option<i64>,
    pub(in crate::store) reasoning_tokens: Option<i64>,
    pub(in crate::store) cache_hit_tokens: Option<i64>,
    pub(in crate::store) cache_miss_tokens: Option<i64>,
    pub(in crate::store) duration_ms: Option<i64>,
    pub(in crate::store) request_bytes: Option<i64>,
}

impl Store {
    /// The producer after this one, by Machine and producer ID.
    pub async fn next_usage_producer(
        &self,
        after: (&str, &str),
    ) -> Result<Option<(String, String)>> {
        Ok(read_source!(self, usage_pool, |pool, _postgres| {
            sql::query_as(
                "SELECT machine_id, producer_id FROM provider_usage_events
                 WHERE (machine_id, producer_id) > ($1, $2)
                 ORDER BY machine_id, producer_id LIMIT 1",
            )
            .bind(after.0)
            .bind(after.1)
            .fetch_optional(pool)
            .await
        })?)
    }

    pub async fn usage_requests(
        &self,
        producer: (&str, &str),
        after_seq: i64,
        limit: i64,
    ) -> Result<Vec<GatewayRequest>> {
        Ok(read_source!(self, usage_pool, |pool, postgres| {
            let at = millis("p.occurred_at", postgres);
            let query = format!(
                "SELECT sequence, {at} AS at_ms, account_fingerprint, provider,
                    COALESCE(NULLIF(resolved_model, ''), model) AS model, reasoning_effort,
                    input_tokens, output_tokens, reasoning_tokens, cache_hit_tokens, cache_miss_tokens,
                    duration_ms, request_bytes
                 FROM provider_usage_events p
                 WHERE machine_id = $1 AND producer_id = $2 AND sequence > $3
                 ORDER BY sequence LIMIT $4",
            );
            sql::query_as(&query)
                .bind(producer.0)
                .bind(producer.1)
                .bind(after_seq)
                .bind(limit)
                .fetch_all(pool)
                .await
        })?)
    }
}

mod audit;
