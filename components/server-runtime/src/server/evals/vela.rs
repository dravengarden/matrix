//! Copies the fact ledger to a Vela collector on this host. The ledger stays
//! the authority: nothing reads the copy back.

use std::net::IpAddr;
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::watch;
use tokio::time::sleep;
use url::Url;

use crate::store::Store;
use crate::store::eval_facts::{EvalCopyCursor, EvalProjectorError, EvalStoredFact};

const LANE: &str = "copy.vela";
const SERVICE: &str = "matrix-evals";
const BATCH: i64 = 1_000;
/// Between full batches, so that the first copy leaves room for other work.
const YIELD: Duration = Duration::from_millis(250);
const IDLE: Duration = Duration::from_secs(10);
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_ANSWER: usize = 16 * 1024;
/// Longer than a write to the ledger takes. See `Store::eval_facts_after`.
const SETTLE_MS: i64 = 60_000;

pub(super) struct Copy {
    client: reqwest::Client,
    endpoint: Url,
}

impl Copy {
    pub(super) fn new(url: &str) -> Result<Self> {
        let url = Url::parse(url).context("invalid Vela URL")?;
        let loopback = url
            .host_str()
            .map(|host| host.trim_matches(['[', ']']))
            .and_then(|host| host.parse::<IpAddr>().ok())
            .is_some_and(|ip| ip.is_loopback());
        ensure!(
            url.scheme() == "http" && loopback,
            "Evals facts are copied only to http on a loopback address"
        );
        Ok(Self {
            client: reqwest::Client::builder()
                .timeout(TIMEOUT)
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            endpoint: url.join("/v1/logs")?,
        })
    }

    pub(super) async fn run(self, store: Store, mut shutdown: watch::Receiver<bool>) {
        let mut backoff = Duration::from_secs(2);
        loop {
            let result = tokio::select! {
                _ = shutdown.wait_for(|stop| *stop) => return,
                result = self.step(&store, super::projectors::now_ms() - SETTLE_MS) => result,
            };
            let pause = match result {
                Ok(more) => {
                    backoff = Duration::from_secs(2);
                    if more { YIELD } else { IDLE }
                }
                Err(error) => {
                    tracing::warn!(%error, ?backoff, "copying eval facts to Vela failed");
                    if let Err(error) = store
                        .advance_eval_projector(LANE, None, &[], Some(EvalProjectorError::Delivery))
                        .await
                    {
                        tracing::warn!(%error, "eval copy could not persist its error state");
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
    async fn step(&self, store: &Store, until_ms: i64) -> Result<bool> {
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
        let body = json!({"resourceLogs": [{
            "resource": {"attributes": [attribute("service.name", &json!(SERVICE))?]},
            "scopeLogs": [{"logRecords": records}],
        }]});
        let mut response = self
            .client
            .post(self.endpoint.clone())
            .json(&body)
            .send()
            .await?;
        ensure!(
            response.status() == reqwest::StatusCode::OK,
            "Vela answered with status {}",
            response.status()
        );
        let mut answer = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                answer.len() + chunk.len() <= MAX_ANSWER,
                "Vela sent too long an answer"
            );
            answer.extend_from_slice(&chunk);
        }
        ensure!(
            accepts_all(&answer),
            "Vela did not accept all of {} facts",
            facts.len()
        );
        Ok(())
    }
}

/// Whether this is the answer of OTLP that nothing was rejected. The count can
/// be a string, as JSON has 64-bit integers.
fn accepts_all(answer: &[u8]) -> bool {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Answer {
        #[serde(default)]
        partial_success: Partial,
    }
    #[derive(Default, Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Partial {
        #[serde(default)]
        rejected_log_records: Value,
        #[serde(default, rename = "errorMessage")]
        _error_message: Option<String>,
    }
    // A struct can also be read from an array.
    answer.trim_ascii_start().starts_with(b"{")
        && serde_json::from_slice::<Answer>(answer).is_ok_and(|answer| {
            let rejected = answer.partial_success.rejected_log_records;
            rejected.is_null() || rejected == 0 || rejected == "0"
        })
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

fn attribute(name: &str, value: &Value) -> Result<Value> {
    let value = match value {
        Value::String(text) => json!({"stringValue": text}),
        Value::Bool(flag) => json!({"boolValue": flag}),
        Value::Number(number) if number.is_i64() => json!({"intValue": number.to_string()}),
        _ => bail!("eval fact has an unexpected value for {name}"),
    };
    Ok(json!({"key": name, "value": value}))
}

#[cfg(test)]
#[path = "vela/tests.rs"]
mod tests;
