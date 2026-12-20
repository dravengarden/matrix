//! Local evidence only. No tracing capture or metrics egress.
use super::{
    capture::{submit_local_event, submit_local_metric},
    data::{now_ms, text},
};
use opentelemetry_proto::tonic::{
    common::v1::KeyValue,
    metrics::v1::{
        Gauge, Histogram, HistogramDataPoint, Metric, NumberDataPoint, Sum, metric::Data,
        number_data_point::Value,
    },
};
use sqlite_observe::{BUCKETS, Distribution, Row, Snapshot};
use std::collections::HashMap;
use std::time::Duration;
mod execution;
mod overview;
pub(crate) mod perf;
mod pool_windows;
use execution::ExecutionMarker;
#[cfg(test)]
use overview::aggregate_overview;
pub(crate) use overview::overview;
#[cfg(test)]
use pool_windows::PoolWindows;

fn attrs(namespace: &str) -> Vec<KeyValue> {
    vec![
        text("db.system.name", "sqlite"),
        text("db.namespace", namespace),
    ]
}

fn histogram(name: &str, d: &Distribution, attrs: Vec<KeyValue>, start: u64, end: u64) {
    if d.count() == 0 {
        return;
    }
    // Merge empty finite buckets into the next nonempty bucket. OTLP
    // permits arbitrary explicit boundaries; occupied upper bounds and
    // the +Inf bucket are unchanged, with considerably less stored data.
    let mut bounds = Vec::new();
    let mut counts = Vec::new();
    for (i, count) in d.buckets.iter().take(BUCKETS - 1).enumerate() {
        if *count > 0 {
            bounds.push(((1u64 << (i + 1)) - 1) as f64 / 1e9);
            counts.push(*count);
        }
    }
    counts.push(d.buckets.get(BUCKETS - 1).copied().unwrap_or_default());
    submit_local_metric(Metric {
        name: name.into(),
        unit: "s".into(),
        data: Some(Data::Histogram(Histogram {
            aggregation_temporality: 1,
            data_points: vec![HistogramDataPoint {
                attributes: attrs,
                start_time_unix_nano: start,
                time_unix_nano: end,
                count: d.count(),
                sum: Some(d.sum_ns as f64 / 1e9),
                bucket_counts: counts,
                explicit_bounds: bounds,
                ..Default::default()
            }],
        })),
        ..Default::default()
    });
}
fn number(
    name: &str,
    unit: &str,
    value: u64,
    attrs: Vec<KeyValue>,
    start: u64,
    end: u64,
    sum: bool,
) {
    if sum && value == 0 {
        return;
    }
    let point = NumberDataPoint {
        attributes: attrs,
        start_time_unix_nano: start,
        time_unix_nano: end,
        value: Some(Value::AsInt(value.min(i64::MAX as u64) as i64)),
        ..Default::default()
    };
    let data = if sum {
        Data::Sum(Sum {
            data_points: vec![point],
            aggregation_temporality: 1,
            is_monotonic: true,
        })
    } else {
        Data::Gauge(Gauge {
            data_points: vec![point],
        })
    };
    submit_local_metric(Metric {
        name: name.into(),
        unit: unit.into(),
        data: Some(data),
        ..Default::default()
    });
}
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Caps {
    day: i64,
    minute: i64,
    minute_outliers: usize,
    outliers: usize,
    fingerprints: usize,
    #[serde(skip)]
    path: Option<std::path::PathBuf>,
}
impl Caps {
    fn load(path: std::path::PathBuf) -> Self {
        let mut caps = match path.try_exists() {
            Ok(false) => Self::default(),
            _ => super::storage::private_read(&path, 4096)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                // Uncertain reservations must never reopen today's allowance.
                .unwrap_or_else(|| Self {
                    day: now_ms().div_euclid(86_400_000),
                    outliers: 500,
                    fingerprints: 1500,
                    ..Default::default()
                }),
        };
        caps.path = Some(path);
        caps
    }
    fn advance(&mut self, now: i64) {
        let day = now.div_euclid(86_400_000);
        if day > self.day {
            self.day = day;
            self.outliers = 0;
            self.fingerprints = 0;
        }
        let minute = now.div_euclid(60_000);
        if minute > self.minute {
            self.minute = minute;
            self.minute_outliers = 0;
        }
    }
    fn reserve(&mut self, wanted: usize, outlier: bool) -> usize {
        if wanted == 0 {
            return 0;
        }
        let path = self.path.clone();
        // Serialize reload + reservation + atomic replacement, including across
        // controller processes. Refuse admission on lock/storage uncertainty.
        let _lock = if let Some(path) = &path {
            use std::os::unix::fs::OpenOptionsExt;
            let lock_path = path.with_extension("lock");
            let Ok(lock) = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW)
                .open(lock_path)
            else {
                return 0;
            };
            if super::storage::private(&path.with_extension("lock"), false).is_err()
                || fs2::FileExt::try_lock_exclusive(&lock).is_err()
            {
                return 0;
            }
            let mut fresh = Self::load(path.clone());
            fresh.advance(self.minute.saturating_mul(60_000));
            *self = fresh;
            Some(lock)
        } else {
            None
        };
        let count = if outlier {
            let n = wanted
                .min(30usize.saturating_sub(self.minute_outliers))
                .min(500usize.saturating_sub(self.outliers));
            self.minute_outliers += n;
            self.outliers += n;
            n
        } else {
            let n = wanted.min(1500usize.saturating_sub(self.fingerprints));
            self.fingerprints += n;
            n
        };
        if count > 0
            && path
                .as_ref()
                .is_none_or(|p| super::storage::atomic_json(p, self).is_ok())
        {
            count
        } else {
            0
        }
    }
    fn reserve_outliers(&mut self, wanted: usize) -> usize {
        self.reserve(wanted, true)
    }
    fn reserve_fingerprints(&mut self, wanted: usize) -> usize {
        self.reserve(wanted, false)
    }
}
#[derive(Default)]
struct Interval {
    read_reservations: bool,
    rows: HashMap<(u64, String), Row>,
    peak_hold: Option<sqlite_observe::Outlier>,
    dropped: u64,
    drains: u64,
    unobserved: u64,
    sample: sqlite_observe::PoolSample,
    artifact_timing: Option<sqlite_observe::ArtifactTiming>,
}
impl Interval {
    fn add(&mut self, mut snap: Snapshot, caps: &mut Caps) {
        // Individual details can be exhausted early in a busy UTC day.
        // Keep the largest completed hold we actually observed across the
        // interval, *before* detail admission. The used gauge already has
        // one bounded observation row per interval.
        if let Some(peak) = snap
            .outliers
            .iter()
            .filter(|o| o.hold_ms > 500.0)
            .max_by(|a, b| a.hold_ms.total_cmp(&b.hold_ms))
            && self
                .peak_hold
                .as_ref()
                .is_none_or(|old| peak.hold_ms > old.hold_ms)
        {
            self.peak_hold = Some(peak.clone());
        }
        self.read_reservations |= snap.read_reservations;
        self.dropped += snap.dropped;
        self.drains += 1;
        self.unobserved += snap.unobserved;
        for row in snap.rows.drain(..) {
            let mut key = (row.fingerprint, row.origin.clone());
            if self.rows.len() >= 4096 && !self.rows.contains_key(&key) {
                key = (0, String::new());
            }
            let target = self.rows.entry(key.clone()).or_insert_with(|| Row {
                fingerprint: key.0,
                summary: if key.0 == 0 {
                    "other".into()
                } else {
                    row.summary.clone()
                },
                origin: key.1,
                ..Default::default()
            });
            target.wait.merge(&row.wait);
            target.hold.merge(&row.hold);
            target.exec.merge(&row.exec);
            target.timed_out += row.timed_out;
            target.interesting |= row.interesting;
        }
        let saturated = self.sample.saturated + snap.sample.saturated;
        let max_used = self.sample.max_used.max(snap.sample.max_used);
        let observed_seconds = self.sample.observed_seconds + snap.sample.observed_seconds;
        let sampled_seconds = self.sample.sampled_seconds + snap.sample.sampled_seconds;
        let max_sampler_lag_ns = self
            .sample
            .max_sampler_lag_ns
            .max(snap.sample.max_sampler_lag_ns);
        let max_runtime_queue_depth = self
            .sample
            .max_runtime_queue_depth
            .max(snap.sample.max_runtime_queue_depth);
        let max_reader_return_ns = self
            .sample
            .max_reader_return_ns
            .max(snap.sample.max_reader_return_ns);
        let runtime_timing = if self.drains == 1 {
            snap.sample.runtime_timing
        } else {
            self.sample
                .runtime_timing
                .zip(snap.sample.runtime_timing)
                .and_then(|(before, after)| before.spanning(after))
        };
        if let Some(timing) = snap.artifact_timing {
            self.artifact_timing
                .get_or_insert_with(Default::default)
                .merge(timing);
        }
        self.sample = snap.sample;
        self.sample.runtime_timing = runtime_timing;
        self.sample.sampled_seconds = sampled_seconds;
        self.sample.observed_seconds = observed_seconds;
        self.sample.saturated = saturated;
        self.sample.max_used = max_used;
        self.sample.max_sampler_lag_ns = max_sampler_lag_ns;
        self.sample.max_runtime_queue_depth = max_runtime_queue_depth;
        self.sample.max_reader_return_ns = max_reader_return_ns;
        let admitted = caps.reserve_outliers(snap.outliers.len());
        self.dropped += (snap.outliers.len() - admitted) as u64;
        for outlier in snap.outliers.into_iter().take(admitted) {
            let mut attributes = attrs(&snap.namespace);
            if let Ok(serde_json::Value::Object(fields)) = serde_json::to_value(outlier) {
                attributes.extend(fields.into_iter().filter_map(|(k, v)| {
                    let key = format!("sqlite.{k}");
                    // Fingerprints are opaque u64s, not lossy floating point
                    // numbers. Durations and counts stay numeric in OTLP.
                    if k.ends_with("fingerprint") {
                        v.as_u64().map(|n| text(&key, &format!("{n:016x}")))
                    } else {
                        super::data::scalar(&key, &v)
                    }
                }));
            }
            submit_local_event(
                signal_codes::SignalCode::SqliteLockOutlier.as_str(),
                attributes,
            );
        }
    }
    fn export_distributions(&mut self, namespace: &str, caps: &mut Caps, start: u64, end: u64) {
        let mut wait = Distribution::default();
        let mut hold = Distribution::default();
        let mut exec = Distribution::default();
        let mut timed_out = 0;
        for row in self.rows.values() {
            wait.merge(&row.wait);
            hold.merge(&row.hold);
            exec.merge(&row.exec);
            timed_out += row.timed_out;
        }
        for (name, d) in [
            ("sqlite.lock.wait.duration", &wait),
            ("sqlite.lock.hold.duration", &hold),
            ("db.client.operation.duration", &exec),
        ] {
            histogram(name, d, attrs(namespace), start, end);
        }
        let mut a = attrs(namespace);
        a.push(text("sqlite.error", "busy_timeout"));
        number(
            "sqlite.busy.errors",
            "{error}",
            timed_out,
            a,
            start,
            end,
            true,
        );
        let mut rows: Vec<_> = std::mem::take(&mut self.rows)
            .into_values()
            .filter(|r| r.timed_out > 0 || r.interesting)
            .collect();
        rows.sort_unstable_by_key(|r| {
            std::cmp::Reverse(r.wait.sum_ns.saturating_add(r.hold.sum_ns))
        });
        rows.truncate(5);
        let wanted = rows
            .iter()
            .map(|r| usize::from(r.wait.count() > 0) + usize::from(r.hold.count() > 0))
            .sum();
        let mut admitted = caps.reserve_fingerprints(wanted);
        self.dropped += (wanted - admitted) as u64;
        for row in rows {
            let mut a = attrs(namespace);
            a.extend([
                text("db.query.summary", &row.summary),
                text("sqlite.fingerprint", &format!("{:016x}", row.fingerprint)),
                text("sqlite.origin", &row.origin),
            ]);
            for (name, d) in [
                ("sqlite.lock.wait.duration", &row.wait),
                ("sqlite.lock.hold.duration", &row.hold),
            ] {
                if d.count() > 0 && admitted > 0 {
                    admitted -= 1;
                    histogram(name, d, a.clone(), start, end);
                }
            }
        }
        number(
            "sqlite.outlier.dropped",
            "{event}",
            self.dropped,
            attrs(namespace),
            start,
            end,
            true,
        );
        number(
            "sqlite.connection.unobserved",
            "{connection}",
            self.unobserved,
            attrs(namespace),
            start,
            end,
            true,
        );
    }

