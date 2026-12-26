use std::collections::BTreeMap;

use anyhow::Result;
use sqlx::Row as _;

use super::super::{
    BreakSegmentInput, NormalizedTurnCacheUsage, TurnCacheFact, classify_break_segment,
};
use super::to_u64;
use crate::store::SqliteStorage;

fn segment_for_row(
    prev_seq: Option<i64>,
    current: Option<i64>,
    cached: Option<i64>,
    usage_observed: bool,
    renewed: bool,
    compacted: bool,
    prev_compacted: Option<bool>,
) -> Option<&'static str> {
    let current = current?;
    let usage = usage_observed.then_some(NormalizedTurnCacheUsage {
        cached_read_tokens: cached,
        total_tokens: current,
        inclusive_input_tokens: current,
        cache_write_tokens: None,
        other_uncached_input_tokens: None,
        output_tokens: 0,
        reasoning_tokens: None,
    });
    classify_break_segment(&BreakSegmentInput {
        has_prior_turn: prev_seq.is_some(),
        renewed,
        compacted,
        prev_compacted: prev_compacted.unwrap_or(false),
        usage,
    })
    .map(|segment| segment.as_str())
}

impl SqliteStorage {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn session_break_segments(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        session_id: &str,
        owner_user_id: Option<&str>,
        provider: &str,
        provider_account_id: &str,
        live_incarnation: Option<i64>,
        recent_rows: &[sqlx::sqlite::SqliteRow],
        recent_turns: &mut [TurnCacheFact],
    ) -> Result<BTreeMap<String, u64>> {
        // Read narrow rows for the whole session so even the oldest returned
        // recent turn has its predecessor, without loading full historical facts.
        let breaks_sql = "SELECT session_created_at_ms, turn_end_seq, renewed, compacted, usage_observed, inclusive_input_tokens, cached_read_tokens, CASE WHEN prev_turn_end_ms IS NOT NULL THEN LAG(turn_end_seq) OVER w END AS prev_seq, CASE WHEN prev_turn_end_ms IS NOT NULL THEN LAG(compacted) OVER w END AS prev_compacted FROM turn_cache_facts WHERE session_id = $1 AND provider = $2 AND provider_account_id = $3 AND owner_user_id IS $4 AND ($5 IS NULL OR session_created_at_ms = $5) WINDOW w AS (PARTITION BY session_created_at_ms, COALESCE(agent_no,1) ORDER BY turn_end_seq)";
        let break_rows = crate::store::observed_sql::query(breaks_sql)
            .bind(session_id)
            .bind(provider)
            .bind(provider_account_id)
            .bind(owner_user_id)
            .bind(live_incarnation)
            .fetch_all(&mut **tx)
            .await?;
        let mut break_segments = BTreeMap::new();
        for row in break_rows {
            if let Some(label) = segment_for_row(
                row.try_get("prev_seq")?,
                row.try_get("inclusive_input_tokens")?,
                row.try_get("cached_read_tokens")?,
                row.try_get("usage_observed")?,
                row.try_get("renewed")?,
                row.try_get("compacted")?,
                row.try_get("prev_compacted")?,
            ) {
                *break_segments.entry(label.to_owned()).or_insert(0) += 1;
                let seq = to_u64(row.try_get("turn_end_seq")?);
                let incarnation: i64 = row.try_get("session_created_at_ms")?;
                for (recent, turn) in recent_rows.iter().zip(recent_turns.iter_mut()) {
                    if turn.turn_end_seq == seq
                        && recent.try_get::<i64, _>("session_created_at_ms")? == incarnation
                    {
                        turn.break_segment = Some(label.to_owned());
                    }
                }
            }
        }

        Ok(break_segments)
    }
}
