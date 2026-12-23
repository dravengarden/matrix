//! Counts over the ledger for `evals.health`. They work without Vela.

use std::collections::BTreeMap;

use anyhow::{Context as _, Result};

use super::ledger::decode_projector;
use super::{EvalLedger, EvalProjectorState, Family, read_ledger};
use crate::store::{Store, observed_sql as sql};

/// One report of a lane about itself.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct EvalLaneCounts {
    pub lane: String,
    pub family: Option<String>,
    pub measures: BTreeMap<String, i64>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct EvalHealthCounts {
    pub backend: &'static str,
    pub rows: i64,
    pub bytes: Option<i64>,
    pub projectors: BTreeMap<String, EvalProjectorState>,
    pub facts: BTreeMap<Family, i64>,
    pub lanes: Vec<EvalLaneCounts>,
}

impl Store {
    pub async fn eval_projector_updates(&self) -> Result<BTreeMap<String, i64>> {
        let rows: Vec<(String, i64)> = read_ledger!(self.eval_ledger()?, |pool| {
            sql::query_as("SELECT family, updated_at_ms FROM eval_projector_state")
                .fetch_all(pool)
                .await
        })?;
        Ok(rows.into_iter().collect())
    }

    pub async fn eval_health_counts(&self, since_ms: i64) -> Result<EvalHealthCounts> {
        let ledger = self.eval_ledger()?;
        let (backend, bytes) = match ledger {
            EvalLedger::Postgres(_) => ("postgres", None),
            EvalLedger::Sqlite(ledger) => {
                let pages: i64 = sql::query_scalar("PRAGMA page_count")
                    .fetch_one(ledger.readers())
                    .await?;
                let page_bytes: i64 = sql::query_scalar("PRAGMA page_size")
                    .fetch_one(ledger.readers())
                    .await?;
                ("sqlite", pages.checked_mul(page_bytes))
            }
        };
        let rows = read_ledger!(ledger, |pool| {
            sql::query_scalar("SELECT COUNT(*) FROM eval_facts")
                .fetch_one(pool)
                .await
        })?;
        let families: Vec<(String, i64)> = read_ledger!(ledger, |pool| sql::query_as(
            "SELECT family, COUNT(*) FROM eval_facts WHERE observed_at_ms >= $1 GROUP BY family"
        )
        .bind(since_ms)
        .fetch_all(pool)
        .await)?;
        let projectors: Vec<(String, String, i64, Option<String>, i64)> = read_ledger!(
            ledger,
            |pool| {
                sql::query_as(
                    "SELECT family, cursor, rows_projected, last_error_code, updated_at_ms FROM eval_projector_state",
                )
                .fetch_all(pool)
                .await
            }
        )?;
        let lanes: Vec<(String, String)> = read_ledger!(ledger, |pool| {
            sql::query_as(
                "SELECT dims, measures FROM eval_facts WHERE family = $1 AND observed_at_ms >= $2",
            )
            .bind(Family::LaneHealth.as_str())
            .bind(since_ms)
            .fetch_all(pool)
            .await
        })?;
        Ok(EvalHealthCounts {
            backend,
            rows,
            bytes,
            projectors: projectors
                .into_iter()
                .map(|(family, cursor, n, error, at_ms)| {
                    Ok((family, decode_projector((cursor, n, error, at_ms))?))
                })
                .collect::<Result<_>>()?,
            facts: families
                .into_iter()
                .filter_map(|(family, n)| Some((Family::parse(&family)?, n)))
                .collect(),
            lanes: lanes
                .into_iter()
                .map(|(dims, measures)| {
                    let mut dims: BTreeMap<String, String> =
                        serde_json::from_str(&dims).context("decoding eval lane dimensions")?;
                    Ok(EvalLaneCounts {
                        lane: dims.remove("lane").unwrap_or_default(),
                        family: dims.remove("family"),
                        measures: serde_json::from_str(&measures)
                            .context("decoding eval lane measures")?,
                    })
                })
                .collect::<Result<_>>()?,
        })
    }
}
