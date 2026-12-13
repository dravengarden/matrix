//! The low-priority, bounded single writer and its FIFO settlement barrier.
use super::*;
use signal_codes::{DiscardReason, record_failure};
use tokio::sync::oneshot;

#[derive(Debug, Default)]
pub struct UiLogHealth {
    started_at_ms: Option<i64>,
    accepted_batches: AtomicU64,
    duplicate_batches: AtomicU64,
    accepted_events: AtomicU64,
    refused_batches: AtomicU64,
    dropped_batches: AtomicU64,
    write_failures: AtomicU64,
    maintenance_runs: AtomicU64,
    maintenance_failures: AtomicU64,
    evicted_segments: AtomicU64,
    eviction_observation_failures: AtomicU64,
    pending_bytes: AtomicUsize,
}

impl UiLogHealth {
    pub fn started_at_ms(&self) -> Option<i64> {
        self.started_at_ms
    }
    pub fn accepted_batches(&self) -> u64 {
        self.accepted_batches.load(Ordering::Relaxed)
    }
    pub fn duplicate_batches(&self) -> u64 {
        self.duplicate_batches.load(Ordering::Relaxed)
    }
    pub fn accepted_events(&self) -> u64 {
        self.accepted_events.load(Ordering::Relaxed)
    }
    pub fn refused_batches(&self) -> u64 {
        self.refused_batches.load(Ordering::Relaxed)
    }
    pub fn dropped_batches(&self) -> u64 {
        self.dropped_batches.load(Ordering::Relaxed)
    }
    pub fn write_failures(&self) -> u64 {
        self.write_failures.load(Ordering::Relaxed)
    }
    pub fn maintenance_runs(&self) -> u64 {
        self.maintenance_runs.load(Ordering::Relaxed)
    }
    pub fn maintenance_failures(&self) -> u64 {
        self.maintenance_failures.load(Ordering::Relaxed)
    }
    pub fn evicted_segments(&self) -> u64 {
        self.evicted_segments.load(Ordering::Relaxed)
    }
    pub fn eviction_observation_failures(&self) -> u64 {
        self.eviction_observation_failures.load(Ordering::Relaxed)
    }
    pub fn pending_bytes(&self) -> usize {
        self.pending_bytes.load(Ordering::Relaxed)
    }
}

type Receipt = std::result::Result<UiLogAdmission, &'static str>;

struct Batch {
    payload: Vec<u8>,
    identity: Option<dedup::Identity>,
    at: i64,
    count: usize,
    reply: oneshot::Sender<Receipt>,
}
enum Work {
    Batch(Batch),
    ReadDay {
        from: i64,
        to: i64,
        at: i64,
        reply: oneshot::Sender<Result<DailySignals>>,
    },
}

#[derive(Clone)]
pub struct UiLogWriter {
    tx: Option<mpsc::Sender<Work>>,
    dir: Option<PathBuf>,
    policy: UiLogPolicy,
    health: Arc<UiLogHealth>,
    shutdown: Arc<watch::Sender<bool>>,
    done: Arc<tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>>,
    seq: Arc<AtomicU64>,
    // Serialize only arrival stamping + bounded queue admission, not I/O.
    // A barrier inserted here follows every previously admitted arrival.
    arrival: Arc<parking_lot::Mutex<i64>>,
}

impl UiLogWriter {
    pub fn disabled() -> Self {
        let (shutdown, _) = watch::channel(false);
        Self {
            tx: None,
            dir: None,
            policy: UiLogPolicy::default(),
            health: Arc::new(UiLogHealth::default()),
            shutdown: Arc::new(shutdown),
            done: Arc::new(tokio::sync::Mutex::new(None)),
            seq: Arc::new(AtomicU64::new(1)),
            arrival: Arc::new(parking_lot::Mutex::new(0)),
        }
    }

    pub fn start(dir: PathBuf, policy: UiLogPolicy) -> Result<Self> {
        ensure_dir(&dir)?;
        write_policy_if_missing(&dir, &policy)?;
        let now = chrono::Utc::now().timestamp_millis();
        let ledger =
            dedup::Ledger::open(&dir, now).inspect_err(|error| report_write("ui_start", error))?;
        let arrival = ledger
            .watermark()
            .inspect_err(|error| report_write("ui_start", error))?;
        let (tx, rx) = mpsc::channel(MAX_PENDING_BATCHES);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let health = Arc::new(UiLogHealth {
            started_at_ms: Some(now),
            ..Default::default()
        });
        let handle = tokio::spawn(run_writer(
            dir.clone(),
            policy.clone(),
            rx,
            Arc::clone(&health),
            shutdown_rx,
            ledger,
        ));
        Ok(Self {
            tx: Some(tx),
            dir: Some(dir),
            policy,
            health,
            shutdown: Arc::new(shutdown_tx),
            done: Arc::new(tokio::sync::Mutex::new(Some(handle))),
            seq: Arc::new(AtomicU64::new(1)),
            arrival: Arc::new(parking_lot::Mutex::new(arrival)),
        })
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }
    pub fn policy(&self) -> &UiLogPolicy {
        &self.policy
    }
    pub fn health(&self) -> &Arc<UiLogHealth> {
        &self.health
    }

