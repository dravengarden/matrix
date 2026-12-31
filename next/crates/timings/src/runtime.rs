//! Closed operational vocabulary. No prompt, path, provider detail, Machine
//! name, account or error string crosses this boundary.
use super::*;

#[derive(Clone, Copy)]
pub enum Stage {
    Connect,
    Bind,
    Start,
    Queue,
    Dispatch,
    Delivery,
    MachineDispatch,
    WorkerQueue,
    WorkerPrompt,
    FirstOutput,
}
#[derive(Clone, Copy)]
pub enum ResultCode {
    Ok,
    Error,
    Cancelled,
    Unknown,
    Waiting,
}

impl Stage {
    fn name(self) -> &'static str {
        match self {
            Self::Connect => "cowboy.machine.connect",
            Self::Bind => "cowboy.controller.bind",
            Self::Start => "cowboy.worker.start",
            Self::Queue => "cowboy.controller.queue",
            Self::Dispatch => "cowboy.controller.dispatch",
            Self::Delivery => "cowboy.controller.delivery",
            Self::MachineDispatch => "cowboy.machine.dispatch",
            Self::WorkerQueue => "cowboy.worker.queue",
            Self::WorkerPrompt => "cowboy.worker.prompt",
            Self::FirstOutput => "cowboy.worker.first_output",
        }
    }
}

tokio::task_local! {pub(super) static TRACE: Option<String>;}
pub fn current_trace() -> Option<String> {
    TRACE.try_with(Clone::clone).ok().flatten()
}

pub struct Measurement<'a> {
    pub session: &'a str,
    pub operation: &'a str,
    pub trace: &'a str,
    pub span: &'a str,
    pub stage: Stage,
    pub code: ResultCode,
    pub at_ms: u64,
    pub duration: Duration,
}

impl Timings {
    pub fn runtime(&self, sample: Measurement<'_>) {
        let mut attributes = Map::new();
        for (key, id) in [
            ("matrix.session.id", sample.session),
            ("matrix.operation.id", sample.operation),
        ] {
            if (1..=128).contains(&id.len())
                && id.as_bytes()[0].is_ascii_alphanumeric()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
            {
                attributes.insert(key.into(), json!(id));
            }
        }
        attributes.insert("duration_ms".into(), ms(sample.duration));
        attributes.insert(
            "outcome".into(),
            json!(match sample.code {
                ResultCode::Ok => "ok",
                ResultCode::Error => "error",
                ResultCode::Cancelled => "cancelled",
                ResultCode::Unknown => "unknown",
                ResultCode::Waiting => "waiting",
            }),
        );
        self.out.put(Row {
            service: "matrix-next",
            event: sample.stage.name(),
            at_ms: sample.at_ms,
            trace: Some(sample.trace.into()),
            span: Some(sample.span.into()),
            bad: matches!(sample.code, ResultCode::Error | ResultCode::Unknown),
            attributes,
        });
    }
}
