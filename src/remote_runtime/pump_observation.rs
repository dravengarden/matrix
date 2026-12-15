//! Bounded runtime delivery and content-free attribution of tunnel stalls.
//! Only the serial processor enters phases. The socket reader records reads independently.

use crate::runtime_wire::{Frame, FrameReader};
use parking_lot::Mutex;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
    time::Duration,
};
use tokio::{
    sync::{Semaphore, mpsc},
    time::Instant,
};
// Each side of the socket has its own allowance. Together they retain at most
// 2048 queued frames / 128 MiB encoded. In-flight frames (including
// WebSocket lookahead) have the wire cap. Startup settlement has one
// additional allowance until the serial processor consumes its prefix.
pub(super) const QUEUE_FRAMES: usize = 1024;
pub(super) const QUEUE_BYTES: usize = 2 * crate::runtime_wire::MAX_FRAME_BYTES;

#[derive(Default)]
struct Backlog {
    pending: VecDeque<(Instant, usize)>,
    bytes: usize,
}

#[derive(Clone, Default)]
pub struct QueueGauge(Arc<Mutex<Backlog>>);

impl QueueGauge {
    pub fn snapshot(&self) -> (usize, usize, u64) {
        let queue = self.0.lock();
        (
            queue.pending.len(),
            queue.bytes,
            queue
                .pending
                .front()
                .map_or(0, |(at, _)| millis(at.elapsed())),
        )
    }
}

type Entry<T> = (T, tokio::sync::OwnedSemaphorePermit);

pub struct DeliverySender<T> {
    tx: mpsc::Sender<Entry<T>>,
    bytes: Arc<Semaphore>,
    gauge: QueueGauge,
}

pub struct DeliveryReceiver<T> {
    rx: mpsc::Receiver<Entry<T>>,
    pub gauge: QueueGauge,
}

pub fn delivery_queue<T>() -> (DeliverySender<T>, DeliveryReceiver<T>) {
    bounded_queue(QUEUE_FRAMES, QUEUE_BYTES)
}

fn bounded_queue<T>(frames: usize, bytes: usize) -> (DeliverySender<T>, DeliveryReceiver<T>) {
    let (tx, rx) = mpsc::channel(frames);
    let gauge = QueueGauge::default();
    (
        DeliverySender {
            tx,
            bytes: Arc::new(Semaphore::new(bytes)),
            gauge: gauge.clone(),
        },
        DeliveryReceiver { rx, gauge },
    )
}

impl<T> DeliverySender<T> {
    pub async fn send(&self, value: T, bytes: usize) -> anyhow::Result<()> {
        anyhow::ensure!(
            bytes <= crate::runtime_wire::MAX_FRAME_BYTES,
            "runtime frame too large"
        );
        let slot = self
            .tx
            .reserve()
            .await
            .map_err(|error| anyhow::anyhow!("runtime queue closed: {error}"))?;
        let permit = self
            .bytes
            .clone()
            .acquire_many_owned(u32::try_from(bytes)?)
            .await?;
        let mut queue = self.gauge.0.lock();
        queue.pending.push_back((Instant::now(), bytes));
        queue.bytes += bytes;
        slot.send((value, permit));
        Ok(())
    }
}

impl<T> DeliveryReceiver<T> {
    pub async fn recv(&mut self) -> Option<T> {
        std::future::poll_fn(|cx| {
            let mut queue = self.gauge.0.lock();
            self.rx.poll_recv(cx).map(|item| {
                item.map(|(value, _permit)| {
                    let (_, bytes) = queue.pending.pop_front().expect("one record per frame");
                    queue.bytes -= bytes;
                    value
                })
            })
        })
        .await
    }
}

// FrameReader owns the wire buffer (including any partial header left by
// settlement). Count the canonical JSON bytes without allocating another copy.
pub(super) fn encoded_bytes(frame: &Frame) -> anyhow::Result<usize> {
    struct Counter(usize);
    impl std::io::Write for Counter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 += buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter(0);
    serde_json::to_writer(&mut counter, frame)?;
    Ok(counter.0)
}

