//! Best effort only. Neither the queue nor the ledger depends on this state.
//! Match returned diagnostics to a nonce issued for this session and attempt.
use aside::Mutex;
use clock::Instant;
use machine_wire::{SpanRecord, TraceCarrier, TraceContext};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicU16, Ordering},
    },
    time::Duration,
};
use timings::{
    Timings,
    runtime::{Measurement, ResultCode, Stage},
};

const LIMIT: usize = 2048;
const DAY: Duration = Duration::from_secs(86400);

#[derive(Default)]
struct Recent<T> {
    order: VecDeque<(String, String)>,
    values: BTreeMap<(String, String), T>,
}
impl<T> Recent<T> {
    fn put(&mut self, key: (String, String), value: T) {
        if self.values.insert(key.clone(), value).is_none() {
            self.order.push_back(key);
            if self.order.len() > LIMIT
                && let Some(old) = self.order.pop_front()
            {
                self.values.remove(&old);
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct Traces {
    out: Timings,
    inner: Arc<Mutex<State>>,
}
struct State {
    queue: Recent<Journey>,
    attempts: Recent<Journey>,
}
#[derive(Clone, Default)]
pub(crate) struct Journey {
    session: String,
    operation: String,
    trace: String,
    span: String,
    nonce: String,
    pub(super) start: Option<Instant>,
    stages: u8,
    dispatch: Arc<AtomicU16>,
}

fn random() -> Option<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(format!("{:032x}", u128::from_be_bytes(bytes)))
}

impl Journey {
    fn new(session: &str, item: &str) -> Option<Self> {
        Some(Self {
            session: session.into(),
            operation: item.strip_prefix("command:").unwrap_or(item).into(),
            trace: timings::runtime::current_trace().or_else(random)?,
            span: random()?[..16].into(),
            nonce: random()?,
            start: Some(Instant::now()),
            stages: 0,
            dispatch: Default::default(),
        })
    }
    // Sweeps clone a journey. Share these flags only within the same attempt.
    pub(super) fn first(&self, stage: Stage, code: ResultCode) -> bool {
        let offset = match stage {
            Stage::Bind => 0,
            Stage::Start => 5,
            Stage::Delivery => 10,
            _ => return true,
        };
        let bit = 1
            << (offset
                + match code {
                    ResultCode::Waiting => 0,
                    ResultCode::Ok => 1,
                    ResultCode::Unknown => 2,
                    ResultCode::Error => 3,
                    ResultCode::Cancelled => 4,
                });
        self.dispatch.fetch_or(bit, Ordering::Relaxed) & bit == 0
    }
    fn carrier(&self) -> TraceCarrier {
        TraceCarrier {
            context: TraceContext {
                traceparent: format!("00-{}-{}-01", self.trace, self.span),
                correlation_id: self.nonce.clone(),
            },
            machine_dispatch: None,
        }
    }
    fn returned<'a>(&'a mut self, s: &'a SpanRecord) -> Option<Measurement<'a>> {
        use machine_wire::Stage as Wire;
        let (bit, stage) = match s.stage {
            Wire::MachineDispatch => (1, Stage::MachineDispatch),
            Wire::WorkerQueue => (2, Stage::WorkerQueue),
            Wire::WorkerPrompt => (4, Stage::WorkerPrompt),
            Wire::WorkerFirstOutput => (8, Stage::FirstOutput),
            _ => return None,
        };
        let span = s
            .context
            .traceparent
            .strip_prefix("00-")?
            .strip_prefix(&self.trace)?
            .strip_prefix('-')?
            .strip_suffix("-01")?;
        let valid = |v: &str| {
            v.len() == 16
                && v.bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                && v != "0000000000000000"
        };
        let duration = Duration::from_nanos(s.duration_ns);
        if self.stages & bit != 0
            || self.start?.elapsed() > DAY
            || !valid(span)
            || !valid(&s.parent_span_id)
            || s.parent_span_id == span
            || s.started_ns == 0
            || s.started_ns.checked_add(s.duration_ns).is_none()
            || duration > DAY
            || s.context.correlation_id != self.nonce
        {
            return None;
        }
        self.stages |= bit;
        let code = match s.outcome {
            machine_wire::Outcome::Ok => ResultCode::Ok,
            machine_wire::Outcome::Error => ResultCode::Error,
            machine_wire::Outcome::Cancelled => ResultCode::Cancelled,
        };
        Some(Measurement {
            session: &self.session,
            operation: &self.operation,
            trace: &self.trace,
            span: &s.context.traceparent[36..52],
            stage,
            code,
            at_ms: s.started_ns / 1_000_000,
            duration,
        })
    }
}

/// The line of one Machine, from its proof to its end. It reports when dropped,
/// so also when a stop or an error ends it.
pub(crate) struct MachineLine {
    out: Timings,
    /// Its place in the sorted list of the configuration. Never its name.
    number: u64,
    since: Instant,
    pub(crate) end: &'static str,
}
impl Drop for MachineLine {
    fn drop(&mut self) {
        let lived = self.since.elapsed().as_millis() as u64;
        self.out.note(
            "machine.line",
            false,
            &[("state", "down"), ("reason", self.end)],
            &[("machine", self.number), ("duration_ms", lived)],
        );
    }
}

impl Traces {
    /// A Machine is connected again, after `away_ms`.
    pub(crate) fn machine(&self, number: u64, away_ms: u64) -> MachineLine {
        self.out.note(
            "machine.line",
            false,
            &[("state", "up")],
            &[("machine", number), ("away_ms", away_ms)],
        );
        MachineLine {
            out: self.out.clone(),
            number,
            since: Instant::now(),
            end: "ended",
        }
    }
    pub(crate) fn timings(&self) -> &Timings {
        &self.out
    }
    pub(crate) fn new(out: Timings) -> Self {
        Self {
            out,
            inner: Arc::new(Mutex::new(State {
                queue: Recent::default(),
                attempts: Recent::default(),
            })),
        }
    }
    pub(super) fn queued(&self, session: &str, item: &str) {
        if let Some(j) = Journey::new(session, item)
            && let Ok(mut state) = self.inner.try_lock()
        {
            state.queue.put((session.into(), item.into()), j);
        }
    }
    pub(super) fn attempt(&self, session: &str, item: &str, id: &str) -> Option<Journey> {
        let mut state = self.inner.try_lock().ok()?;
        let key = (session.into(), id.into());
        if let Some(j) = state.attempts.values.get(&key) {
            return Some(j.clone());
        }
        let mut j = state
            .queue
            .values
            .get(&(session.into(), item.into()))
            .cloned()
            .or_else(|| Journey::new(session, item))?;
        j.nonce = random()?;
        j.dispatch = Default::default();
        state.attempts.put(key, j.clone());
        Some(j)
    }
    pub(crate) fn carrier(&self, session: &str, id: &str) -> Option<TraceCarrier> {
        self.inner
            .try_lock()
            .ok()?
            .attempts
            .values
            .get(&(session.into(), id.into()))
            .map(Journey::carrier)
    }
    pub(crate) fn diagnostics(&self, session: &str, records: &[SpanRecord]) {
        if records.is_empty() || records.len() > 4 {
            return;
        }
        if let Ok(mut state) = self.inner.try_lock() {
            for record in records {
                if let Some(j) = state
                    .attempts
                    .values
                    .values_mut()
                    .find(|j| j.session == session && j.nonce == record.context.correlation_id)
                    && let Some(m) = j.returned(record)
                {
                    self.out.runtime(m);
                }
            }
        }
    }
    pub(crate) fn emit(&self, j: Option<&Journey>, stage: Stage, code: ResultCode, since: Instant) {
        self.interval(j, stage, code, since, Instant::now());
    }
    pub(super) fn interval(
        &self,
        j: Option<&Journey>,
        stage: Stage,
        code: ResultCode,
        since: Instant,
        end: Instant,
    ) {
        let duration = end.saturating_duration_since(since);
        let blank = Journey::default();
        let j = j.unwrap_or(&blank);
        self.out.runtime(Measurement {
            session: &j.session,
            operation: &j.operation,
            trace: &j.trace,
            span: &j.span,
            stage,
            code,
            at_ms: timings::now_ms().saturating_sub(since.elapsed().as_millis() as u64),
            duration,
        });
    }
}

#[test]
fn worker_timings_require_the_issued_context_and_are_counted_once() {
    let mut j = Journey::new("n-session", "command:op-1").unwrap();
    let mut context = j.carrier().context;
    context.traceparent = format!("00-{}-123456789abcdef0-01", j.trace);
    let mut span = SpanRecord {
        context,
        parent_span_id: j.span.clone(),
        stage: machine_wire::Stage::WorkerPrompt,
        started_ns: 1_000_000,
        duration_ns: 3_000_000,
        outcome: machine_wire::Outcome::Ok,
    };
    let good = span.context.correlation_id.clone();
    span.context.correlation_id = "another".into();
    assert!(j.returned(&span).is_none());
    span.context.correlation_id = good;
    let record = j.returned(&span).unwrap();
    assert_eq!(record.session, "n-session");
    assert_eq!(record.operation, "op-1");
    assert_eq!(record.duration, Duration::from_millis(3));
    assert!(j.returned(&span).is_none());
    span.stage = machine_wire::Stage::ControllerDelivery;
    assert!(j.returned(&span).is_none());
    span.stage = machine_wire::Stage::WorkerFirstOutput;
    span.duration_ns = u64::MAX;
    assert!(j.returned(&span).is_none());
}

#[test]
fn old_attempts_leave_at_the_bound() {
    let mut recent = Recent::default();
    for i in 0..=LIMIT {
        recent.put(("n-one".into(), i.to_string()), i);
    }
    assert_eq!(recent.values.len(), LIMIT);
    assert!(!recent.values.contains_key(&("n-one".into(), "0".into())));
}

#[test]
fn repeated_sweeps_keep_each_dispatch_transition_once() {
    let j = Journey::default();
    for stage in [Stage::Bind, Stage::Start, Stage::Delivery] {
        assert!(j.first(stage, ResultCode::Waiting));
        assert!(!j.clone().first(stage, ResultCode::Waiting));
        assert!(j.first(stage, ResultCode::Ok));
        assert!(!j.clone().first(stage, ResultCode::Ok));
    }
}
