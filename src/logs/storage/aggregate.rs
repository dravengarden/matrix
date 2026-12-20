//! Metrics aggregated inside each SQLite segment.
//!
//! A per-record scan stopped at `MAX_SCAN` records: on OVH one per-call
//! overhead event made up 97% of the store, so a 7-day `metrics` request
//! covered only its newest 21 hours. Grouping in SQLite reads the indexed
//! columns once and returns one row per group, so the whole retained window
//! fits the same 5-second budget. Results equal the record scan's, newest
//! evidence first.

use super::super::analysis::{BUCKETS, series};
use super::super::data::{Coverage, Query, Series};
use super::{SqliteStore, query_deadline, query_step};
use anyhow::Result;
use rusqlite::{Connection, params};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// The scan filters without a page position; `?12` selects one evidence ID.
const FILTER: &str = "observed_ms>=?1 AND observed_ms<?2 AND (?3 IS NULL OR session=?3) AND (?4 IS NULL OR machine=?4) AND (?5 IS NULL OR environment=?5) AND (?6 IS NULL OR trace_id=?6) AND (?7 IS NULL OR event=?7) AND (?8 IS NULL OR service=?8) AND (?9 IS NULL OR signal=?9) AND severity>=?10 AND (?11 IS NULL OR instr(body,?11)>0 OR instr(event,?11)>0) AND (?12 IS NULL OR id=?12)";

/// Evidence IDs a group keeps, as the record scan keeps them.
const EVIDENCE: usize = 4;

fn totals_sql() -> String {
    // Cumulative counts at each boundary; their differences are the
    // explicit histogram's buckets, the remainder its +Inf bucket.
    let cumulative: String = BUCKETS
        .iter()
        .map(|upper| format!(",sum(duration_ms<={upper:?})"))
        .collect();
    format!(
        "SELECT service,signal,event,count(*),sum(severity>=17),sum(severity>=13 AND severity<17),count(duration_ms),total(duration_ms),max(duration_ms),min(duration_ms){cumulative} FROM entries WHERE {FILTER} GROUP BY service,signal,event ORDER BY max(observed_ms) DESC"
    )
}

fn evidence_sql() -> String {
    format!(
        "SELECT service,signal,event,id,failure,n,f FROM (SELECT service,signal,event,id,observed_ms,severity>=13 AS failure,row_number() OVER (PARTITION BY service,signal,event ORDER BY observed_ms DESC,id DESC) AS n,row_number() OVER (PARTITION BY service,signal,event,severity>=13 ORDER BY observed_ms DESC,id DESC) AS f FROM entries WHERE {FILTER} AND service||char(31)||signal||char(31)||event IN (SELECT value FROM json_each(?13))) WHERE n<={EVIDENCE} OR (failure AND f<={EVIDENCE}) ORDER BY observed_ms DESC,id DESC"
    )
}

macro_rules! filter_params {
    ($query:expr) => {
        params![
            $query.from_ms,
            $query.to_ms,
            $query.session,
            $query.machine,
            $query.environment,
            $query.trace_id,
            $query.event,
            $query.service,
            $query.signal,
            $query.min_severity,
            $query.contains,
            $query.id
        ]
    };
}

