//! A bounded queue and one task that empties it into the collector.
use crate::{Row, now_ms};
use clock::{sleep, timeout};
use serde_json::{Map, Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::mpsc,
};

/// More than that is lost while the collector is away.
const QUEUE: usize = 2048;
const BYTES: usize = 4 * 1024 * 1024;
const BATCH: usize = 256;
const GATHER: Duration = Duration::from_secs(1);
const ANSWER: Duration = Duration::from_secs(3);
const AWAY: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub(crate) struct Sender {
    rows: mpsc::Sender<Row>,
    lost: Arc<AtomicU64>,
    told: Arc<Told>,
    /// Of the queue and of the batch on its way.
    held: Arc<AtomicUsize>,
}

/// Since the start of the service, for a person who asks.
#[derive(Default)]
struct Told {
    arrived: AtomicU64,
    batches: AtomicU64,
    lost: AtomicU64,
    last_ms: AtomicU64,
}

impl Sender {
    /// Records that arrived, in how many batches, records lost, and when the
    /// last ones arrived.
    pub(crate) fn told(&self) -> [u64; 4] {
        let told = &self.told;
        let read = |n: &AtomicU64| n.load(Relaxed);
        [&told.arrived, &told.batches, &told.lost, &told.last_ms].map(read)
    }
    pub(crate) fn put(&self, row: Row) {
        let row = row.bounded();
        let size = row.size();
        let fits = self.held.fetch_add(size, Relaxed) + size <= BYTES;
        if !fits || self.rows.try_send(row).is_err() {
            self.held.fetch_sub(size, Relaxed);
            self.lost.fetch_add(1, Relaxed);
            self.told.lost.fetch_add(1, Relaxed);
        }
    }
}

pub(crate) fn start(socket: PathBuf) -> Sender {
    let (rows, queue) = mpsc::channel(QUEUE);
    let lost = Arc::new(AtomicU64::new(0));
    let held = Arc::new(AtomicUsize::new(0));
    let told = Arc::new(Told::default());
    tokio::spawn(run(socket, queue, lost.clone(), held.clone(), told.clone()));
    Sender {
        rows,
        lost,
        told,
        held,
    }
}

async fn run(
    socket: PathBuf,
    mut queue: mpsc::Receiver<Row>,
    lost: Arc<AtomicU64>,
    held: Arc<AtomicUsize>,
    told: Arc<Told>,
) {
    let version = crate::host::version();
    let mut batch: Vec<Row> = Vec::new();
    let done = |batch: &mut Vec<Row>| {
        held.fetch_sub(batch.iter().map(Row::size).sum(), Relaxed);
        batch.clear();
    };
    loop {
        if batch.is_empty() && queue.recv_many(&mut batch, BATCH).await == 0 {
            return;
        }
        if batch.len() < BATCH {
            sleep(GATHER).await;
            while batch.len() < BATCH {
                let Ok(row) = queue.try_recv() else { break };
                batch.push(row);
            }
        }
        let missing = lost.load(Relaxed);
        match timeout(ANSWER, send(&socket, body(&batch, missing, &version))).await {
            Ok(Ok(())) => {
                told.arrived.fetch_add(batch.len() as u64, Relaxed);
                told.batches.fetch_add(1, Relaxed);
                told.last_ms.store(now_ms(), Relaxed);
                done(&mut batch);
                lost.fetch_sub(missing, Relaxed);
            }
            // It has seen nothing of this batch.
            Ok(Err(Failed::Unsent)) => sleep(AWAY).await,
            // It may have stored them. A second time would count them twice.
            Ok(Err(Failed::Unsure)) | Err(_) => {
                lost.fetch_add(batch.len() as u64, Relaxed);
                told.lost.fetch_add(batch.len() as u64, Relaxed);
                done(&mut batch);
                sleep(AWAY).await;
            }
        }
    }
}

enum Failed {
    Unsent,
    Unsure,
}

async fn send(socket: &Path, body: Vec<u8>) -> Result<(), Failed> {
    let mut line = UnixStream::connect(socket)
        .await
        .map_err(|_| Failed::Unsent)?;
    let head = format!(
        "POST /v1/logs HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let mut answer = [0; 12];
    let exchange = async {
        line.write_all(head.as_bytes()).await?;
        line.write_all(&body).await?;
        line.read_exact(&mut answer).await
    };
    exchange.await.map_err(|_| Failed::Unsure)?;
    if answer == *b"HTTP/1.1 200" {
        Ok(())
    } else {
        Err(Failed::Unsure)
    }
}

fn log(row: &Row) -> Value {
    let attributes: Vec<_> = row.attributes.iter().map(attribute).collect();
    let mut log = json!({
        "timeUnixNano": format!("{}000000", row.at_ms),
        "severityNumber": if row.bad { 17 } else { 9 },
        "eventName": row.event,
        "attributes": attributes,
    });
    if let Some(trace) = &row.trace {
        log["traceId"] = json!(trace);
    }
    if let Some(span) = &row.span {
        log["spanId"] = json!(span);
    }
    log
}

fn attribute((key, value): (&String, &Value)) -> Value {
    let value = match value {
        Value::Number(n) if n.is_u64() || n.is_i64() => json!({"intValue": n.to_string()}),
        Value::Number(n) => json!({"doubleValue": n}),
        Value::Bool(b) => json!({"boolValue": b}),
        other => json!({"stringValue": other.as_str().unwrap_or_default()}),
    };
    json!({"key": key, "value": value})
}

fn body(rows: &[Row], missing: u64, version: &str) -> Vec<u8> {
    let gap = (missing > 0).then(|| {
        log(&Row {
            service: "matrix-next",
            event: "timings.lost",
            at_ms: now_ms(),
            trace: None,
            span: None,
            bad: false,
            attributes: Map::from_iter([("records".to_owned(), json!(missing))]),
        })
    });
    let of = |service: &str| {
        let logs: Vec<_> = rows
            .iter()
            .filter(|r| r.service == service)
            .map(log)
            .chain(gap.clone().filter(|_| service == "matrix-next"))
            .collect();
        json!({
            "resource": {"attributes": [
                {"key": "service.name", "value": {"stringValue": service}},
                // For the rows of a page: the service that took its report.
                {"key": "service.version", "value": {"stringValue": version}},
            ]},
            "scopeLogs": [{"scope": {"name": "matrix.timings", "version": "1"}, "logRecords": logs}],
        })
    };
    json!({"resourceLogs": [of("matrix-next"), of("matrix-next-page")]})
        .to_string()
        .into_bytes()
}
