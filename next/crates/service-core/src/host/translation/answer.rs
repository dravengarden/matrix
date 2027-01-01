//! What the translator may say. Every answer is decoded and written again from
//! these fields, so the page gets nothing that is unknown, broken or endless.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

pub(super) const EVENT_LIMIT: usize = 2 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Status {
    Waiting,
    Translating,
    Verified,
    Unverified,
    Failed,
}
#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Degraded {
    Authentication,
    Quota,
    Budget,
    /// Also a reason that this service does not know.
    #[serde(other)]
    Unavailable,
}
#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Heading,
    Prose,
    Cell,
}
#[derive(Serialize, Deserialize)]
struct State {
    index: u32,
    generation: u32,
    status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    translation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    draft: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Unit {
    index: usize,
    kind: Kind,
    from: usize,
    to: usize,
    line_prefix: String,
    key: String,
}
#[derive(Serialize, Deserialize)]
struct Opened {
    id: String,
    units: Vec<Unit>,
    states: Vec<State>,
    degraded: Option<Degraded>,
}

pub(super) fn id(text: &str) -> bool {
    text.len() == 32
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The page cuts its text at the ranges, which count UTF-16 units.
pub(super) fn opened(bytes: &[u8], source: &str) -> Result<Vec<u8>> {
    let reply: Opened = serde_json::from_slice(bytes).map_err(|_| broken())?;
    let length = source.encode_utf16().count();
    let mut end = 0;
    for (index, unit) in reply.units.iter().enumerate() {
        ensure!(
            unit.index == index && end <= unit.from && unit.from <= unit.to && unit.to <= length,
            "wrong ranges"
        );
        end = unit.to;
    }
    ensure!(
        id(&reply.id) && (reply.states.iter()).all(|s| (s.index as usize) < reply.units.len()),
        "wrong document"
    );
    Ok(serde_json::to_vec(&reply)?)
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    revision: u64,
    units: Vec<State>,
}
#[derive(Serialize, Deserialize)]
struct Ready {
    revision: u64,
    degraded: Option<Degraded>,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Event {
    Unit {
        revision: u64,
        unit: State,
    },
    Delta {
        revision: u64,
        index: u32,
        generation: u32,
        text: String,
    },
    Degraded {
        revision: u64,
        reason: Option<Degraded>,
    },
    Idle {
        revision: u64,
        complete: bool,
    },
}

fn broken() -> anyhow::Error {
    // The decoder's message could quote the text.
    anyhow::anyhow!("not the expected JSON")
}
fn again<T: Serialize + for<'a> Deserialize<'a>>(data: &str) -> Result<String> {
    let value: T = serde_json::from_str(data).map_err(|_| broken())?;
    Ok(serde_json::to_string(&value)?)
}

/// Cuts a stream into events. It never holds more than one event and one chunk.
#[derive(Default)]
pub(super) struct Events {
    held: Vec<u8>,
    seen: usize,
}
impl Events {
    pub(super) fn push(&mut self, chunk: &[u8]) {
        self.held.extend_from_slice(chunk);
    }
    /// The next whole event as the page gets it, or None until more arrives.
    pub(super) fn next(&mut self) -> Result<Option<String>> {
        let Some(at) = self.held[self.seen..]
            .windows(2)
            .position(|pair| pair == b"\n\n")
            .map(|at| at + self.seen)
        else {
            ensure!(self.held.len() <= EVENT_LIMIT, "event too large");
            self.seen = self.held.len().saturating_sub(1);
            return Ok(None);
        };
        ensure!(at <= EVENT_LIMIT, "event too large");
        let rest = self.held.split_off(at + 2);
        let event = std::mem::replace(&mut self.held, rest);
        self.seen = 0;
        let text = std::str::from_utf8(&event[..at]).map_err(|_| broken())?;
        decode(text).map(Some)
    }
}

fn decode(text: &str) -> Result<String> {
    let mut name = None;
    let mut data = None;
    for line in text.lines().filter(|line| !line.starts_with(':')) {
        let (field, value) = line.split_once(':').context("not an event")?;
        let slot = match field {
            "event" => &mut name,
            "data" => &mut data,
            _ => continue,
        };
        let value = value.strip_prefix(' ').unwrap_or(value);
        ensure!(slot.replace(value).is_none(), "repeated field");
    }
    let (Some(name), Some(data)) = (name, data) else {
        ensure!(name.is_none() && data.is_none(), "incomplete event");
        return Ok(": keep-alive\n\n".into());
    };
    let data = match name {
        "snapshot" => again::<Snapshot>(data)?,
        "ready" => again::<Ready>(data)?,
        "unit" | "delta" | "degraded" | "idle" => again::<Event>(data)?,
        _ => anyhow::bail!("unknown event"),
    };
    Ok(format!("event: {name}\ndata: {data}\n\n"))
}