pub(super) struct Ingress {
    reader: tokio::task::JoinSet<anyhow::Result<()>>,
    queue: DeliveryReceiver<Frame>,
}

impl Ingress {
    // Dropping the processor aborts the reader, including a blocked enqueue.
    pub(super) fn start<R: tokio::io::AsyncRead + Unpin + Send + 'static>(
        mut reader: FrameReader<R>,
        pump: &PumpObservation,
    ) -> Self {
        let (tx, queue) = delivery_queue();
        let mut tasks = tokio::task::JoinSet::new();
        let observer = pump.clone();
        pump.0.lock().delivery.ingress = queue.gauge.clone();
        tasks.spawn(async move {
            while let Some(frame) = reader.next().await? {
                observer.0.lock().delivery.last_read = Some(Instant::now());
                let bytes = encoded_bytes(&frame)?;
                tx.send(frame, bytes).await?;
            }
            anyhow::bail!("Machine broker closed")
        });
        Self {
            reader: tasks,
            queue,
        }
    }

    pub(super) async fn next(&mut self) -> anyhow::Result<Frame> {
        if let Some(frame) = self.queue.recv().await {
            return Ok(frame);
        }
        self.reader
            .join_next()
            .await
            .expect("one ingress reader")??;
        anyhow::bail!("Machine broker reader stopped")
    }

    pub(super) fn has_backlog(&self) -> bool {
        !self.queue.rx.is_empty()
    }
}

impl super::RemoteRuntime {
    pub fn delivery_observer(&self) -> PumpObservation {
        self.shared.pump_observation.clone()
    }
}

const SLOW_PHASE: Duration = Duration::from_secs(2);
const RECENT_PHASE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndedPumpPhase {
    pub phase: &'static str,
    pub duration_ms: u64,
    pub ended_ago_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PumpProgress {
    pub phase: &'static str,
    pub duration_ms: u64,
    pub recent_slow: Option<EndedPumpPhase>,
    pub worker_stage: Option<WorkerStageProgress>,
    pub recent_worker_stage: Option<EndedPumpPhase>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkerStageProgress {
    pub phase: &'static str,
    pub duration_ms: u64,
}

pub(super) enum WorkerStage {
    AdvanceGate,
    Hydration,
    TaskDelivery,
    Projection,
    Ack,
}

impl WorkerStage {
    fn label(self) -> &'static str {
        match self {
            Self::AdvanceGate => "advance_gate",
            Self::Hydration => "hydration",
            Self::TaskDelivery => "task_delivery",
            Self::Projection => "projection_settlement",
            Self::Ack => "ack",
        }
    }
}

struct Progress {
    phase: &'static str,
    since: Instant,
    last_slow: Option<(&'static str, Duration, Instant)>,
}

impl Progress {
    fn new(phase: &'static str, now: Instant) -> Self {
        Self {
            phase,
            since: now,
            last_slow: None,
        }
    }

    fn enter(&mut self, phase: &'static str, now: Instant) {
        let elapsed = now.saturating_duration_since(self.since);
        if self.phase != "waiting" && elapsed >= SLOW_PHASE {
            self.last_slow = Some((self.phase, elapsed, now));
        }
        self.phase = phase;
        self.since = now;
    }

    fn duration_ms(&self, now: Instant) -> u64 {
        millis(now.saturating_duration_since(self.since))
    }

    fn recent_slow(&self, now: Instant) -> Option<EndedPumpPhase> {
        self.last_slow.and_then(|(phase, duration, end)| {
            let age = now.saturating_duration_since(end);
            (age <= RECENT_PHASE).then(|| EndedPumpPhase {
                phase,
                duration_ms: millis(duration),
                ended_ago_ms: millis(age),
            })
        })
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[derive(Default)]
struct Delivery {
    last_read: Option<Instant>,
    last_stage: Option<Instant>,
    stages: BTreeMap<&'static str, Duration>,
    ingress: QueueGauge,
}

struct DeliveryProgress {
    pub last_read: Option<Instant>,
    pub last_stage: Option<Instant>,
    pub stages: BTreeMap<&'static str, Duration>,
    pub backlog: (usize, usize, u64),
}

struct Phases {
    delivery: Delivery,
    pump: Progress,
    worker: Progress,
}

impl Phases {
    fn transition_worker(&mut self, next: &'static str, now: Instant) {
        if self.worker.phase != "waiting" {
            let elapsed = now.duration_since(self.worker.since);
            *self.delivery.stages.entry(self.worker.phase).or_default() += elapsed;
            self.delivery.last_stage = Some(now);
        }
        self.worker.enter(next, now);
    }

    fn new(now: Instant) -> Self {
        Self {
            delivery: Delivery::default(),
            pump: Progress::new("bootstrap", now),
            worker: Progress::new("waiting", now),
        }
    }

    fn snapshot(&self, now: Instant) -> PumpProgress {
        PumpProgress {
            phase: self.pump.phase,
            duration_ms: self.pump.duration_ms(now),
            recent_slow: self.pump.recent_slow(now),
            worker_stage: (self.worker.phase != "waiting").then(|| WorkerStageProgress {
                phase: self.worker.phase,
                duration_ms: self.worker.duration_ms(now),
            }),
            recent_worker_stage: self.worker.recent_slow(now),
        }
    }
}

#[derive(Clone)]
pub struct PumpObservation(Arc<Mutex<Phases>>);

#[must_use]
pub(super) struct PhaseGuard<'a> {
    observer: &'a PumpObservation,
    resume_worker: Option<&'static str>,
}

impl Drop for PhaseGuard<'_> {
    fn drop(&mut self) {
        let mut phases = self.observer.0.lock();
        let now = Instant::now();
        if let Some(previous) = self.resume_worker {
            phases.transition_worker(previous, now);
        } else {
            phases.pump.enter("waiting", now);
        }
    }
}

impl Default for PumpObservation {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Phases::new(Instant::now()))))
    }
}

