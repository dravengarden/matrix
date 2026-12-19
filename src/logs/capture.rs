use super::data::{Entry, Level, now_ms, text};
use super::storage::{SqliteStore, atomic_json, private_read};
use anyhow::{Result, ensure};
use opentelemetry_proto::tonic::{
    common::v1::{AnyValue, InstrumentationScope, KeyValue, any_value},
    logs::v1::LogRecord,
    resource::v1::Resource,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};
use tracing::{
    Event, Subscriber,
    field::{Field, Visit},
};
use tracing_subscriber::{
    Layer, filter::EnvFilter, layer::SubscriberExt as _, util::SubscriberInitExt as _,
};

const MAX_PENDING_BYTES: usize = 8 * 1024 * 1024;
/// Target of high-volume per-call evidence: retained in the local store,
/// queryable with `cowboy logs`, and kept out of stderr (the journal), which
/// otherwise repeated every executor call of every session.
pub const EVIDENCE_ONLY: &str = "cowboy::evidence";
/// Writer health is rewritten (fsynced) at least this often, well within the
/// 30 s staleness bound; sooner only when losses or failures change.
const HEALTH_INTERVAL: Duration = Duration::from_secs(15);
/// How long an ordinary record may wait for others to share its transaction.
const BATCH_LINGER: Duration = Duration::from_millis(500);
/// Within the store's per-append bound.
const MAX_BATCH: usize = 128;
const MAX_BATCH_BYTES: usize = 1024 * 1024;
static CAPTURE: OnceLock<Arc<Capture>> = OnceLock::new();

/// Non-secret correlation supplied by the process owner, never environment
/// capabilities, prompts, command parameters or provider authentication.
#[derive(Clone, Default)]
pub struct Context {
    pub service: String,
    pub machine: String,
    pub session: String,
    pub environment: String,
    pub generation: String,
    #[cfg(test)]
    executable_path: Option<String>,
}
impl Context {
    pub fn new(service: &str) -> Self {
        Self {
            service: service.into(),
            ..Default::default()
        }
    }
    fn resource(&self, instance: &str) -> Resource {
        #[cfg(test)]
        let executable = self.executable_path.clone().unwrap_or_else(|| {
            std::env::current_exe()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        });
        #[cfg(not(test))]
        let executable = std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        Resource {
            attributes: vec![
                text("service.name", &self.service),
                text("service.version", env!("CARGO_PKG_VERSION")),
                text("service.instance.id", instance),
                text("host.id", &self.machine),
                text("cowboy.generation", &self.generation),
                text("process.executable.path", &executable),
            ],
            ..Default::default()
        }
    }
}

struct Pending {
    entry: Entry,
    bytes: usize,
}
struct Capture {
    normal: mpsc::SyncSender<Pending>,
    critical: mpsc::SyncSender<Pending>,
    context: parking_lot::RwLock<Context>,
    instance: String,
    pending: AtomicUsize,
    admitted: AtomicU64,
    dropped: AtomicU64,
    failures: AtomicU64,
    last_failure: parking_lot::Mutex<Option<String>>,
    written: AtomicU64,
    forward: AtomicBool,
    stopping: AtomicBool,
}
impl Capture {
    fn submit(&self, entry: Entry) {
        let bytes = entry.protobuf.len() + entry.body.len() + 2048;
        let important = entry.severity >= 13;
        let budget = if important {
            MAX_PENDING_BYTES
        } else {
            MAX_PENDING_BYTES - 1024 * 1024
        };
        let reserved = bytes <= super::data::MAX_RECORD_BYTES + 10240
            && !self.stopping.load(Ordering::Relaxed)
            && self
                .pending
                .try_update(Ordering::AcqRel, Ordering::Relaxed, |v| {
                    v.checked_add(bytes).filter(|n| *n <= budget)
                })
                .is_ok();
        if !reserved {
            self.drop_record();
            return;
        }
        let tx = if important {
            &self.critical
        } else {
            &self.normal
        };
        if tx.try_send(Pending { entry, bytes }).is_ok() {
            self.admitted.fetch_add(1, Ordering::Relaxed);
        } else {
            self.pending.fetch_sub(bytes, Ordering::Relaxed);
            self.drop_record();
        }
    }
    fn drop_record(&self) {
        let count = self.dropped.fetch_add(1, Ordering::Relaxed) + 1;
        if count.is_power_of_two() {
            eprintln!("cowboy logs: local evidence queue full; dropped_records={count}");
        }
    }
    fn failed(&self, error: &anyhow::Error) {
        let kind = super::storage::write_error_kind(error);
        *self.last_failure.lock() = Some(kind.clone());
        let count = self.failures.fetch_add(1, Ordering::Relaxed) + 1;
        if count.is_power_of_two() {
            eprintln!(
                "cowboy logs: local evidence write/maintenance failed; reason={kind}; failures={count}; inspect cowboy logs status"
            );
        }
    }
    fn entry(&self, name: &str, severity: i32, attributes: Vec<KeyValue>) -> Entry {
        self.entry_at(name, severity, None, attributes)
    }

