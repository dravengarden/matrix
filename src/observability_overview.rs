//! Content-free projections for the operator HTTP and MCP read surfaces.
//! Time windows use the local store's observation clock, like the daily
//! report. Neither the projections nor the caches are persisted.
pub(crate) mod perf;
pub use crate::analytical_query::OverviewQuery;
use crate::analytical_query::{
    self as query, BUDGET_STATUSES, BUSY_ERROR, CLOSE_GRACE_MS, OverviewFilters, PresetWindow,
    ResolvedOverviewQuery, ResolvedTimeRange,
};
use crate::core::Hub;
use crate::logs::storage::{Entry, Query, SqliteStore, StoreSummary};
use crate::memory_observability::{MemorySchema, overview_memory};
use crate::observability::{Observability, redact_message};
use crate::otlp::performance_evidence::{
    CoverageCounts, DeliveryCoverage, Histogram, Labels, Point, Population, operation, parse_point,
};
use crate::store::Store;
pub use crate::ui_logs::UiAnomaliesQuery;
use crate::ui_logs::{self, UiLogs};
use crate::vela::sql::StreamStats;
use anyhow::Result;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use tokio::sync::watch;

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;
const SCAN_TIME: Duration = Duration::from_millis(1500);
const OP_DAY_RECORDS: usize = 8192;
const WINDOW_POINTS: usize = 65_536;
const HOUR_CACHE_ENTRIES: usize = 256;
const OVERVIEW_ENTRIES: usize = 16;
const TTL: Duration = Duration::from_secs(10);
const REFRESH_INTERVAL: Duration = Duration::from_secs(3);

/// Constructed only from the authenticated handler identity. Product Owners
/// are still product principals, not admin-cookie identities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrincipalScope {
    All,
    Product(String),
}