    /// No interaction-time disk work. Limit queued requests by bytes/count.
    /// An HTTP success is issued only after the exact receipt is durable.
    pub async fn submit(&self, principal: &str, batch: UiLogBatch) -> Receipt {
        if batch.events.is_empty() || batch.events.len() > MAX_EVENTS_PER_BATCH {
            self.health.refused_batches.fetch_add(1, Ordering::Relaxed);
            return Err("invalid UI log batch size");
        }
        if batch
            .principal
            .as_deref()
            .is_some_and(|owner| owner != principal)
        {
            self.health.refused_batches.fetch_add(1, Ordering::Relaxed);
            return Err("UI batch principal changed");
        }
        let identity = dedup::identity(principal, &batch)?;
        let receiver = match self.enqueue(principal, batch, identity, || {
            chrono::Utc::now().timestamp_millis()
        })? {
            Some(receiver) => receiver,
            None => {
                // Retryable admission refusal, not evidence of server-side loss.
                self.health.dropped_batches.fetch_add(1, Ordering::Relaxed);
                return Ok(UiLogAdmission::Dropped);
            }
        };
        receiver.await.unwrap_or(Ok(UiLogAdmission::Dropped))
    }

    fn enqueue(
        &self,
        principal: &str,
        batch: UiLogBatch,
        identity: Option<dedup::Identity>,
        clock: impl FnOnce() -> i64,
    ) -> std::result::Result<Option<oneshot::Receiver<Receipt>>, &'static str> {
        let Some(tx) = self.tx.as_ref() else {
            return Ok(None);
        };
        let mut arrival = self.arrival.lock();
        let now = clock();
        if now < *arrival {
            return Ok(None);
        }
        let Ok(permit) = tx.try_reserve() else {
            return Ok(None);
        };
        let owner = owner_short_hash(principal);
        let platform = normalize_platform(batch.platform.as_deref());
        let surface = normalize_surface(batch.surface.as_deref());
        let build = batch
            .build
            .as_deref()
            .map(|b| truncate_utf8(&redact_message(b), 128).to_owned())
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| "unknown".into());
        let mut payload = Vec::with_capacity(batch.events.len() * 256);
        let mut count = 0;
        for event in batch.events {
            if let Some(line) = format_record_v1(
                &event,
                now,
                &owner,
                platform,
                surface,
                &build,
                self.seq.fetch_add(1, Ordering::Relaxed),
            ) {
                payload.extend_from_slice(line.as_bytes());
                payload.push(b'\n');
                count += 1;
            }
        }
        if count == 0 {
            self.health.refused_batches.fetch_add(1, Ordering::Relaxed);
            return Err("no valid UI log events in batch");
        }
        if self
            .health
            .pending_bytes
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |pending| {
                let total = pending.checked_add(payload.len())?;
                (total <= MAX_PENDING_BYTES).then_some(total)
            })
            .is_err()
        {
            return Ok(None);
        }
        *arrival = now;
        let (reply, receiver) = oneshot::channel();
        permit.send(Work::Batch(Batch {
            payload,
            identity,
            at: now,
            count,
            reply,
        }));
        Ok(Some(receiver))
    }

    /// A full queue or a still-running barrier is retryable. The scheduler
    /// must not checkpoint a day while an accepted earlier batch can append.
    pub async fn read_settled_day(&self, from: i64, to: i64) -> Result<Option<DailySignals>> {
        let tx = self
            .tx
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("UI writer unavailable"))?;
        let (reply, receiver) = oneshot::channel();
        {
            let mut arrival = self.arrival.lock();
            let at = chrono::Utc::now().timestamp_millis();
            if at < *arrival || at < to {
                return Ok(None);
            }
            match tx.try_send(Work::ReadDay {
                from,
                to,
                at,
                reply,
            }) {
                Ok(()) => *arrival = at,
                Err(mpsc::error::TrySendError::Full(_)) => return Ok(None),
                Err(mpsc::error::TrySendError::Closed(_)) => anyhow::bail!("UI writer unavailable"),
            }
        }
        match tokio::time::timeout(Duration::from_secs(10), receiver).await {
            Ok(result) => result?.map(Some),
            Err(_) => Ok(None),
        }
    }

    pub async fn drain(&self) {
        signal_codes::discard(self.shutdown.send(true), DiscardReason::ChannelClosed);
        if let Some(handle) = self.done.lock().await.take() {
            match tokio::time::timeout(Duration::from_secs(5), handle).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => report_write("ui_drain", &error.into()),
                Err(_) => record_failure(SignalCode::CowboyLogsWriteFailed, "ui_drain", "deadline"),
            }
        }
    }
}