    fn entry_at(
        &self,
        name: &str,
        severity: i32,
        source_ms: Option<i64>,
        attributes: Vec<KeyValue>,
    ) -> Entry {
        local_event_entry(
            &self.context.read(),
            &self.instance,
            name,
            severity,
            source_ms,
            attributes,
        )
    }
}

fn local_event_entry(
    context: &Context,
    instance: &str,
    name: &str,
    severity: i32,
    source_ms: Option<i64>,
    attributes: Vec<KeyValue>,
) -> Entry {
    let now = now_ms();
    let mut attrs = vec![
        text("cowboy.session.id", &context.session),
        text("cowboy.execution.environment.id", &context.environment),
    ];
    for attribute in attributes {
        attrs.retain(|a| a.key != attribute.key);
        attrs.push(attribute);
    }
    Entry::log(
        context.resource(instance),
        InstrumentationScope {
            name: "cowboy.runtime".into(),
            version: "1".into(),
            ..Default::default()
        },
        LogRecord {
            time_unix_nano: u64::try_from(source_ms.unwrap_or(now))
                .unwrap_or_default()
                .saturating_mul(1_000_000),
            observed_time_unix_nano: now.max(0) as u64 * 1_000_000,
            severity_number: severity,
            event_name: name.into(),
            body: Some(AnyValue {
                value: Some(any_value::Value::StringValue(name.into())),
            }),
            attributes: attrs,
            ..Default::default()
        },
        now,
    )
}

/// Standalone Machine supervisors have no process capture thread. Append a
/// content-free signal through the same private, bounded host store. This
/// port never initializes a runtime and is not exposed to task commands.
#[cfg(feature = "machine-host")]
pub fn append_standalone_failure(
    directory: PathBuf,
    code: signal_codes::SignalCode,
    phase: &'static str,
    cause: &str,
) -> Result<()> {
    ensure!(
        !cause.is_empty()
            && cause.len() <= 96
            && cause
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
        "invalid standalone signal cause"
    );
    let definition = code.definition();
    let severity = match definition.level {
        signal_codes::Level::Debug => 5,
        signal_codes::Level::Info => 9,
        signal_codes::Level::Warning => 13,
        signal_codes::Level::Error => 17,
    };
    let fields = [("phase", phase), ("reason", cause), ("error_kind", cause)];
    let attrs = fields
        .into_iter()
        .filter_map(|(field, value)| {
            definition
                .field(field)
                .and_then(|_| signal_codes::tracing_field(field))
                .map(|key| text(key, value))
        })
        .collect();
    let entry = local_event_entry(
        &Context::new("cowboy-machine"),
        &uuid::Uuid::new_v4().simple().to_string(),
        code.as_str(),
        severity,
        None,
        attrs,
    );
    SqliteStore::open(directory, false)?.append(&[entry], now_ms())
}

pub(super) fn wait_cache_record(
    name: &str,
    identity: &[&str],
    source_ms: Option<i64>,
    attributes: Vec<KeyValue>,
) {
    let Some(capture) = CAPTURE.get() else {
        return;
    };
    let mut entry = capture.entry_at(name, 9, source_ms, attributes);
    if !identity.is_empty() {
        use sha2::{Digest as _, Sha256};
        let mut hash = Sha256::new();
        for part in std::iter::once(&name).chain(identity) {
            hash.update(part.len().to_le_bytes());
            hash.update(part.as_bytes());
        }
        entry.id = format!("{:x}", hash.finalize())[..32].to_owned();
    }
    capture.submit(entry);
}

