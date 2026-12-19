//! Indexed raw-fact sampling over one ledger snapshot.

use std::collections::BTreeMap;

use anyhow::Result;
use serde::Serialize;
use serde_json::Value;
use tokio::time::{Instant, timeout_at};

use super::tier_reads::{EvalReadTransaction, read_snapshot};
use super::{EvalReadSnapshot, Family};
use crate::store::{Store, observed_sql as sql};

pub const EVAL_EXEMPLAR_SAMPLE_LIMIT: usize = 20_000;
const PAGE_SIZE: usize = 512;

pub struct EvalExemplarScan {
    pub family: Family,
    pub from_ms: i64,
    pub to_ms: i64,
    pub deadline: Instant,
    pub row_budget: usize,
}

#[derive(sqlx::FromRow)]
struct EncodedFact {
    fact_id: String,
    observed_at_ms: i64,
    session_id: String,
    session_created_at_ms: i64,
    provider: Option<String>,
    model: Option<String>,
    execution_mode: Option<String>,
    session_origin: Option<String>,
    account_id: Option<String>,
    machine_id: Option<String>,
    dims: String,
    measures: String,
}

pub struct EvalExemplarFact<'a> {
    fact: &'a EncodedFact,
    dims: BTreeMap<String, Value>,
    measures: BTreeMap<String, i64>,
}

impl EvalExemplarFact<'_> {
    pub fn dimension(&self, name: &str) -> Option<&str> {
        match name {
            "provider" => self.fact.provider.as_deref(),
            "model" => self.fact.model.as_deref(),
            "execution_mode" => self.fact.execution_mode.as_deref(),
            "session_origin" => self.fact.session_origin.as_deref(),
            "account_id" => self.fact.account_id.as_deref(),
            "machine_id" => self.fact.machine_id.as_deref(),
            _ => self.dims.get(name).and_then(|value| {
                value
                    .as_str()
                    .or_else(|| value.as_bool().map(|b| if b { "true" } else { "false" }))
            }),
        }
    }

    pub fn has_measure(&self, measure: &str) -> bool {
        self.measures.contains_key(measure)
    }
}

#[derive(Serialize)]
pub struct EvalExemplarSession {
    pub session_id: String,
    pub session_created_at_ms: i64,
    pub events: usize,
    pub first_at_ms: i64,
    pub last_at_ms: i64,
}

#[derive(Default)]
pub struct EvalExemplarSample {
    pub sessions: Vec<EvalExemplarSession>,
    /// Facts that contribute to the visible sample.
    pub scanned: usize,
    pub truncated: bool,
}

impl Store {
    /// Check visibility before evaluating dimensions or counting observations.
    /// Rows rejected by either predicate still consume the internal scan budget.
    pub async fn eval_exemplar_sample(
        &self,
        snapshot: &mut EvalReadSnapshot,
        scan: EvalExemplarScan,
        mut visible: impl FnMut(&str, i64) -> bool,
        mut matches: impl FnMut(&EvalExemplarFact<'_>) -> bool,
    ) -> Result<EvalExemplarSample> {
        let mut sample = EvalExemplarSample::default();
        let mut sessions = BTreeMap::new();
        let mut after = (scan.to_ms, String::new());
        let mut points = 0;
        'pages: while points < scan.row_budget {
            let limit = (scan.row_budget - points).min(PAGE_SIZE);
            let Ok(page) = timeout_at(
                scan.deadline,
                self.eval_exemplar_page(snapshot, &scan, &after, limit),
            )
            .await
            else {
                sample.truncated = true;
                break;
            };
            let page = page?;
            let full = page.len() == limit;
            for row in page {
                if Instant::now() >= scan.deadline {
                    sample.truncated = true;
                    break 'pages;
                }
                points += 1;
                after = (row.observed_at_ms, row.fact_id.clone());
                if !visible(&row.session_id, row.session_created_at_ms) {
                    continue;
                }
                let fact = EvalExemplarFact {
                    fact: &row,
                    dims: serde_json::from_str(&row.dims)?,
                    measures: serde_json::from_str(&row.measures)?,
                };
                if matches(&fact) {
                    if sample.scanned == EVAL_EXEMPLAR_SAMPLE_LIMIT {
                        sample.truncated = true;
                        break 'pages;
                    }
                    sample.scanned += 1;
                    record_session(&mut sessions, row);
                }
            }
            if !full {
                break;
            }
            sample.truncated = points == scan.row_budget;
        }
        sample.sessions = sessions.into_values().collect();
        Ok(sample)
    }