    fn execution_marker(&self, drains: [u64; 2], span_ns: u64) -> Option<ExecutionMarker> {
        self.read_reservations.then(|| {
            let runtime = if marker_is_complete(self.drains, self.unobserved, &self.sample, span_ns)
            {
                self.sample
                    .runtime_timing
                    .and_then(sqlite_observe::RuntimeTiming::delta)
                    .filter(|delta| delta.3 <= span_ns)
            } else {
                None
            };
            ExecutionMarker(self.artifact_timing, drains, runtime)
        })
    }

    fn export_pool(
        &self,
        namespace: &str,
        start: u64,
        end: u64,
        execution: Option<ExecutionMarker>,
    ) {
        for (state, value) in [("used", self.sample.used), ("idle", self.sample.idle)] {
            let mut a = attrs(namespace);
            a.extend([
                text("db.client.connection.state", state),
                text("db.client.connection.pool.name", namespace),
            ]);
            if state == "used" {
                if self.read_reservations {
                    a.push(text("sqlite.observation.read_reservations", "true"));
                }
                a.extend(observation_attributes(
                    self.drains,
                    self.unobserved,
                    &self.sample,
                    end.saturating_sub(start),
                    self.peak_hold.as_ref(),
                ));
                if let Some(execution) = execution
                    && let Ok(encoded) = serde_json::to_string(&execution)
                {
                    a.push(text(execution::ATTRIBUTE, &encoded));
                }
            }
            number(
                "db.client.connection.count",
                "{connection}",
                value,
                a,
                start,
                end,
                false,
            );
        }
        number(
            "db.client.connection.saturated",
            "s",
            self.sample.saturated,
            attrs(namespace),
            start,
            end,
            true,
        );
        number(
            "db.client.connection.max_used",
            "{connection}",
            self.sample.max_used,
            attrs(namespace),
            start,
            end,
            false,
        );
        for (name, unit, v) in [
            ("sqlite.db.size", "By", self.sample.db_bytes),
            ("sqlite.wal.size", "By", self.sample.wal_bytes),
            ("sqlite.freelist.pages", "{page}", self.sample.freelist),
        ] {
            if let Some(v) = v {
                number(name, unit, v, attrs(namespace), start, end, false);
            }
        }
    }
}

