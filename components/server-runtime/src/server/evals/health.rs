//! Operator diagnostics for the fact ledger and for the reads from Vela.

use std::{collections::BTreeMap, sync::Arc};

use serde_json::{Value, json};
use tokio::time::{Duration, Instant};

use crate::server::{
    AppState, AuthenticatedProductRequest, Extension, HeaderMap, IntoResponse, Json, Response,
    State, StatusCode, Uri,
};
use crate::store::eval_facts::{
    EVAL_HOUR_MS, EvalHealthCounts, EvalUnsent, EvalsMode, Family,
    capture::{CaptureCounts, capture_counts},
};

use super::{
    query::{
        Anchor, Detail, EVALS_READ, Failure, Horizon, Scope, cap, no_store, omit, reader,
        trim_array,
    },
    registry,
    vela::{LANE, ask},
};

const DEADLINE: Duration = Duration::from_secs(5);
/// For the question whether Vela answers. The rest of the page does not need it.
const PROBE: Duration = Duration::from_secs(2);

pub(super) async fn run(state: Arc<AppState>) {
    // The capture collector and projectors write their own health evidence.
    let mut shutdown = state.shutdown.clone();
    let _ = shutdown.wait_for(|stopping| *stopping).await;
}

pub async fn api_evals_health(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let response = match Scope::authorize(&state, authenticated.map(|auth| auth.0), &headers) {
        Ok(scope) => read(&state, &scope, &uri).await,
        Err(status) => status.into_response(),
    };
    no_store(response)
}

async fn read(state: &AppState, scope: &Scope, uri: &Uri) -> Response {
    if uri.query().is_some_and(|query| !query.is_empty()) {
        return error(
            StatusCode::BAD_REQUEST,
            "evals.health accepts no query parameters",
        );
    }
    let Some(store) = &state.store else {
        return Failure::Unavailable.into_response();
    };
    let now = chrono::Utc::now().timestamp_millis();
    let mode = store.evals_mode();
    let registry = registry::snapshot(state);
    let (counts, vela, _oldest) = if mode.enabled() {
        match evidence(state, scope, now).await {
            Ok(evidence) => evidence,
            Err(error) => return error.into_response(),
        }
    } else {
        let counts = EvalHealthCounts {
            backend: store.backend_name(),
            ..EvalHealthCounts::default()
        };
        let probe = reader(state).map(|_| ());
        (
            counts,
            vela_body(probe, None, EvalUnsent::default(), now),
            None,
        )
    };
    let totals = capture_counts();
    #[cfg(target_os = "linux")]
    let observation = state.evals.observe(scope, now, "health").map(|mut obs| {
        snapshot(&mut obs, &counts, totals, _oldest);
        obs
    });
    let mut body = health_body(mode, counts, totals, now);
    #[cfg(target_os = "linux")]
    if let Some(obs) = observation {
        let expected = BTreeMap::from([
            ("schema", &body["schema"]),
            ("capture", &body["capture"]),
            ("lanes_24h", &body["lanes_24h"]),
            ("projectors", &body["projectors"]),
            ("oldest_unsent_age_ms", &vela["oldest_unsent_age_ms"]),
        ]);
        obs.compare_expected(&expected);
    }
    body["vela"] = vela;
    body["registry"] = registry::health(&registry);
    body["schemas"] = json!(
        Family::ALL
            .iter()
            .map(|family| {
                json!({"family": family, "schema_version": family.spec().schema_version})
            })
            .collect::<Vec<_>>()
    );
    Json(cap(body, Detail::Compact, trim)).into_response()
}