impl SqliteStore {
    pub(super) fn aggregate(
        &self,
        query: &Query,
        groups: &mut BTreeMap<String, Series>,
    ) -> Result<Coverage> {
        let state = self.state()?;
        let segments = self.segments()?;
        let mut coverage = Coverage {
            segments: segments.len(),
            retained_bytes: segments
                .iter()
                .map(|s| s.bytes)
                .sum::<u64>()
                .saturating_add(
                    super::wait_cache_daily::Space::read(&self.directory, &state.policy, false)
                        .bytes(),
                ),
            expired_records: state.expired_records,
            capacity_evicted_segments: state.capacity_evicted_segments,
            ..Default::default()
        };
        coverage.issues = super::super::capture::health_issues(&self.directory, query.from_ms)?;
        let start = Instant::now();
        let mut histograms = Histograms {
            from_ns: u64::try_from(query.from_ms)
                .unwrap_or_default()
                .saturating_mul(1_000_000),
            ..Default::default()
        };
        let (totals, evidence) = (totals_sql(), evidence_sql());
        for segment in segments.iter().rev() {
            if start.elapsed() >= Duration::from_secs(5) {
                coverage.truncated = true;
                coverage.issues.push("query_budget_exhausted".into());
                histograms.finish(groups, &mut coverage);
                return Ok(coverage);
            }
            let mut db = Self::connection(&segment.path, false)?;
            query_deadline(&mut db, start)?;
            let Some(rows) = segment_totals(&db, &totals, query, &mut coverage)? else {
                histograms.finish(groups, &mut coverage);
                return Ok(coverage);
            };
            // Evidence rows arrive in the scan's (observed_ms, id) order, so
            // they name groups first and the 128-group cap picks the same ones.
            // Newer segments usually fill every group's evidence: then the
            // window query, most of a segment's cost, is skipped.
            // Only groups that can still gain one: a frequent group's rows
            // never reach the window query once its evidence is complete.
            let needed: Vec<String> = rows
                .iter()
                .filter(|row| row.needs_evidence(groups))
                .map(|row| {
                    [&row.key.0, &row.key.1, &row.key.2]
                        .map(String::as_str)
                        .join("\u{1f}")
                })
                .collect();
            if !needed.is_empty()
                && !segment_evidence(&db, &evidence, query, &needed, groups, &mut coverage)?
            {
                histograms.finish(groups, &mut coverage);
                return Ok(coverage);
            }
            let has_metrics = rows.iter().any(|row| row.key.1 == "metrics");
            for row in rows {
                row.add(groups, &mut coverage);
            }
            if has_metrics
                && !segment_histograms(&db, query, groups, &mut coverage, &mut histograms)?
            {
                histograms.finish(groups, &mut coverage);
                return Ok(coverage);
            }
        }
        if coverage
            .oldest_observed_ms
            .is_none_or(|v| query.from_ms < v)
        {
            coverage
                .issues
                .push("requested_window_precedes_retained_evidence".into());
        }
        histograms.finish(groups, &mut coverage);
        Ok(coverage)
    }
}

/// One group's totals in one segment.
struct Totals {
    key: (String, String, String),
    counts: [u64; 4],
    sum: f64,
    max: Option<f64>,
    min: Option<f64>,
    cumulative: Vec<u64>,
}

impl Totals {
    /// Whether this group may still gain an evidence ID from this segment.
    fn needs_evidence(&self, groups: &BTreeMap<String, Series>) -> bool {
        let (service, signal, event) = &self.key;
        groups
            .get(&format!("{service}/{signal}/{event}"))
            .is_none_or(|series| {
                series.evidence_ids.len() < EVIDENCE
                    || (self.counts[1] + self.counts[2] > 0
                        && series.failure_evidence_ids.len() < EVIDENCE)
            })
    }

    fn add(self, groups: &mut BTreeMap<String, Series>, coverage: &mut Coverage) {
        let (service, signal, event) = &self.key;
        let [count, errors, warnings, durations] = self.counts;
        let target = series(groups, service, signal, event);
        target.count += count;
        target.errors += errors;
        target.warnings += warnings;
        target.add_extrema(durations, self.min, self.max, self.max);
        target.duration_count += durations;
        target.duration_sum_ms += self.sum;
        let mut below = 0;
        for (index, at) in self.cumulative.iter().enumerate() {
            target.duration_buckets[index] += at.saturating_sub(below);
            below = *at;
        }
        target.duration_buckets[BUCKETS.len()] += durations.saturating_sub(below);
        coverage.scanned = coverage.scanned.saturating_add(count as usize);
    }
}

