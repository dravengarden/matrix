//! Reports of a page. The contract admits IDs, numbers and short words only.
use crate::{
    LIMIT, Row,
    generated::{ActionName, Batch, ChangeName, Event},
    hex, ship,
};
use axum::http::StatusCode;
use serde_json::{Map, Value, json};

/// The random part of an ID: a UUID, or 32 to 64 hexadecimal digits.
fn random(text: &str) -> bool {
    let digits = |b: &u8| b.is_ascii_digit() || (b'a'..=b'f').contains(b);
    let uuid = || {
        let sizes = text.split('-').map(str::len);
        sizes.eq([8, 4, 4, 4, 12]) && text.bytes().all(|b| b == b'-' || digits(&b))
    };
    (32..=64).contains(&text.len()) && text.as_bytes().iter().all(digits) || uuid()
}

/// An ID is made by the page or the service: known short words, then the random
/// part. An address, a file name, a token or a name is none, whoever sends it.
/// A page that makes an ID with a new word adds it here, or its rows lack it.
fn session(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("n-") else {
        return false;
    };
    let kind = ["auto-", "c-", "tree-"];
    random(
        kind.iter()
            .find_map(|k| rest.strip_prefix(k))
            .unwrap_or(rest),
    )
}

fn operation(text: &str) -> bool {
    const WORDS: [&str; 15] = [
        "a", "agent", "c", "d", "draft", "e", "end", "f", "p", "paid", "r", "s", "stop", "t", "u",
    ];
    let mut rest = text;
    // `s-c-` stops a turn for the operation `c-`.
    for _ in 0..2 {
        match rest.split_once('-') {
            Some((word, after)) if WORDS.contains(&word) => rest = after,
            _ => break,
        }
    }
    // A later attempt has its number behind.
    let count = |n: &str| (1..=6).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit());
    random(rest) || matches!(rest.rsplit_once('-'), Some((id, n)) if count(n) && random(id))
}

/// As the page reads it from the name of its own file.
fn build(text: &str) -> &str {
    if hex(text, 12) { text } else { "unknown" }
}

/// `now` is the moment the report reached the service.
pub(crate) fn take(out: &ship::Sender, now: u64, way: Option<&str>, body: &[u8]) -> StatusCode {
    if body.len() > LIMIT {
        return StatusCode::PAYLOAD_TOO_LARGE;
    }
    let Ok(batch) = serde_json::from_slice::<Batch>(body) else {
        return StatusCode::UNPROCESSABLE_ENTITY;
    };
    // The clock of a device can be wrong. How long ago something was is not:
    // `sent` is when the page expects its report here.
    let when = |at: u64| now.saturating_sub(batch.sent.saturating_sub(at));
    let skew = now as i64 - batch.sent as i64;
    let base = |n: u64| {
        let mut all = Map::new();
        all.insert("page".into(), json!(batch.page));
        all.insert("build".into(), json!(build(batch.build.as_str())));
        all.insert("engine".into(), json!(batch.engine));
        all.insert("platform".into(), json!(batch.platform));
        put(&mut all, "way", way);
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
                put(
                    &mut all,
                    "matrix.session.id",
                    e.session.as_ref().filter(|id| session(id.as_str())),
                );
                put(
                    &mut all,
                    "matrix.operation.id",
                    e.operation.as_ref().filter(|id| operation(id.as_str())),
                );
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
                put(&mut all, "way", e.way.as_ref());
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
                put(
                    &mut all,
                    "matrix.session.id",
                    e.session.as_ref().filter(|id| session(id.as_str())),
                );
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