#[cfg(test)]
impl Interval {
    fn export(mut self, namespace: &str, caps: &mut Caps, start: u64, end: u64) {
        self.export_distributions(namespace, caps, start, end);
        self.export_pool(
            namespace,
            start,
            end,
            self.execution_marker([0, 0], end.saturating_sub(start)),
        );
    }
}

fn marker_is_complete(
    drains: u64,
    unobserved: u64,
    sample: &sqlite_observe::PoolSample,
    span_ns: u64,
) -> bool {
    drains == 5
        && unobserved == 0
        && (295..=305).contains(&sample.sampled_seconds)
        && sample.observed_seconds == sample.sampled_seconds
        && (295_000_000_000..=305_000_000_000).contains(&span_ns)
}

/// The used gauge doubles as a periodic observation marker. Do not claim
/// a complete interval when a pool started mid-window or missed samples.
fn observation_attributes(
    drains: u64,
    unobserved: u64,
    sample: &sqlite_observe::PoolSample,
    span_ns: u64,
    peak: Option<&sqlite_observe::Outlier>,
) -> Vec<KeyValue> {
    let observed = marker_is_complete(drains, unobserved, sample, span_ns);
    let mut attributes = vec![text(
        "sqlite.observation.complete",
        if observed { "true" } else { "false" },
    )];
    for (key, seconds) in [
        ("sqlite.observation.sampled_seconds", sample.sampled_seconds),
        (
            "sqlite.observation.observed_seconds",
            sample.observed_seconds,
        ),
    ] {
        attributes.extend(super::data::scalar(key, &serde_json::json!(seconds)));
    }
    // Bounded phase observations on the existing marker, absent from
    // historical intervals and intervals without the measured endpoint.
    for (key, value) in [
        (
            "sqlite.observation.max_sampler_lag_ns",
            sample.max_sampler_lag_ns,
        ),
        (
            "sqlite.observation.max_runtime_queue_depth",
            sample.max_runtime_queue_depth,
        ),
        (
            "sqlite.observation.max_reader_return_ns",
            sample.max_reader_return_ns,
        ),
    ] {
        if let Some(n) = value {
            attributes.extend(super::data::scalar(key, &serde_json::json!(n)));
        }
    }
    if let Some(peak) = peak {
        attributes.extend(peak_hold_attributes(peak));
    }
    attributes
}

/// Only the completed holder's own identity and numeric timing breakdown.
/// A busy autocommit statement may also have a hold duration, but its
/// holder_* fields identify the *previous* writer it waited on.
const PEAK_HOLD_PREFIX: &str = "sqlite.peak_hold.";
const PEAK_HOLD_FIELDS: &[&str] = &[
    "origin",
    "fingerprint",
    "summary",
    "hold_ms",
    "sql_exec_ms",
    "idle_ms",
    "action_ms",
    "stmt_count",
];

const PEAK_GAP_FIELDS: &[&str] = &[
    "action_setup_ms",
    "longest_idle_gap_ms",
    "gap_from_fingerprint",
    "gap_to_fingerprint",
    "gap_from_site",
    "gap_to_site",
    "gap_next_dispatch_ms",
    "gap_previous_return_ms",
    "gap_ended_at_ms",
];

fn peak_hold_attributes(peak: &sqlite_observe::Outlier) -> Vec<KeyValue> {
    use serde_json::json;
    let base = [
        json!(peak.origin),
        json!(format!("{:016x}", peak.fingerprint)),
        json!(peak.summary),
        json!(peak.hold_ms),
        json!(peak.sql_exec_ms),
        json!(peak.idle_ms),
        json!(peak.action_ms),
        json!(peak.stmt_count),
    ];
    let gap = [
        json!(peak.action_setup_ms),
        json!(peak.longest_idle_gap_ms),
        json!(peak.gap_from_fingerprint.map(|hash| format!("{hash:016x}"))),
        json!(peak.gap_to_fingerprint.map(|hash| format!("{hash:016x}"))),
        json!(peak.gap_from_site),
        json!(peak.gap_to_site),
        json!(peak.gap_next_dispatch_ms),
        json!(peak.gap_previous_return_ms),
        json!(peak.gap_ended_at_ms),
    ];
    base.iter()
        .zip(PEAK_HOLD_FIELDS)
        .chain(gap.iter().zip(PEAK_GAP_FIELDS))
        .filter_map(|(value, name)| {
            super::data::scalar(&format!("{PEAK_HOLD_PREFIX}{name}"), value)
        })
        .collect()
}

/// Highest retained interval exemplars, not a proof of the true maximum
/// (rings, observation intervals or the evidence store may have lost data).
/// The pool-marker query has lookahead for coverage; never use that
/// lookahead to attribute a holder outside the requested receipt window.
fn peak_holders(rows: &[super::data::Entry], from: i64, to: i64) -> Vec<serde_json::Value> {
    use serde_json::{Value, json};
    let mut ranked: Vec<_> = rows
        .iter()
        .filter(|row| (from..=to).contains(&row.observed_ms))
        .filter_map(|row| {
            let fields = &row.attributes;
            if fields.get("db.system.name")?.as_str()? != "sqlite"
                || fields.get("db.client.connection.state")?.as_str()? != "used"
                || pool_windows::is_reserved(fields.get("db.namespace")?.as_str()?)
            {
                return None;
            }
            let hold_ms = fields
                .get("sqlite.peak_hold.hold_ms")?
                .as_f64()
                .filter(|ms| ms.is_finite() && *ms > 500.0)?;
            let mut evidence = serde_json::Map::new();
            for key in PEAK_HOLD_FIELDS {
                let field = fields.get(&format!("{PEAK_HOLD_PREFIX}{key}"))?;
                evidence.insert((*key).into(), field.clone());
            }
            // Historical rows predate gap attribution. Their base peak remains
            // useful, with unavailable phase endpoints omitted rather than zero.
            for key in PEAK_GAP_FIELDS {
                if let Some(field) = fields.get(&format!("{PEAK_HOLD_PREFIX}{key}")) {
                    evidence.insert((*key).into(), field.clone());
                }
            }
            evidence.insert("namespace".into(), fields.get("db.namespace")?.clone());
            evidence.insert("observed_ms".into(), json!(row.observed_ms));
            evidence.insert("interval_end_ms".into(), json!(row.timestamp_ms));
            Some((hold_ms, Value::Object(evidence)))
        })
        .collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    ranked.truncate(3);
    ranked.into_iter().map(|(_, value)| value).collect()
}

