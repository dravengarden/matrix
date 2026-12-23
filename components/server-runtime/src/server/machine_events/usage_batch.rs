//! What becomes of each event of a Provider usage batch.
//!
//! A Machine keeps its events until they are acknowledged, and an
//! acknowledgement drops everything up to a sequence. One event this
//! Controller cannot take must therefore neither be acknowledged by accident
//! nor keep the events behind it from being stored.

use crate::machine_protocol::ProviderUsageEvent;
use crate::store::{RuntimeIncidentWrite, Store};

#[derive(Debug, Default)]
pub struct UsageBatch {
    accepted: Vec<ProviderUsageEvent>,
    /// Broken for every Controller. Kept whole in the incident ledger.
    invalid: Vec<(ProviderUsageEvent, String)>,
    /// The first event that waits on its Machine: a Provider this Controller
    /// does not know now, or a newer format, may be accepted later.
    pub held: Option<(u64, String)>,
    /// The Machine may drop everything up to here once the batch is settled.
    acknowledge: Option<u64>,
}

/// Sort a batch by what this Controller can do with its events.
/// `source_allowed` says whether a Provider agent may report through the
/// producer.
pub fn sort(
    producer_id: &str,
    (first, last): (u64, u64),
    events: Vec<ProviderUsageEvent>,
    source_allowed: impl Fn(&ProviderUsageEvent) -> bool,
) -> Result<UsageBatch, &'static str> {
    if events.len() > 200
        || events.first().is_none_or(|event| event.sequence != first)
        || events.last().is_none_or(|event| event.sequence != last)
        || events
            .windows(2)
            .any(|pair| pair[0].sequence >= pair[1].sequence)
    {
        return Err("invalid provider usage sequence envelope");
    }
    let mut batch = UsageBatch::default();
    for event in events {
        let sequence = event.sequence;
        if let Some(reason) = Store::invalid_provider_usage_event(producer_id, &event) {
            batch.invalid.push((event, reason));
        } else if event.schema_version > Store::USAGE_SCHEMA_VERSION {
            let version = event.schema_version;
            batch
                .held
                .get_or_insert_with(|| (sequence, format!("usage format {version} is newer")));
        } else if source_allowed(&event) {
            batch.accepted.push(event);
        } else {
            let (agent, provider) = (event.agent, event.provider);
            batch.held.get_or_insert_with(|| {
                let reason = format!("agent {agent} of {provider} may not report through it");
                (sequence, reason)
            });
        }
        if batch.held.is_none() {
            batch.acknowledge = Some(sequence);
        }
    }
    Ok(batch)
}

/// What the store did with a batch.
#[derive(Debug, PartialEq, Eq)]
pub enum Settled {
    /// Everything it can take is stored; acknowledge up to here.
    Stored(Option<u64>),
    /// The connection that delivered it is over.
    Superseded,
}

/// Store the accepted events, and keep each broken one as an incident. An
/// error leaves the whole batch to the Machine; repeating it changes nothing.
/// After the acknowledgement the incident is the only copy of a broken event, so
/// never store it with `note_runtime_incident`, which may give up.
pub async fn settle(
    store: &Store,
    machine_id: &str,
    connection_epoch: &str,
    producer_id: &str,
    batch: &UsageBatch,
) -> anyhow::Result<Settled> {
    for (event, reason) in &batch.invalid {
        store
            .upsert_runtime_incident(&incident(machine_id, producer_id, event, reason))
            .await?;
        tracing::warn!(
            machine = %machine_id,
            producer_id = %producer_id,
            sequence = event.sequence,
            %reason,
            "broken provider usage event kept as a runtime incident"
        );
    }
    if !batch.accepted.is_empty()
        && store
            .ingest_provider_usage_for_epoch(
                machine_id,
                connection_epoch,
                producer_id,
                &batch.accepted,
            )
            .await?
            .is_none()
    {
        return Ok(Settled::Superseded);
    }
    Ok(Settled::Stored(batch.acknowledge))
}

fn incident(
    machine_id: &str,
    producer_id: &str,
    event: &ProviderUsageEvent,
    reason: &str,
) -> RuntimeIncidentWrite {
    let (sequence, at) = (event.sequence, event.occurred_at_ms);
    RuntimeIncidentWrite {
        // The time tells apart a sequence that a new spool counts again.
        id: format!("provider-usage:{machine_id}:{producer_id}:{sequence}:{at}"),
        occurred_at_ms: at,
        source: "controller".to_owned(),
        classification: "provider_usage_invalid".to_owned(),
        severity: "warning".to_owned(),
        state: "failed".to_owned(),
        summary: format!("Usage event {sequence} of {producer_id} was not counted: {reason}"),
        fingerprint: format!("provider_usage_invalid:{producer_id}:{reason}"),
        session_id: None,
        client_id: None,
        machine_id: Some(machine_id.to_owned()),
        trace_id: None,
        build: Some(env!("CARGO_PKG_VERSION").to_owned()),
        evidence_start_ms: at,
        evidence_end_ms: at,
        detail: serde_json::json!({ "source": "provider_usage", "event": event }),
    }
}

#[cfg(test)]
mod tests;