/// One segment's groups; `None` once the budget interrupted SQLite.
fn segment_totals(
    db: &Connection,
    sql: &str,
    query: &Query,
    coverage: &mut Coverage,
) -> Result<Option<Vec<Totals>>> {
    let limits: rusqlite::Result<(Option<i64>, Option<i64>)> = db.query_row(
        "SELECT min(observed_ms),max(observed_ms) FROM entries",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    );
    let Some((lo, hi)) = query_step(limits, coverage)? else {
        return Ok(None);
    };
    if let Some(lo) = lo {
        coverage.oldest_observed_ms = Some(coverage.oldest_observed_ms.map_or(lo, |v| v.min(lo)));
    }
    if let Some(hi) = hi {
        coverage.newest_observed_ms = Some(coverage.newest_observed_ms.map_or(hi, |v| v.max(hi)));
    }
    let count = |value: Option<i64>| value.and_then(|v| u64::try_from(v).ok()).unwrap_or(0);
    let mut statement = db.prepare(sql)?;
    let rows = statement.query_map(filter_params!(query), |r| {
        let mut cumulative = Vec::with_capacity(BUCKETS.len());
        for index in 0..BUCKETS.len() {
            cumulative.push(count(r.get(10 + index)?));
        }
        Ok(Totals {
            key: (r.get(0)?, r.get(1)?, r.get(2)?),
            counts: [
                count(r.get(3)?),
                count(r.get(4)?),
                count(r.get(5)?),
                count(r.get(6)?),
            ],
            sum: r.get(7)?,
            max: r.get(8)?,
            min: r.get(9)?,
            cumulative,
        })
    })?;
    let mut totals = Vec::new();
    for row in rows {
        let Some(row) = query_step(row, coverage)? else {
            return Ok(None);
        };
        totals.push(row);
    }
    Ok(Some(totals))
}

/// Adds the newest evidence IDs, as a newest-first record scan would.
fn segment_evidence(
    db: &Connection,
    sql: &str,
    query: &Query,
    needed: &[String],
    groups: &mut BTreeMap<String, Series>,
    coverage: &mut Coverage,
) -> Result<bool> {
    let mut statement = db.prepare(sql)?;
    let needed = serde_json::to_string(needed)?;
    let rows = statement.query_map(
        params![
            query.from_ms,
            query.to_ms,
            query.session,
            query.machine,
            query.environment,
            query.trace_id,
            query.event,
            query.service,
            query.signal,
            query.min_severity,
            query.contains,
            query.id,
            needed
        ],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, bool>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
            ))
        },
    )?;
    for row in rows {
        let Some((service, signal, event, id, failure, n, f)) = query_step(row, coverage)? else {
            return Ok(false);
        };
        let target = series(groups, &service, &signal, &event);
        if n <= EVIDENCE as i64 && target.evidence_ids.len() < EVIDENCE {
            target.evidence_ids.push(id.clone());
        }
        if failure && f <= EVIDENCE as i64 && target.failure_evidence_ids.len() < EVIDENCE {
            target.failure_evidence_ids.push(id);
        }
    }
    Ok(true)
}

// Detail and global rows may reside in different segments, or the query
// may select only the detail row by ID. Match the actual export interval
// and resource identity, not merely its metric name.
type CumulativeKey = (String, String, String, String, Vec<u8>, Vec<u8>, Vec<u8>);
type CumulativePoint = opentelemetry_proto::tonic::metrics::v1::HistogramDataPoint;
type HistKey = (String, String, String, String, u64, u64);
#[derive(Default)]
struct Histograms {
    global: std::collections::HashSet<HistKey>,
    detail: BTreeMap<HistKey, Series>,
    cumulative: BTreeMap<CumulativeKey, Vec<CumulativePoint>>,
    cumulative_points: usize,
    cumulative_bytes: usize,
    from_ns: u64,
}
impl Histograms {
    fn finish(self, groups: &mut BTreeMap<String, Series>, coverage: &mut Coverage) {
        for ((service, event, _, unit, _, _, _), mut points) in self.cumulative {
            let scale = if unit == "s" { 1000.0 } else { 1.0 };
            let target = series(groups, &service, "metrics", &event);
            points.sort_unstable_by_key(|p| (p.time_unix_nano, p.count));
            let mut epoch: Option<CumulativePoint> = None;
            let mut baseline = None;
            for point in points {
                if let Some(previous) = &epoch {
                    if point.time_unix_nano == previous.time_unix_nano {
                        if point != *previous {
                            coverage_issue(coverage, "cumulative_histogram_conflicting_point");
                        }
                        continue;
                    }
                    let declared_reset = point.start_time_unix_nano
                        != previous.start_time_unix_nano
                        || point.count < previous.count;
                    if !declared_reset && point.explicit_bounds != previous.explicit_bounds {
                        coverage_issue(coverage, "cumulative_histogram_bounds_changed");
                        continue;
                    }
                    let reset = declared_reset
                        || point
                            .bucket_counts
                            .iter()
                            .zip(&previous.bucket_counts)
                            .any(|(a, b)| a < b);
                    if reset {
                        finish_epoch(target, epoch.take().unwrap(), baseline.take(), scale);
                    }
                } else if point.start_time_unix_nano < self.from_ns {
                    // The first retained point is a baseline, not evidence
                    // of activity before it. Only subsequent differences
                    // belong to this partly observed requested range.
                    coverage_issue(coverage, "cumulative_histogram_baseline_before_window");
                    baseline = Some(point.clone());
                }
                // Per-series differences telescope to the terminal epoch
                // point minus its baseline. A reset starts a new epoch.
                epoch = Some(point);
            }
            if let Some(point) = epoch {
                finish_epoch(target, point, baseline, scale);
            }
        }
        for ((service, event, namespace, instance, start, end), detail) in self.detail {
            if self.global.contains(&(
                service.clone(),
                event.clone(),
                namespace,
                instance,
                start,
                end,
            )) {
                continue;
            }
            let target = series(groups, &service, "metrics", &event);
            target.add_extrema(
                detail.duration_count,
                detail.duration_min_ms,
                detail.duration_max_ms,
                detail.duration_max_upper_bound_ms,
            );
            target.duration_count += detail.duration_count;
            target.duration_sum_ms += detail.duration_sum_ms;
            for (a, b) in target
                .duration_buckets
                .iter_mut()
                .zip(detail.duration_buckets)
            {
                *a += b;
            }
            let issue = "sqlite_detail_without_global".to_owned();
            if !coverage.issues.contains(&issue) {
                coverage.issues.push(issue);
            }
        }
    }
}