impl PrincipalScope {
    pub(crate) fn owner(&self) -> Option<&str> {
        match self {
            Self::All => None,
            Self::Product(owner) => Some(owner),
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Evidence {
    points: Vec<Point>,
    common_issues: BTreeSet<String>,
    operation_issues: BTreeMap<&'static str, BTreeSet<String>>,
    truncated: bool,
}

impl Evidence {
    fn issue(&mut self, issue: &str) {
        self.common_issues.insert(issue.into());
        self.truncated = true;
    }

    fn add(&mut self, entry: Entry, op: &'static str) {
        match parse_point(
            entry.observed_ms,
            &entry.attributes,
            &entry.event,
            op,
            entry.metric.as_ref().unwrap_or(&Value::Null),
        ) {
            Ok(point) => self.points.push(point),
            Err(issue) => {
                self.operation_issues
                    .entry(op)
                    .or_default()
                    .insert(issue.into());
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Slice {
    from: i64,
    to: i64,
    closed: bool,
}

fn slices(from: i64, to: i64, now_ms: i64) -> Vec<Slice> {
    let end = to.saturating_add(1); // SQL query upper edge is exclusive.
    let mut cursor = from;
    let mut slices = Vec::new();
    while cursor < end {
        let next = (cursor - cursor % HOUR_MS).saturating_add(HOUR_MS).min(end);
        // An hour is closed only AFTER the clock leaves it.
        slices.push(Slice {
            from: cursor,
            to: next,
            closed: cursor % HOUR_MS == 0
                && next - cursor == HOUR_MS
                && next.saturating_add(CLOSE_GRACE_MS) <= now_ms,
        });
        cursor = next;
    }
    slices.reverse();
    slices
}

#[derive(Default)]
struct HourCache {
    entries: VecDeque<(i64, Arc<Evidence>)>,
    generation: Option<(String, u64, u64)>,
    last_now: i64,
    revision: u64,
    point_count: usize,
}

impl HourCache {
    fn prepare(&mut self, summary: &StoreSummary, now: i64) -> u64 {
        let generation = (
            summary.store_id.clone(),
            summary.expired_records,
            summary.capacity_evicted_segments,
        );
        if self.generation.as_ref() != Some(&generation) || now < self.last_now {
            self.entries.clear();
            self.point_count = 0;
            self.revision = self.revision.wrapping_add(1);
        }
        self.entries.retain(|(hour, _)| *hour >= now - 7 * DAY_MS);
        self.point_count = self
            .entries
            .iter()
            .map(|(_, evidence)| evidence.points.len())
            .sum();
        self.generation = Some(generation);
        self.last_now = now;
        self.revision
    }
    fn get(&mut self, hour: i64) -> Option<Arc<Evidence>> {
        let index = self.entries.iter().position(|(at, _)| *at == hour)?;
        let entry = self.entries.remove(index)?;
        let evidence = Arc::clone(&entry.1);
        self.entries.push_back(entry);
        Some(evidence)
    }
    fn put(&mut self, revision: u64, hour: i64, evidence: Arc<Evidence>) {
        if revision != self.revision
            || hour < self.last_now - 7 * DAY_MS
            || hour.saturating_add(HOUR_MS + CLOSE_GRACE_MS) > self.last_now
            || evidence.truncated
            || !evidence.common_issues.is_empty()
            || !evidence.operation_issues.is_empty()
            || evidence.points.len() > WINDOW_POINTS
            || self.entries.iter().any(|(at, _)| *at == hour)
        {
            return;
        }
        while self.entries.len() >= HOUR_CACHE_ENTRIES
            || self.point_count + evidence.points.len() > WINDOW_POINTS
        {
            if let Some((_, old)) = self.entries.pop_front() {
                self.point_count -= old.points.len();
            }
        }
        self.point_count += evidence.points.len();
        self.entries.push_back((hour, evidence));
    }
}

fn local_issue(issue: &str) -> Option<&'static str> {
    Some(match issue {
        // Each subquery sees the store-wide oldest timestamp. Evaluate this
        // once against the actual rolling window, not every slice.
        "requested_window_precedes_retained_evidence" => return None,
        "query_budget_exhausted" => "query_budget_exhausted",
        "writer_health_inventory_truncated" => "writer_health_inventory_truncated",
        "writer_history_compacted" => "writer_history_compacted",
        _ => "local_evidence_incomplete",
    })
}

fn page_query(from: i64, to: i64) -> Query {
    Query {
        from_ms: from,
        to_ms: to,
        limit: 128,
        id: None,
        session: None,
        machine: None,
        environment: None,
        trace_id: None,
        event: None,
        service: Some("cowboy-web".into()),
        signal: Some("metrics".into()),
        min_severity: 0,
        contains: None,
        after: None,
        include_protobuf: false,
    }
}

struct ScanBudget {
    deadline: Instant,
    remaining_points: usize,
}

impl ScanBudget {
    fn new() -> Self {
        Self {
            deadline: Instant::now() + SCAN_TIME,
            remaining_points: WINDOW_POINTS,
        }
    }
    fn exhausted(&self) -> Option<&'static str> {
        if Instant::now() >= self.deadline {
            Some("query_budget_exhausted")
        } else if self.remaining_points == 0 {
            Some("window_record_budget_exhausted")
        } else {
            None
        }
    }
}

/// Read contiguous missing slices together, at most one UTC day per scan.
/// Both cache hits and live pages debit the same request-wide point budget.
fn read_slices(
    store: &SqliteStore,
    slices: &[Slice],
    budget: &mut ScanBudget,
) -> Result<Vec<Evidence>> {
    let mut evidence = vec![Evidence::default(); slices.len()];
    let mut common = Evidence::default();
    let mut query = page_query(slices.last().unwrap().from, slices[0].to);
    let mut counts = BTreeMap::<&str, usize>::new();
    loop {
        if let Some(issue) = budget.exhausted() {
            common.issue(issue);
            break;
        }
        query.limit = 128.min(budget.remaining_points);
        let remaining = budget.deadline.saturating_duration_since(Instant::now());
        let page = match store.query_with_deadline(&query, remaining) {
            Ok(page) => page,
            Err(_) if Instant::now() >= budget.deadline => {
                common.issue("query_budget_exhausted");
                break;
            }
            Err(error) => return Err(error),
        };
        for issue in &page.coverage.issues {
            if let Some(issue) = local_issue(issue) {
                common.issue(issue);
            }
        }
        budget.remaining_points -= page.items.len();
        for entry in page.items {
            let Some(op) = operation(&entry.event) else {
                continue;
            };
            let count = counts.entry(op).or_default();
            *count += 1;
            if *count > OP_DAY_RECORDS {
                common
                    .operation_issues
                    .entry(op)
                    .or_default()
                    .insert("operation_record_budget_exhausted".into());
                common.truncated = true;
                continue;
            }
            if let Some(index) = slices
                .iter()
                .position(|slice| entry.observed_ms >= slice.from && entry.observed_ms < slice.to)
            {
                evidence[index].add(entry, op);
            }
        }
        if common.common_issues.contains("query_budget_exhausted") {
            break;
        }
        match page.next_cursor {
            Some(cursor) if page.coverage.truncated && query.after.as_ref() != Some(&cursor) => {
                query.after = Some(cursor)
            }
            None if !page.coverage.truncated => break,
            _ => {
                common.issue("incomplete_pagination");
                break;
            }
        }
    }
    for slice in &mut evidence {
        slice.truncated |= common.truncated;
        slice.common_issues.extend(common.common_issues.clone());
        for (op, issues) in &common.operation_issues {
            slice
                .operation_issues
                .entry(op)
                .or_default()
                .extend(issues.clone());
        }
    }
    Ok(evidence)
}

struct WindowEvidence {
    results: Vec<Arc<Evidence>>,
    pending: Vec<(i64, Arc<Evidence>)>,
    revision: u64,
}

fn window_evidence(
    cache: &Mutex<HourCache>,
    range: &ResolvedTimeRange,
    now: i64,
    before: &StoreSummary,
    budget: &mut ScanBudget,
    mut read: impl FnMut(&[Slice], &mut ScanBudget) -> Result<Vec<Evidence>>,
) -> Result<WindowEvidence> {
    let slices = slices(range.from_ms, range.to_ms, now);
    let (revision, hits) = {
        let mut cache = cache.lock();
        let revision = cache.prepare(before, now);
        let hits: Vec<_> = slices
            .iter()
            .map(|slice| slice.closed.then(|| cache.get(slice.from)).flatten())
            .collect();
        (revision, hits)
    };
    let mut results = Vec::new();
    let mut pending = Vec::new();
    let mut index = 0;
    while index < slices.len() {
        let exhausted = budget.exhausted().or_else(|| {
            hits[index]
                .as_ref()
                .filter(|e| e.points.len() > budget.remaining_points)
                .map(|_| "window_record_budget_exhausted")
        });
        if let Some(issue) = exhausted {
            let mut incomplete = Evidence::default();
            incomplete.issue(issue);
            results.push(Arc::new(incomplete));
            break;
        }
        if let Some(evidence) = &hits[index] {
            budget.remaining_points -= evidence.points.len();
            results.push(Arc::clone(evidence));
            index += 1;
            continue;
        }
        let mut end = index + 1;
        if slices[index].closed {
            while end < slices.len()
                && hits[end].is_none()
                && slices[end].closed
                && slices[end].from / DAY_MS == slices[index].from / DAY_MS
            {
                end += 1;
            }
        }
        for (offset, evidence) in read(&slices[index..end], budget)?.into_iter().enumerate() {
            let slice = slices[index + offset];
            let evidence = Arc::new(evidence);
            if slice.closed && slice.from >= now - 7 * DAY_MS && !evidence.truncated {
                pending.push((slice.from, Arc::clone(&evidence)));
            }
            results.push(evidence);
        }
        index = end;
    }
    Ok(WindowEvidence {
        results,
        pending,
        revision,
    })
}

struct Group {
    histogram: Histogram,
    trend: BTreeMap<i64, Histogram>,
}

type Cohort = (&'static str, &'static str);
fn cohort(labels: &Labels) -> Cohort {
    (labels.surface, labels.engine)
}

#[derive(Default)]
struct OperationRollup {
    groups: BTreeMap<Labels, Group>,
    deliveries: BTreeMap<(Cohort, Population), DeliveryCoverage>,
    issues: BTreeSet<String>,
    cohort_issues: BTreeMap<Cohort, BTreeSet<String>>,
}

impl OperationRollup {
    fn add(&mut self, point: &Point, bucket: i64) {
        let labels = &point.labels;
        if let Some(delivery) = &point.delivery
            && !self
                .deliveries
                .entry((cohort(labels), labels.population()))
                .or_default()
                .add(delivery, labels, &point.histogram)
        {
            return;
        }
        if labels.milestone == "coverage" {
            return;
        }
        let empty = || Histogram {
            modern: point.histogram.modern,
            buckets: vec![0; point.histogram.buckets.len()],
        };
        let group = self.groups.entry(labels.clone()).or_insert_with(|| Group {
            histogram: empty(),
            trend: BTreeMap::new(),
        });
        if !group.histogram.add(&point.histogram) {
            self.cohort_issues
                .entry(cohort(labels))
                .or_default()
                .insert("incompatible_histogram".into());
            return;
        }
        group
            .trend
            .entry(bucket)
            .or_insert_with(empty)
            .add(&point.histogram);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum CoverageStatus {
    Valid,
    Incomplete,
    NoData,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum BudgetStatus {
    Pass,
    Warn,
    Breach,
    InsufficientSamples,
    Incomplete,
    Observed,
}

impl BudgetStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Warn => "warn",
            Self::Breach => "breach",
            Self::InsufficientSamples => "insufficient_samples",
            Self::Incomplete => "incomplete",
            Self::Observed => "observed",
        }
    }
}

#[derive(Deserialize)]
struct BudgetContract {
    production: ProductionBudgets,
}
#[derive(Deserialize)]
struct ProductionBudgets {
    min_samples: u64,
    min_delivery_ratio: f64,
    duration_slos: Vec<DurationBudget>,
}
#[derive(Deserialize)]
struct DurationBudget {
    id: String,
    operation: String,
    milestone: String,
    source: String,
    pass_p95_ms: f64,
    warn_p95_ms: Option<f64>,
    breach_p95_ms: Option<f64>,
    recurring_over_ms: Option<f64>,
    recurring_count: Option<u64>,
    #[serde(default)]
    kinds: Vec<String>,
}

static BUDGETS: LazyLock<ProductionBudgets> = LazyLock::new(|| {
    serde_json::from_str::<BudgetContract>(include_str!(
        "../contracts/frontend-performance-budgets.json"
    ))
    .expect("validated frontend performance budget contract")
    .production
});

fn budget(labels: &Labels) -> Option<&'static DurationBudget> {
    if labels.outcome != "completed" {
        return None;
    }
    // UI response uses the same explicit paint boundary across admitted cohorts.
    // Existing interaction SLOs retain their calibrated Desktop Blink scope.
    let admitted = if labels.operation == "ui.response" {
        matches!(
            (labels.surface, labels.engine, labels.platform),
            ("desktop", "blink" | "webkit", "web" | "macos")
                | ("mobile" | "tablet", "webkit", "ios" | "web" | "macos")
        )
    } else {
        labels.surface == "desktop"
            && labels.engine == "blink"
            && matches!(labels.platform, "web" | "macos")
    };
    if !admitted {
        return None;
    }
    BUDGETS.duration_slos.iter().find(|budget| {
        budget.operation == labels.operation
            && budget.milestone == labels.milestone
            && budget.source == labels.source
            && (budget.kinds.is_empty()
                || labels.context.get("kind").is_some_and(|kind| {
                    budget.kinds.iter().any(|allowed| allowed.as_str() == *kind)
                }))
    })
}

#[derive(Clone, Debug, Serialize)]
struct SloRow {
    #[serde(flatten)]
    labels: Labels,
    sample_count: u64,
    delivery_ratio: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    delivery: Option<CoverageCounts>,
    coverage_status: CoverageStatus,
    budget_status: BudgetStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    budget_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    budget_target_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    budget_breach_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    over_budget_samples: Option<u64>,
    p50_upper_ms: Option<f64>,
    p95_upper_ms: Option<f64>,
    p99_upper_ms: Option<f64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    p95_overflow: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    trend: Option<Vec<(i64, u64, Option<f64>)>>,
}

fn budget_verdict(
    budget: Option<&DurationBudget>,
    histogram: &Histogram,
    coverage: CoverageStatus,
) -> BudgetStatus {
    let Some(budget) = budget else {
        return BudgetStatus::Observed;
    };
    if coverage != CoverageStatus::Valid {
        return BudgetStatus::Incomplete;
    }
    if histogram.count() < BUDGETS.min_samples {
        return BudgetStatus::InsufficientSamples;
    }
    let p95 = histogram.percentile(95).unwrap_or(f64::INFINITY);
    let over = budget
        .recurring_over_ms
        .map_or(0, |edge| histogram.count_over(edge));
    if budget.breach_p95_ms.is_some_and(|edge| p95 > edge)
        || budget.recurring_count.is_some_and(|count| over >= count)
    {
        BudgetStatus::Breach
    } else if p95 > budget.pass_p95_ms
        || budget.warn_p95_ms.is_some_and(|edge| p95 > edge)
        || over > 0
    {
        BudgetStatus::Warn
    } else {
        BudgetStatus::Pass
    }
}

fn row_from_group(
    labels: Labels,
    group: Group,
    counts: Option<&CoverageCounts>,
    complete: bool,
    range: &ResolvedTimeRange,
) -> SloRow {
    let ratio = counts.and_then(CoverageCounts::ratio);
    let coverage_status =
        if complete && ratio.is_some_and(|value| value >= BUDGETS.min_delivery_ratio) {
            CoverageStatus::Valid
        } else {
            CoverageStatus::Incomplete
        };
    let sample_count = group.histogram.count();
    let reliable = coverage_status == CoverageStatus::Valid && sample_count >= BUDGETS.min_samples;
    let percentile = |rank| reliable.then(|| group.histogram.percentile(rank)).flatten();
    let budget = budget(&labels);
    let trend = (0..range.bucket_count())
        .map(|index| {
            let start = range.from_ms + index * range.bucket_ms;
            let Some(histogram) = group.trend.get(&start) else {
                return (start, 0, None);
            };
            let count = histogram.count();
            let p95 = (complete
                && coverage_status == CoverageStatus::Valid
                && count >= BUDGETS.min_samples)
                .then(|| histogram.percentile(95))
                .flatten();
            (start, count, p95)
        })
        .collect();
    SloRow {
        labels,
        sample_count,
        delivery_ratio: ratio,
        delivery: counts.cloned(),
        coverage_status,
        budget_status: budget_verdict(budget, &group.histogram, coverage_status),
        budget_id: budget.map(|b| b.id.clone()),
        budget_target_ms: budget.map(|b| b.pass_p95_ms),
        budget_breach_ms: budget.and_then(|b| b.breach_p95_ms),
        over_budget_samples: budget
            .and_then(|b| b.recurring_over_ms)
            .map(|edge| group.histogram.count_over(edge)),
        p50_upper_ms: percentile(50),
        p95_upper_ms: percentile(95),
        p99_upper_ms: percentile(99),
        p95_overflow: reliable && percentile(95).is_none(),
        trend: Some(trend),
    }
}

#[derive(Clone)]
struct RowSummary {
    labels: Labels,
    budget_status: BudgetStatus,
    coverage_status: CoverageStatus,
}

#[derive(Default)]
struct Performance {
    rows: Vec<SloRow>,
    // A compact index of ALL row verdicts, before rollup and response caps.
    // This is also how a cached view counts omissions within its own filters.
    summaries: Vec<RowSummary>,
    incomplete_populations: BTreeSet<Cohort>,
    cohort_issues: BTreeMap<Cohort, BTreeSet<String>>,
    issues: BTreeSet<String>,
    truncated: bool,
}

fn matches_pre_cap(filters: &OverviewFilters, labels: &Labels) -> bool {
    query::matches(&filters.operation, labels.operation)
        && query::matches(&filters.build, &labels.build)
}

fn matches_row(filters: &OverviewFilters, labels: &Labels, status: BudgetStatus) -> bool {
    filters.population_matches(labels.surface, labels.engine)
        && matches_pre_cap(filters, labels)
        && query::matches(&filters.milestone, labels.milestone)
        && query::matches(&filters.budget_status, status.as_str())
}

fn rollup_operation(
    op: OperationRollup,
    common_issues: &BTreeSet<String>,
    result: &mut Performance,
    range: &ResolvedTimeRange,
    pre_cap: &OverviewFilters,
) {
    let mut cohort_issues = op.cohort_issues;
    let delivery: BTreeMap<_, _> = op
        .deliveries
        .into_iter()
        .map(|((pair, key), state)| {
            let summary = state.summarize();
            if summary.is_none() {
                cohort_issues
                    .entry(pair)
                    .or_default()
                    .insert("inconsistent_delivery".into());
            }
            if !summary
                .as_ref()
                .and_then(CoverageCounts::ratio)
                .is_some_and(|ratio| ratio >= BUDGETS.min_delivery_ratio)
            {
                result.incomplete_populations.insert(pair);
            }
            (key, summary)
        })
        .collect();
    let mut groups: Vec<_> = op.groups.into_iter().collect();
    groups.sort_by(|(a, _), (b, _)| b.build_rank().cmp(&a.build_rank()).then_with(|| a.cmp(b)));
    let mut builds = BTreeSet::new();
    let mut retained = 0;
    for (labels, group) in groups {
        let counts = delivery.get(&labels.population()).and_then(Option::as_ref);
        let complete = op.issues.is_empty()
            && common_issues.is_empty()
            && !cohort_issues.contains_key(&cohort(&labels));
        let row = row_from_group(labels, group, counts, complete, range);
        result.summaries.push(RowSummary {
            labels: row.labels.clone(),
            budget_status: row.budget_status,
            coverage_status: row.coverage_status,
        });
        // Population verdicts above never use cohort filters or output caps.
        // Explicit operation/build queries choose candidates BEFORE the caps.
        if matches_pre_cap(pre_cap, &row.labels)
            && pre_cap.population_matches(row.labels.surface, row.labels.engine)
            && retained < 512
            && (builds.len() < 8 || builds.contains(&row.labels.build))
        {
            builds.insert(row.labels.build.clone());
            result.rows.push(row);
            retained += 1;
        }
    }
    result.issues.extend(op.issues);
    for (pair, issues) in cohort_issues {
        result.cohort_issues.entry(pair).or_default().extend(issues);
    }
}

fn aggregate(
    evidence: &[Arc<Evidence>],
    range: &ResolvedTimeRange,
    mut common: BTreeSet<String>,
    pre_cap: &OverviewFilters,
) -> Performance {
    let mut operations = BTreeMap::<&str, OperationRollup>::new();
    let mut per_day = BTreeMap::<(&str, i64), usize>::new();
    let mut result = Performance::default();
    for slice in evidence {
        common.extend(slice.common_issues.clone());
        result.truncated |= slice.truncated;
        for (operation, issues) in &slice.operation_issues {
            operations
                .entry(operation)
                .or_default()
                .issues
                .extend(issues.clone());
        }
        for point in &slice.points {
            if !(range.from_ms..=range.to_ms).contains(&point.at) {
                continue;
            }
            let op = operations.entry(point.labels.operation).or_default();
            let count = per_day
                .entry((point.labels.operation, point.at / DAY_MS))
                .or_default();
            *count += 1;
            if *count > OP_DAY_RECORDS {
                op.issues.insert("operation_record_budget_exhausted".into());
                result.truncated = true;
                continue;
            }
            op.add(point, range.bucket_start(point.at));
        }
    }
    result.issues = common.clone();
    for op in operations.into_values() {
        rollup_operation(op, &common, &mut result, range, pre_cap);
    }
    result.rows.sort_by(|a, b| {
        let priority = |row: &SloRow| match row.budget_status {
            BudgetStatus::Breach => 0,
            BudgetStatus::Warn => 1,
            BudgetStatus::Pass => 2,
            BudgetStatus::Incomplete | BudgetStatus::InsufficientSamples => 3,
            BudgetStatus::Observed => 4,
        };
        priority(a)
            .cmp(&priority(b))
            .then_with(|| b.labels.build_rank().cmp(&a.labels.build_rank()))
            .then_with(|| a.labels.cmp(&b.labels))
    });
    result
}

fn read_performance(
    store: &SqliteStore,
    hours: &Mutex<HourCache>,
    range: &ResolvedTimeRange,
    now: i64,
    pre_cap: &OverviewFilters,
) -> Result<(Performance, StoreSummary)> {
    let before = store.summary()?;
    let evidence = window_evidence(
        hours,
        range,
        now,
        &before,
        &mut ScanBudget::new(),
        |slices, budget| read_slices(store, slices, budget),
    )?;
    let after = store.summary()?;
    let mut issues = BTreeSet::new();
    if after
        .oldest_record_ms
        .is_none_or(|oldest| oldest > range.from_ms)
    {
        issues.insert("requested_window_precedes_retained_evidence".into());
    }
    let retention_changed = before.store_id != after.store_id
        || before.expired_records != after.expired_records
        || before.capacity_evicted_segments != after.capacity_evicted_segments;
    {
        let mut cache = hours.lock();
        if retention_changed {
            issues.insert("retention_changed_during_scan".into());
            // Do not overwrite a newer concurrent scan's generation.
            if cache.revision == evidence.revision {
                cache.prepare(&after, now);
            }
        } else {
            for (hour, slice) in evidence.pending {
                cache.put(evidence.revision, hour, slice);
            }
        }
    }
    let mut performance = aggregate(&evidence.results, range, issues, pre_cap);
    performance.truncated |= retention_changed;
    Ok((performance, after))
}

#[derive(Clone)]
pub struct OverviewSources {
    pub frontend_performance_store: Option<SqliteStore>,
    pub logs_dir: Option<PathBuf>,
    pub ui_logs: UiLogs,
    pub observability: Observability,
    pub store: Option<Store>,
    pub hub: Hub,
    pub pilot_scope: String,
}

struct OverviewData {
    range: ResolvedTimeRange,
    performance: Performance,
    anomaly_rollups: Vec<ui_logs::UiAnomalyRollup>,
    omitted_anomaly_rollups: usize,
    ui_coverage: Value,
    runtime_incidents: Vec<Value>,
    runtime_incidents_truncated: bool,
    omitted_runtime_incidents: usize,
    storage: Value,
    sqlite: Value,
    pilot: Value,
    cacheable: bool,
}

fn sqlite_health(summary: Option<StoreSummary>, counters: Value, from: i64) -> Value {
    match summary {
        Some(summary) => json!({
            "available": true, "bytes_used": summary.bytes_used, "segment_count": summary.segment_count,
            "policy": summary.policy, "oldest_record_ms": summary.oldest_record_ms,
            "retention_limited": summary.oldest_record_ms.is_some_and(|at| at > from),
            "evictions": summary.capacity_evicted_segments,
            "expired_records": summary.expired_records, "maintained_ms": summary.maintained_ms, "health": counters,
        }),
        None => json!({"available":false, "health":counters}),
    }
}

/// The size, age and limits are those that Vela reports for the stream.
fn ui_health(logs: &UiLogs, stats: Option<StreamStats>, ui: &ui_logs::UiAnomalyReport) -> Value {
    let health = logs.health();
    let counters = json!({
        "accepted":health.accepted_batches(), "accepted_events":health.accepted_events(),
        "refused":health.refused_batches(), "dropped":health.dropped_batches(),
        "errors":health.write_failures(),
    });
    let Some(StreamStats { policy, health }) = stats else {
        return json!({"available":false, "health":counters});
    };
    json!({
        "available": true, "bytes_used": health.hot_bytes + health.cold_bytes,
        "segment_count": health.segment_count,
        "policy": {
            "retain_seconds":policy.retain_seconds, "rotate_seconds":policy.rotate_seconds,
            "segment_bytes":policy.segment_bytes, "max_bytes":policy.max_bytes,
        },
        "oldest_record_ms":ui.oldest_record_ms, "retention_limited":ui.retention_limited,
        "health":counters,
    })
}

struct UiSummary {
    anomalies: ui_logs::UiAnomalyReport,
    health: Value,
}

async fn read_ui(
    logs: &UiLogs,
    scope: &PrincipalScope,
    range: &ResolvedTimeRange,
) -> Result<UiSummary> {
    let (anomalies, stats) = tokio::join!(
        logs.anomaly_rollups(range.from_ms, range.to_ms, scope.owner(), UI_READ_TIME),
        logs.stats(),
    );
    let anomalies = anomalies?;
    let health = ui_health(logs, stats, &anomalies);
    Ok(UiSummary { anomalies, health })
}

fn blocking_overview(
    sources: &OverviewSources,
    ui: UiSummary,
    hours: &Mutex<HourCache>,
    range: ResolvedTimeRange,
    now: i64,
    pre_cap: &OverviewFilters,
    memory: MemorySchema,
) -> Result<OverviewData> {
    let from = range.from_ms;
    let (performance, summary) = match &sources.frontend_performance_store {
        Some(store) => {
            let (performance, summary) = read_performance(store, hours, &range, now, pre_cap)?;
            (performance, Some(summary))
        }
        None => (
            Performance {
                issues: BTreeSet::from(["frontend_performance_unavailable".into()]),
                ..Default::default()
            },
            None,
        ),
    };
    let controller = sources
        .logs_dir
        .as_ref()
        .filter(|dir| dir.join("store.json").is_file())
        .map(|dir| SqliteStore::open(dir.clone(), false).and_then(|store| store.summary()))
        .transpose()?;
    let sqlite = sources
        .logs_dir
        .as_ref()
        .filter(|dir| dir.join("store.json").is_file())
        .map(|dir| {
            SqliteStore::open(dir.clone(), false)
                .and_then(|store| crate::logs::sqlite_metrics::overview(&store, from, range.to_ms))
        })
        .map(|value| value.unwrap_or_else(|_| json!({"available":false,"reason":"SQLite contention evidence unavailable; retry the local logs query"})))
        .unwrap_or_else(|| json!({"available":false,"reason":"Controller local logs unavailable"}));
    let health = sources.observability.health();
    let storage = json!({
        "frontend_performance":sqlite_health(summary, health.frontend_performance_health(), from),
        "ui_logs":ui.health,
        "controller_logs":sqlite_health(controller, health.controller_logs_health(), from),
        "runtime":overview_memory(memory),
    });
    let ui = ui.anomalies;
    let ui_coverage = json!({"oldest_record_ms":ui.oldest_record_ms, "retention_limited":ui.retention_limited,
        "truncated":ui.truncated,"issues":ui.issues});
    let cacheable = !performance.truncated && !ui.truncated;
    Ok(OverviewData {
        range,
        performance,
        anomaly_rollups: ui.rollups,
        omitted_anomaly_rollups: ui.omitted_rollups,
        ui_coverage,
        runtime_incidents: Vec::new(),
        runtime_incidents_truncated: false,
        omitted_runtime_incidents: 0,
        storage,
        sqlite,
        pilot: json!({"enabled":sources.pilot_scope != "off", "scope":sources.pilot_scope}),
        cacheable,
    })
}

fn brief(value: &str, max: usize) -> String {
    redact_message(value).chars().take(max).collect()
}

async fn attach_runtime(
    data: &mut OverviewData,
    sources: &OverviewSources,
    scope: &PrincipalScope,
) -> Result<()> {
    let Some(store) = &sources.store else {
        data.storage["runtime"]["db_bytes"] = Value::Null;
        return Ok(());
    };
    let (bytes, _, _) = store.observed_storage_metrics().await?;
    data.storage["runtime"]["db_bytes"] = bytes.into();
    // Existing incident ledger is bounded. Only project content-free fields;
    // for a product account, require exact ownership of the incident session.
    // Unattributed incidents remain admin-only in this scoped read.
    let incidents = store.runtime_incidents(201).await?;
    project_runtime_incidents(data, incidents, scope, &sources.hub);
    Ok(())
}

fn project_runtime_incidents(
    data: &mut OverviewData,
    incidents: Vec<crate::store::RuntimeIncident>,
    scope: &PrincipalScope,
    hub: &Hub,
) {
    // The bounded journal read is newest-first, independent of this window.
    // If its floor is inside or newer than the requested range, we cannot
    // claim a complete history. Do not count unseen or other owners' rows.
    data.runtime_incidents_truncated = incidents.len() == 201
        && incidents
            .last()
            .is_some_and(|row| row.occurred_at_ms >= data.range.from_ms);
    for incident in incidents.into_iter().filter(|incident| {
        (data.range.from_ms..=data.range.to_ms).contains(&incident.occurred_at_ms)
    }) {
        if scope.owner().is_some_and(|owner| {
            incident
                .session_id
                .as_deref()
                .and_then(|id| hub.session_info(id))
                .is_none_or(|info| info.meta.owner_user_id.as_deref() != Some(owner))
        }) {
            continue;
        }
        if data.runtime_incidents.len() == 10 {
            data.omitted_runtime_incidents += 1;
            data.runtime_incidents_truncated = true;
            continue;
        }
        data.runtime_incidents.push(json!({
            "occurred_at_ms":incident.occurred_at_ms, "classification":brief(&incident.classification,64),
            "severity":brief(&incident.severity,16), "state":brief(&incident.state,32),
            "summary":brief(&incident.summary,96),
            "session_id":incident.session_id.as_deref().map(|v|brief(v,64)),
            "trace_id":incident.trace_id.as_deref().map(|v|brief(v,64)),
        }));
    }
}

impl OverviewData {
    fn view(&self, query: &ResolvedOverviewQuery) -> Value {
        let filters = &query.filters;
        let mut issues = self.performance.issues.clone();
        for (&(surface, engine), cohort_issues) in &self.performance.cohort_issues {
            if filters.population_matches(surface, engine) {
                issues.extend(cohort_issues.clone());
            }
        }
        let local_query_complete = issues.is_empty() && !self.performance.truncated;
        let mut status_counts: BTreeMap<&str, usize> =
            BUDGET_STATUSES.iter().map(|&s| (s, 0)).collect();
        let mut matched = 0;
        let mut any_rows = false;
        let mut incomplete = self
            .performance
            .incomplete_populations
            .iter()
            .any(|&(surface, engine)| filters.population_matches(surface, engine));
        for row in &self.performance.summaries {
            if !filters.population_matches(row.labels.surface, row.labels.engine) {
                continue;
            }
            any_rows = true;
            incomplete |= row.coverage_status != CoverageStatus::Valid;
            *status_counts.get_mut(row.budget_status.as_str()).unwrap() += 1;
            matched += usize::from(matches_row(filters, &row.labels, row.budget_status));
        }
        let coverage_status = if incomplete || (any_rows && !local_query_complete) {
            CoverageStatus::Incomplete
        } else if any_rows {
            CoverageStatus::Valid
        } else {
            CoverageStatus::NoData
        };
        let mut rows: Vec<_> = self
            .performance
            .rows
            .iter()
            .filter(|row| matches_row(filters, &row.labels, row.budget_status))
            .take(24)
            .cloned()
            .collect();
        let omitted = matched.saturating_sub(rows.len());
        if !query.include_trends {
            for row in &mut rows {
                row.trend = None;
            }
        }
        let range = query.range.at_bounds(self.range.from_ms, self.range.to_ms);
        let mut report = json!({
            "schema":"cowboy.observability.overview/v1", "window":range.window,
            "from_ms":range.from_ms, "to_ms":range.to_ms, "pilot":self.pilot, "storage":self.storage, "sqlite":self.sqlite,
            "resolved_query":{"window":range, "filters":filters, "include_trends":query.include_trends},
            "coverage_status":coverage_status, "local_query_complete":local_query_complete, "status_counts":status_counts,
            "unobserved_page_tail":"unknown", "slo_rows":rows, "matched_slo_rows":matched, "omitted_slo_rows":omitted,
            "response_budget_exhausted":omitted > 0,
            "anomaly_rollups":self.anomaly_rollups, "omitted_anomaly_rollups":self.omitted_anomaly_rollups,
            "ui_anomalies":self.ui_coverage, "runtime_incidents":self.runtime_incidents,
            "runtime_incidents_truncated":self.runtime_incidents_truncated,
            "omitted_runtime_incidents":self.omitted_runtime_incidents,
            "truncated":self.performance.truncated, "issues":issues,
        });
        fit_overview(&mut report, query.include_trends);
        report
    }
}

fn fit_overview(report: &mut Value, trends: bool) {
    let cap = if trends { 24 * 1024 } else { 10 * 1024 };
    loop {
        if report["response_budget_exhausted"] == true
            || report["omitted_slo_rows"].as_u64().unwrap_or(0) > 0
        {
            report["next_hint"] = "narrow operation/build/milestone/budget_status or from_ms/to_ms; omit trends for a smaller response".into();
        }
        if serde_json::to_vec(report).is_ok_and(|bytes| bytes.len() <= cap) {
            break;
        }
        let Some((array, omitted)) = [
            ("slo_rows", "omitted_slo_rows"),
            ("anomaly_rollups", "omitted_anomaly_rollups"),
            ("runtime_incidents", "omitted_runtime_incidents"),
        ]
        .into_iter()
        .filter(|(name, _)| {
            report[name]
                .as_array()
                .is_some_and(|array| !array.is_empty())
        })
        .max_by_key(|(name, _)| serde_json::to_vec(&report[name]).map_or(0, |bytes| bytes.len())) else {
            break;
        };
        report[array].as_array_mut().unwrap().pop();
        report[omitted] = (report[omitted].as_u64().unwrap_or(0) + 1).into();
        report["response_budget_exhausted"] = true.into();
        if array == "runtime_incidents" {
            report["runtime_incidents_truncated"] = true.into();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadError {
    Invalid(&'static str),
    Busy,
    Unavailable,
}

impl ReadError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Invalid(message) => message,
            Self::Busy => BUSY_ERROR,
            Self::Unavailable => "observability evidence unavailable",
        }
    }
}

type ReadResult<T> = std::result::Result<T, ReadError>;
type FlightResult = ReadResult<Arc<OverviewData>>;
type Flight = watch::Receiver<Option<FlightResult>>;
type Key = (PrincipalScope, PresetWindow, MemorySchema);

const ADMISSION_SCOPES: usize = 1024;
/// Two weeks of records take about half a second.
const UI_READ_TIME: Duration = Duration::from_secs(5);
const PERMIT_WAIT: Duration = Duration::from_secs(1);
const BURST: Duration = Duration::from_secs(4);
const TOKEN: Duration = Duration::from_secs(1);

struct TokenBucket {
    tokens: Duration,
    updated: tokio::time::Instant,
    refresh: Option<tokio::time::Instant>,
}

impl TokenBucket {
    fn refill(&mut self, now: tokio::time::Instant) {
        self.tokens = self
            .tokens
            .saturating_add(now.duration_since(self.updated))
            .min(BURST);
        self.updated = now;
    }
}

#[derive(Default)]
struct Admission {
    buckets: Vec<(PrincipalScope, TokenBucket)>,
}

impl Admission {
    fn take(&mut self, scope: &PrincipalScope, refresh: bool, now: tokio::time::Instant) -> bool {
        // A fully replenished idle bucket carries no remaining rate-limit
        // state. Never evict a depleted bucket to admit another principal.
        self.buckets.retain(|(_, b)| {
            b.tokens.saturating_add(now.duration_since(b.updated)) < BURST
                || b.refresh
                    .is_some_and(|at| now.duration_since(at) < REFRESH_INTERVAL)
        });
        let index = match self.buckets.iter().position(|(key, _)| key == scope) {
            Some(index) => index,
            None if self.buckets.len() < ADMISSION_SCOPES => {
                self.buckets.push((
                    scope.clone(),
                    TokenBucket {
                        tokens: BURST,
                        updated: now,
                        refresh: None,
                    },
                ));
                self.buckets.len() - 1
            }
            None => return false,
        };
        let bucket = &mut self.buckets[index].1;
        bucket.refill(now);
        if bucket.tokens < TOKEN
            || (refresh
                && bucket
                    .refresh
                    .is_some_and(|at| now.duration_since(at) < REFRESH_INTERVAL))
        {
            return false;
        }
        bucket.tokens -= TOKEN;
        if refresh {
            bucket.refresh = Some(now);
        }
        true
    }
}

struct CacheEntry {
    key: Key,
    started: Option<Instant>,
    cached: Option<(Instant, Arc<OverviewData>)>,
    flight: Option<Flight>,
}

pub struct ObservabilityOverviewCache {
    entries: Mutex<VecDeque<CacheEntry>>,
    hours: Arc<Mutex<HourCache>>,
    // Bound independent scopes' disk readers too, not just identical requests.
    // The number of pending flights is bounded by OVERVIEW_ENTRIES.
    readers: Arc<tokio::sync::Semaphore>,
    admission: Mutex<Admission>,
}

impl Default for ObservabilityOverviewCache {
    fn default() -> Self {
        Self::new()
    }
}

impl ObservabilityOverviewCache {
    pub fn new() -> Self {
        Self {
            entries: Mutex::default(),
            hours: Arc::default(),
            readers: Arc::new(tokio::sync::Semaphore::new(2)),
            admission: Mutex::default(),
        }
    }

    async fn admit(
        &self,
        scope: &PrincipalScope,
        refresh: bool,
    ) -> ReadResult<tokio::sync::OwnedSemaphorePermit> {
        if !self
            .admission
            .lock()
            .take(scope, refresh, tokio::time::Instant::now())
        {
            return Err(ReadError::Busy);
        }
        tokio::time::timeout(PERMIT_WAIT, Arc::clone(&self.readers).acquire_owned())
            .await
            .map_err(|_| ReadError::Busy)?
            .map_err(|_| ReadError::Unavailable)
    }

    pub async fn overview(
        self: &Arc<Self>,
        sources: OverviewSources,
        scope: PrincipalScope,
        query: OverviewQuery,
    ) -> ReadResult<Value> {
        let query = query
            .resolve(crate::logs::now_ms())
            .map_err(ReadError::Invalid)?;
        let preset = query.preset();
        let pre_cap = if preset.is_some() {
            OverviewFilters::default()
        } else {
            query.filters.clone()
        };
        let range = query.range.clone();
        let cache = Arc::clone(self);
        let compute_scope = scope.clone();
        let refresh = preset.is_none() && query.refresh;
        let memory = query.memory_schema;
        let compute = async move {
            cache
                .compute(sources, compute_scope, range, pre_cap, refresh, memory)
                .await
        };
        if let Some(preset) = preset {
            let data = self
                .get((scope, preset, memory), query.refresh, compute)
                .await?;
            Ok(data.view(&query))
        } else {
            // No custom range, duration or pre-cap filter ever occupies a
            // shared preset slot. Admission still applies to all disk reads.
            Ok(compute.await?.view(&query))
        }
    }

    async fn compute(
        &self,
        sources: OverviewSources,
        scope: PrincipalScope,
        range: ResolvedTimeRange,
        pre_cap: OverviewFilters,
        refresh: bool,
        memory: MemorySchema,
    ) -> ReadResult<OverviewData> {
        let permit = self.admit(&scope, refresh).await?;
        let blocking_sources = sources.clone();
        let ui = read_ui(&sources.ui_logs, &scope, &range)
            .await
            .map_err(|_| ReadError::Unavailable)?;
        let hours = Arc::clone(&self.hours);
        let (result, _permit) = tokio::task::spawn_blocking(move || {
            // The blocking job owns its permit even if an HTTP waiter leaves.
            let result = blocking_overview(
                &blocking_sources,
                ui,
                &hours,
                range,
                crate::logs::now_ms(),
                &pre_cap,
                memory,
            );
            (result, permit)
        })
        .await
        .map_err(|_| ReadError::Unavailable)?;
        let mut data = result.map_err(|_| ReadError::Unavailable)?;
        attach_runtime(&mut data, &sources, &scope)
            .await
            .map_err(|_| ReadError::Unavailable)?;
        Ok(data)
    }

    pub async fn ui_anomalies(
        &self,
        logs: UiLogs,
        scope: PrincipalScope,
        query: UiAnomaliesQuery,
    ) -> ReadResult<Value> {
        let query = query
            .resolve(crate::logs::now_ms(), scope.owner())
            .map_err(ReadError::Invalid)?;
        let _permit = self.admit(&scope, false).await?;
        let range = query.range();
        let report = logs
            .anomalies(
                range.from_ms,
                range.to_ms,
                scope.owner(),
                query.filter(),
                UI_READ_TIME,
            )
            .await
            .map_err(|_| ReadError::Unavailable)?;
        Ok(report.fit_response(&query))
    }

    async fn get(
        self: &Arc<Self>,
        key: Key,
        refresh: bool,
        compute: impl Future<Output = ReadResult<OverviewData>> + Send + 'static,
    ) -> FlightResult {
        let mut receiver = {
            let mut entries = self.entries.lock();
            let mut entry = if let Some(index) = entries.iter().position(|entry| entry.key == key) {
                entries.remove(index).unwrap()
            } else {
                if entries.len() == OVERVIEW_ENTRIES {
                    let Some(index) = entries.iter().position(|entry| entry.flight.is_none())
                    else {
                        return Err(ReadError::Busy);
                    };
                    entries.remove(index);
                }
                CacheEntry {
                    key: key.clone(),
                    started: None,
                    cached: None,
                    flight: None,
                }
            };
            if let Some(flight) = &entry.flight
                && flight.has_changed().is_ok()
            {
                let receiver = flight.clone();
                entries.push_back(entry);
                receiver
            } else if let Some((at, value)) = &entry.cached
                && at.elapsed() < TTL
                && (!refresh
                    || entry
                        .started
                        .is_some_and(|at| at.elapsed() < REFRESH_INTERVAL))
            {
                let result = Arc::clone(value);
                entry.flight = None;
                entries.push_back(entry);
                return Ok(result);
            } else if refresh
                && entry
                    .started
                    .is_some_and(|at| at.elapsed() < REFRESH_INTERVAL)
            {
                entries.push_back(entry);
                return Err(ReadError::Busy);
            } else {
                let (sender, receiver) = watch::channel(None);
                entry.started = Some(Instant::now());
                entry.flight = Some(receiver.clone());
                entries.push_back(entry);
                let cache = Arc::clone(self);
                // This task owns the flight even when the originating HTTP
                // request is canceled. Waiters use the very same result.
                tokio::spawn(async move {
                    let result = match tokio::spawn(compute).await {
                        Ok(Ok(data)) => Ok(Arc::new(data)),
                        Ok(Err(error)) => Err(error),
                        Err(_) => Err(ReadError::Unavailable),
                    };
                    if let Some(entry) = cache
                        .entries
                        .lock()
                        .iter_mut()
                        .find(|entry| entry.key == key)
                    {
                        entry.cached = result
                            .as_ref()
                            .ok()
                            .filter(|data| data.cacheable)
                            .map(|data| (Instant::now(), Arc::clone(data)));
                        entry.flight = None;
                    }
                    sender.send_replace(Some(result));
                });
                receiver
            }
        };
        loop {
            if let Some(result) = receiver.borrow_and_update().as_ref() {
                return result.clone();
            }
            receiver
                .changed()
                .await
                .map_err(|_| ReadError::Unavailable)?;
        }
    }
}

#[cfg(test)]
mod tests;
