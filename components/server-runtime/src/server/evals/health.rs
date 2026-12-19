//! Operator diagnostics for the Controller fact ledger.

use std::{collections::BTreeMap, sync::Arc};

use serde_json::{Value, json};

use crate::server::{
    AppState, AuthenticatedProductRequest, Extension, HeaderMap, IntoResponse, Json, Response,
    State, StatusCode, Uri,
};
use crate::store::eval_facts::{
    EVAL_HOUR_MS, EVAL_ROLLUP_PAGE_SIZE, EvalHealthCounts, EvalRollupGrain, EvalRollupPage,
    EvalsMode, Family,
    capture::{CaptureCounts, capture_counts},
};

use super::{
    query::{
        Detail, EVALS_READ, Failure, Flight, FlightKey, POINT_LIMIT, ReadSnapshot, Scope, cap,
        follow, no_store, omit, trim_array,
    },
    registry,
};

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
    let mut body = if mode.enabled() {
        match shared_health(state, scope, now, &registry).await {
            Ok(body) => body,
            Err(error) => return error.into_response(),
        }
    } else {
        let counts = EvalHealthCounts {
            backend: store.backend_name(),
            ..EvalHealthCounts::default()
        };
        let mut body = health_body(mode, counts, capture_counts(), now);
        body["rollups"] = json!({
            "complete_through_ms": null,
            "dirty_hours": 0,
            "session_daily": {
                "covered": [], "pending_days": 0, "late_facts": 0, "excluded_facts": 0,
            },
        });
        body["lanes_24h"] = json!([]);
        body
    };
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

async fn shared_health(
    state: &AppState,
    scope: &Scope,
    now: i64,
    registry: &registry::MetricRegistry,
) -> Result<Value, Failure> {
    let store = state.store.as_ref().ok_or(Failure::Unavailable)?;
    let mut snapshot = ReadSnapshot::begin(state, scope).await?;
    let key = FlightKey {
        scope: (
            Arc::as_ptr(&state.plugin_catalog) as usize,
            scope.fingerprint(),
        ),
        query: cowboy::analytical_query::filter_hash(&"evals.health"),
        registry_digest: registry.digest.clone(),
        complete_through_ms: snapshot.complete_through_ms,
    };
    let payload = match EVALS_READ.join(key) {
        Flight::Lead(leader) => {
            let result =
                health_evidence(store, &mut snapshot, now)
                    .await
                    .map(|(counts, evidence)| {
                        let mut body =
                            health_body(store.evals_mode(), counts, capture_counts(), now);
                        body["rollups"] = evidence["rollups"].clone();
                        body["lanes_24h"] = evidence["lanes_24h"].clone();
                        if evidence["lanes_24h_truncated"] == true {
                            body["lanes_24h_truncated"] = json!(true);
                        }
                        json!({"body": body, "computed_at_ms": now})
                    });
            leader.publish(result)?
        }
        Flight::Follow(receiver) => {
            let deadline = snapshot.deadline;
            drop(snapshot);
            follow(deadline, receiver).await?
        }
    };
    let mut body = payload["body"].clone();
    let delay = now.saturating_sub(payload["computed_at_ms"].as_i64().unwrap());
    for projector in body["projectors"].as_array_mut().unwrap() {
        projector["cursor_age_ms"] = json!(
            projector["cursor_age_ms"]
                .as_i64()
                .unwrap()
                .saturating_add(delay)
                .max(0)
        );
    }
    let totals = capture_counts();
    body["capture"]["emitted_total"] = json!(totals.emitted);
    body["capture"]["dropped_total"] = json!(totals.dropped);
    Ok(body)
}