/// Holds a bounded flush lifetime; SIGKILL can still lose queued records. The
/// fsynced SQLite transactions and writer health distinguish that from delivery.
pub struct Guard {
    capture: Arc<Capture>,
    job: Option<std::thread::JoinHandle<()>>,
    finished: mpsc::Receiver<()>,
    outcome_pending: bool,
}
impl Guard {
    /// Track the owning process result, including early returns or unwinding.
    #[must_use]
    pub fn track_outcome(mut self) -> Self {
        self.outcome_pending = true;
        self
    }

    /// Record only a closed error category; arbitrary error chains may include
    /// credentials, command arguments or provider response bodies.
    pub fn finish<T>(mut self, result: Result<T>) -> Result<T> {
        self.outcome_pending = false;
        if let Err(error) = &result {
            let reason = error
                .downcast_ref::<std::io::Error>()
                .map(|e| format!("io_{:?}", e.kind()))
                .unwrap_or_else(|| "returned_error".into());
            self.capture.submit(self.capture.entry(
                signal_codes::SignalCode::CowboyProcessFailed.as_str(),
                17,
                vec![text("error.type", &reason)],
            ));
        }
        result
    }

    /// Enrollment may resolve the Machine identity after logging has started.
    pub fn set_machine(&self, machine: &str) -> Result<()> {
        ensure!(
            machine.len() <= 256 && !machine.chars().any(char::is_control),
            "invalid log Machine identity"
        );
        self.capture.context.write().machine = machine.into();
        Ok(())
    }
}
impl Drop for Guard {
    fn drop(&mut self) {
        if self.outcome_pending {
            self.capture.submit(self.capture.entry(
                signal_codes::SignalCode::CowboyProcessOutcomeMissing.as_str(),
                13,
                vec![text(
                    "error.type",
                    if std::thread::panicking() {
                        "panic"
                    } else {
                        "early_return_or_cancellation"
                    },
                )],
            ));
        }
        self.capture.submit(self.capture.entry(
            signal_codes::SignalCode::CowboyLogsWriterStopping.as_str(),
            9,
            vec![],
        ));
        self.capture.stopping.store(true, Ordering::Release);
        if let Some(job) = self.job.take() {
            if self.finished.recv_timeout(Duration::from_secs(5)).is_ok() || job.is_finished() {
                let _ = job.join();
            } else {
                eprintln!(
                    "cowboy logs: shutdown flush deadline exceeded; queued evidence may be lost"
                );
                // A stalled filesystem must not hold the execution process
                // hostage. Its stale heartbeat remains evidence of uncertainty.
                drop(job);
            }
        }
    }
}

pub fn directory(default: &Path) -> PathBuf {
    super::directory_override()
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            default
                .canonicalize()
                .unwrap_or_else(|_| default.to_owned())
                .join("logs")
        })
}

pub fn init_stderr() {
    // EnvFilter belongs only to stderr. A user's RUST_LOG=off must not disable
    // the independently bounded failure-evidence lane.
    let fmt = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new(format!("info,{EVIDENCE_ONLY}=off"))),
        );
    #[cfg(feature = "full")]
    let fmt = fmt.with_filter(tracing_subscriber::filter::DynFilterFn::new(|meta, _| {
        !sqlite_observe::suppress_slow_log(meta)
    }));
    let subscriber = tracing_subscriber::registry().with(fmt).with(LogLayer);
    #[cfg(feature = "full")]
    let subscriber = subscriber.with(sqlite_observe::OriginLayer);
    let _ = subscriber.try_init();
}