impl PumpObservation {
    /// Write a complete length-prefixed wire frame. The caller must retire
    /// the writer on any error, since a prefix may already be on the stream.
    pub async fn write_packet<W: tokio::io::AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        wire: &[u8],
        frame_kind: &'static str,
        gauge: &QueueGauge,
        machine: &str,
    ) -> anyhow::Result<()> {
        use anyhow::Context as _;
        use tokio::io::AsyncWriteExt as _;
        const WARN: Duration = Duration::from_secs(5);
        const STUCK: Duration = Duration::from_secs(30);
        let encoded_bytes = wire.len().checked_sub(4).context("missing frame header")?;
        let start = Instant::now();
        // Keep polling the same write across warnings. On failure the caller
        // drops the stream, even if only part of the length prefix was sent.
        let write = async {
            writer.write_all(wire).await?;
            writer.flush().await
        };
        tokio::pin!(write);
        loop {
            let result = tokio::time::timeout(WARN, &mut write).await;
            if start.elapsed() < WARN
                && let Ok(done) = result
            {
                return done.context("writing Machine runtime frame");
            }
            let progress = self.delivery_progress();
            let (frames, bytes, oldest) = gauge.snapshot();
            let (inner_frames, inner_bytes, inner_oldest) = progress.backlog;
            let idle = start
                .max(progress.last_read.unwrap_or(start))
                .max(progress.last_stage.unwrap_or(start))
                .elapsed();
            tracing::warn!(
                machine, frame_kind, encoded_bytes,
                write_elapsed_ms = start.elapsed().as_millis(),
                queue_frames = frames + inner_frames, queue_bytes = bytes + inner_bytes,
                oldest_frame_ms = oldest.max(inner_oldest),
                last_runtime_read_ago_ms = ?progress.last_read.map(|t| t.elapsed().as_millis()),
                idle_ms = idle.as_millis(), stage_durations = ?progress.stages,
                "Slow Machine runtime delivery"
            );
            if let Ok(done) = result {
                return done.context("writing Machine runtime frame");
            }
            anyhow::ensure!(
                idle < STUCK,
                "Machine runtime reader made no progress for 30s"
            );
        }
    }

    fn delivery_progress(&self) -> DeliveryProgress {
        let phases = self.0.lock();
        let mut stages = phases.delivery.stages.clone();
        if phases.worker.phase != "waiting" {
            *stages.entry(phases.worker.phase).or_default() += phases.worker.since.elapsed();
        }
        DeliveryProgress {
            last_read: phases.delivery.last_read,
            last_stage: phases.delivery.last_stage,
            stages,
            backlog: phases.delivery.ingress.snapshot(),
        }
    }

    pub(super) fn enter(&self, phase: &'static str) -> PhaseGuard<'_> {
        self.0.lock().pump.enter(phase, Instant::now());
        PhaseGuard {
            observer: self,
            resume_worker: None,
        }
    }

    pub(super) fn enter_worker(&self, stage: WorkerStage) -> PhaseGuard<'_> {
        let mut phases = self.0.lock();
        let previous = phases.worker.phase;
        phases.transition_worker(stage.label(), Instant::now());
        PhaseGuard {
            observer: self,
            resume_worker: Some(previous),
        }
    }

    pub(super) fn snapshot(&self) -> PumpProgress {
        self.0.lock().snapshot(Instant::now())
    }
}