fn trim(body: &mut Value) -> bool {
    let changes = [
        ("/rollups/session_daily/covered", "covered"),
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

async fn health_evidence(
    store: &crate::server::Store,
    snapshot: &mut ReadSnapshot,
    now: i64,
) -> Result<(EvalHealthCounts, Value), Failure> {
    let work = tokio::time::timeout_at(snapshot.deadline, async {
        let counts = store
            .eval_health_counts_in_snapshot(&mut snapshot.ledger, now - 24 * EVAL_HOUR_MS)
            .await?;
        let covered = store
            .eval_session_rollup_coverage(&mut snapshot.ledger, Family::ALL)
            .await?;
        let rollup_counts = store
            .eval_rollup_health_counts(&mut snapshot.ledger)
            .await?;
        anyhow::Ok((counts, covered, rollup_counts))
    })
    .await;
    let Ok(work) = work else {
        return Err(Failure::Unavailable);
    };
    let (counts, covered, (dirty_hours, pending_days, excluded_facts)) =
        work.map_err(Failure::storage)?;
    let (lanes, truncated) = lane_health(store, snapshot, now).await?;
    let evidence = json!({
        "rollups": {
            "complete_through_ms": snapshot.complete_through_ms,
            "dirty_hours": dirty_hours,
            "session_daily": {
                "covered": covered,
                "pending_days": pending_days,
                "late_facts": counts.session_daily_late_facts,
                "excluded_facts": excluded_facts,
            }
        },
        "lanes_24h": lanes,
        "lanes_24h_truncated": truncated,
    });
    Ok((counts, evidence))
}

#[derive(Default)]
struct LaneCounts {
    emitted: u64,
    dropped: u64,
    lag: matrix_evals_stats::Log2Hist,
}

async fn lane_health(
    store: &crate::server::Store,
    snapshot: &mut ReadSnapshot,
    now: i64,
) -> Result<(Vec<Value>, bool), Failure> {
    let closed = now - now.rem_euclid(EVAL_HOUR_MS);
    let mut lanes = BTreeMap::<_, LaneCounts>::new();
    let mut after = None;
    let mut points = 0;
    loop {
        let limit = (POINT_LIMIT - points).min(EVAL_ROLLUP_PAGE_SIZE);
        if limit == 0 {
            return Ok((Vec::new(), true));
        }
        let page = tokio::time::timeout_at(
            snapshot.deadline,
            store.eval_rollup_page(
                &mut snapshot.ledger,
                EvalRollupGrain::Hourly,
                EvalRollupPage {
                    families: &[Family::LaneHealth],
                    from_ms: closed - 24 * EVAL_HOUR_MS,
                    to_ms: closed,
                    after: after.as_ref(),
                    limit,
                },
            ),
        )
        .await;
        let Ok(page) = page else {
            return Ok((Vec::new(), true));
        };
        let (mut page, more) = page.map_err(Failure::storage)?;
        points += page.len();
        after = page.pop();
        for row in page.iter().chain(&after) {
            let Some(lane) = row.dims["lane"].as_str() else {
                continue;
            };
            let key = (
                lane.to_owned(),
                row.dims["family"].as_str().map(str::to_owned),
            );
            let totals = lanes.entry(key).or_default();
            for (name, total) in [
                ("emitted", &mut totals.emitted),
                ("dropped", &mut totals.dropped),
            ] {
                if let Some(measure) = row.stats.get(name) {
                    let count = measure.sum.clamp(0, i128::from(u64::MAX)) as u64;
                    *total = total.saturating_add(count);
                }
            }
            if let Some(measure) = row.stats.get("lag_ms") {
                for (&bucket, &count) in &measure.histogram {
                    let total = totals.lag.entry(bucket).or_default();
                    *total = total.saturating_add(count.max(0) as u64);
                }
            }
        }
        if !more {
            break;
        }
    }
    Ok((lanes.into_iter().map(|((lane, family), totals)| {
        json!({
            "lane": lane, "family": family,
            "emitted": totals.emitted, "dropped": totals.dropped,
            "lag_ms_p95": matrix_evals_stats::histogram_quantile(&totals.lag, 0.95).estimate,
        })
    }).collect(), false))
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
            "emitted_24h": counts.emitted,
            "dropped_24h": counts.dropped,
        },
        "projectors": projectors,
        "facts_24h": facts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::eval_facts::{EvalProjectorError, EvalProjectorState};

    #[test]
    fn evals_health_projects_bounded_diagnostics_without_cursors() {
        let counts = EvalHealthCounts {
            backend: "postgres",
            rows: 12,
            emitted: 4,
            dropped: 1,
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
            })
        );
    }
}