/// Initialize the owned log directory and all-process tracing bridge.
///
/// # Errors
/// Invalid/private storage or a second initialization refuses startup rather
/// than pretending diagnostics were enabled. Subsequent failures are observable
/// and cannot block an execution/control socket.
pub fn init(directory: PathBuf, context: Context) -> Result<Guard> {
    ensure!(
        [
            &context.service,
            &context.machine,
            &context.session,
            &context.environment,
            &context.generation
        ]
        .iter()
        .all(|s| s.len() <= 256),
        "log identity exceeds bounds"
    );
    let store = SqliteStore::open(directory.clone(), true)?;
    let policy = store.policy()?;
    // Queries can own the lock for seconds. Defer routine startup cleanup to
    // the writer instead of making logging contention prevent execution.
    if let Err(error) = store.maintain_if_due(now_ms())
        && !error.is::<super::storage::Busy>()
    {
        return Err(error);
    }
    let (normal, rx) = mpsc::sync_channel(1024);
    let (critical, errors) = mpsc::sync_channel(256);
    let capture = Arc::new(Capture {
        normal,
        critical,
        context: parking_lot::RwLock::new(context),
        instance: uuid::Uuid::new_v4().simple().to_string(),
        pending: AtomicUsize::new(0),
        admitted: AtomicU64::new(0),
        dropped: AtomicU64::new(0),
        failures: AtomicU64::new(0),
        last_failure: parking_lot::Mutex::new(None),
        written: AtomicU64::new(0),
        forward: AtomicBool::new(policy.forward_runtime),
        stopping: AtomicBool::new(false),
    });
    ensure!(
        CAPTURE.set(Arc::clone(&capture)).is_ok(),
        "logs already initialized"
    );
    init_stderr();
    #[cfg(feature = "full")]
    if tokio::runtime::Handle::try_current().is_ok() {
        tokio::spawn(super::sqlite_metrics::run(directory));
    }
    let writer = Arc::clone(&capture);
    let (done, finished) = mpsc::sync_channel(1);
    let job = std::thread::Builder::new()
        .name("cowboy-local-otel".into())
        .spawn(move || {
            run(store, writer, rx, errors);
            let _ = done.send(());
        })?;
    capture.submit(capture.entry(
        signal_codes::SignalCode::CowboyLogsWriterStarted.as_str(),
        9,
        vec![],
    ));
    Ok(Guard {
        capture,
        job: Some(job),
        finished,
        outcome_pending: false,
    })
}

