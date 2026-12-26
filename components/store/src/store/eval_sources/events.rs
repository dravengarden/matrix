use std::collections::{BTreeMap, HashSet};

use anyhow::Result;
use serde_json::Value;

use crate::{
    agent_model::Event,
    context_rollover::{AGENT_SWITCH_UPDATE, CLEAR_UPDATE},
    model::Envelope,
};

use super::super::super::{EvalSessionKey, canonical_json, now_ms, write_ledger};
use super::super::{EventMapper, EventRow, TurnRow};
use super::{Store, millis, sql};
use crate::store::transcript_steps::{PROMPT, TURN_END};
use crate::store::transcripts::{Find, Kind};

const TURN_BATCH: u16 = 32;
const EVENT_PAGE: usize = 256;

/// The sequence after `seq`, which is -1 before the first row.
fn next(seq: i64) -> u64 {
    u64::try_from(seq.saturating_add(1)).unwrap_or(0)
}

#[derive(Default)]
pub struct EventProgress {
    /// Backlog may remain for this session. The next invocation reads the
    /// durable cursor again and can safely race pre-delete projection.
    pub more: bool,
    pub inserted: i64,
    pub(super) checkpoint: Option<(i64, i64)>,
}

impl Store {
    pub async fn eval_reconcile_sessions(
        &self,
        since_ms: i64,
        after_id: &str,
        limit: i64,
    ) -> Result<Vec<String>> {
        // The facts are in another file.
        let with_facts: String = sql::query_scalar(
            "SELECT json_group_array(DISTINCT session_id) FROM turn_cache_facts
             WHERE session_id > $1 AND occurred_at_ms >= $2",
        )
        .bind(after_id)
        .bind(since_ms)
        .fetch_one(self.turn_facts().await?.readers())
        .await?;
        Ok(read_source!(self, |pool, postgres| {
            let updated = if postgres {
                "s.updated_at >= to_timestamp(CAST($2 AS BIGINT)::double precision / 1000)"
            } else {
                "s.updated_at_ms >= $2"
            };
            let query = format!(
                "SELECT s.id FROM sessions s WHERE s.id > $1
                   AND ({updated} OR s.id IN (SELECT value FROM json_each($4)))
                 ORDER BY s.id LIMIT $3",
            );
            sql::query_scalar(&query)
                .bind(after_id)
                .bind(since_ms)
                .bind(limit)
                .bind(&with_facts)
                .fetch_all(pool)
                .await
        })?)
    }

    pub async fn project_eval_session_batch(
        &self,
        session_id: &str,
        expected_creation: Option<i64>,
    ) -> Result<EventProgress> {
        self.project_eval_session(session_id, expected_creation, false)
            .await
    }

    /// `leaving`: the transcript is about to be deleted.
    pub(super) async fn project_eval_session(
        &self,
        session_id: &str,
        expected_creation: Option<i64>,
        leaving: bool,
    ) -> Result<EventProgress> {
        if !self.evals_mode().enabled() {
            return Ok(EventProgress::default());
        }
        let Some(created_ms) = self.eval_session_creation(session_id).await? else {
            return Ok(EventProgress::default());
        };
        if created_ms <= 0 || expected_creation.is_some_and(|expected| expected != created_ms) {
            return Ok(EventProgress::default());
        }
        let session = EvalSessionKey {
            session_id: session_id.to_owned(),
            session_created_at_ms: created_ms,
        };
        let previous_seq = self.eval_session_cursor(&session).await?.unwrap_or(-1);
        let turns = self.eval_turn_page(&session, previous_seq, leaving).await?;
        let Some(through) = turns.last().map(|row| row.seq) else {
            return Ok(EventProgress {
                checkpoint: Some((created_ms, previous_seq)),
                ..EventProgress::default()
            });
        };
        let more = turns.len() == usize::from(TURN_BATCH);
        let (last_seq, facts) = self
            .map_eval_event_page(&session, previous_seq, through, turns)
            .await?;
        let inserted = if last_seq > previous_seq {
            self.advance_eval_session_cursor(&session, last_seq, &facts)
                .await?
        } else {
            0
        };
        Ok(EventProgress {
            more: more && last_seq == through,
            inserted,
            checkpoint: Some((created_ms, last_seq)),
        })
    }

