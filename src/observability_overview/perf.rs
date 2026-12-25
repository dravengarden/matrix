//! Trace/Perf reuses the frontend delivery and histogram rules with a
//! sliced, half-open observation-time reader.
use super::*;
use crate::analytical_query::TimeSource;
use crate::analytical_query::{Filters, Window};
use crate::logs::storage::diagnostics::{ScanBudget, ScanCoverage, Selector};

pub(crate) const INSTRUMENTS: &[&str] = &[
    crate::otlp::SESSION_SWITCH_DURATION,
    "cowboy.client.performance.ui_response.duration",
    crate::otlp::TRANSCRIPT_SCROLLBACK_DURATION,
    "cowboy.client.performance.prompt_input.duration",
    "cowboy.client.performance.prompt_long_input.duration",
    "cowboy.client.performance.transcript_stream.duration",
    crate::otlp::MAIN_THREAD_STALL_DURATION,
];

const MAX_PROJECTED_BYTES: usize = 112 * 1024;

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Observation {
    pub(crate) metric: &'static str,
    pub(crate) labels: Labels,
    pub(crate) from_ms: i64,
    pub(crate) to_ms: i64,
    pub(crate) sample_count: u64,
    pub(crate) p95_upper_ms: Option<f64>,
    pub(crate) delivery_ratio: Option<f64>,
    pub(crate) coverage: &'static str,
    pub(crate) verdict: &'static str,
}

impl Observation {
    fn from_row(row: SloRow, interval: Window, instrument: &'static str) -> Self {
        Self {
            metric: instrument,
            labels: row.labels,
            from_ms: interval.from_ms,
            to_ms: interval.to_ms,
            sample_count: row.sample_count,
            p95_upper_ms: row.p95_upper_ms,
            delivery_ratio: row.delivery_ratio,
            coverage: match row.coverage_status {
                CoverageStatus::Valid => "valid",
                CoverageStatus::Incomplete => "incomplete",
                CoverageStatus::NoData => "unverified",
            },
            verdict: row.budget_status.as_str(),
        }
    }
}

pub(crate) struct RumEvidence {
    pub(crate) rows: Vec<Observation>,
    pub(crate) scan: ScanCoverage,
    pub(crate) omitted: usize,
}

fn closed_range(window: Window) -> ResolvedTimeRange {
    let duration_ms = window.to_ms - window.from_ms;
    ResolvedTimeRange {
        from_ms: window.from_ms,
        to_ms: window.to_ms,
        duration_ms,
        bucket_ms: duration_ms,
        source: TimeSource::Range,
        window: "custom".into(),
        canonical: "custom".into(),
    }
}

impl Filters {
    pub(crate) fn includes(&self, labels: &Labels) -> bool {
        let matches = |values: &[String], value: &str| {
            values.is_empty() || values.iter().any(|candidate| candidate == value)
        };
        matches(&self.build, &labels.build)
            && matches(&self.surface, labels.surface)
            && matches(&self.platform, labels.platform)
            && matches(&self.engine, labels.engine)
    }
}

pub(crate) fn read(
    store: &SqliteStore,
    window: Window,
    step_ms: Option<i64>,
    metrics: &[String],
    filters: &Filters,
    budget: &mut ScanBudget,
) -> RumEvidence {
    let duration = window.to_ms - window.from_ms;
    let step = step_ms.unwrap_or(duration).max(1);
    let buckets = ((duration + step - 1) / step).clamp(1, 48) as usize;
    let mut evidence = vec![Evidence::default(); buckets];
    let mut scan = store.scan_diagnostics(
        window.from_ms,
        window.to_ms,
        Selector::Frontend,
        budget,
        |mut entry| {
            let Some(op) = operation(&entry.event) else {
                return true;
            };
            if !metrics.is_empty() && !metrics.contains(&entry.event) {
                return true;
            }
            let index = ((entry.observed_ms - window.from_ms) / step) as usize;
            let Some(bucket) = evidence.get_mut(index) else {
                return false;
            };
            if entry.project_attributes().is_err() {
                bucket.issue("invalid_frontend_record");
                return true;
            }
            // Retain all milestones and outcomes for each selected
            // population so a delivery denominator is never row-filtered.
            bucket.add(entry, op);
            if bucket
                .points
                .last()
                .is_some_and(|point| !filters.includes(&point.labels))
            {
                bucket.points.pop();
            }
            true
        },
    );
    if crate::logs::storage::diagnostics::writer_has_gaps(store, window.from_ms, budget) {
        scan.issues.insert("writer_evidence_incomplete");
    }
    let common: BTreeSet<_> = scan
        .issues
        .iter()
        .map(|issue| (*issue).to_owned())
        .collect();
    let mut output = RumEvidence {
        rows: Vec::new(),
        scan,
        omitted: 0,
    };
    let mut bytes: usize = 0;
    for (index, evidence) in evidence.into_iter().enumerate() {
        if budget.exhausted() {
            output.scan.complete = false;
            output.scan.issues.insert("query_budget_exhausted");
            output.rows.clear();
            break;
        }
        let start = window.from_ms + index as i64 * step;
        let interval = Window {
            from_ms: start,
            to_ms: (start + step).min(window.to_ms),
        };
        let mut issues = common.clone();
        if !output.scan.complete {
            issues.insert("incomplete_scan".into());
        }
        let result = aggregate(
            &[Arc::new(evidence)],
            &closed_range(interval),
            issues,
            &OverviewFilters::default(),
        );
        if result.truncated {
            output.scan.complete = false;
            output.scan.issues.insert("producer_query_budget_exhausted");
        }
        output.omitted += result.summaries.len().saturating_sub(result.rows.len());
        for row in result.rows {
            let Some(metric) = INSTRUMENTS
                .iter()
                .copied()
                .find(|id| operation(id) == Some(row.labels.operation))
            else {
                continue;
            };
            let row = Observation::from_row(row, interval, metric);
            let len = serde_json::to_vec(&row).map_or(MAX_PROJECTED_BYTES, |row| row.len());
            if bytes.saturating_add(len) > MAX_PROJECTED_BYTES {
                output.omitted += 1;
                continue;
            }
            bytes += len;
            output.rows.push(row);
        }
    }
    if !output.scan.complete {
        for row in &mut output.rows {
            row.coverage = "incomplete";
            // More samples cannot take back a breach of the delivered ones.
            if row.verdict != "breach" {
                row.verdict = "incomplete";
            }
            row.p95_upper_ms = None;
        }
    }
    output
}