#[derive(Serialize, Deserialize)]
pub struct Health {
    schema: u16,
    instance: String,
    service: String,
    pid: u32,
    updated_ms: i64,
    stopped: bool,
    admitted: u64,
    written: u64,
    dropped: u64,
    failures: u64,
    #[serde(default)]
    last_failure: Option<String>,
    pending_bytes: usize,
}
fn run(
    store: SqliteStore,
    capture: Arc<Capture>,
    rx: mpsc::Receiver<Pending>,
    errors: mpsc::Receiver<Pending>,
) {
    let mut maintenance = Instant::now() - Duration::from_secs(30);
    let mut health_time = maintenance;
    let mut reported = (0, 0);
    let mut rolled_up = (0, 0);
    let mut shutdown = None;
    loop {
        if capture.stopping.load(Ordering::Acquire) {
            shutdown.get_or_insert_with(Instant::now);
        }
        let (first, mut urgent) = match errors.try_recv() {
            Ok(first) => (Some(first), true),
            Err(_) => (rx.recv_timeout(Duration::from_millis(100)).ok(), false),
        };
        if let Some(first) = first {
            let mut batch = vec![first.entry];
            let mut bytes = first.bytes;
            // Each batch is a durable SQLite transaction. Ordinary records
            // wait briefly for company: one transaction per tool call kept a
            // busy Device writing megabytes a second. Warnings and failures,
            // and shutdown, still write at once.
            let linger = Instant::now() + BATCH_LINGER;
            while batch.len() < MAX_BATCH && bytes < MAX_BATCH_BYTES {
                let next = if let Ok(next) = errors.try_recv() {
                    urgent = true;
                    next
                } else if let Ok(next) = rx.try_recv() {
                    next
                } else {
                    let left = linger.saturating_duration_since(Instant::now());
                    if urgent || left.is_zero() || capture.stopping.load(Ordering::Acquire) {
                        break;
                    }
                    // Short waits, so a warning arriving meanwhile is not held.
                    match rx.recv_timeout(left.min(Duration::from_millis(50))) {
                        Ok(next) => next,
                        Err(_) => continue,
                    }
                };
                bytes += next.bytes;
                batch.push(next.entry);
            }
            let started = Instant::now();
            let written = loop {
                match store.append(&batch, now_ms()) {
                    Ok(()) => break true,
                    Err(error)
                        if error.is::<super::storage::Busy>()
                            && started.elapsed() < Duration::from_secs(5) =>
                    {
                        // A lock failure proves no write began. Retain the batch
                        // during a query; never replay a partial database error.
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => {
                        capture.failed(&error);
                        break false;
                    }
                }
            };
            if written {
                capture
                    .written
                    .fetch_add(batch.len() as u64, Ordering::Relaxed);
            }
            capture.pending.fetch_sub(bytes, Ordering::Relaxed);
        }
        if maintenance.elapsed() >= Duration::from_secs(30) {
            if let Err(error) = store.maintain_if_due(now_ms())
                && !error.is::<super::storage::Busy>()
            {
                capture.failed(&error);
            }
            match store.policy() {
                Ok(policy) => {
                    capture
                        .forward
                        .store(policy.forward_runtime, Ordering::Relaxed);
                }
                Err(error) => capture.failed(&error),
            }
            maintenance = Instant::now();
        }
        let stop = shutdown.is_some_and(|s| {
            capture.pending.load(Ordering::Relaxed) == 0 || s.elapsed() >= Duration::from_secs(5)
        });
        let troubled = (
            capture.dropped.load(Ordering::Relaxed),
            capture.failures.load(Ordering::Relaxed),
        );
        if stop
            || health_time.elapsed() >= HEALTH_INTERVAL
            || (troubled != reported && health_time.elapsed() >= Duration::from_secs(5))
        {
            reported = troubled;
            if rolled_up != troubled
                && store
                    .append(&[loss_record(&capture, rolled_up, troubled)], now_ms())
                    .is_ok()
            {
                rolled_up = troubled;
            }
            let health = Health {
                schema: 1,
                instance: capture.instance.clone(),
                service: capture.context.read().service.clone(),
                pid: std::process::id(),
                updated_ms: now_ms(),
                stopped: stop,
                admitted: capture.admitted.load(Ordering::Relaxed),
                written: capture.written.load(Ordering::Relaxed),
                dropped: capture.dropped.load(Ordering::Relaxed),
                failures: capture.failures.load(Ordering::Relaxed),
                last_failure: capture.last_failure.lock().clone(),
                pending_bytes: capture.pending.load(Ordering::Relaxed),
            };
            if let Err(error) = atomic_json(
                &store
                    .directory
                    .join(format!("writer-{}.json", capture.instance)),
                &health,
            ) {
                capture.failed(&error);
            }
            health_time = Instant::now();
        }
        if stop {
            break;
        }
    }
}

fn loss_record(capture: &Capture, old: (u64, u64), new: (u64, u64)) -> Entry {
    use super::wait_cache::{Fields, LOSS};
    capture.entry(
        LOSS,
        9,
        Fields::default()
            .integer("local_dropped_records", new.0.saturating_sub(old.0))
            .integer("local_write_failures", new.1.saturating_sub(old.1))
            .0,
    )
}
fn health_paths(directory: &Path, limit: usize) -> Result<(Vec<PathBuf>, bool)> {
    let mut paths = Vec::new();
    for (index, entry) in std::fs::read_dir(directory)?.enumerate() {
        if index >= 16384 {
            return Ok((paths, true));
        }
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if let Some(id) = name
            .strip_prefix("writer-")
            .and_then(|s| s.strip_suffix(".json"))
            && id.len() == 32
            && id.bytes().all(|b| b.is_ascii_hexdigit())
        {
            if paths.len() == limit {
                return Ok((paths, true));
            }
            paths.push(entry.path());
        }
    }
    Ok((paths, false))
}

#[derive(Default, Serialize, Deserialize)]
pub struct HealthSummary {
    compacted_records: u64,
    oldest_ms: i64,
    newest_ms: i64,
    issues: Vec<String>,
}
#[derive(Serialize)]
pub struct HealthReport {
    pub writers: Vec<Health>,
    pub summary: HealthSummary,
    pub inventory_truncated: bool,
}
fn health_summary(directory: &Path) -> Result<HealthSummary> {
    let path = directory.join("writer-history.json");
    if !path.try_exists()? {
        return Ok(HealthSummary::default());
    }
    Ok(serde_json::from_slice(&private_read(&path, 8192)?)?)
}
pub fn read_health(directory: &Path) -> Result<HealthReport> {
    let (paths, inventory_truncated) = health_paths(directory, 4096)?;
    Ok(HealthReport {
        writers: paths
            .iter()
            .map(|path| Ok(serde_json::from_slice(&private_read(path, 8192)?)?))
            .collect::<Result<_>>()?,
        summary: health_summary(directory)?,
        inventory_truncated,
    })
}

impl Health {
    fn issues(&self, now: i64) -> Vec<String> {
        let mut issues = Vec::new();
        if self.dropped > 0 {
            issues.push("writer_reported_queue_loss".into());
        }
        if self.failures > 0 {
            issues.push("writer_reported_storage_failures".into());
        }
        if self.stopped && self.pending_bytes > 0 {
            issues.push("writer_shutdown_flush_incomplete".into());
        }
        if !self.stopped && now.saturating_sub(self.updated_ms) > 30_000 {
            issues.push("writer_health_stale".into());
        }
        issues
    }
}

pub fn health_issues(directory: &Path, from: i64) -> Result<Vec<String>> {
    let report = read_health(directory)?;
    let mut issues = Vec::new();
    if report.inventory_truncated {
        issues.push("writer_health_inventory_truncated".into());
    }
    if report.summary.compacted_records > 0 && report.summary.newest_ms >= from {
        issues.push("writer_history_compacted".into());
        issues.extend(report.summary.issues);
    }
    for h in report.writers.into_iter().filter(|h| h.updated_ms >= from) {
        for issue in h.issues(now_ms()) {
            if !issues.contains(&issue) {
                issues.push(issue);
            }
        }
    }
    Ok(issues)
}
pub fn cleanup_health(directory: &Path, cutoff: i64) -> Result<()> {
    let mut records = Vec::new();
    for path in health_paths(directory, 8192)?.0 {
        let record: Health = serde_json::from_slice(&private_read(&path, 8192)?)?;
        records.push((record, path));
    }
    records.sort_by_key(|r| r.0.updated_ms);
    let mut summary = health_summary(directory)?;
    if summary.newest_ms < cutoff {
        summary = HealthSummary::default();
    }
    let mut overflow = records.len().saturating_sub(4096);
    let now = now_ms();
    let mut removals = Vec::new();
    for (record, path) in records {
        if record.updated_ms < cutoff
            || (overflow > 0 && (record.stopped || now.saturating_sub(record.updated_ms) > 30_000))
        {
            if record.updated_ms >= cutoff {
                summary.oldest_ms = if summary.compacted_records == 0 {
                    record.updated_ms
                } else {
                    summary.oldest_ms.min(record.updated_ms)
                };
                summary.newest_ms = summary.newest_ms.max(record.updated_ms);
                summary.compacted_records = summary.compacted_records.saturating_add(1);
                for issue in record.issues(now) {
                    if !summary.issues.contains(&issue) {
                        summary.issues.push(issue);
                    }
                }
            }
            removals.push(path);
            overflow = overflow.saturating_sub(1);
        }
    }
    // Persist uncertainty before removing its detailed record. A crash can
    // conservatively count it twice, but cannot turn unknown loss into health.
    atomic_json(&directory.join("writer-history.json"), &summary)?;
    for path in removals {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

struct LogLayer;
impl<S: Subscriber> Layer<S> for LogLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: tracing_subscriber::layer::Context<'_, S>) {
        let Some(capture) = CAPTURE.get() else {
            return;
        };
        let meta = event.metadata();
        if !meta.target().starts_with("cowboy") || *meta.level() > tracing::Level::INFO {
            return;
        }
        let mut fields = Fields::default();
        event.record(&mut fields);
        let name = fields.normalize_name(meta.target(), meta.line().unwrap_or(0));
        fields
            .attributes
            .push(text("code.file.path", meta.file().unwrap_or("")));
        fields.attributes.push(text(
            "code.line.number",
            &meta.line().unwrap_or(0).to_string(),
        ));
        capture.submit(capture.entry(
            &name,
            Level::parse(meta.level().as_str()).number(),
            fields.attributes,
        ));
    }
}
#[derive(Default)]
struct Fields {
    name: Option<String>,
    attributes: Vec<KeyValue>,
}
fn field_name(name: &str) -> Option<&'static str> {
    signal_codes::tracing_field(name)
}
/// The telemetry attribute a tracing field is projected to, if any.
#[cfg(test)]
pub(super) fn telemetry_field(name: &str) -> Option<&'static str> {
    field_name(name)
}
impl Fields {
    fn normalize_name(&mut self, target: &str, line: u32) -> String {
        let Some(name) = self.name.take() else {
            // Existing uncoded diagnostics remain readable during the ratchet.
            return format!("{target}:{line}");
        };
        if let Some(code) = signal_codes::SignalCode::parse(&name) {
            let definition = code.definition();
            self.attributes.retain(|attr| {
                definition.fields.iter().any(|(field, kind)| {
                    field_name(field) == Some(attr.key.as_str()) && field_kind_matches(*kind, attr)
                })
            });
            return name;
        }
        self.attributes.clear();
        self.attributes.push(text(
            "cowboy.signal.submitted_code",
            &signal_codes::bounded_submitted_code(&name),
        ));
        signal_codes::SignalCode::SignalsUnknownCode.as_str().into()
    }