fn export_process_errors(errors: sqlite_observe::ProcessErrors, start: u64, end: u64) {
    for (kind, count) in [
        ("busy", errors.busy),
        ("busy_snapshot", errors.busy_snapshot),
    ] {
        number(
            "sqlite.busy.errors",
            "{error}",
            count,
            vec![
                text("db.system.name", "sqlite"),
                text("sqlite.scope", "process"),
                text("sqlite.error", kind),
            ],
            start,
            end,
            true,
        );
    }
    for (lane, count) in sqlite_observe::PoolLane::ALL
        .into_iter()
        .zip(errors.pool_timed_out)
    {
        number(
            "sqlite.pool.acquire.timeouts",
            "{error}",
            count,
            vec![
                text("db.system.name", "sqlite"),
                text("sqlite.scope", "process"),
                text("sqlite.pool.lane", lane.as_str()),
            ],
            start,
            end,
            true,
        );
    }
}
pub(super) async fn run(directory: std::path::PathBuf) {
    let mut tick = tokio::time::interval(Duration::from_secs(60));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tick.tick().await;
    // Keep the state in a single sequential job. The runtime owns the
    // timer, while file locks, durable cap reservations and exports all
    // run on the blocking pool, including the initial caps load.
    let mut drain = tokio::task::spawn_blocking(move || drain_job(directory))
        .await
        .expect("initialize SQLite metrics");
    loop {
        tick.tick().await;
        drain = tokio::task::spawn_blocking(move || {
            drain();
            drain
        })
        .await
        .expect("drain SQLite metrics");
    }
}

