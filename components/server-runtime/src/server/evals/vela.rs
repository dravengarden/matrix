//! Sends the facts of the ledger to a Vela collector on this host. All Evals
//! reads get their numbers there, with [`ask`].

use std::time::Duration;

use anyhow::Result;
use serde_json::{Map, Value, json};
use tokio::sync::watch;
use tokio::time::{Instant, sleep};

use super::query::Failure;
use crate::store::Store;
use crate::store::eval_facts::{EvalCopyCursor, EvalProjectorError, EvalStoredFact};
use crate::vela::{
    Sender, attribute,
    sql::{self, Coverage, Rows},
};

pub(super) const LANE: &str = "copy.vela";
const SERVICE: &str = "matrix-evals";
const BATCH: i64 = 1_000;
/// Between full batches, so that the first copy leaves room for other work.
const YIELD: Duration = Duration::from_millis(250);
/// Where writes are serialized, a fact is in Vela a moment after this.
const IDLE: Duration = Duration::from_secs(2);
const IDLE_SETTLING: Duration = Duration::from_secs(10);
const TIMEOUT: Duration = Duration::from_secs(30);
/// Longer than a write to the ledger takes where writes run beside each other.
/// See `Store::eval_facts_after`.
const SETTLE_MS: i64 = 60_000;

#[derive(Debug, PartialEq)]
pub(super) enum Answer {
    Complete(Vec<Vec<Value>>),
    /// More rows than one answer can have. Ask for less.
    Truncated,
}

/// Runs one statement. Only an answer that Vela calls complete becomes numbers.
pub(super) async fn ask(
    vela: &sql::Reader,
    statement: &str,
    deadline: Instant,
) -> Result<Answer, Failure> {
    let left = deadline.saturating_duration_since(Instant::now());
    match vela.query_arrays(statement, left).await {
        Ok(Rows { rows, coverage }) => match coverage {
            Coverage::Complete => Ok(Answer::Complete(rows)),
            Coverage::Truncated => Ok(Answer::Truncated),
            Coverage::OutOfTime => Err(Failure::VELA_TIMEOUT),
            Coverage::Partial => Err(Failure::VELA_INCOMPLETE),
        },
        Err(error) => {
            tracing::warn!(%error, "evals cannot read Vela");
            Err(match error {
                sql::Error::OutOfTime => Failure::VELA_TIMEOUT,
                sql::Error::Unavailable(_) => Failure::VELA_UNAVAILABLE,
            })
        }
    }
}

pub(super) struct Copy {
    sender: Sender,
}

impl Copy {
    pub(super) fn new(url: &str) -> Result<Self> {
        let sender = Sender::new(url, TIMEOUT)?;
        Ok(Self { sender })
    }

    pub(super) async fn run(self, store: Store, mut shutdown: watch::Receiver<bool>) {
        let mut backoff = Duration::from_secs(2);
        let serialized = store.eval_writes_are_serialized();
        let idle = if serialized { IDLE } else { IDLE_SETTLING };
        loop {
            let until = if serialized {
                i64::MAX
            } else {
                super::projectors::now_ms() - SETTLE_MS
            };
            let result = tokio::select! {
                _ = shutdown.wait_for(|stop| *stop) => return,
                result = self.step(&store, until) => result,
            };
            let pause = match result {
                Ok(more) => {
                    backoff = Duration::from_secs(2);
                    if more { YIELD } else { idle }
                }
                Err(error) => {
                    tracing::warn!(%error, ?backoff, "sending eval facts to Vela failed");
                    if let Err(error) = store
                        .advance_eval_projector(LANE, None, &[], Some(EvalProjectorError::Delivery))
                        .await
                    {
                        tracing::warn!(%error, "sending eval facts could not persist its error state");
                    }
                    let pause = backoff;
                    backoff = (backoff * 2).min(Duration::from_secs(300));
                    pause
                }
            };
            tokio::select! {
                _ = shutdown.wait_for(|stop| *stop) => return,
                () = sleep(pause) => {}
            }
        }
    }

    /// Sends one batch. A batch can be sent twice, and a fact keeps its key.
    pub(super) async fn step(&self, store: &Store, until_ms: i64) -> Result<bool> {
        let cursor: EvalCopyCursor = store.eval_copy_cursor(LANE).await?;
        let facts = store.eval_facts_after(&cursor, until_ms, BATCH).await?;
        let Some(last) = facts.last() else {
            return Ok(false);
        };
        self.send(&facts).await?;
        let count = i64::try_from(facts.len())?;
        store.advance_eval_copy(LANE, &last.cursor(), count).await?;
        Ok(count == BATCH)
    }

    async fn send(&self, facts: &[EvalStoredFact]) -> Result<()> {
        let records = facts.iter().map(record).collect::<Result<Vec<_>>>()?;
        self.sender.send(SERVICE, records).await
    }
}

fn record(fact: &EvalStoredFact) -> Result<Value> {
    let mut all = Map::new();
    all.insert("vela.key".into(), json!(fact.fact_id));
    for (name, value) in [
        ("family", json!(fact.family)),
        ("schema_version", json!(fact.schema_version)),
        ("ingested_at_ms", json!(fact.ingested_at_ms)),
        ("lane", json!(fact.lane)),
        ("owner_user_id", json!(fact.owner_user_id)),
        ("session_id", json!(fact.session_id)),
        ("session_created_at_ms", json!(fact.session_created_at_ms)),
        ("agent_no", json!(fact.agent_no)),
        ("session_origin", json!(fact.session_origin)),
        ("eval_trial_id", json!(fact.eval_trial_id)),
        ("task_episode_id", json!(fact.task_episode_id)),
        ("turn_seq", json!(fact.turn_seq)),
        ("provider", json!(fact.provider)),
        ("provider_version", json!(fact.provider_version)),
        ("model", json!(fact.model)),
        ("effort", json!(fact.effort)),
        ("account_id", json!(fact.account_id)),
        ("machine_id", json!(fact.machine_id)),
        ("execution_mode", json!(fact.execution_mode)),
        ("workspace_key", json!(fact.workspace_key)),
        ("release_set_digest", json!(fact.release_set_digest)),
        ("config_digest", json!(fact.config_digest)),
    ] {
        if !value.is_null() {
            all.insert(name.into(), value);
        }
    }
    // Families have dimensions with names from the envelope, such as `lane`.
    for (name, value) in fact.dims()? {
        all.insert(format!("dim.{name}"), value);
    }
    for (name, value) in fact.measures()? {
        all.insert(format!("measure.{name}"), json!(value));
    }
    let attributes = all
        .iter()
        .map(|(name, value)| attribute(name, value))
        .collect::<Result<Vec<_>>>()?;
    let nanos = i128::from(fact.observed_at_ms) * 1_000_000;
    Ok(json!({
        "timeUnixNano": nanos.to_string(),
        "severityNumber": 9,
        "eventName": "matrix.eval.fact",
        "attributes": attributes,
    }))
}

#[cfg(test)]
#[path = "vela/tests.rs"]
mod tests;