    fn string(&mut self, field: &Field, value: &str) {
        if field.name() == "event_name" {
            self.name = Some(signal_codes::bounded_submitted_code(value));
            return;
        }
        if value.len() > 256 || value.chars().any(char::is_control) {
            return;
        }
        if let Some(name) = field_name(field.name()) {
            self.attributes.push(text(name, value));
        }
    }
}
fn field_kind_matches(kind: signal_codes::FieldKind, attr: &KeyValue) -> bool {
    use any_value::Value;
    use signal_codes::FieldKind;
    let value = attr.value.as_ref().and_then(|v| v.value.as_ref());
    match kind {
        FieldKind::Scalar => matches!(
            value,
            Some(
                Value::StringValue(_)
                    | Value::BoolValue(_)
                    | Value::IntValue(_)
                    | Value::DoubleValue(_)
            )
        ),
        FieldKind::String => matches!(value, Some(Value::StringValue(_))),
        FieldKind::Integer => matches!(value, Some(Value::IntValue(_))),
        FieldKind::Number => matches!(value, Some(Value::IntValue(_) | Value::DoubleValue(_))),
        FieldKind::Boolean => matches!(value, Some(Value::BoolValue(_))),
    }
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.string(field, value);
    }
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field_name(field.name()).is_some() {
            self.string(field, &format!("{value:?}"));
        }
    }
    fn record_bool(&mut self, field: &Field, value: bool) {
        if let Some(name) = field_name(field.name()) {
            self.attributes.push(KeyValue {
                key: name.into(),
                value: Some(AnyValue {
                    value: Some(any_value::Value::BoolValue(value)),
                }),
                ..Default::default()
            });
        }
    }
    fn record_u64(&mut self, field: &Field, value: u64) {
        if let Some(name) = field_name(field.name())
            && let Ok(value) = i64::try_from(value)
        {
            self.attributes.push(KeyValue {
                key: name.into(),
                value: Some(AnyValue {
                    value: Some(any_value::Value::IntValue(value)),
                }),
                ..Default::default()
            });
        }
    }
    fn record_i64(&mut self, field: &Field, value: i64) {
        if let Some(name) = field_name(field.name()) {
            self.attributes.push(KeyValue {
                key: name.into(),
                value: Some(AnyValue {
                    value: Some(any_value::Value::IntValue(value)),
                }),
                ..Default::default()
            });
        }
    }
    fn record_f64(&mut self, field: &Field, value: f64) {
        if let Some(name) = field_name(field.name())
            && value.is_finite()
        {
            self.attributes.push(KeyValue {
                key: name.into(),
                value: Some(AnyValue {
                    value: Some(any_value::Value::DoubleValue(value)),
                }),
                ..Default::default()
            });
        }
    }
}