type Journal = Arc<parking_lot::Mutex<dedup::Ledger>>;

fn report_write(phase: &'static str, error: &anyhow::Error) {
    record_failure(
        SignalCode::CowboyLogsWriteFailed,
        phase,
        &crate::logs::storage::write_error_kind(error),
    );
}

fn store_batch(
    ledger: &mut dedup::Ledger,
    identity: Option<dedup::Identity>,
    at: i64,
    count: usize,
    payload: &[u8],
) -> (Receipt, bool) {
    match ledger.append(identity, at, count, payload) {
        Ok(dedup::Admission::New) => (Ok(UiLogAdmission::Accepted(count)), false),
        Ok(dedup::Admission::Duplicate) => (Ok(UiLogAdmission::Duplicate), false),
        Ok(dedup::Admission::Conflict) => (
            Err("UI batch identity reused with different content"),
            false,
        ),
        Ok(dedup::Admission::Capacity) => (Ok(UiLogAdmission::Dropped), false),
        Err(error) => {
            report_write("ui_append", &error);
            if let Err(error) = ledger.note_write_failure(at, count) {
                report_write("ui_loss_receipt", &error);
            }
            (Ok(UiLogAdmission::Dropped), true)
        }
    }
}

async fn write_batch(batch: Batch, ledger: &Journal, health: &UiLogHealth) -> usize {
    let Batch {
        payload,
        identity,
        at,
        count,
        reply,
    } = batch;
    let len = payload.len();
    let journal = Arc::clone(ledger);
    let result = tokio::task::spawn_blocking(move || {
        store_batch(&mut journal.lock(), identity, at, count, &payload)
    })
    .await;
    let (receipt, failed) = match result {
        Ok(result) => result,
        Err(error) => {
            report_write("ui_writer_task", &error.into());
            let journal = Arc::clone(ledger);
            match tokio::task::spawn_blocking(move || journal.lock().note_write_failure(at, count))
                .await
            {
                Ok(Ok(())) => {}
                Ok(Err(error)) => report_write("ui_loss_receipt", &error),
                Err(error) => report_write("ui_loss_receipt", &error.into()),
            }
            (Ok(UiLogAdmission::Dropped), true)
        }
    };
    health.pending_bytes.fetch_sub(len, Ordering::Relaxed);
    if failed {
        health.write_failures.fetch_add(1, Ordering::Relaxed);
    }
    match &receipt {
        Ok(UiLogAdmission::Accepted(events)) => {
            health.accepted_batches.fetch_add(1, Ordering::Relaxed);
            health
                .accepted_events
                .fetch_add(*events as u64, Ordering::Relaxed);
        }
        Ok(UiLogAdmission::Duplicate) => {
            health.duplicate_batches.fetch_add(1, Ordering::Relaxed);
        }
        Ok(UiLogAdmission::Dropped) => {
            health.dropped_batches.fetch_add(1, Ordering::Relaxed);
        }
        Err(_) => {
            health.refused_batches.fetch_add(1, Ordering::Relaxed);
        }
    }
    let written = if matches!(receipt, Ok(UiLogAdmission::Accepted(_))) {
        len
    } else {
        0
    };
    signal_codes::discard(reply.send(receipt), DiscardReason::ChannelClosed);
    written
}

async fn settle_day(
    ledger: &Journal,
    dir: &Path,
    from: i64,
    to: i64,
    at: i64,
) -> Result<DailySignals> {
    let journal = Arc::clone(ledger);
    let dir = dir.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut ledger = journal.lock();
        ledger.seal_through(at)?;
        // No writer append/rotation can pass the FIFO barrier during the scan.
        let mut report = read_daily_signals(&dir, from, to)?;
        let issues = ledger.issues(from, to)?;
        if issues.is_empty() {
            // The durable watermark, unlike a later unrelated record, proves
            // that the asynchronous admission interval has settled.
            report
                .issues
                .retain(|issue| issue != "settled_window_unproven");
        }
        report.issues.extend(issues);
        report.issues.sort();
        report.issues.dedup();
        report.complete = report.issues.is_empty();
        Ok(report)
    })
    .await?
}