fn finish_epoch(
    target: &mut Series,
    mut point: CumulativePoint,
    baseline: Option<CumulativePoint>,
    scale: f64,
) {
    if let Some(base) = baseline {
        point.count = point.count.saturating_sub(base.count);
        for (a, b) in point.bucket_counts.iter_mut().zip(base.bucket_counts) {
            *a = a.saturating_sub(b);
        }
        point.sum = point.sum.zip(base.sum).map(|(a, b)| a - b);
        // Cumulative extrema cannot be subtracted.
        point.min = None;
        point.max = None;
    }
    add_histogram(target, point, scale);
}
fn add_histogram(
    target: &mut Series,
    point: opentelemetry_proto::tonic::metrics::v1::HistogramDataPoint,
    scale: f64,
) {
    let exact_max = point.max.map(|m| m * scale).filter(|m| m.is_finite());
    let min = point.min.map(|m| m * scale).filter(|m| m.is_finite());
    let mut finite_max = None::<f64>;
    let mut overflow = false;
    for (i, n) in point
        .bucket_counts
        .iter()
        .enumerate()
        .filter(|(_, n)| **n > 0)
    {
        let upper = point
            .explicit_bounds
            .get(i)
            .map(|v| v * scale)
            .unwrap_or(f64::INFINITY);
        let bucket = BUCKETS
            .iter()
            .position(|b| upper <= *b)
            .unwrap_or(BUCKETS.len());
        target.duration_buckets[bucket] += n;
        if upper.is_finite() {
            finite_max = Some(finite_max.map_or(upper, |v| v.max(upper)));
        } else {
            overflow = true;
        }
    }
    let bound = exact_max.or(if overflow { None } else { finite_max });
    target.add_extrema(point.count, min, exact_max, bound);
    target.duration_count += point.count;
    target.duration_sum_ms += point.sum.unwrap_or_default() * scale;
}