    async fn eval_exemplar_page(
        &self,
        snapshot: &mut EvalReadSnapshot,
        scan: &EvalExemplarScan,
        after: &(i64, String),
        limit: usize,
    ) -> Result<Vec<EncodedFact>> {
        Ok(read_snapshot!(snapshot, |tx, _Db| {
            sql::query_as(
                "SELECT fact_id, observed_at_ms, session_id, session_created_at_ms,
                        provider, model, execution_mode, session_origin, account_id, machine_id, dims, measures
                 FROM eval_facts
                 WHERE family = $1 AND observed_at_ms >= $2 AND observed_at_ms < $3
                   AND (observed_at_ms, fact_id) < ($4, $5)
                   AND session_id IS NOT NULL AND session_created_at_ms IS NOT NULL
                 ORDER BY observed_at_ms DESC, fact_id DESC LIMIT $6",
            )
            .bind(scan.family.as_str())
            .bind(scan.from_ms)
            .bind(scan.to_ms)
            .bind(after.0)
            .bind(&after.1)
            .bind(i64::try_from(limit).expect("bounded exemplar page size"))
            .fetch_all(&mut **tx)
            .await?
        }))
    }
}

fn record_session(sessions: &mut BTreeMap<(String, i64), EvalExemplarSession>, fact: EncodedFact) {
    let session = sessions
        .entry((fact.session_id.clone(), fact.session_created_at_ms))
        .or_insert(EvalExemplarSession {
            session_id: fact.session_id,
            session_created_at_ms: fact.session_created_at_ms,
            events: 0,
            first_at_ms: fact.observed_at_ms,
            last_at_ms: fact.observed_at_ms,
        });
    session.events += 1;
    session.first_at_ms = fact.observed_at_ms;
}

#[derive(sqlx::FromRow)]
struct RawReleaseMarker {
    observed_at_ms: i64,
    dims: String,
}

impl Store {
    pub async fn eval_release_markers(
        &self,
        snapshot: &mut EvalReadSnapshot,
        from_ms: i64,
        to_ms: i64,
        limit: usize,
    ) -> Result<Vec<(i64, Value)>> {
        let rows: Vec<RawReleaseMarker> = read_snapshot!(snapshot, |tx, _Db| {
            sql::query_as(
                "SELECT observed_at_ms, dims FROM eval_facts
                 WHERE family = 'release_marker' AND observed_at_ms >= $1 AND observed_at_ms < $2
                 ORDER BY observed_at_ms DESC, fact_id DESC LIMIT $3",
            )
            .bind(from_ms)
            .bind(to_ms)
            .bind(i64::try_from(limit.min(20)).expect("bounded marker page size"))
            .fetch_all(&mut **tx)
            .await?
        });
        rows.into_iter()
            .map(|row| Ok((row.observed_at_ms, serde_json::from_str(&row.dims)?)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::eval_facts::{EvalFact, EvalLane, EvalsMode};

    #[tokio::test]
    async fn evals_exemplar_sample_applies_visibility_before_counting() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", dir.path().to_path_buf())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        store.set_evals_mode(EvalsMode::Monitor);
        let facts = [
            (1, "shared", 1, true),
            (2, "owned", 1, true),
            (3, "other-owner", 1, true),
            (4, "owned", 1, false),
            (5, "owned", 9, true),
            (6, "owned", 1, true),
        ]
        .map(|(at, id, created, has_measure)| {
            let mut fact =
                EvalFact::new(Family::Turn, EvalLane::Projector, at, &("fixture", at)).unwrap();
            fact.envelope.session_id = Some(id.to_owned());
            fact.envelope.session_created_at_ms = Some(created);
            if has_measure {
                fact.measures.insert("uncached_input".into(), 10);
            }
            fact
        });
        store.insert_eval_facts(&facts).await.unwrap();
        let mut snapshot = store.begin_eval_read_snapshot().await.unwrap();
        let sample = store
            .eval_exemplar_sample(
                &mut snapshot,
                EvalExemplarScan {
                    family: Family::Turn,
                    from_ms: 1,
                    to_ms: 7,
                    deadline: Instant::now() + std::time::Duration::from_secs(10),
                    row_budget: 512,
                },
                |id, created| created == 1 && matches!(id, "shared" | "owned"),
                |row| row.has_measure("uncached_input"),
            )
            .await
            .unwrap();
        assert_eq!(sample.scanned, 3);
        assert!(!sample.truncated);
        assert_eq!(sample.sessions.len(), 2);
        let owned = &sample.sessions[0];
        assert_eq!(owned.session_id, "owned");
        assert_eq!(
            (owned.events, owned.first_at_ms, owned.last_at_ms),
            (2, 2, 6)
        );
    }
}
