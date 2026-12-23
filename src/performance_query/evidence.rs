use super::page::{Coverage, Payload};
use super::request::{Kind, MAX_POINTS, Population, ResolvedQuery, SignalClass, Stat, Window};
use super::{Sources, traces};
use crate::logs::SqliteStore;
use crate::logs::sqlite_metrics::perf as sqlite;
use crate::logs::storage::diagnostics::{ScanBudget, ScanCoverage};
use crate::observability_overview::{PrincipalScope, perf as rum};
use crate::trace_evidence::TraceSession;
use crate::ui_logs::UiAnomalyFilter;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, atomic::AtomicBool};
use std::time::Instant;

pub(crate) struct Evidence {
    pub(crate) payload: Payload,
    pub(crate) coverage: Coverage,
    pub(crate) omitted: usize,
    pub(crate) can_continue: bool,
    pub(crate) proofs: Vec<TraceSession>,
}

impl Evidence {
    fn rows(kind: &'static str, rows: Vec<Value>, coverage: Coverage) -> Self {
        Self {
            payload: Payload {
                kind,
                rows,
                facts: None,
            },
            coverage,
            omitted: 0,
            can_continue: false,
            proofs: Vec::new(),
        }
    }

    pub(crate) fn unavailable(reason: &'static str) -> Self {
        Self::rows("unavailable", Vec::new(), Coverage::unavailable(reason))
    }
}

pub(crate) fn catalog(query: &ResolvedQuery, sources: &Sources) -> Evidence {
    let mut rows = Vec::new();
    let selected = |id: &str| {
        query.metric_ids.is_empty() || query.metric_ids.iter().any(|metric| metric == id)
    };
    if query.population == Population::FrontendLatency
        || (query.population == Population::Operational && query.source == "controller_logs")
    {
        rows.extend(rum::INSTRUMENTS.iter().filter(|id| selected(id)).map(|id| json!({
            "id":id, "population":"frontend_latency", "source":"frontend_latency", "revision":"1",
            "kind":"delta_histogram", "unit":"s", "projection_unit":"ms", "clock":"observation",
            "available":sources.frontend.is_some(), "operations":["find","series","top","compare"],
            "dimensions":["cohort","platform","surface","engine","build"],
        })));
    }
    if query.population == Population::Sqlite || query.population == Population::Operational {
        rows.extend(sqlite::LOCK_METRICS.iter().filter(|id| selected(id)).map(|id| json!({
            "id":id, "population":"sqlite", "source":"sqlite", "revision":"1", "kind":"delta_histogram",
            "unit":"s", "clock":"observation", "available":sources.logs.is_some(), "operations":["top"],
            "dimensions":["pool","fingerprint"], "stats":["sum","count"],
        })));
    }
    let mut evidence = Evidence::rows(
        "catalog",
        rows,
        Coverage::new("unverified", "unverified", "observation", []),
    );
    evidence.payload.facts = Some(json!({
        "controller_logs":sources.logs.is_some(), "frontend_latency":sources.frontend.is_some(),
        "frontend_pilot_scope":sources.frontend_pilot_scope,
        "ui_anomalies":sources.ui_logs.dir().is_some(), "incidents":sources.store.is_some(),
        "remote_read":"unsupported", "source_clock_alignment":"unavailable",
    }));
    evidence
}

pub(crate) fn local(
    query: &ResolvedQuery,
    sources: &Sources,
    scope: &PrincipalScope,
    deadline: Instant,
    cancelled: Arc<AtomicBool>,
) -> Evidence {
    let Some(window) = query.window else {
        return Evidence::unavailable("time_range_required");
    };
    let mut budget = ScanBudget::new(deadline, Arc::clone(&cancelled));
    match (query.population, query.kind) {
        (Population::Operational, Kind::Trace | Kind::Around) => {
            let Some(store) = logs(sources) else {
                return Evidence::unavailable("controller_logs_unavailable");
            };
            let result = traces::read(&store, query, window, &sources.hub, scope, &mut budget);
            let mut evidence = Evidence::rows(
                "spans",
                json_rows(result.rows),
                Coverage::from_scan(&result.scan, "sampled", "observation"),
            );
            evidence.proofs = result.proof;
            evidence.can_continue =
                result.scan.complete && !result.scan.issues.contains("evidence_ref_unavailable");
            evidence
        }
        (Population::FrontendLatency, Kind::Find | Kind::Top | Kind::Series | Kind::Compare) => {
            frontend(query, window, sources, &mut budget)
        }
        (Population::Sqlite, Kind::Top) => {
            let Some(store) = logs(sources) else {
                return Evidence::unavailable("controller_logs_unavailable");
            };
            let metric = &query.metric_ids[0];
            if !sqlite::LOCK_METRICS.contains(&metric.as_str()) {
                return Evidence::unavailable("metric_not_in_population");
            }
            if query.stat == Stat::P95 {
                return Evidence::unavailable("sqlite_detail_supports_sum_or_count");
            }
            let read = sqlite::read(&store, window, metric, query.stat, &mut budget);
            let mut evidence = Evidence::rows(
                "ranks",
                read.rows,
                Coverage::from_scan(
                    &read.scan,
                    if read.population_complete {
                        "valid"
                    } else {
                        "incomplete"
                    },
                    "observation",
                ),
            );
            evidence.payload.facts = Some(read.facts);
            evidence.can_continue = read.scan.complete;
            evidence
        }
        _ => Evidence::unavailable("unsupported_local_operation"),
    }
}

