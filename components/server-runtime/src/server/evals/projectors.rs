//! Controller projector workers. Each source owns one durable checkpoint.

mod events;
mod historical;
mod releases;
mod requests;
mod windows;

use std::{sync::Arc, time::Duration};

use anyhow::Error;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

use crate::server::state::AppState;
use crate::store::Store;
use crate::store::eval_facts::{EvalFact, EvalProjectorError, EvalSessionKey};
use crate::store::eval_sources::EvalTimeKey;

const BATCH: u16 = 128;
const YIELD: Duration = Duration::from_millis(50);
const IDLE: Duration = Duration::from_secs(10);
const PASS_TIMEOUT: Duration = Duration::from_secs(60);
const TWO_HOURS_MS: i64 = 7_200_000;

pub(super) async fn run(state: Arc<AppState>, dirty: Option<mpsc::Receiver<EvalSessionKey>>) {
    let Some(store) = state
        .store
        .as_ref()
        .filter(|store| store.evals_mode().enabled())
    else {
        return;
    };
    let mut workers = JoinSet::new();
    for source in [
        Source::Events(events::Events::new(dirty)),
        Source::Cache { requests: true },
        Source::Cache { requests: false },
        Source::Gateway,
        Source::Incidents,
        Source::HistoricalCalls,
        Source::Windows,
        Source::Releases(Arc::clone(&state)),
    ] {
        workers.spawn(drive(store.clone(), state.shutdown.clone(), source));
    }
    while let Some(result) = workers.join_next().await {
        if let Err(error) = result {
            tracing::error!(%error, "eval projector worker exited unexpectedly");
        }
    }
}

enum Source {
    Events(events::Events),
    Cache { requests: bool },
    Gateway,
    Incidents,
    HistoricalCalls,
    Windows,
    Releases(Arc<AppState>),
}

impl Source {
    fn key(&self) -> &'static str {
        match self {
            Self::Events(_) => "turn",
            Self::Cache { requests } => requests::cache_lane(*requests),
            Self::Gateway => "llm_request.deepseek_gateway",
            Self::Incidents => "execution_event",
            Self::HistoricalCalls => "delegation",
            Self::Windows => "account_window",
            Self::Releases(_) => "release_marker",
        }
    }

    async fn step(&mut self, store: &Store) -> Result<Step> {
        match self {
            Self::Events(events) => events.step(store).await,
            Self::Cache { requests } => requests::cache_step(store, *requests).await,
            Self::Gateway => requests::gateway_step(store).await,
            Self::Incidents => historical::incident_step(store).await,
            Self::HistoricalCalls => historical::call_step(store).await,
            Self::Windows => windows::step(store).await,
            Self::Releases(state) => releases::step(store, state).await,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Work,
    Idle,
    Complete,
}

type Result<T> = std::result::Result<T, Failure>;

#[derive(Debug)]
struct Failure {
    code: EvalProjectorError,
    error: Error,
}

trait Classify<T> {
    fn classify(self, code: EvalProjectorError) -> Result<T>;
}

impl<T, E: Into<Error>> Classify<T> for std::result::Result<T, E> {
    fn classify(self, code: EvalProjectorError) -> Result<T> {
        self.map_err(|error| Failure {
            code,
            error: error.into(),
        })
    }
}

use EvalProjectorError::{LedgerWrite, SourceDecode, StoreUnavailable};

async fn drive(store: Store, mut shutdown: watch::Receiver<bool>, mut source: Source) {
    let lane = source.key();
    let idle = if matches!(source, Source::Releases(_)) {
        Duration::from_secs(300)
    } else {
        IDLE
    };
    let mut backoff_secs = 2;
    loop {
        let result = tokio::select! {
            _ = shutdown.wait_for(|stop| *stop) => return,
            result = timeout(PASS_TIMEOUT, source.step(&store)) => result,
        };
        let pause = match result {
            Ok(Ok(Step::Complete)) => return,
            Ok(Ok(step)) => {
                backoff_secs = 2;
                if step == Step::Work { YIELD } else { idle }
            }
            result => {
                let failure = result
                    .unwrap_or_else(|error| {
                        Err(Failure {
                            code: EvalProjectorError::Timeout,
                            error: error.into(),
                        })
                    })
                    .unwrap_err();
                tracing::warn!(lane, code = failure.code.as_str(), error = %failure.error,
                    backoff_secs, "eval projector pass failed");
                let recorded = tokio::select! {
                    _ = shutdown.wait_for(|stop| *stop) => return,
                    recorded = timeout(PASS_TIMEOUT, store.advance_eval_projector(lane, None, &[], Some(failure.code))) => recorded,
                };
                if !matches!(recorded, Ok(Ok(_))) {
                    tracing::warn!(lane, "eval projector could not persist its error state");
                }
                let backoff = Duration::from_secs(backoff_secs);
                backoff_secs = (backoff_secs * 2).min(60);
                backoff
            }
        };
        tokio::select! {
            _ = shutdown.wait_for(|stop| *stop) => return,
            () = sleep(pause) => {}
        }
    }
}

async fn cursor<T: DeserializeOwned + Default>(store: &Store, lane: &str) -> Result<T> {
    let value = store
        .eval_projector_cursor(lane)
        .await
        .classify(StoreUnavailable)?
        .map(|state| state.cursor)
        .unwrap_or(Value::Null);
    if value.is_null() {
        Ok(T::default())
    } else {
        serde_json::from_value(value).classify(SourceDecode)
    }
}

async fn commit(
    store: &Store,
    lane: &str,
    cursor: &impl Serialize,
    facts: &[EvalFact],
) -> Result<()> {
    let cursor = serde_json::to_value(cursor).classify(SourceDecode)?;
    store
        .advance_eval_projector(lane, Some(&cursor), facts, None)
        .await
        .classify(LedgerWrite)?;
    Ok(())
}

#[derive(Default, serde::Deserialize, serde::Serialize)]
struct TimeScan {
    watermark_ms: i64,
    through_ms: Option<i64>,
    after: EvalTimeKey,
}

impl TimeScan {
    fn bounds(&self, lookback_ms: i64) -> (i64, i64) {
        (
            self.watermark_ms.saturating_sub(lookback_ms).max(0),
            self.through_ms
                .unwrap_or_else(|| now_ms().max(self.watermark_ms)),
        )
    }

    async fn finish(
        mut self,
        store: &Store,
        lane: &str,
        through_ms: i64,
        last: Option<EvalTimeKey>,
        more: bool,
        facts: &[EvalFact],
    ) -> Result<Step> {
        if more {
            self.through_ms = Some(through_ms);
            self.after = last.expect("full source page has a last row");
        } else {
            self.watermark_ms = through_ms;
            self.through_ms = None;
            self.after = EvalTimeKey::default();
        }
        commit(store, lane, &self, facts).await?;
        Ok(if more { Step::Work } else { Step::Idle })
    }
}

pub(super) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(test)]
#[path = "projectors/tests.rs"]
mod tests;
