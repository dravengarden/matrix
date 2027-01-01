//! Reports of a page. The contract admits IDs, numbers and short words only.
use crate::{
    LIMIT, Row,
    generated::{ActionName, Batch, ChangeName, Event},
    hex, now_ms, ship,
};
use axum::http::StatusCode;
use serde_json::{Map, Value, json};

pub(crate) fn take(out: &ship::Sender, body: &[u8]) -> StatusCode {
    if body.len() > LIMIT {
        return StatusCode::PAYLOAD_TOO_LARGE;
    }
    let Ok(batch) = serde_json::from_slice::<Batch>(body) else {
        return StatusCode::UNPROCESSABLE_ENTITY;
    };
    let now = now_ms();
    // The clock of a device can be wrong. How long ago something was is not.
    let when = |at: u64| now.saturating_sub(batch.sent.saturating_sub(at));
    let skew = now as i64 - batch.sent as i64;
    let base = |n: u64| {
        let mut all = Map::new();
        all.insert("page".into(), json!(batch.page));
        all.insert("build".into(), json!(batch.build));
        all.insert("engine".into(), json!(batch.engine));
        all.insert("platform".into(), json!(batch.platform));
        // A report that is repeated replaces the first one.
        all.insert("vela.key".into(), json!(format!("{}.{n}", batch.page)));
        if skew.abs() > 2000 {
            all.insert("clock_skew_ms".into(), json!(skew));
        }
        all
    };
    let trace = |id: &str| hex(id, 32).then(|| id.to_owned());
    for event in &batch.events {
        out.put(match event {
            Event::Asked(e) => {
                let mut all = base(e.n);
                put(&mut all, "http.route", Some(format!("/v1/{}", e.route)));
                put(&mut all, "kind", e.kind.as_ref());
                put(&mut all, "matrix.session.id", e.session.as_ref());
                put(&mut all, "matrix.operation.id", e.operation.as_ref());
                put(&mut all, "attempt", e.attempt);
                put(&mut all, "waited_ms", e.waited);
                put(&mut all, "stalled_ms", e.stalled);
                put(&mut all, "connecting_ms", e.connecting);
                put(&mut all, "first_byte_ms", e.first);
                put(&mut all, "duration_ms", Some(e.ms));
                put(&mut all, "bytes", e.bytes);
                put(&mut all, "http.response.status_code", e.status);
                put(&mut all, "outcome", Some(&e.outcome));
                put(&mut all, "reason", e.reason.as_ref());
                put(&mut all, "purpose", e.purpose.as_ref());
                let good = e.outcome.as_str() == "ok";
                Row {
                    service: "matrix-next-page",
                    event: if good {
                        "network.http_completed"
                    } else {
                        "network.http_failed"
                    },
                    at_ms: when(e.at),
                    trace: trace(&e.trace),
                    span: hex(&e.span, 16).then(|| e.span.clone()),
                    bad: false,
                    attributes: all,
                }
            }
            Event::Action(e) => {
                let mut all = base(e.n);
                put(&mut all, "matrix.session.id", e.session.as_ref());
                put(&mut all, "duration_ms", Some(e.ms));
                put(&mut all, "outcome", Some(&e.outcome));
                put(&mut all, "reason", e.reason.as_ref());
                put(&mut all, "source", e.source.as_ref());
                for stage in &e.stages {
                    put(&mut all, &format!("{}_ms", stage.name), Some(stage.ms));
                }
                Row {
                    service: "matrix-next-page",
                    event: match e.name {
                        ActionName::AppOpen => "app.open",
                        ActionName::LineOpen => "line.open",
                        ActionName::SessionSwitch => "session.switch",
                        ActionName::Scrollback => "transcript.scrollback",
                    },
                    at_ms: when(e.at),
                    trace: trace(&e.trace),
                    span: None,
                    bad: false,
                    attributes: all,
                }
            }
            Event::Change(e) => {
                let mut all = base(e.n);
                put(&mut all, "state", Some(&e.name));
                put(&mut all, "reason", e.reason.as_ref());
                put(&mut all, "duration_ms", e.ms);
                Row {
                    service: "matrix-next-page",
                    event: match e.name {
                        ChangeName::LineClosed => "network.ws.lifecycle",
                        _ => "network.connectivity",
                    },
                    at_ms: when(e.at),
                    trace: trace(&e.trace),
                    span: None,
                    bad: false,
                    attributes: all,
                }
            }
            Event::Fault(e) => {
                let mut all = base(e.n);
                put(&mut all, "code", Some(&e.code));
                put(&mut all, "count", Some(e.count));
                Row {
                    service: "matrix-next-page",
                    event: "page.fault",
                    at_ms: when(e.at),
                    trace: trace(&e.trace),
                    span: None,
                    bad: matches!(e.level.as_str(), "error" | "critical"),
                    attributes: all,
                }
            }
            Event::Smooth(e) => {
                let mut all = base(e.n);
                put(&mut all, "during", Some(&e.during));
                put(&mut all, "duration_ms", Some(e.ms));
                put(&mut all, "tasks", e.tasks);
                put(&mut all, "blocked_ms", e.blocked);
                put(&mut all, "worst_ms", Some(e.worst));
                put(&mut all, "frames", e.frames);
                put(&mut all, "late_frames", e.late);
                put(&mut all, "input_ms", e.input);
                Row {
                    service: "matrix-next-page",
                    event: "page.smooth",
                    at_ms: when(e.at),
                    trace: trace(&e.trace),
                    span: None,
                    bad: false,
                    attributes: all,
                }
            }
        });
    }
    if batch.dropped > 0 {
        let mut all = base(0);
        all.remove("vela.key");
        put(&mut all, "records", Some(batch.dropped));
        out.put(Row {
            service: "matrix-next-page",
            event: "signals.client_dropped",
            at_ms: now,
            trace: None,
            span: None,
            bad: false,
            attributes: all,
        });
    }
    StatusCode::NO_CONTENT
}

fn put<T: serde::Serialize>(all: &mut Map<String, Value>, name: &str, value: Option<T>) {
    if let Some(value) = value {
        all.insert(name.into(), json!(value));
    }
}