// Keep the original awaited future in the pump. An async wrapper around it
// duplicates its large coroutine state; a synchronous guard adds no future
// allocation or second frame buffer. Drop also ends an interrupted phase.
macro_rules! observe_phase {
    ($pump:expr, $phase:expr, $work:expr) => {{
        let _phase = $pump.enter($phase);
        $work.await
    }};
}
pub(super) use observe_phase;

pub fn frame_phase(frame: &crate::runtime_wire::Frame) -> &'static str {
    match frame {
        Frame::WorkerEvent { .. } => "worker_event",
        Frame::BtwEvent { .. } => "btw_event",
        Frame::CommandAck { .. } => "command_ack",
        Frame::Snapshot { .. } => "snapshot",
        Frame::Welcome { .. } => "welcome",
        Frame::Heartbeat => "heartbeat",
        Frame::ProviderCustodyRemoved { .. } => "provider_custody_removed",
        Frame::ExecutionRequest { .. } => "execution_request",
        Frame::ExecutionReply { .. } => "execution_reply",
        Frame::PostEditInspectRequest { .. } => "post_edit_inspect_request",
        Frame::PostEditInspectReply { .. } => "post_edit_inspect_reply",
        Frame::Hello { .. } => "hello",
        Frame::Reject { .. } => "reject",
        Frame::CoreCommand { .. } => "core_command",
        Frame::WorkerCommand { .. } => "worker_command",
        Frame::Ack { .. } => "ack",
        Frame::Replay { .. } => "replay",
        Frame::CrashedDrainCompleted { .. } => "crashed_drain_completed",
        Frame::CrashedDrainAborted { .. } => "crashed_drain_aborted",
        Frame::CrashedWorkerDrained { .. } => "crashed_worker_drained",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Event, Hub};
    use crate::remote_runtime::{RemoteRuntime, RuntimeHighwaters, handle_frame};
    use crate::runtime_wire::{RuntimeEvent, read_frame, write_frame};

    fn worker_event(runtime_seq: u64) -> Frame {
        Frame::WorkerEvent {
            agent_no: None,
            session_id: "ingress".into(),
            worker_epoch: "epoch-1".into(),
            runtime_seq,
            event: RuntimeEvent::TurnEnded {
                turn_id: format!("turn-{runtime_seq}"),
                stop_reason: "end_turn".into(),
                usage: None,
            },
            diagnostics: vec![],
        }
    }

    fn ingress_hub() -> Hub {
        let hub = Hub::new();
        hub.create_local_session(
            "ingress".into(),
            "antigravity".into(),
            "/tmp".into(),
            "ingress".into(),
            crate::model::SessionOrigin::Web,
            false,
        );
        hub
    }

    fn test_runtime(hub: &Hub) -> Arc<RemoteRuntime> {
        let mut snap = super::super::tests::snapshot("ingress");
        snap.last_runtime_seq = 0;
        RemoteRuntime::for_test(hub.clone(), vec![snap])
    }

    #[tokio::test(start_paused = true)]
    async fn ingress_drains_during_repeated_advance_gate_stalls_and_preserves_ack_order() {
        let hub = ingress_hub();
        let runtime = test_runtime(&hub);
        let pump = runtime.delivery_observer();
        let (reader, mut writer) = tokio::io::duplex(8);
        let mut ingress = Ingress::start(FrameReader::new(reader), &pump);
        let gate = hub.agent_advance_gate("ingress");
        let mut written = Vec::new();
        let mut expected_ms = 0;
        write_frame(&mut writer, &worker_event(1)).await.unwrap();
        for seq in 1..=12 {
            let hold = gate.lock().await;
            let frame = ingress.next().await.unwrap();
            assert_eq!(frame, worker_event(seq));
            let mut work = Box::pin(handle_frame(&runtime.shared, frame, &mut written));
            assert!(futures::poll!(&mut work).is_pending());
            assert_eq!(
                runtime.pump_progress().worker_stage.unwrap().phase,
                "advance_gate"
            );
            if seq == 1 {
                for next in 2..=12 {
                    write_frame(&mut writer, &worker_event(next)).await.unwrap();
                }
                write_frame(&mut writer, &Frame::Heartbeat).await.unwrap();
                // Completing the heartbeat write requires the reader to have
                // consumed every preceding event on the tiny duplex stream.
                assert!(pump.delivery_progress().backlog.0 >= 11);
            }
            let ms = [3500, 3000, 4000][usize::try_from(seq - 1).unwrap() % 3];
            tokio::time::advance(Duration::from_millis(ms)).await;
            expected_ms += ms;
            drop(hold);
            work.await.unwrap();
        }
        assert_eq!(ingress.next().await.unwrap(), Frame::Heartbeat);
        let progress = pump.delivery_progress();
        assert_eq!(progress.backlog, (0, 0, 0));
        assert_eq!(
            progress.stages["advance_gate"],
            Duration::from_millis(expected_ms)
        );
        let mut acks = written.as_slice();
        for runtime_seq in 1..=12 {
            assert_eq!(
                read_frame(&mut acks).await.unwrap(),
                Some(Frame::Ack {
                    session_id: "ingress".into(),
                    worker_epoch: "epoch-1".into(),
                    runtime_seq,
                })
            );
        }
        assert!(acks.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn slow_partial_write_survives_stage_progress_past_watchdog() {
        let pump = PumpObservation::default();
        let (mut reader, mut writer) = tokio::io::duplex(2);
        let mut wire = Vec::new();
        write_frame(&mut wire, &worker_event(1)).await.unwrap();
        let gauge = QueueGauge::default();
        let mut write =
            Box::pin(pump.write_packet(&mut writer, &wire, "worker_event", &gauge, "test"));
        assert!(futures::poll!(&mut write).is_pending());
        for _ in 0..12 {
            let stage = pump.enter_worker(WorkerStage::AdvanceGate);
            tokio::time::advance(Duration::from_millis(3500)).await;
            drop(stage);
            assert!(futures::poll!(&mut write).is_pending());
        }
        let (sent, frame) = tokio::join!(write, read_frame(&mut reader));
        sent.unwrap();
        assert_eq!(frame.unwrap(), Some(worker_event(1)));
    }

    #[tokio::test(start_paused = true)]
    async fn bounded_delivery_waits_for_both_frame_and_byte_capacity() {
        for (count, bytes) in [(2, 100), (5, 10)] {
            let (tx, mut rx) = bounded_queue(count, bytes);
            tx.send(1, 5).await.unwrap();
            tx.send(2, 5).await.unwrap();
            let mut pending = Box::pin(tx.send(3, 5));
            assert!(futures::poll!(&mut pending).is_pending());
            tokio::time::advance(Duration::from_secs(4)).await;
            assert_eq!(rx.gauge.snapshot(), (2, 10, 4000));
            assert_eq!(rx.recv().await, Some(1));
            pending.await.unwrap();
            assert_eq!(rx.recv().await, Some(2));
            assert_eq!(rx.recv().await, Some(3));
            assert_eq!(rx.gauge.snapshot(), (0, 0, 0));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn failed_ack_replays_once_and_advances_cumulative_ack() {
        let hub = ingress_hub();
        let highwaters = Arc::new(RuntimeHighwaters::new());
        let first = test_runtime(&hub);
        first.attach_highwaters(Arc::clone(&highwaters));
        let (peer, mut broken) = tokio::io::duplex(1);
        drop(peer);
        assert!(
            handle_frame(&first.shared, worker_event(1), &mut broken)
                .await
                .is_err()
        );
        first.disconnect();
        let replacement = test_runtime(&hub);
        replacement.attach_highwaters(highwaters);
        let mut bytes = Vec::new();
        for seq in 1..=2 {
            handle_frame(&replacement.shared, worker_event(seq), &mut bytes)
                .await
                .unwrap();
            let history = hub.history_page("ingress", u64::MAX).unwrap().0;
            assert_eq!(
                history
                    .iter()
                    .filter(|e| matches!(e.event, Event::TurnEnd { .. }))
                    .count(),
                usize::try_from(seq).unwrap()
            );
        }
        let mut acks = bytes.as_slice();
        for runtime_seq in 1..=2 {
            assert_eq!(
                read_frame(&mut acks).await.unwrap(),
                Some(Frame::Ack {
                    session_id: "ingress".into(),
                    worker_epoch: "epoch-1".into(),
                    runtime_seq,
                })
            );
        }
        assert!(acks.is_empty());
    }

    #[test]
    fn runtime_pump_progress_attributes_pending_and_recent_ended_stall() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut phases = Phases::new(start);
        phases.pump.enter("send_pending", at(1));
        assert_eq!(
            phases.snapshot(at(16)),
            PumpProgress {
                phase: "send_pending",
                duration_ms: 15_000,
                recent_slow: None,
                worker_stage: None,
                recent_worker_stage: None,
            }
        );
        phases.pump.enter("waiting", at(17));
        phases.pump.enter("worker_event", at(18));
        assert_eq!(
            phases.snapshot(at(19)).recent_slow,
            Some(EndedPumpPhase {
                phase: "send_pending",
                duration_ms: 16_000,
                ended_ago_ms: 2_000,
            })
        );
        phases.pump.enter("waiting", at(19));
        assert_eq!(phases.snapshot(at(48)).recent_slow, None);
        // Ordinary idle/read wait is not a completed processing stall.
        phases.pump.enter("heartbeat", at(58));
        assert_eq!(phases.snapshot(at(58)).recent_slow, None);
    }
    #[test]
    fn runtime_worker_stage_keeps_independent_slow_history() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut phases = Phases::new(start);
        phases.pump.enter("worker_event", at(1));
        phases.worker.enter(WorkerStage::AdvanceGate.label(), at(1));
        phases.worker.enter("waiting", at(5));
        phases.worker.enter(WorkerStage::Hydration.label(), at(5));
        let current = phases.snapshot(at(8));
        assert_eq!((current.phase, current.duration_ms), ("worker_event", 7000));
        assert_eq!(current.worker_stage.unwrap().phase, "hydration");
        assert_eq!(current.recent_worker_stage.unwrap().phase, "advance_gate");
        phases.worker.enter("waiting", at(8));
        phases.pump.enter("waiting", at(8));
        let ended = phases.snapshot(at(10));
        assert!(ended.worker_stage.is_none());
        assert_eq!(ended.recent_slow.unwrap().duration_ms, 7000);
        assert_eq!(ended.recent_worker_stage.unwrap().duration_ms, 3000);
        assert!(phases.snapshot(at(39)).recent_worker_stage.is_none());
    }
}