fn logs(sources: &Sources) -> Option<SqliteStore> {
    SqliteStore::open(sources.logs.clone()?, false).ok()
}

fn json_rows<T: serde::Serialize>(items: impl IntoIterator<Item = T>) -> Vec<Value> {
    items
        .into_iter()
        .filter_map(|item| serde_json::to_value(item).ok())
        .collect()
}

pub(crate) fn is_anomaly_query(query: &ResolvedQuery) -> bool {
    query.population == Population::Operational
        && query.kind == Kind::Find
        && query.source == "ui_anomalies"
}

pub(crate) async fn anomalies(
    query: &ResolvedQuery,
    window: Window,
    sources: &Sources,
    scope: &PrincipalScope,
    deadline: Instant,
) -> Evidence {
    if query.session_id.is_some() || !query.arm.engine.is_empty() || !query.arm.platform.is_empty()
    {
        return Evidence::unavailable("anomaly_scope_unavailable");
    }
    let set = |values: &[String]| {
        (!values.is_empty()).then(|| values.iter().cloned().collect::<BTreeSet<_>>())
    };
    let mut filter = UiAnomalyFilter::default();
    filter.code.clone_from(&query.code);
    filter.surface = set(&query.arm.surface);
    filter.build = set(&query.arm.build);
    filter.limit = 50;
    let read = sources.ui_logs.anomalies(
        window.from_ms,
        window.to_ms.saturating_sub(1),
        scope.owner(),
        &filter,
        deadline.saturating_duration_since(Instant::now()),
    );
    let report = match read.await {
        Ok(report) if !report.issues.contains("ui_logs_unavailable") => report,
        Ok(_) => return Evidence::unavailable("ui_logs_unavailable"),
        Err(_) => return Evidence::unavailable("ui_log_scan_unavailable"),
    };
    let mut coverage = Coverage::new(
        if report.truncated {
            "partial"
        } else {
            "complete"
        },
        if report.truncated || report.retention_limited {
            "incomplete"
        } else {
            "unverified"
        },
        "emitter_unaligned",
        report.issues,
    );
    coverage.retained_from_ms = report.oldest_record_ms;
    if report.retention_limited {
        coverage.add_issue("requested_window_precedes_retained_evidence");
    }
    let rows = report.items.into_iter().map(|row| json!({
        "type":"anomaly", "code":row.code, "domain":row.domain, "level":row.level,
        "at_ms":row.ts_ms, "surface":row.surface, "build":row.build,
        "evidence_ref":format!("at:{}",row.ts_ms), "trace_id":row.trace_id.filter(|id| super::request::valid_hex(id,32)),
    })).collect();
    let mut evidence = Evidence::rows("findings", rows, coverage);
    evidence.omitted = report.omitted_items;
    evidence.can_continue = !report.truncated && report.omitted_items == 0;
    evidence
}