#[cfg(target_os = "linux")]
fn snapshot(
    obs: &mut super::query::observation::Observation,
    counts: &EvalHealthCounts,
    totals: CaptureCounts,
    oldest: Option<i64>,
) {
    if counts.lanes.len() > 4096 || counts.projectors.len() > 4096 {
        obs.reject();
        return;
    }
    let mut lanes = Vec::new();
    for report in &counts.lanes {
        if !obs.reserve(96) {
            return;
        }
        lanes.push(json!({"lane":report.lane,"family":report.family,
            "emitted":report.measures.get("emitted").copied().unwrap_or_default(),
            "dropped":report.measures.get("dropped").copied().unwrap_or_default(),
            "lag_ms":report.measures.get("lag_ms")}));
    }
    let mut projectors = Vec::new();
    for (family, row) in &counts.projectors {
        if !obs.reserve(96) {
            return;
        }
        projectors.push(json!({"family":family,"updated_at_ms":row.updated_at_ms,"rows_projected":row.rows_projected,
            "last_error_code":row.last_error_code.as_ref().map(|code| code.as_str())}));
    }
    obs.input =
        json!({"tag":"health","oldest":oldest,"emitted":totals.emitted,"dropped":totals.dropped});
    obs.input["lanes"] = Value::Array(lanes);
    obs.input["projectors"] = Value::Array(projectors);
}

async fn evidence(
    state: &AppState,
    scope: &Scope,
    now: i64,
) -> Result<(EvalHealthCounts, Value, Option<i64>), Failure> {
    let store = state.store.as_ref().ok_or(Failure::Unavailable)?;
    let _permit = EVALS_READ
        .admit((
            Arc::as_ptr(&state.plugin_catalog) as usize,
            scope.fingerprint(),
        ))
        .await?;
    let deadline = Instant::now() + DEADLINE;
    let horizon = Horizon::read(state, now, deadline).await?;
    let work = async {
        let counts = store.eval_health_counts(now - 24 * EVAL_HOUR_MS).await?;
        anyhow::Ok((counts, store.eval_unsent_facts(LANE).await?))
    };
    let Ok(work) = tokio::time::timeout_at(deadline, work).await else {
        return Err(Failure::Unavailable);
    };
    let (counts, unsent) = work.map_err(Failure::storage)?;
    let probe = probe(state, horizon.anchor.as_ref()).await;
    let through = Some(horizon.complete_through_ms);
    let oldest = unsent.oldest_ingested_ms;
    Ok((counts, vela_body(probe, through, unsent, now), oldest))
}

/// Whether Vela answers, and has what was sent to it.
async fn probe(state: &AppState, anchor: Option<&Anchor>) -> Result<(), Failure> {
    let vela = reader(state)?;
    let deadline = Instant::now() + PROBE;
    match anchor {
        Some(anchor) => anchor.check(vela, deadline).await,
        None => ask(vela, "SELECT 1", deadline).await.map(|_| ()),
    }
}

fn vela_body(
    probe: Result<(), Failure>,
    complete_through_ms: Option<i64>,
    unsent: EvalUnsent,
    now: i64,
) -> Value {
    json!({
        "configured": probe != Err(Failure::VELA_NOT_CONFIGURED),
        "readable": probe.is_ok(),
        "error": probe.err().map(Failure::code),
        "complete_through_ms": complete_through_ms,
        "unsent_facts": unsent.facts,
        "oldest_unsent_age_ms": unsent.oldest_ingested_ms.map(|at| now.saturating_sub(at).max(0)),
    })
}

fn trim(body: &mut Value) -> bool {
    let changes = [
        ("/registry/rejected", "rejected"),
        ("/registry/packs", "packs"),
    ];
    for (pointer, field) in changes {
        if let Some(items) = body.pointer_mut(pointer).and_then(Value::as_array_mut)
            && !items.is_empty()
        {
            let removed = (items.len() / 4).max(1);
            items.truncate(items.len() - removed);
            omit(body, field, removed);
            return true;
        }
    }
    trim_array(body, "lanes_24h")
}

#[derive(Default)]
struct LaneCounts {
    emitted: u64,
    dropped: u64,
    lag: matrix_evals_stats::Log2Hist,
}