fn coverage_issue(coverage: &mut Coverage, issue: &str) {
    if !coverage.issues.iter().any(|v| v == issue) {
        coverage.issues.push(issue.into());
    }
}
fn attribute_identity(attrs: &[opentelemetry_proto::tonic::common::v1::KeyValue]) -> Vec<u8> {
    use prost::Message as _;
    let mut keys: Vec<_> = attrs.iter().map(|attr| attr.encode_to_vec()).collect();
    keys.sort_unstable();
    let mut bytes = Vec::new();
    for key in keys {
        bytes.extend((key.len() as u64).to_le_bytes());
        bytes.extend(key);
    }
    bytes
}
// Histogram rows retain their original protobuf. Read only metric rows, not
// the much larger log population, and honor the same segment query deadline.
fn segment_histograms(
    db: &Connection,
    query: &Query,
    groups: &mut BTreeMap<String, Series>,
    coverage: &mut Coverage,
    histograms: &mut Histograms,
) -> Result<bool> {
    use super::super::data::attr;
    use opentelemetry_proto::tonic::{
        collector::metrics::v1::ExportMetricsServiceRequest, metrics::v1::metric::Data,
    };
    use prost::Message as _;
    let sql =
        format!("SELECT service,event,protobuf FROM entries WHERE {FILTER} AND signal='metrics'");
    let mut stmt = db.prepare(&sql)?;
    let rows = stmt.query_map(filter_params!(query), |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, Vec<u8>>(2)?,
        ))
    })?;
    for row in rows {
        let Some((service, event, bytes)) = query_step(row, coverage)? else {
            return Ok(false);
        };
        let request = ExportMetricsServiceRequest::decode(bytes.as_slice())?;
        for resource in request.resource_metrics {
            let instance = resource
                .resource
                .as_ref()
                .map(|r| attr(&r.attributes, "service.instance.id"))
                .unwrap_or_default();
            let resource_key = resource
                .resource
                .as_ref()
                .map(|r| attribute_identity(&r.attributes))
                .unwrap_or_default();
            for scope in resource.scope_metrics {
                let scope_key = scope
                    .scope
                    .as_ref()
                    .map(|s| {
                        let mut copy = s.clone();
                        copy.attributes.sort_by(|a, b| a.key.cmp(&b.key));
                        copy.encode_to_vec()
                    })
                    .unwrap_or_default();
                for metric in scope.metrics {
                    let Some(Data::Histogram(hist)) = metric.data else {
                        continue;
                    };
                    let scale = match metric.unit.as_str() {
                        "s" => 1000.0,
                        "ms" => 1.0,
                        _ => continue,
                    };
                    for point in hist.data_points {
                        match hist.aggregation_temporality {
                            2 => {
                                if point.bucket_counts.len() != point.explicit_bounds.len() + 1
                                    || point
                                        .bucket_counts
                                        .iter()
                                        .try_fold(0u64, |a, b| a.checked_add(*b))
                                        != Some(point.count)
                                {
                                    coverage_issue(
                                        coverage,
                                        "cumulative_histogram_invalid_buckets",
                                    );
                                    continue;
                                }
                                if point.count > 0 && point.sum.is_none() {
                                    coverage_issue(
                                        coverage,
                                        "cumulative_histogram_sum_unavailable",
                                    );
                                }
                                let bytes =
                                    point.encoded_len() + resource_key.len() + scope_key.len();
                                if histograms.cumulative_points >= 100_000
                                    || histograms.cumulative_bytes.saturating_add(bytes)
                                        > 16 * 1024 * 1024
                                {
                                    coverage_issue(coverage, "cumulative_histogram_point_limit");
                                    coverage.truncated = true;
                                    continue;
                                }
                                let key = (
                                    service.clone(),
                                    event.clone(),
                                    metric.name.clone(),
                                    metric.unit.clone(),
                                    resource_key.clone(),
                                    scope_key.clone(),
                                    attribute_identity(&point.attributes),
                                );
                                histograms.cumulative.entry(key).or_default().push(point);
                                histograms.cumulative_points += 1;
                                histograms.cumulative_bytes += bytes;
                                continue;
                            }
                            1 => {}
                            _ => {
                                coverage_issue(coverage, "histogram_temporality_unsupported");
                                continue;
                            }
                        }
                        let key = (
                            service.clone(),
                            event.clone(),
                            attr(&point.attributes, "db.namespace"),
                            instance.clone(),
                            point.start_time_unix_nano,
                            point.time_unix_nano,
                        );
                        let detail = !attr(&point.attributes, "sqlite.fingerprint").is_empty();
                        let target = if detail {
                            histograms.detail.entry(key).or_insert_with(|| Series {
                                duration_buckets: vec![0; BUCKETS.len() + 1],
                                ..Default::default()
                            })
                        } else {
                            if event.starts_with("sqlite.lock.") {
                                histograms.global.insert(key);
                            }
                            series(groups, &service, "metrics", &event)
                        };
                        add_histogram(target, point, scale);
                    }
                }
            }
        }
    }
    Ok(true)
}