pub(crate) async fn incidents(
    query: &ResolvedQuery,
    window: Window,
    sources: &Sources,
    scope: &PrincipalScope,
) -> Evidence {
    let Some(store) = &sources.store else {
        return Evidence::unavailable("incident_ledger_unavailable");
    };
    let Ok(items) = store.runtime_incidents(201).await else {
        return Evidence::unavailable("incident_ledger_unavailable");
    };
    let partial = items.len() == 201
        && items
            .last()
            .is_some_and(|row| row.occurred_at_ms >= window.from_ms);
    let mut proofs = BTreeMap::new();
    let mut rows = Vec::new();
    for row in items
        .into_iter()
        .filter(|row| window.contains(row.occurred_at_ms))
    {
        if query
            .session_id
            .as_ref()
            .is_some_and(|id| row.session_id.as_ref() != Some(id))
        {
            continue;
        }
        let proof = row
            .session_id
            .as_deref()
            .and_then(|id| sources.hub.retained_trace_session(id))
            .filter(|proof| proof.created_at_ms <= row.occurred_at_ms);
        if let PrincipalScope::Product(owner) = scope
            && proof
                .as_ref()
                .is_none_or(|proof| proof.owner_hash != crate::trace_evidence::owner_hash(owner))
        {
            continue;
        }
        let code = signal_codes::SignalCode::parse(&row.classification)
            .map_or("runtime_incident", |code| code.as_str());
        if query.code.as_deref().is_some_and(|wanted| wanted != code) {
            continue;
        }
        let session_id = proof.as_ref().map(|proof| proof.session_id.clone());
        if let Some(proof) = proof {
            proofs.insert(proof.session_id.clone(), proof);
        }
        let level = match row.severity.as_str() {
            "warning" | "warn" => "warning",
            "critical" => "critical",
            "error" => "error",
            _ => "unknown",
        };
        rows.push(
            json!({"type":"incident","code":code,"level":level,"at_ms":row.occurred_at_ms,
            "session_id":session_id,"evidence_ref":format!("at:{}",row.occurred_at_ms)}),
        );
    }
    let issues = partial.then_some("incident_ledger_window_truncated");
    let mut evidence = Evidence::rows(
        "findings",
        rows,
        Coverage::new(
            if partial { "partial" } else { "complete" },
            "unverified",
            "observation",
            issues,
        ),
    );
    evidence.proofs = proofs.into_values().collect();
    evidence.can_continue = !partial;
    evidence
}

fn frontend(
    query: &ResolvedQuery,
    window: Window,
    sources: &Sources,
    budget: &mut ScanBudget,
) -> Evidence {
    if query.stat == Stat::Sum {
        return Evidence::unavailable("unsupported_frontend_stat");
    }
    if query
        .metric_ids
        .iter()
        .any(|id| !rum::INSTRUMENTS.contains(&id.as_str()))
    {
        return Evidence::unavailable("metric_not_in_population");
    }
    let Some(store) = &sources.frontend else {
        return Evidence::unavailable("frontend_latency_unavailable");
    };
    let mut input = rum::read(
        store,
        window,
        query.step_ms,
        &query.metric_ids,
        &query.arm,
        budget,
    );
    if sources.frontend_pilot_scope == "off" {
        input.scan.issues.insert("frontend_pilot_disabled");
        for row in &mut input.rows {
            if matches!(row.verdict, "pass" | "warn" | "breach") {
                row.verdict = "observed";
            }
        }
    }
    if query.kind == Kind::Compare {
        let Some(baseline) = query.baseline_window else {
            return Evidence::unavailable("baseline_unavailable");
        };
        let mut filters = query.arm.clone();
        if let Some(build) = &query.baseline_build {
            filters.build = vec![build.clone()];
        }
        let baseline = rum::read(store, baseline, None, &query.metric_ids, &filters, budget);
        return compare(query, input, baseline);
    }
    let complete = input.scan.complete && input.omitted == 0;
    let population = population(&input.rows, &input.scan);
    let coverage = Coverage::from_scan(&input.scan, population, "observation");
    let mut evidence = match query.kind {
        Kind::Find => {
            let rows = input
                .rows
                .into_iter()
                .filter(|row| {
                    query.budget_status.as_deref().map_or(
                        matches!(row.verdict, "warn" | "breach" | "incomplete"),
                        |status| status == row.verdict,
                    )
                })
                .map(|row| {
                    let mut value = serde_json::to_value(&row).unwrap_or_default();
                    value["type"] = "slo".into();
                    value["at_ms"] = row.to_ms.into();
                    value["evidence_ref"] = format!("at:{}", row.to_ms.saturating_sub(1)).into();
                    value
                })
                .collect();
            Evidence::rows("findings", rows, coverage)
        }
        Kind::Top => {
            let mut rows = input.rows;
            rows.sort_by(|a, b| {
                numeric(b, query.stat)
                    .unwrap_or(f64::NEG_INFINITY)
                    .total_cmp(&numeric(a, query.stat).unwrap_or(f64::NEG_INFINITY))
                    .then_with(|| a.labels.cmp(&b.labels))
            });
            let rows = rows
                .into_iter()
                .enumerate()
                .map(|(index, row)| {
                    let mut value = serde_json::to_value(&row).unwrap_or_default();
                    value["value"] = numeric(&row, query.stat).into();
                    value["rank"] = (complete && numeric(&row, query.stat).is_some())
                        .then_some(index + 1)
                        .into();
                    value
                })
                .collect();
            Evidence::rows("ranks", rows, coverage)
        }
        Kind::Series => {
            let (rows, omitted) = series(input.rows, query.stat);
            let mut evidence = Evidence::rows("series", rows, coverage);
            evidence.omitted = omitted;
            evidence
        }
        _ => Evidence::unavailable("unsupported_frontend_operation"),
    };
    evidence.omitted += input.omitted;
    evidence.can_continue = complete && evidence.omitted == 0 && query.kind != Kind::Series;
    evidence
}