fn lanes(counts: &EvalHealthCounts) -> Vec<Value> {
    let mut lanes = BTreeMap::<_, LaneCounts>::new();
    for report in &counts.lanes {
        let totals = lanes.entry((&report.lane, &report.family)).or_default();
        let measure = |name| report.measures.get(name).map(|value| value.unsigned_abs());
        totals.emitted += measure("emitted").unwrap_or(0);
        totals.dropped += measure("dropped").unwrap_or(0);
        if let Some(lag) = measure("lag_ms") {
            *totals.lag.entry(lag.bit_width()).or_default() += 1;
        }
    }
    lanes
        .into_iter()
        .map(|((lane, family), totals)| {
            json!({
                "lane": lane, "family": family,
                "emitted": totals.emitted, "dropped": totals.dropped,
                "lag_ms_p95": matrix_evals_stats::histogram_quantile(&totals.lag, 0.95).estimate,
            })
        })
        .collect()
}

fn error(status: StatusCode, code: &'static str) -> Response {
    (status, Json(json!({ "error": code }))).into_response()
}

fn health_body(
    mode: EvalsMode,
    counts: EvalHealthCounts,
    totals: CaptureCounts,
    now: i64,
) -> Value {
    let lanes = lanes(&counts);
    let sum = |field| {
        let all = lanes.iter().filter(|one| one["lane"] == "capture");
        all.filter_map(|one| one[field].as_u64()).sum::<u64>()
    };
    let (emitted, dropped) = (sum("emitted"), sum("dropped"));
    let projectors: Vec<_> = counts
        .projectors
        .into_iter()
        .map(|(family, row)| {
            json!({
                "family": family,
                "cursor_age_ms": now.saturating_sub(row.updated_at_ms).max(0),
                "rows_projected": row.rows_projected,
                "last_error_code": row.last_error_code.map(|code| code.as_str()),
            })
        })
        .collect();
    let facts: Vec<_> = counts
        .facts
        .into_iter()
        .map(|(family, rows)| json!({ "family": family.as_str(), "rows": rows }))
        .collect();
    json!({
        "schema": "matrix.evals.health/v1",
        "resolved_query": {},
        "mode": mode.as_str(),
        "ledger": {"backend": counts.backend, "rows": counts.rows, "bytes": counts.bytes},
        "capture": {
            "emitted_total": totals.emitted,
            "dropped_total": totals.dropped,
            "emitted_24h": emitted,
            "dropped_24h": dropped,
        },
        "projectors": projectors,
        "facts_24h": facts,
        "lanes_24h": lanes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::eval_facts::{EvalLaneCounts, EvalProjectorError, EvalProjectorState};

    #[test]
    fn evals_health_projects_bounded_diagnostics_without_cursors() {
        let counts = EvalHealthCounts {
            backend: "postgres",
            rows: 12,
            lanes: [(3, 1), (1, 0)]
                .map(|(emitted, dropped)| EvalLaneCounts {
                    lane: "capture".into(),
                    family: None,
                    measures: [("emitted".into(), emitted), ("dropped".into(), dropped)].into(),
                })
                .into(),
            projectors: [(
                "turn".into(),
                EvalProjectorState {
                    cursor: json!({"private": "checkpoint"}),
                    rows_projected: 3,
                    last_error_code: Some(EvalProjectorError::SourceDecode),
                    updated_at_ms: 99,
                },
            )]
            .into(),
            facts: [(Family::Turn, 7)].into(),
            ..EvalHealthCounts::default()
        };
        assert_eq!(
            health_body(
                EvalsMode::Monitor,
                counts,
                CaptureCounts {
                    emitted: 5,
                    dropped: 2
                },
                100
            ),
            json!({
                "schema": "matrix.evals.health/v1",
                "resolved_query": {},
                "mode": "monitor",
                "ledger": {"backend":"postgres","rows":12,"bytes":null},
                "capture": {"emitted_total":5,"dropped_total":2,"emitted_24h":4,"dropped_24h":1},
                "projectors": [{"family":"turn","cursor_age_ms":1,"rows_projected":3,"last_error_code":"source_decode"}],
                "facts_24h": [{"family":"turn","rows":7}],
                "lanes_24h": [{"lane":"capture","family":null,"emitted":4,"dropped":1,"lag_ms_p95":null}],
            })
        );
    }
}