async fn run_writer(
    dir: PathBuf,
    policy: UiLogPolicy,
    mut rx: mpsc::Receiver<Work>,
    health: Arc<UiLogHealth>,
    mut shutdown: watch::Receiver<bool>,
    ledger: dedup::Ledger,
) {
    let ledger = Arc::new(parking_lot::Mutex::new(ledger));
    let active_path = dir.join("active.jsonl");
    let mut closing = false;
    let mut maintenance = tokio::time::interval(MAINTENANCE_INTERVAL);
    maintenance.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    maintenance.tick().await;
    let mut active_bytes = fs::metadata(&active_path).map(|m| m.len()).unwrap_or(0);
    loop {
        let work = tokio::select! {
            biased;
            _=shutdown.changed(),if !closing=>{ closing=true;rx.close();continue; }
            _=maintenance.tick(),if !closing=>{
                run_maintenance(&dir,&policy,&health,&ledger).await;
                active_bytes=fs::metadata(&active_path).map(|m|m.len()).unwrap_or(0);
                continue;
            }
            item=rx.recv()=>item,
        };
        match work {
            Some(Work::Batch(batch)) => {
                active_bytes =
                    active_bytes.saturating_add(write_batch(batch, &ledger, &health).await as u64);
                if !closing && active_bytes >= policy.segment_bytes {
                    run_maintenance(&dir, &policy, &health, &ledger).await;
                    active_bytes = fs::metadata(&active_path).map(|m| m.len()).unwrap_or(0);
                }
            }
            Some(Work::ReadDay {
                from,
                to,
                at,
                reply,
            }) => {
                let result = settle_day(&ledger, &dir, from, to, at).await;
                signal_codes::discard(reply.send(result), DiscardReason::ChannelClosed);
            }
            None => break,
        }
    }
    match tokio::task::spawn_blocking(move || {
        ledger
            .lock()
            .seal_through(chrono::Utc::now().timestamp_millis())
    })
    .await
    {
        Ok(Ok(())) => {}
        Ok(Err(error)) => report_write("ui_shutdown_watermark", &error),
        Err(error) => report_write("ui_shutdown_watermark", &error.into()),
    }
}
async fn run_maintenance(dir: &Path, policy: &UiLogPolicy, health: &UiLogHealth, ledger: &Journal) {
    let dir = dir.to_owned();
    let policy = policy.clone();
    let journal = Arc::clone(ledger);
    let result = tokio::task::spawn_blocking(move || {
        let mut ledger = journal.lock();
        ledger.recover_pending()?;
        let now = chrono::Utc::now().timestamp_millis();
        // Seal only after pending inode/offset recovery. Include this generation
        // in the eviction baseline even if retention immediately removes it.
        let sealed = rotation::seal_active(&dir, &policy);
        let before = retained_segment_names(&dir);
        let ok = match sealed {
            Ok(()) => rotation::maintain_sealed(&dir, &policy),
            Err(error) => {
                report_write("ui_rotation", &error);
                false
            }
        };
        let after = retained_segment_names(&dir);
        if !ok {
            ledger.loss(now, now, "ui_maintenance_failed", 1)?;
        }
        let evictions = match (before, after) {
            (Ok(before), Ok(after)) => {
                let removed: Vec<_> = before.difference(&after).collect();
                for name in &removed {
                    let (from, to) = evicted_arrival_window(name, now, &policy);
                    ledger.loss(from, to, "ui_retention_evicted", 1)?;
                }
                Some(removed.len() as u64)
            }
            (before, after) => {
                if let Err(error) = before {
                    report_write("ui_retention_inventory", &error);
                }
                if let Err(error) = after {
                    report_write("ui_retention_inventory", &error);
                }
                let (from, to) = evicted_arrival_window("", now, &policy);
                ledger.loss(from, to, "ui_retention_observation_failed", 1)?;
                None
            }
        };
        ledger.prune(now)?;
        Ok::<_, anyhow::Error>((ok, evictions))
    })
    .await;
    health.maintenance_runs.fetch_add(1, Ordering::Relaxed);
    match result {
        Ok(Ok((ok, Some(evictions)))) => {
            if !ok {
                health.maintenance_failures.fetch_add(1, Ordering::Relaxed);
            }
            health
                .evicted_segments
                .fetch_add(evictions, Ordering::Relaxed);
        }
        Ok(Ok((ok, None))) => {
            if !ok {
                health.maintenance_failures.fetch_add(1, Ordering::Relaxed);
            }
            health
                .eviction_observation_failures
                .fetch_add(1, Ordering::Relaxed);
        }
        Ok(Err(error)) => {
            health.maintenance_failures.fetch_add(1, Ordering::Relaxed);
            report_write("ui_maintenance", &error);
        }
        Err(error) => {
            health.maintenance_failures.fetch_add(1, Ordering::Relaxed);
            report_write("ui_maintenance", &error.into());
        }
    }
}