    async fn map_eval_event_page(
        &self,
        session: &EvalSessionKey,
        previous_seq: i64,
        through: i64,
        turns: Vec<TurnRow>,
    ) -> Result<(i64, Vec<super::super::super::EvalFact>)> {
        let key = self.eval_user_text_hmac_key().await?;
        let envelopes = self
            .eval_agent_envelopes(&session.session_id, None, true, &key)
            .await?;
        let segments = self
            .eval_agent_segments(&session.session_id, through)
            .await?;
        let keys = self
            .eval_user_turn_text_keys(session)
            .await?
            .into_iter()
            .collect();
        let previous = self.eval_previous_turn(session, previous_seq).await?;
        let mut mapper = EventMapper::new(session, &key, &envelopes, &segments, keys, previous);
        let turns: BTreeMap<_, _> = turns.into_iter().map(|turn| (turn.seq, turn)).collect();
        let mut completed = previous_seq;
        let mut after = previous_seq;
        let mut facts = Vec::new();
        while after < through {
            let rows = self.eval_events_page(session, after, through).await?;
            if rows.is_empty() {
                break;
            }
            for row in rows {
                after = row.seq;
                let projected = mapper.push(&row, turns.get(&row.seq))?;
                if !projected.is_empty() {
                    completed = row.seq;
                    facts.extend(projected);
                }
            }
        }
        Ok((completed, facts))
    }

    async fn eval_session_creation(&self, id: &str) -> Result<Option<i64>> {
        Ok(read_source!(self, |pool, postgres| {
            let query = format!(
                "SELECT {} FROM sessions s WHERE s.id = $1",
                millis("s.created_at", postgres)
            );
            sql::query_scalar(&query)
                .bind(id)
                .fetch_optional(pool)
                .await
        })?)
    }

    async fn eval_agent_segments(&self, id: &str, through: i64) -> Result<Vec<(i64, i32)>> {
        Ok(read_source!(self, |pool, _postgres| {
            sql::query_as(
                "SELECT start_seq, agent_no FROM session_agent_segments
                WHERE session_id = $1 AND start_seq <= $2 ORDER BY start_seq",
            )
            .bind(id)
            .bind(through)
            .fetch_all(pool)
            .await
        })?)
    }

    async fn eval_turn_page(
        &self,
        session: &EvalSessionKey,
        after: i64,
        leaving: bool,
    ) -> Result<Vec<TurnRow>> {
        if self.eval_session_creation(&session.session_id).await?
            != Some(session.session_created_at_ms)
        {
            return Ok(Vec::new());
        }
        let ends = Find {
            range: next(after)..u64::MAX,
            kinds: &[TURN_END],
            limit: usize::from(TURN_BATCH),
            ..Find::default()
        };
        let mut rows = self.transcript(&session.session_id).await?;
        let ends = rows.outline(&ends).await?;
        drop(rows);
        let ends = ends.into_iter().map(|row| i64::try_from(row.seq));
        let ends = ends.collect::<Result<Vec<_>, _>>()?;
        let (Some(first), Some(last)) = (ends.first(), ends.last()) else {
            return Ok(Vec::new());
        };
        let places = match self.turn_facts().await {
            Ok(ledger) => vec![ledger.readers()],
            // Nobody can wait for the copy, so read both places. The later wins.
            Err(_) if leaving => vec![&self.sqlite().pool, self.eval_ledger()?.readers()],
            Err(error) => return Err(error),
        };
        let mut facts = BTreeMap::new();
        for place in places {
            let rows: Vec<TurnRow> = sql::query_as(
                "SELECT f.turn_end_seq AS seq, f.provider, f.provider_version,
                        f.provider_account_id, f.model,
                        f.prompt_origin, f.idle_gap_ms, f.renewed, f.compacted, f.resume_cause,
                        f.inclusive_input_tokens AS input, f.other_uncached_input_tokens AS uncached_input,
                        f.cached_read_tokens AS cache_read, f.cache_write_tokens AS cache_write,
                        f.output_tokens AS output, f.reasoning_tokens AS reasoning
                 FROM turn_cache_facts f
                 WHERE f.session_id = $1 AND f.session_created_at_ms = $2
                    AND f.turn_end_seq BETWEEN $3 AND $4",
            )
            .bind(&session.session_id)
            .bind(session.session_created_at_ms)
            .bind(first)
            .bind(last)
            .fetch_all(place)
            .await?;
            facts.extend(rows.into_iter().map(|fact| (fact.seq, fact)));
        }
        let turn = |seq| {
            facts.remove(&seq).unwrap_or(TurnRow {
                seq,
                ..TurnRow::default()
            })
        };
        Ok(ends.into_iter().map(turn).collect())
    }