fn drain_job(directory: std::path::PathBuf) -> impl FnMut() + Send {
    let mut intervals: HashMap<String, Interval> = HashMap::new();
    let mut caps = Caps::load(directory.join("sqlite-observe-caps.json"));
    let mut start = now_ms() as u64 * 1_000_000;
    let mut minutes = 0u8;
    let mut errors = sqlite_observe::ProcessErrors::default();
    let mut drain_timing = [0_u64; 2];
    move || {
        let started = std::time::Instant::now();
        let at = now_ms();
        caps.advance(at);
        let delta = sqlite_observe::drain_process_errors();
        errors.busy += delta.busy;
        errors.busy_snapshot += delta.busy_snapshot;
        for (total, count) in errors.pool_timed_out.iter_mut().zip(delta.pool_timed_out) {
            *total += count;
        }
        for snap in sqlite_observe::drain() {
            intervals
                .entry(snap.namespace.clone())
                .or_default()
                .add(snap, &mut caps);
        }
        minutes += 1;
        let end = at as u64 * 1_000_000;
        if minutes == 5 {
            for (name, interval) in &mut intervals {
                interval.export_distributions(name, &mut caps, start, end);
            }
            export_process_errors(std::mem::take(&mut errors), start, end);
        }
        // Include caps reservation/fsync, observer drains and distribution
        // export. The marker carrying this measurement is emitted afterwards.
        drain_timing[0] += 1;
        drain_timing[1] = drain_timing[1].max(sqlite_observe::duration_ns(started.elapsed()));
        if minutes == 5 {
            for (name, interval) in intervals.drain() {
                interval.export_pool(
                    &name,
                    start,
                    end,
                    interval.execution_marker(drain_timing, end.saturating_sub(start)),
                );
            }
            drain_timing = [0; 2];
            minutes = 0;
            start = end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sqlite_observe_longest_interstatement_gap_identifies_actual_idle_boundary() {
        use sqlite_observe::{ActionTimer, ErrorScope, Observer, OriginLayer};
        use sqlx::{
            Connection, SqliteConnection,
            sqlite::{SqliteConnectOptions, SqliteJournalMode},
        };
        use tracing_subscriber::prelude::*;
        async fn execute(conn: &mut SqliteConnection, query: &'static str) {
            sqlx::query(query).execute(conn).await.unwrap();
        }
        let _subscriber =
            tracing::subscriber::set_default(tracing_subscriber::registry().with(OriginLayer));
        let dir = tempfile::tempdir().unwrap();
        let options = SqliteConnectOptions::new()
            .filename(dir.path().join("gap.sqlite"))
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal);
        let obs = Observer::new("gap".into());
        let mut conn = sqlx::SqliteConnection::connect_with(&options)
            .await
            .unwrap();
        obs.install(&mut conn).await;
        execute(&mut conn, "CREATE TABLE t(x INTEGER)").await;
        execute(&mut conn, "BEGIN IMMEDIATE").await;
        let previous_line = line!() + 1;
        let previous = ErrorScope::new();
        previous
            .run(sqlx::query("SELECT x FROM t").fetch_all(&mut conn))
            .await
            .unwrap();
        {
            let _action = ActionTimer::start(&mut conn).await;
            tokio::time::sleep(Duration::from_millis(650)).await;
        }
        let next_line = line!() + 1;
        let next = ErrorScope::new();
        next.run(sqlx::query("INSERT INTO t VALUES (1)").execute(&mut conn))
            .await
            .unwrap();
        execute(&mut conn, "COMMIT").await;
        let snap = obs.drain();
        let hold = snap
            .outliers
            .iter()
            .find(|outlier| outlier.kind == "hold")
            .unwrap();
        let exported = serde_json::to_value(hold).unwrap();
        let gap = exported["longest_idle_gap_ms"]
            .as_f64()
            .expect("retain actual interstatement gap, not only aggregate idle");
        assert!(gap >= 600.0 && gap <= hold.idle_ms);
        assert_eq!(
            exported["gap_from_fingerprint"].as_u64(),
            snap.rows
                .iter()
                .find(|row| row.summary.starts_with("SELECT"))
                .map(|row| row.fingerprint)
        );
        assert_eq!(
            exported["gap_to_fingerprint"].as_u64(),
            snap.rows
                .iter()
                .find(|row| row.summary.starts_with("INSERT"))
                .map(|row| row.fingerprint)
        );
        assert_eq!(
            exported["gap_from_site"],
            format!("{}:{previous_line}", file!())
        );
        assert_eq!(exported["gap_to_site"], format!("{}:{next_line}", file!()));
        let dispatch = exported["gap_next_dispatch_ms"].as_f64().unwrap();
        assert!((0.0..=gap).contains(&dispatch));
        let returned = exported["gap_previous_return_ms"].as_f64().unwrap();
        assert!(gap - returned - dispatch >= 600.0);
        let setup = exported["action_setup_ms"].as_f64().unwrap();
        assert!((0.0..=hold.idle_ms).contains(&setup));
        assert!(hold.action_ms >= 600.0);
        assert_eq!(hold.stmt_count, 4);

        let mut caps = Caps {
            outliers: 500,
            fingerprints: 1500,
            ..Default::default()
        };
        let mut interval = Interval::default();
        interval.add(snap, &mut caps);
        let entries = super::super::capture::collect_local_entries(|| {
            interval.export("gap", &mut caps, 0, 1)
        });
        assert!(!entries.iter().any(|e| e.event == "sqlite.lock.outlier"));
        let observed = entries[0].observed_ms;
        let peaks = peak_holders(&entries, observed - 1000, observed + 1000);
        assert_eq!(peaks.len(), 1);
        assert_eq!(peaks[0]["gap_from_site"], exported["gap_from_site"]);
        assert_eq!(peaks[0]["gap_to_site"], exported["gap_to_site"]);
        assert_eq!(
            peaks[0]["longest_idle_gap_ms"],
            exported["longest_idle_gap_ms"]
        );
    }

    #[tokio::test]
    async fn sqlite_observe_previous_return_phase_distinguishes_caller_work() {
        use sqlite_observe::{ErrorScope, Observer, OriginLayer};
        use sqlx::{
            Connection,
            sqlite::{SqliteConnectOptions, SqliteJournalMode},
        };
        use tracing_subscriber::prelude::*;
        let _subscriber =
            tracing::subscriber::set_default(tracing_subscriber::registry().with(OriginLayer));
        let dir = tempfile::tempdir().unwrap();
        let opts = SqliteConnectOptions::new()
            .filename(dir.path().join("handoff.sqlite"))
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal);
        let observer = Observer::new("handoff".into());
        let mut conn = sqlx::SqliteConnection::connect_with(&opts).await.unwrap();
        observer.install(&mut conn).await;
        sqlx::query("CREATE TABLE t(x INTEGER)")
            .execute(&mut conn)
            .await
            .unwrap();
        sqlx::query("BEGIN IMMEDIATE")
            .execute(&mut conn)
            .await
            .unwrap();
        // Controlled delay after SQLite PROFILE but before the observed
        // execution future returns. No claim that the fixture is a
        // production scheduler reproduction.
        let previous = ErrorScope::new();
        previous
            .run(async {
                let rows = sqlx::query("SELECT x FROM t").fetch_all(&mut conn).await?;
                tokio::time::sleep(Duration::from_millis(650)).await;
                Ok(rows)
            })
            .await
            .unwrap();
        let next = ErrorScope::new();
        next.run(sqlx::query("INSERT INTO t VALUES (1)").execute(&mut conn))
            .await
            .unwrap();
        sqlx::query("COMMIT").execute(&mut conn).await.unwrap();
        let snap = observer.drain();
        let hold = snap
            .outliers
            .iter()
            .find(|record| record.kind == "hold")
            .unwrap();
        let evidence = serde_json::to_value(hold).unwrap();
        let gap = evidence["longest_idle_gap_ms"].as_f64().unwrap();
        let returned = evidence["gap_previous_return_ms"]
            .as_f64()
            .expect("the prior observed query completion must be separated from caller work");
        let dispatch = evidence["gap_next_dispatch_ms"].as_f64().unwrap();
        assert!(returned >= 600.0 && returned + dispatch <= gap + 0.001);
        let end_ms = evidence["gap_ended_at_ms"]
            .as_i64()
            .expect("local monotonic-to-observation timestamp");
        assert!((now_ms() - 10_000..=now_ms() + 100).contains(&end_ms));
        // A single ErrorScope can wrap a multi-statement driver execution.
        // Its terminal return cannot be attributed to one constituent row.
        sqlx::query("BEGIN IMMEDIATE")
            .execute(&mut conn)
            .await
            .unwrap();
        let multi = ErrorScope::new();
        multi
            .run(async {
                sqlx::raw_sql("INSERT INTO t VALUES (2); INSERT INTO t VALUES (3)")
                    .execute(&mut conn)
                    .await?;
                tokio::time::sleep(Duration::from_millis(650)).await;
                Ok(())
            })
            .await
            .unwrap();
        ErrorScope::new()
            .run(sqlx::query("INSERT INTO t VALUES (4)").execute(&mut conn))
            .await
            .unwrap();
        sqlx::query("COMMIT").execute(&mut conn).await.unwrap();
        let snap = observer.drain();
        let hold = snap
            .outliers
            .iter()
            .find(|record| record.kind == "hold")
            .unwrap();
        assert!(hold.longest_idle_gap_ms.unwrap() >= 600.0);
        assert_eq!(hold.gap_previous_return_ms, None);
    }

    #[tokio::test]
    async fn sqlite_observe_peak_holder_survives_daily_detail_exhaustion() {
        use sqlx::{
            Connection,
            sqlite::{SqliteConnectOptions, SqliteJournalMode},
        };
        use tracing_subscriber::prelude::*;

        let _subscriber = tracing::subscriber::set_default(
            tracing_subscriber::registry().with(sqlite_observe::OriginLayer),
        );
        let dir = tempfile::tempdir().unwrap();
        let options = SqliteConnectOptions::new()
            .filename(dir.path().join("contention.sqlite"))
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .busy_timeout(Duration::from_secs(15));
        let observer = sqlite_observe::Observer::new("fixture".into());
        let mut holder = sqlx::SqliteConnection::connect_with(&options)
            .await
            .unwrap();
        let mut waiter = sqlx::SqliteConnection::connect_with(&options)
            .await
            .unwrap();
        observer.install(&mut holder).await;
        observer.install(&mut waiter).await;
        sqlx::query("CREATE TABLE t (x INTEGER)")
            .execute(&mut holder)
            .await
            .unwrap();
        observer.drain();
        sqlite_observe::query_origin(
            "fixture::long_holder",
            sqlx::query("BEGIN IMMEDIATE").execute(&mut holder),
        )
        .await
        .unwrap();
        let write = sqlx::query("INSERT INTO t VALUES (1)").execute(&mut waiter);
        let release = async {
            {
                let _action = sqlite_observe::ActionTimer::start(&mut holder).await;
                tokio::time::sleep(Duration::from_millis(1200)).await;
            }
            sqlx::query("COMMIT").execute(&mut holder).await.unwrap();
        };
        let (result, ()) = tokio::join!(write, release);
        result.unwrap();
        let snapshot = observer.drain();
        let expected = snapshot
            .outliers
            .iter()
            .find(|o| o.kind == "hold" && o.origin == "fixture::long_holder")
            .expect("the actual WAL write holder must be observed")
            .clone();
        assert!(expected.hold_ms >= 1000.0);
        assert!(expected.idle_ms >= 1000.0 && expected.action_ms >= 1000.0);

        // A full day's detail budget has already been consumed. Preserve the
        // holder evidence in the bounded interval summary, without reopening
        // either cap or pretending the individual outliers were retained.
        let mut caps = Caps {
            outliers: 500,
            fingerprints: 1500,
            ..Default::default()
        };
        let now = now_ms();
        let entries = super::super::capture::collect_local_entries(|| {
            let mut interval = Interval::default();
            interval.add(snapshot, &mut caps);
            interval.export("fixture", &mut caps, 0, now as u64 * 1_000_000);
        });
        assert!(!entries.iter().any(|e| e.event == "sqlite.lock.outlier"));
        assert_eq!(caps.outliers, 500);
        assert_eq!(caps.fingerprints, 1500);

        let store = super::super::SqliteStore::open(dir.path().join("logs"), true).unwrap();
        let observed_ms = entries.iter().map(|e| e.observed_ms).max().unwrap();
        store.append(&entries, observed_ms).unwrap();
        let result = overview(&store, now - 1_000, observed_ms + 1_000).unwrap();
        assert_eq!(result["complete"], false);
        assert_eq!(result["outliers"], 0);
        assert!(result["dropped"].as_f64().unwrap() > 0.0);
        let peak = &result["peak_holders"][0];
        assert_eq!(peak["origin"], expected.origin);
        assert_eq!(
            peak["fingerprint"],
            format!("{:016x}", expected.fingerprint)
        );
        assert_eq!(peak["hold_ms"], expected.hold_ms);
        assert_eq!(peak["idle_ms"], expected.idle_ms);
        assert_eq!(peak["action_ms"], expected.action_ms);
        assert_eq!(peak["sql_exec_ms"], expected.sql_exec_ms);
        assert_eq!(peak["stmt_count"], expected.stmt_count);
        // Observation-marker lookahead must not import future peak holds.
        let past = overview(&store, now - 10_000, now - 1).unwrap();
        assert_eq!(past["peak_holders"], serde_json::json!([]));
    }

    #[test]
    fn sqlite_observe_caps_survive_restart() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("caps.json");
        let mut caps = Caps::load(path.clone());
        caps.advance(60_000);
        assert_eq!(caps.reserve_outliers(64), 30);
        assert_eq!(caps.reserve_fingerprints(1500), 1500);
        let mut caps = Caps::load(path);
        caps.advance(60_000);
        assert_eq!(caps.reserve_outliers(1), 0);
        assert_eq!(caps.reserve_fingerprints(1), 0);
        caps.advance(120_000);
        assert_eq!(caps.reserve_outliers(1), 1);
    }

    #[test]
    fn sqlite_observe_overview_reports_incomplete_quiet_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let store = super::super::SqliteStore::open(dir.path().join("logs"), true).unwrap();
        let entries = super::super::capture::collect_local_entries(|| {
            number(
                "db.client.connection.count",
                "{connection}",
                1,
                attrs("matrix"),
                0,
                1,
                false,
            )
        });
        let now = entries[0].observed_ms;
        store.append(&entries, now).unwrap();
        let result = overview(&store, now - 1000, now + 1000).unwrap();
        assert_eq!(result["available"], true);
        assert_eq!(result["complete"], false);
        assert!(
            result["coverage_issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "requested_window_precedes_retained_evidence")
        );
    }
    #[test]
    fn sqlite_observe_overview_requires_contiguous_observed_intervals() {
        let dir = tempfile::tempdir().unwrap();
        let store = super::super::SqliteStore::open(dir.path().join("logs"), true).unwrap();
        let marker = |start: u64, end: u64, at: i64, complete: bool| {
            let mut a = attrs("matrix");
            a.push(text(
                "sqlite.observation.complete",
                if complete { "true" } else { "false" },
            ));
            let mut entries = super::super::capture::collect_local_entries(|| {
                number(
                    "db.client.connection.count",
                    "{connection}",
                    1,
                    a,
                    start * 1_000_000,
                    end * 1_000_000,
                    false,
                )
            });
            entries[0].observed_ms = at;
            store.append(&entries, at).unwrap();
        };
        marker(0, 1000, 1000, true);
        marker(1500, 2000, 2002, true);
        marker(1000, 1500, 1498, false);
        let result = overview(&store, 1000, 2000).unwrap();
        assert_eq!(result["available"], true);
        assert_eq!(result["complete"], false);
        assert_eq!(result["unobserved_ms"], 500);
        assert_eq!(result["missing_observation_intervals"], 1);
        assert!(
            result["coverage_issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "sqlite_observation_intervals_missing")
        );
        marker(1000, 1500, 1502, true);
        let result = overview(&store, 1000, 2000).unwrap();
        assert_eq!(result["unobserved_ms"], 0);
        assert_eq!(result["missing_observation_intervals"], 0);
        assert_eq!(result["complete"], true);
    }
    #[test]
    fn sqlite_observe_reserved_pool_markers_coverage_and_legacy_saturation() {
        let dir = tempfile::tempdir().unwrap();
        let store = super::super::SqliteStore::open(dir.path().join("logs"), true).unwrap();
        let interval =
            |name: &str, from: u64, to: u64, at: i64, reserves: bool, saturated: u64, used: u64| {
                let mut entries = super::super::capture::collect_local_entries(|| {
                    let mut marker = attrs(name);
                    marker.push(text("sqlite.observation.complete", "true"));
                    if reserves {
                        marker.push(text("sqlite.observation.read_reservations", "true"));
                        marker.extend(super::super::data::scalar(
                            "sqlite.observation.max_sampler_lag_ns",
                            &serde_json::json!(400_000_000),
                        ));
                        marker.extend(super::super::data::scalar(
                            "sqlite.observation.max_runtime_queue_depth",
                            &serde_json::json!(23),
                        ));
                    } else if pool_windows::is_reserved(name) {
                        marker.extend(super::super::data::scalar(
                            "sqlite.observation.max_reader_return_ns",
                            &serde_json::json!(2_000_000_000_u64),
                        ));
                    }
                    for key in [
                        "sqlite.observation.sampled_seconds",
                        "sqlite.observation.observed_seconds",
                    ] {
                        marker.extend(super::super::data::scalar(key, &serde_json::json!(60)));
                    }
                    let start = from * 1_000_000;
                    let end = to * 1_000_000;
                    number(
                        "db.client.connection.count",
                        "{connection}",
                        used,
                        marker,
                        start,
                        end,
                        false,
                    );
                    number(
                        "db.client.connection.saturated",
                        "s",
                        saturated,
                        attrs(name),
                        start,
                        end,
                        true,
                    );
                    number(
                        "db.client.connection.max_used",
                        "{connection}",
                        used,
                        attrs(name),
                        start,
                        end,
                        false,
                    );
                });
                for entry in &mut entries {
                    entry.observed_ms = at;
                }
                store.append(&entries, at).unwrap();
            };
        interval("matrix", 0, 1000, 1000, false, 0, 2);
        interval("matrix", 1000, 1500, 1499, false, 1, 3);
        interval("matrix", 1500, 2000, 1999, true, 2, 10);
        interval("matrix::control_read", 1500, 2000, 1999, false, 7, 1);
        let historical = overview(&store, 1000, 1500).unwrap();
        assert_eq!(historical["pools"].as_object().unwrap().len(), 1);
        assert_eq!(historical["complete"], true);
        assert!(historical["pools"]["matrix"]["max_sampler_lag_ms"].is_null());
        let mixed = overview(&store, 1000, 2000).unwrap();
        assert_eq!(mixed["saturation_seconds"].as_f64(), Some(3.0));
        assert_eq!(mixed["pools"]["matrix"]["max_used"], 10);
        assert_eq!(mixed["pools"]["matrix"]["complete"], true);
        assert_eq!(
            mixed["pools"]["matrix"]["max_sampler_lag_ms"].as_f64(),
            Some(400.0)
        );
        assert_eq!(mixed["pools"]["matrix"]["max_runtime_queue_depth"], 23);
        let control = &mixed["pools"]["matrix::control_read"];
        assert_eq!(control["complete"], true);
        assert_eq!(control["expected_from_ms"], 1500);
        assert_eq!(control["saturation_seconds"], 7);
        assert_eq!(control["max_used"], 1);
        assert_eq!(control["sampled_seconds"], 60);
        assert_eq!(control["observed_seconds"], 60);
        assert_eq!(control["max_reader_return_ms"].as_f64(), Some(2000.0));
        let content = &mixed["pools"]["matrix::content_read"];
        assert_eq!(content["expected_from_ms"], 1500);
        assert_eq!(content["unobserved_ms"], 500);
        assert_eq!(content["complete"], false);
        assert_eq!(mixed["complete"], false);
        interval("matrix::content_read", 1500, 2000, 2001, false, 0, 1);
        let complete = overview(&store, 1000, 2000).unwrap();
        assert_eq!(complete["missing_observation_intervals"], 0);
        assert_eq!(complete["complete"], true);
        // The coverage lookahead is not a counter receipt.
        assert!(complete["pools"]["matrix::content_read"]["sampled_seconds"].is_null());
        assert!(complete["pools"]["matrix::content_read"]["max_reader_return_ms"].is_null());
    }

    #[test]
    fn sqlite_observe_export_marker_requires_all_scheduled_samples() {
        for (drains, sampled, observed, span, unobserved, expected) in [
            (4, 300, 300, 300, 0, "false"),
            (5, 294, 294, 300, 0, "false"),
            (5, 299, 299, 300, 0, "true"),
            (5, 300, 299, 300, 0, "false"),
            (5, 301, 301, 300, 0, "true"),
            (5, 306, 306, 300, 0, "false"),
            (5, 300, 300, 294, 0, "false"),
            (5, 300, 300, 306, 0, "false"),
            (5, 300, 300, 300, 1, "false"),
        ] {
            let mut interval = Interval::default();
            let mut caps = Caps::default();
            for i in 0..drains {
                interval.add(
                    Snapshot {
                        sample: sqlite_observe::PoolSample {
                            sampled_seconds: sampled / drains + u64::from(i < sampled % drains),
                            observed_seconds: observed / drains + u64::from(i < observed % drains),
                            max_sampler_lag_ns: (i == 0).then_some(2_000_000),
                            max_runtime_queue_depth: (i == 0).then_some(17),
                            ..Default::default()
                        },
                        unobserved: if i == 0 { unobserved } else { 0 },
                        ..Default::default()
                    },
                    &mut caps,
                );
            }
            let entries = super::super::capture::collect_local_entries(|| {
                interval.export("matrix", &mut caps, 0, span * 1_000_000_000)
            });
            let marker = entries
                .iter()
                .find(|e| e.attributes.contains_key("sqlite.observation.complete"))
                .unwrap();
            assert_eq!(marker.attributes["sqlite.observation.complete"], expected);
            assert_eq!(
                marker.attributes["sqlite.observation.sampled_seconds"],
                sampled
            );
            assert_eq!(
                marker.attributes["sqlite.observation.observed_seconds"],
                observed
            );
            assert_eq!(
                marker.attributes["sqlite.observation.max_sampler_lag_ns"],
                2_000_000
            );
            assert_eq!(
                marker.attributes["sqlite.observation.max_runtime_queue_depth"],
                17
            );
        }
    }

    #[test]
    fn sqlite_observe_process_error_metrics_are_not_pool_attributed() {
        let entries = super::super::capture::collect_local_entries(|| {
            export_process_errors(
                sqlite_observe::ProcessErrors {
                    busy: 1,
                    busy_snapshot: 2,
                    ..Default::default()
                },
                0,
                1,
            )
        });
        assert_eq!(entries.len(), 2);
        for entry in entries {
            assert_eq!(entry.attributes["sqlite.scope"], "process");
            assert!(!entry.attributes.contains_key("db.namespace"));
        }
    }
    #[test]
    fn sqlite_observe_pool_timeouts_are_separate_and_lane_attributed() {
        let entries = super::super::capture::collect_local_entries(|| {
            export_process_errors(
                sqlite_observe::ProcessErrors {
                    busy: 3,
                    busy_snapshot: 4,
                    pool_timed_out: [1, 2, 3, 4],
                },
                0,
                1_000_000_000,
            )
        });
        let mut pools = PoolWindows::new(0, 1000);
        let (timeouts, busy): (Vec<_>, Vec<_>) = entries
            .into_iter()
            .partition(|entry| entry.event == "sqlite.pool.acquire.timeouts");
        assert_eq!(timeouts.len(), 4);
        assert_eq!(busy.len(), 2);
        assert_eq!(
            aggregate_overview("pool_timeouts", timeouts, &mut pools).unwrap(),
            serde_json::json!({
                "main":1.0, "control_read":2.0, "content_read":3.0, "unknown":4.0,
            })
        );
        assert_eq!(
            aggregate_overview("busy_errors", busy, &mut pools).unwrap(),
            serde_json::json!({"busy":3.0, "busy_snapshot":4.0})
        );
    }

    #[test]
    fn sqlite_observe_concurrent_caps_reserve_once() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("caps.json");
        let mut a = Caps::load(path.clone());
        let mut b = Caps::load(path);
        a.advance(60000);
        b.advance(60000);
        assert_eq!(a.reserve_outliers(30), 30);
        assert_eq!(b.reserve_outliers(30), 0);
        assert_eq!(b.reserve_fingerprints(1500), 1500);
        assert_eq!(a.reserve_fingerprints(1500), 0);
    }
    #[test]
    fn sqlite_observe_daily_caps() {
        use super::super::capture::collect_local_entries;
        for incident in [false, true] {
            let mut caps = Caps::default();
            let entries = collect_local_entries(|| {
                let namespaces = ["matrix", "matrix::control_read", "matrix::content_read"];
                let mut intervals: [Interval; 3] = std::array::from_fn(|_| Interval::default());
                for minute in 0..1440u64 {
                    caps.advance((minute * 60_000) as i64);
                    let distribution = Distribution {
                        buckets: {
                            let mut b = vec![0; BUCKETS];
                            b[26] = 1;
                            b
                        },
                        sum_ns: 80_000_000,
                        qualifying: u64::from(incident),
                    };
                    let rows: Vec<_> = (0..5)
                        .map(|i| Row {
                            fingerprint: i + 1,
                            summary: "UPDATE table SET value = ?".into(),
                            origin: "provider_accounts::renewals".into(),
                            wait: distribution.clone(),
                            hold: distribution.clone(),
                            exec: distribution.clone(),
                            interesting: incident,
                            timed_out: u64::from(incident),
                        })
                        .collect();
                    let outliers: Vec<_> = if incident {
                        (0..64)
                            .map(|_| sqlite_observe::Outlier {
                                kind: "hold",
                                connection: 1,
                                fingerprint: 123,
                                summary: "UPDATE table SET value = ?".into(),
                                origin: "provider_accounts::renewals".into(),
                                holder_connection: 2,
                                holder_fingerprint: 222,
                                holder_start_ns: 100,
                                holder_summary:
                                    "UPDATE provider_account_registries SET revision = revision"
                                        .into(),
                                holder_origin: "provider_accounts::renewals".into(),
                                hold_ms: 1000.0,
                                wait_ms: 0.0,
                                exec_ms: 1.0,
                                stmt_count: 3,
                                sql_exec_ms: 1.0,
                                idle_ms: 999.0,
                                action_ms: 0.0,
                                action_setup_ms: Some(5.0),
                                longest_idle_gap_ms: Some(900.0),
                                gap_from_fingerprint: Some(222),
                                gap_to_fingerprint: Some(444),
                                gap_from_site: Some("components/store/src/store/provider_accounts/logins/native_selection.rs:177".into()),
                                gap_to_site: Some("components/store/src/store/provider_accounts/logins/native_selection.rs:233".into()),
                                gap_next_dispatch_ms: Some(830.0),
                                gap_previous_return_ms: Some(30.0),
                                gap_ended_at_ms: Some(1796976000123),
                                last_fingerprint: 444,
                                busy_timeout: false,
                                error_code: None,
                            })
                            .collect()
                    } else {
                        vec![]
                    };
                    for (i, interval) in intervals.iter_mut().enumerate() {
                        let primary = i == 0;
                        let lane_rows = if primary {
                            rows.clone()
                        } else {
                            vec![Row {
                                fingerprint: 55,
                                summary: "SELECT committed row".into(),
                                exec: distribution.clone(),
                                ..Default::default()
                            }]
                        };
                        interval.add(
                            Snapshot {
                                namespace: namespaces[i].into(),
                                read_reservations: primary,
                                rows: lane_rows,
                                outliers: if primary { outliers.clone() } else { vec![] },
                                sample: sqlite_observe::PoolSample {
                                    used: if primary { 2 } else { 1 },
                                    idle: if primary { 8 } else { 0 },
                                    saturated: u64::from(incident),
                                    max_used: if primary { 2 } else { 1 },
                                    observed_seconds: 60,
                                    sampled_seconds: 60,
                                    db_bytes: primary.then_some(100000),
                                    wal_bytes: primary.then_some(10000),
                                    freelist: primary.then_some(2),
                                    max_sampler_lag_ns: primary.then_some(400_000_000),
                                    max_runtime_queue_depth: primary.then_some(23),
                                    max_reader_return_ns: (!primary).then_some(2_000_000_000),
                                    runtime_timing: None,
                                },
                                ..Default::default()
                            },
                            &mut caps,
                        );
                    }
                    if (minute + 1).is_multiple_of(5) {
                        export_process_errors(
                            sqlite_observe::ProcessErrors {
                                busy: u64::from(incident) * 5,
                                busy_snapshot: u64::from(incident) * 5,
                                pool_timed_out: [u64::from(incident) * 5; 4],
                            },
                            minute.saturating_sub(4) * 60_000_000_000,
                            (minute + 1) * 60_000_000_000,
                        );
                        for (index, (namespace, interval)) in
                            namespaces.iter().zip(&mut intervals).enumerate()
                        {
                            let mut interval = std::mem::take(interval);
                            let start = minute.saturating_sub(4) * 60_000_000_000;
                            let end = (minute + 1) * 60_000_000_000;
                            interval.export_distributions(namespace, &mut caps, start, end);
                            let execution = (index == 0).then_some(ExecutionMarker(
                                Some(sqlite_observe::ArtifactTiming(
                                    [sqlite_observe::ArtifactPhaseTiming(u64::MAX, u64::MAX, 7); 5],
                                )),
                                [5, u64::MAX],
                                Some(sqlite_observe::RuntimeDelta(
                                    16,
                                    u64::MAX,
                                    u64::MAX,
                                    299_000_000_000,
                                )),
                            ));
                            interval.export_pool(namespace, start, end, execution);
                        }
                    }
                }
            });
            // Measure actual protobufs and bodies stored in the evidence DB,
            // not an assumed per-row size. Append through the real store too.
            let bytes: usize = entries
                .iter()
                .map(|e| e.protobuf.len() + e.body.len())
                .sum();
            let root = tempfile::tempdir().unwrap();
            let dir = root.path().join("logs");
            let store = super::super::SqliteStore::open(dir.clone(), true).unwrap();
            for chunk in entries.chunks(256) {
                store.append(chunk, now_ms()).unwrap();
            }
            let mut physical = 0u64;
            let mut stored = 0usize;
            for file in std::fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap()) {
                if file.file_name().to_string_lossy().starts_with("otel-")
                    && file.path().extension().is_some_and(|e| e == "sqlite")
                {
                    physical += file.metadata().unwrap().len();
                    let db = rusqlite::Connection::open_with_flags(
                        file.path(),
                        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                    )
                    .unwrap();
                    stored += db
                        .query_row(
                            "SELECT coalesce(sum(length(protobuf)+length(body)),0) FROM entries",
                            [],
                            |r| r.get::<_, usize>(0),
                        )
                        .unwrap();
                }
            }
            assert_eq!(stored, bytes, "all serialized rows must be retained");
            eprintln!(
                "SQLite volume incident={incident}: {} rows, {bytes} serialized bytes, {physical} physical bytes",
                entries.len()
            );
            assert_eq!(caps.outliers, if incident { 500 } else { 0 });
            assert_eq!(caps.fingerprints, if incident { 1500 } else { 0 });
            assert!(
                bytes <= 6 * 1024 * 1024,
                "combined main + two reader pools exceed the 6 MiB/day bound"
            );
        }
    }
}