fn evicted_arrival_window(name: &str, now: i64, policy: &UiLogPolicy) -> (i64, i64) {
    let fallback = now
        .saturating_sub((policy.retain_seconds.min(45 * 86_400) * 1000) as i64)
        .saturating_sub(MAX_PAST_SKEW_MS);
    if let Some((start, end)) = named_segment_event_bounds(name) {
        // Clio names describe the clamped client time, not arrival. Mark the
        // full possible arrival interval of the removed evidence.
        return (
            start.saturating_sub(MAX_FUTURE_SKEW_MS),
            end.saturating_add(MAX_PAST_SKEW_MS).min(now),
        );
    }
    (fallback, now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ui_writer_backward_restart_defers_admission_and_settlement() {
        let dir = tempfile::tempdir().unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        let previous = now + 60_000;
        let ledger = dedup::Ledger::open(dir.path(), now - 1000).unwrap();
        ledger.advance(previous).unwrap();
        drop(ledger);

        let writer = UiLogWriter::start(dir.path().into(), UiLogPolicy::default()).unwrap();
        assert_eq!(*writer.arrival.lock(), previous);
        let raw = serde_json::json!({
            "batch_id":"backward-clock-fixture",
            "events":[{"code":"network.http_failed"}]
        });
        let batch = serde_json::from_value::<UiLogBatch>(raw.clone()).unwrap();
        assert_eq!(
            writer.submit("owner", batch).await.unwrap(),
            UiLogAdmission::Dropped
        );
        assert!(
            writer
                .read_settled_day(now - 1000, now)
                .await
                .unwrap()
                .is_none()
        );
        // Deterministically exercise the same queue admission after catch-up.
        let batch = serde_json::from_value::<UiLogBatch>(raw).unwrap();
        let identity = dedup::identity("owner", &batch).unwrap();
        let receipt = writer
            .enqueue("owner", batch, identity, || previous + 1)
            .unwrap()
            .unwrap();
        assert_eq!(receipt.await.unwrap().unwrap(), UiLogAdmission::Accepted(1));
        writer.drain().await;
    }

    #[tokio::test]
    async fn ui_settlement_barrier_follows_queued_batches_and_refusal_is_not_loss() {
        let dir = tempfile::tempdir().unwrap();
        let writer = UiLogWriter::start(dir.path().into(), UiLogPolicy::default()).unwrap();
        let raw = serde_json::json!({"batch_id":"queued-day-fixture","events":[{"code":"network.http_failed"}]});
        let batch = || serde_json::from_value::<UiLogBatch>(raw.clone()).unwrap();
        writer
            .health
            .pending_bytes
            .store(MAX_PENDING_BYTES, Ordering::Relaxed);
        assert_eq!(
            writer.submit("owner", batch()).await.unwrap(),
            UiLogAdmission::Dropped
        );
        writer.health.pending_bytes.store(0, Ordering::Relaxed);
        let from = chrono::Utc::now().timestamp_millis() - 1000;
        let batch = batch();
        let identity = dedup::identity("owner", &batch).unwrap();
        let receipt = writer
            .enqueue("owner", batch, identity, || {
                chrono::Utc::now().timestamp_millis()
            })
            .unwrap()
            .unwrap();
        // Ensure the exclusive upper bound follows admission, then queue
        // the read before consuming the request's durable receipt.
        std::thread::sleep(Duration::from_millis(2));
        let to = chrono::Utc::now().timestamp_millis();
        let report = writer.read_settled_day(from, to).await.unwrap().unwrap();
        assert_eq!(receipt.await.unwrap().unwrap(), UiLogAdmission::Accepted(1));
        assert_eq!(
            report
                .counts
                .iter()
                .map(|(_, count)| count.count)
                .sum::<u64>(),
            1
        );
        assert!(
            !report
                .issues
                .iter()
                .any(|issue| issue == "ui_writer_write_loss")
        );
        assert_eq!(writer.health.dropped_batches(), 1);
        writer.drain().await;
    }
}
