use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::store::eval_sources::EvalProducer;

use super::{
    BATCH, Classify, Result, SourceDecode, Step, Store, StoreUnavailable, TWO_HOURS_MS, TimeScan,
    commit, cursor,
};

pub(super) fn cache_lane(requests: bool) -> &'static str {
    if requests {
        "llm_request.claude_otlp"
    } else {
        "cache_event"
    }
}

pub(super) async fn cache_step(store: &Store, requests: bool) -> Result<Step> {
    let lane = cache_lane(requests);
    let scan: TimeScan = cursor(store, lane).await?;
    let (since, through) = scan.bounds(TWO_HOURS_MS);
    let rows = store
        .cache_observations(
            requests,
            since,
            through,
            scan.after.parts(),
            i64::from(BATCH),
        )
        .await
        .classify(StoreUnavailable)?;
    let mut facts = Vec::new();
    let mut envelopes: BTreeMap<_, crate::store::eval_facts::EvalEnvelope> = BTreeMap::new();
    for row in &rows {
        if requests && !row.is_claude_request() {
            continue;
        }
        let key = (row.session_id.as_str(), row.agent_no);
        let envelope = match envelopes.entry(key) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.get().clone(),
            std::collections::btree_map::Entry::Vacant(entry) => entry
                .insert(
                    store
                        .eval_session_envelope(&row.session_id, row.agent_no)
                        .await
                        .classify(StoreUnavailable)?,
                )
                .clone(),
        };
        if requests {
            facts.extend(row.claude_facts(envelope).classify(SourceDecode)?);
        } else {
            facts.push(row.cache_fact(envelope).classify(SourceDecode)?);
        }
    }
    scan.finish(
        store,
        lane,
        through,
        rows.last().map(|row| row.key()),
        rows.len() == usize::from(BATCH),
        &facts,
    )
    .await
}

#[derive(Default, Deserialize, Serialize)]
struct GatewayCursor {
    /// JSON maps cannot have tuple keys. Checkpoint a sorted list of
    /// (producer, sequence) pairs so the source key remains unambiguous.
    sequences: Vec<(EvalProducer, i64)>,
    after: EvalProducer,
    active: Option<EvalProducer>,
}

pub(super) async fn gateway_step(store: &Store) -> Result<Step> {
    const LANE: &str = "llm_request.deepseek_gateway";
    let mut cursor: GatewayCursor = cursor(store, LANE).await?;
    let next = match cursor.active.take() {
        Some(active) => Some(active),
        None => store
            .next_usage_producer((&cursor.after.machine_id, &cursor.after.producer_id))
            .await
            .classify(StoreUnavailable)?
            .map(|(machine_id, producer_id)| EvalProducer {
                machine_id,
                producer_id,
            }),
    };
    let Some(producer) = next else {
        cursor.after = EvalProducer::default();
        commit(store, LANE, &cursor, &[]).await?;
        return Ok(Step::Idle);
    };
    let index = cursor
        .sequences
        .binary_search_by(|(key, _)| key.cmp(&producer));
    let sequence = index.ok().map_or(-1, |index| cursor.sequences[index].1);
    let rows = store
        .usage_requests(
            (&producer.machine_id, &producer.producer_id),
            sequence,
            i64::from(BATCH),
        )
        .await
        .classify(StoreUnavailable)?;
    let mut facts = Vec::new();
    for row in &rows {
        facts.extend(row.facts(&producer).classify(SourceDecode)?);
    }
    if let Some(last) = rows.last() {
        match index {
            Ok(index) => cursor.sequences[index].1 = last.sequence,
            Err(index) => cursor
                .sequences
                .insert(index, (producer.clone(), last.sequence)),
        }
    }
    cursor.after = producer.clone();
    if rows.len() == usize::from(BATCH) {
        cursor.active = Some(producer);
    }
    commit(store, LANE, &cursor, &facts).await?;
    Ok(Step::Work)
}