fn population(rows: &[rum::Observation], scan: &ScanCoverage) -> &'static str {
    if !scan.complete || !scan.issues.is_empty() {
        "incomplete"
    } else if rows.is_empty() {
        "unverified"
    } else if rows.iter().all(|row| row.coverage == "valid") {
        "valid"
    } else {
        "incomplete"
    }
}

fn numeric(row: &rum::Observation, stat: Stat) -> Option<f64> {
    if row.coverage != "valid" {
        return None;
    }
    match stat {
        Stat::Count => Some(row.sample_count as f64),
        Stat::P95 => row.p95_upper_ms,
        Stat::Sum => None,
    }
}

fn series(rows: Vec<rum::Observation>, stat: Stat) -> (Vec<Value>, usize) {
    let mut groups = BTreeMap::new();
    for row in rows {
        let point = json!([
            row.from_ms,
            row.to_ms,
            numeric(&row, stat),
            row.sample_count,
            row.coverage
        ]);
        groups
            .entry((row.metric, row.labels))
            .or_insert_with(Vec::new)
            .push(point);
    }
    let mut remaining = MAX_POINTS;
    let mut omitted = 0;
    let mut output = Vec::new();
    for ((metric, cohort), mut points) in groups {
        let before = points.len();
        points.truncate(remaining);
        remaining -= points.len();
        omitted += before - points.len();
        if !points.is_empty() {
            output.push(json!({"metric":metric,"cohort":cohort,"unit":if stat == Stat::Count {"{event}"} else {"ms"},"points":points}));
        }
    }
    (output, omitted)
}

fn compare(
    query: &ResolvedQuery,
    current: rum::RumEvidence,
    baseline: rum::RumEvidence,
) -> Evidence {
    let complete = current.scan.complete
        && baseline.scan.complete
        && current.omitted == 0
        && baseline.omitted == 0;
    let mut scan = current.scan;
    scan.complete &= baseline.scan.complete;
    scan.issues.extend(baseline.scan.issues);
    let key = |row: &rum::Observation| {
        let mut labels = row.labels.clone();
        if query.baseline_build.is_some() {
            labels.build.clear();
        }
        (row.metric, labels)
    };
    let mut first: BTreeMap<_, _> = baseline
        .rows
        .into_iter()
        .map(|row| (key(&row), row))
        .collect();
    let mut rows = Vec::new();
    for row in current.rows {
        let old = first.remove(&key(&row));
        let delta = complete
            .then(|| {
                numeric(&row, query.stat).zip(old.as_ref().and_then(|old| numeric(old, query.stat)))
            })
            .flatten()
            .map(|(now, before)| now - before);
        rows.push(json!({"current":row,"baseline":old,"change":delta,
            "coverage":if delta.is_some() {"valid"} else {"incomplete"}}));
    }
    rows.extend(
        first.into_values().map(
            |row| json!({"current":null,"baseline":row,"change":null,"coverage":"incomplete"}),
        ),
    );
    let mut coverage = Coverage::from_scan(
        &scan,
        if rows.is_empty() {
            "unverified"
        } else if rows.iter().all(|row| row["coverage"] == "valid") {
            "valid"
        } else {
            "incomplete"
        },
        "observation",
    );
    if !complete {
        coverage.add_issue("comparison_incomplete");
    }
    let mut evidence = Evidence::rows("comparison", rows, coverage);
    evidence.omitted = current.omitted + baseline.omitted;
    evidence.can_continue = complete;
    evidence
}

pub(crate) fn is_incident_query(query: &ResolvedQuery) -> bool {
    query.kind == Kind::Find
        && query.population == Population::Operational
        && query.signal_class == Some(SignalClass::Incident)
}