#[cfg(any(feature = "full", feature = "machine-host"))]
pub fn forward_runtime() -> bool {
    CAPTURE
        .get()
        .is_none_or(|capture| capture.forward.load(Ordering::Relaxed))
}

#[cfg(any(feature = "full", feature = "machine-host"))]
pub fn runtime_spans(session: &str, records: &[crate::runtime_trace::SpanRecord]) {
    use opentelemetry_proto::tonic::trace::v1::{Span, Status};
    let Some(capture) = CAPTURE.get() else {
        return;
    };
    for record in records.iter().filter(|r| r.valid()) {
        let span = Span {
            trace_id: super::data::unhex(record.context.trace_id()),
            span_id: super::data::unhex(record.context.span_id()),
            parent_span_id: super::data::unhex(&record.parent_span_id),
            name: record.stage.name().into(),
            start_time_unix_nano: record.started_ns,
            end_time_unix_nano: record.started_ns.saturating_add(record.duration_ns),
            attributes: vec![text("cowboy.session.id", session)],
            status: Some(Status {
                code: if record.outcome == crate::runtime_trace::Outcome::Error {
                    2
                } else {
                    1
                },
                message: String::new(),
            }),
            ..Default::default()
        };
        capture.submit(Entry::span(
            capture.context.read().resource(&capture.instance),
            InstrumentationScope {
                name: "cowboy.runtime".into(),
                ..Default::default()
            },
            span,
            now_ms(),
        ));
    }
}