    /// The next rows, with the content of those that the mapper reads.
    async fn eval_events_page(
        &self,
        session: &EvalSessionKey,
        after: i64,
        through: i64,
    ) -> Result<Vec<EventRow>> {
        let page = Find {
            range: next(after)..next(through),
            limit: EVENT_PAGE,
            ..Find::default()
        };
        let mut rows = self.transcript(&session.session_id).await?;
        let page = rows.outline(&page).await?;
        let (Some(first), Some(last)) = (page.first(), page.last()) else {
            return Ok(Vec::new());
        };
        let mapped = Find {
            range: first.seq..last.seq + 1,
            kinds: &[
                TURN_END,
                PROMPT,
                Kind::Update("tool_call"),
                Kind::Update("tool_call_update"),
                Kind::Update(CLEAR_UPDATE),
                Kind::Update(AGENT_SWITCH_UPDATE),
            ],
            ..Find::default()
        };
        let mapped = rows.find(&mapped).await?.into_iter();
        let mut mapped: BTreeMap<_, _> = mapped.map(|row| (row.seq, row.payload)).collect();
        page.into_iter()
            .map(|row| {
                Ok(EventRow {
                    seq: i64::try_from(row.seq)?,
                    at_ms: row.at_ms,
                    payload: mapped.remove(&row.seq),
                })
            })
            .collect()
    }

    async fn eval_previous_turn(
        &self,
        session: &EvalSessionKey,
        seq: i64,
    ) -> Result<Option<(i64, bool)>> {
        let Ok(seq) = u64::try_from(seq) else {
            return Ok(None);
        };
        let row = self.transcript(&session.session_id).await?.row(seq).await?;
        let row = row.filter(|row| row.text("/kind") == Some("turn_end"));
        Ok(row.map(|row| {
            let cancelled = row.text("/stop_reason").is_some_and(|raw| {
                crate::store::turn_cache_facts::normalize_stop_reason(raw) == "cancelled"
            });
            (row.at_ms, cancelled)
        }))
    }

    /// Session cursors commit their own facts. Track their lane's aggregate
    /// progress alongside the checkpoint for the reconciliation scan.
    pub async fn record_eval_event_progress(&self, cursor: &Value, inserted: i64) -> Result<()> {
        if self.evals_mode().enabled() {
            let cursor = canonical_json(cursor.clone())?;
            write_ledger!(self, |tx| {
                sql::query(
                    "INSERT INTO eval_projector_state (family, cursor, rows_projected, updated_at_ms)
                     VALUES ('turn', $1, $2, $3)
                     ON CONFLICT (family) DO UPDATE SET cursor = excluded.cursor,
                       rows_projected = eval_projector_state.rows_projected + excluded.rows_projected,
                       last_error_code = NULL, updated_at_ms = excluded.updated_at_ms",
                )
                .bind(&cursor).bind(inserted).bind(now_ms()).execute(&mut *tx).await?;
            });
        }
        Ok(())
    }
}

/// A wake-up hint, sent only after the batch commits. The writer already
/// knows session ids. Resolve their creation times in the read lane so the
/// persistence path needs no extra store call.
pub fn mark_session_dirty(store: &Store, events: &[Envelope]) {
    if store.evals_mode().enabled() {
        let mut marked = HashSet::new();
        for event in events {
            if matches!(event.event, Event::TurnEnd { .. }) && marked.insert(&event.session_id) {
                super::super::super::capture::mark_session_dirty(EvalSessionKey {
                    session_id: event.session_id.clone(),
                    session_created_at_ms: 0,
                });
            }
        }
    }
}