#[cfg(feature = "machine-host")]
pub fn provider_usage(event: &crate::machine_protocol::ProviderUsageEvent) {
    let Some(capture) = CAPTURE.get() else {
        return;
    };
    // Preserve the existing gateway diagnostic and its error classification.
    let mut attributes = vec![
        text("cowboy.provider.name", &event.provider),
        text("cowboy.provider.model", &event.model),
        text("cowboy.provider.operation", &event.operation),
        text("cowboy.provider.request_purpose", &event.request_purpose),
        text(
            "cowboy.provider.cache_observation",
            &event.cache_observation,
        ),
    ];
    for (key, value) in [
        ("http.response.status_code", Some(u64::from(event.status))),
        ("cowboy.duration_ms", event.duration_ms),
        ("cowboy.provider.input_tokens", event.input_tokens),
        ("cowboy.provider.output_tokens", event.output_tokens),
        ("cowboy.provider.cache_hit_tokens", event.cache_hit_tokens),
        ("cowboy.provider.cache_miss_tokens", event.cache_miss_tokens),
        ("cowboy.request.bytes", event.request_bytes),
    ] {
        if let Some(value) = value.and_then(|v| i64::try_from(v).ok()) {
            attributes.push(KeyValue {
                key: key.into(),
                value: Some(AnyValue {
                    value: Some(any_value::Value::IntValue(value)),
                }),
                ..Default::default()
            });
        }
    }
    let failed = event.status >= 400 || event.completed == Some(false);
    if failed {
        attributes.push(text(
            "error.type",
            if event.status >= 400 {
                "provider_http_error"
            } else {
                "provider_stream_incomplete"
            },
        ));
    }
    capture.submit(capture.entry(
        signal_codes::SignalCode::CowboyProviderRequestObserved.as_str(),
        if failed { 17 } else { 9 },
        attributes,
    ));
}

#[cfg(feature = "full")]
fn local_metric_entry(
    context: &Context,
    instance: &str,
    metric: opentelemetry_proto::tonic::metrics::v1::Metric,
) -> Entry {
    Entry::metric(
        context.resource(instance),
        InstrumentationScope {
            name: "sqlite-observe".into(),
            ..Default::default()
        },
        metric,
        now_ms(),
    )
}

#[cfg(all(test, feature = "full"))]
thread_local! {static TEST_LOCAL_ENTRIES:std::cell::RefCell<Option<Vec<Entry>>>=const {std::cell::RefCell::new(None)};}
#[cfg(all(test, feature = "full"))]
pub(super) fn collect_local_entries(f: impl FnOnce()) -> Vec<Entry> {
    TEST_LOCAL_ENTRIES.with(|entries| {
        assert!(entries.borrow().is_none());
        *entries.borrow_mut() = Some(Vec::new());
    });
    f();
    TEST_LOCAL_ENTRIES.with(|entries| entries.borrow_mut().take().unwrap())
}
#[cfg(all(test, feature = "full"))]
fn test_local_entry(f: impl FnOnce(&Context, &str) -> Entry) -> bool {
    TEST_LOCAL_ENTRIES.with(|entries| {
        if let Some(entries) = entries.borrow_mut().as_mut() {
            let mut context = Context::new("cowboy-controller");
            context.executable_path = Some("/usr/bin/matrix-controller".into());
            entries.push(f(&context, "0123456789abcdef0123456789abcdef"));
            true
        } else {
            false
        }
    })
}
#[cfg(feature = "full")]
pub(super) fn submit_local_metric(metric: opentelemetry_proto::tonic::metrics::v1::Metric) {
    #[cfg(test)]
    if test_local_entry(|context, instance| local_metric_entry(context, instance, metric.clone())) {
        return;
    }
    if let Some(capture) = CAPTURE.get() {
        capture.submit(local_metric_entry(
            &capture.context.read(),
            &capture.instance,
            metric,
        ));
    }
}
#[cfg(feature = "full")]
pub(super) fn submit_local_event(name: &str, attributes: Vec<KeyValue>) {
    #[cfg(test)]
    if test_local_entry(|context, instance| {
        local_event_entry(context, instance, name, 9, None, attributes.clone())
    }) {
        return;
    }
    if let Some(capture) = CAPTURE.get() {
        capture.submit(capture.entry(name, 9, attributes));
    }
}
