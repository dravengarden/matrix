//! Text frames only. Never log a rejected frame or a serde error containing its data.
use crate::{
    Frame, MACHINE_PROTOCOL_VERSION, MAX_FRAME_BYTES, MachineEnrollRequest, MachineEnrollResponse,
    MachineEvent, MachineFrame, RUNTIME_PROTOCOL_VERSION, RuntimeEvent,
};
use serde::de::{self, DeserializeOwned, DeserializeSeed, Visitor};
use serde_json::value::RawValue;
use std::{
    collections::{HashMap, HashSet},
    fmt,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    Size,
    Shape,
    Protocol,
    Direction,
    MissingProof,
    InvalidSequence,
}

/// Retains the original text, including unknown fields, without copying it.
/// Callers keep it in private storage and report only the rule.
#[derive(PartialEq, Eq)]
pub struct Rejected<'a> {
    pub rule: Rule,
    pub raw: &'a str,
}

impl fmt::Debug for Rejected<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Rejected")
            .field("rule", &self.rule)
            .finish()
    }
}

/// The sender of a WebSocket text frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FromPeer {
    Machine,
    Controller,
}

pub fn decode(text: &str) -> Result<MachineFrame, Rejected<'_>> {
    let mut frame = parse(text)?;
    validate(&frame)
        .and_then(|()| retain_unknown(&mut frame, text))
        .map_err(|rule| Rejected { rule, raw: text })?;
    Ok(frame)
}

// Recover the tag on the second pass. The first pass has checked the
// complete envelope, including worker identity and sequence, and JSON limits.
fn retain_unknown(frame: &mut MachineFrame, text: &str) -> Result<(), Rule> {
    fn kind(text: &str, path: &str) -> Result<String, Rule> {
        let value: serde_json::Value = serde_json::from_str(text).map_err(|_| Rule::Shape)?;
        value
            .pointer(path)
            .and_then(serde_json::Value::as_str)
            .filter(|tag| !tag.trim().is_empty())
            .map(str::to_owned)
            .ok_or(Rule::Shape)
    }
    match frame {
        MachineFrame::Event {
            event: event @ MachineEvent::Unrecognized,
        } => {
            *event = MachineEvent::Unknown {
                kind: kind(text, "/event/event")?,
                raw: text.into(),
            };
        }
        MachineFrame::Runtime {
            frame:
                Frame::WorkerEvent {
                    event: event @ RuntimeEvent::Unrecognized,
                    ..
                },
        } => {
            *event = RuntimeEvent::Unknown {
                kind: kind(text, "/frame/event/event")?,
                raw: text.into(),
            };
        }
        _ => {}
    }
    Ok(())
}

/// On an authenticated line retain an undecodable body only if the entire
/// envelope, including its identity, sequence and diagnostics, still validates.
/// Strict callers continue to reject malformed events.
pub fn decode_report(text: &str) -> Result<MachineFrame, Rejected<'_>> {
    match decode_from(FromPeer::Machine, text) {
        Err(err) if err.rule == Rule::Shape => {
            let mut value: serde_json::Value = parse(text)?;
            let Some(body) = value.pointer_mut("/frame/event") else {
                return Err(err);
            };
            *body = serde_json::json!({"event":"malformed"});
            let Ok(mut report) = serde_json::from_value::<MachineFrame>(value) else {
                return Err(err);
            };
            let MachineFrame::Runtime {
                frame: Frame::WorkerEvent { event, .. },
            } = &mut report
            else {
                return Err(err);
            };
            *event = RuntimeEvent::Malformed;
            validate(&report).map_err(|rule| Rejected { rule, raw: text })?;
            Ok(report)
        }
        // An agent chooses how deep and how wide its values are.
        Err(err) if err.rule == Rule::Size => {
            let mut report = without(text, ["frame", "event"], r#"{"event":"malformed"}"#);
            let Some(MachineFrame::Runtime {
                frame: Frame::WorkerEvent { event, .. },
            }) = &mut report
            else {
                return Err(err);
            };
            *event = RuntimeEvent::Malformed;
            report.ok_or(err)
        }
        other => other,
    }
}

/// A gateway request whose action alone is beyond the limits of a frame. It is
/// returned without the action, so that its sender can be refused.
pub fn oversized_call(text: &str) -> Option<MachineEvent> {
    match without(text, ["event", "action"], "null")? {
        MachineFrame::Event {
            event: event @ MachineEvent::ManagedCall { .. },
        } => Some(event),
        _ => None,
    }
}

/// Reads a frame of the Machine with one of its values replaced. Everything
/// else, also a second field of the same name, is checked as in any frame.
fn without(text: &str, path: [&str; 2], value: &str) -> Option<MachineFrame> {
    type Fields<'a> = HashMap<String, &'a RawValue>;
    if text.len() > MAX_FRAME_BYTES {
        return None;
    }
    let mut body = text;
    for key in path {
        body = serde_json::from_str::<Fields<'_>>(body)
            .ok()?
            .get(key)?
            .get();
    }
    let start = body.as_ptr() as usize - text.as_ptr() as usize;
    let rest = &text[start + body.len()..];
    let text = [&text[..start], value, rest].concat();
    decode_from(FromPeer::Machine, &text).ok()
}

pub fn decode_from(peer: FromPeer, text: &str) -> Result<MachineFrame, Rejected<'_>> {
    let frame = decode(text)?;
    let expected = match &frame {
        MachineFrame::Hello { .. }
        | MachineFrame::Event { .. }
        | MachineFrame::Heartbeat { .. } => FromPeer::Machine,
        MachineFrame::Runtime { frame } => match frame {
            Frame::Heartbeat {} => peer,
            Frame::Hello { .. }
            | Frame::CoreCommand { .. }
            | Frame::Ack { .. }
            | Frame::Replay { .. } => FromPeer::Controller,
            Frame::Welcome { .. }
            | Frame::Reject { .. }
            | Frame::CommandAck { .. }
            | Frame::Snapshot { .. }
            | Frame::BtwEvent { .. }
            | Frame::CrashedWorkerDrained { .. }
            | Frame::WorkerEvent { .. } => FromPeer::Machine,
        },
        MachineFrame::Challenge { .. }
        | MachineFrame::Welcome { .. }
        | MachineFrame::Reject { .. }
        | MachineFrame::Command { .. } => FromPeer::Controller,
    };
    if peer != expected {
        return Err(Rejected {
            rule: Rule::Direction,
            raw: text,
        });
    }
    Ok(frame)
}

pub fn encode(frame: &MachineFrame) -> Result<String, Rule> {
    validate(frame)?;
    // An opaque observation can only be returned verbatim. Never let a
    // caller attach a new identity, sequence or kind to retained bytes.
    if let MachineFrame::Event {
        event: MachineEvent::Unknown { raw, .. },
    }
    | MachineFrame::Runtime {
        frame:
            Frame::WorkerEvent {
                event: RuntimeEvent::Unknown { raw, .. },
                ..
            },
    } = frame
    {
        return if decode(raw).as_ref().ok() == Some(frame) {
            Ok(raw.clone())
        } else {
            Err(Rule::Shape)
        };
    }
    let text = serde_json::to_string(frame).map_err(|_| Rule::Shape)?;
    check_json(&text)?;
    Ok(text)
}

pub fn decode_enroll_request(text: &str) -> Result<MachineEnrollRequest, Rejected<'_>> {
    parse(text)
}

pub fn decode_enroll_response(text: &str) -> Result<MachineEnrollResponse, Rejected<'_>> {
    parse(text)
}

pub(super) fn parse<T: DeserializeOwned>(text: &str) -> Result<T, Rejected<'_>> {
    check_json(text)
        .and_then(|()| serde_json::from_str(text).map_err(|_| Rule::Shape))
        .map_err(|rule| Rejected { rule, raw: text })
}

fn validate(frame: &MachineFrame) -> Result<(), Rule> {
    const MACHINE: u16 = MACHINE_PROTOCOL_VERSION;
    const RUNTIME: u16 = RUNTIME_PROTOCOL_VERSION;
    match frame {
        MachineFrame::Hello {
            hello,
            device_report,
        } => {
            if hello.max_protocol != MACHINE
                || !(1..=MACHINE).contains(&hello.min_protocol)
                || hello.max_runtime_protocol != RUNTIME
                || !(1..=RUNTIME).contains(&hello.min_runtime_protocol)
            {
                return Err(Rule::Protocol);
            }
            for proof in [
                &hello.challenge_id,
                &hello.challenge_signature,
                &hello.encryption_public_key,
            ] {
                if proof.as_deref().is_none_or(str::is_empty) {
                    return Err(Rule::MissingProof);
                }
            }
            if device_report.as_ref().is_some_and(|r| r.body.len() > 8192) {
                return Err(Rule::Size);
            }
        }
        MachineFrame::Welcome { protocol, .. } if *protocol != MACHINE => {
            return Err(Rule::Protocol);
        }
        MachineFrame::Challenge { proof_version, .. } if *proof_version != 3 => {
            return Err(Rule::Protocol);
        }
        MachineFrame::Runtime { frame } => match frame {
            Frame::Hello {
                min_protocol,
                max_protocol,
                outer_machine_protocol,
                ..
            } if *max_protocol != RUNTIME
                || !(1..=RUNTIME).contains(min_protocol)
                || outer_machine_protocol.is_some_and(|p| p != MACHINE) =>
            {
                return Err(Rule::Protocol);
            }
            Frame::Welcome { protocol, .. } if *protocol != RUNTIME => return Err(Rule::Protocol),
            Frame::CrashedWorkerDrained {
                session_id,
                worker_epoch,
                ..
            }
            | Frame::WorkerEvent {
                session_id,
                worker_epoch,
                ..
            } if session_id.trim().is_empty() || worker_epoch.trim().is_empty() => {
                return Err(Rule::Shape);
            }
            Frame::WorkerEvent { runtime_seq: 0, .. } => return Err(Rule::InvalidSequence),
            Frame::WorkerEvent { diagnostics, .. } if diagnostics.len() > 4 => {
                return Err(Rule::Size);
            }
            _ => {}
        },
        _ => {}
    }
    Ok(())
}

// Serde maps (including open content blocks) otherwise silently replace keys.
// Count values before the internally tagged enums buffer any of the tree.
pub(super) fn check_json(text: &str) -> Result<(), Rule> {
    if text.len() > MAX_FRAME_BYTES {
        return Err(Rule::Size);
    }
    if !text.trim_start().starts_with('{') {
        return Err(Rule::Shape);
    }
    let mut decoder = serde_json::Deserializer::from_str(text);
    let mut remaining = 262_144;
    let scan = Scan {
        remaining: &mut remaining,
        depth: 64,
    };
    scan.deserialize(&mut decoder)
        .and_then(|()| decoder.end())
        .map_err(|_| {
            if remaining == 0 {
                Rule::Size
            } else {
                Rule::Shape
            }
        })
}

struct Scan<'a> {
    remaining: &'a mut usize,
    depth: u8,
}

impl<'de> DeserializeSeed<'de> for Scan<'_> {
    type Value = ();
    fn deserialize<D: de::Deserializer<'de>>(mut self, decoder: D) -> Result<(), D::Error> {
        if *self.remaining == 0 || self.depth == 0 {
            *self.remaining = 0;
            return Err(de::Error::custom("JSON limit"));
        }
        *self.remaining -= 1;
        self.depth -= 1;
        decoder.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Scan<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }
    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
    fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq
            .next_element_seed(Scan {
                remaining: self.remaining,
                depth: self.depth,
            })?
            .is_some()
        {}
        Ok(())
    }
    fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let mut keys = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key) {
                return Err(de::Error::custom("duplicate field"));
            }
            map.next_value_seed(Scan {
                remaining: self.remaining,
                depth: self.depth,
            })?;
        }
        Ok(())
    }
}

/// Optional extensions are recognized only after proof. A malformed known
/// envelope, duplicate key or foreign identity is still a protocol error.
pub fn extension(text: &str, machine: &str) -> bool {
    if text.len() > MAX_FRAME_BYTES {
        return false;
    }
    let floor = text.strip_prefix("matrix.egress_facts.v1:");
    if matches!(floor, Some("" | "refresh-google")) {
        return true;
    }
    let Ok(value) = parse::<serde_json::Value>(floor.unwrap_or(text)) else {
        return false;
    };
    let matches_identity =
        |v: &serde_json::Value| v.get("machine_id").is_none_or(|id| id == machine);
    if !value.is_object() || !matches_identity(&value) {
        return false;
    }
    if floor.is_some() {
        return true;
    }
    fn tag(v: &serde_json::Value) -> Option<&str> {
        v.get("type")?.as_str().filter(|s| !s.trim().is_empty())
    }
    match tag(&value) {
        Some("runtime") => value.get("frame").is_some_and(|f| {
            let Some(kind) = tag(f) else { return false };
            matches_identity(f)
                && !matches!(
                    kind,
                    "hello"
                        | "welcome"
                        | "reject"
                        | "heartbeat"
                        | "core_command"
                        | "worker_event"
                        | "command_ack"
                        | "crashed_worker_drained"
                        | "snapshot"
                        | "ack"
                        | "replay"
                )
        }),
        Some(t) => !matches!(
            t,
            "hello" | "challenge" | "welcome" | "reject" | "command" | "event" | "heartbeat"
        ),
        None => false,
    }
}

impl MachineEvent {
    /// These replies must never enter opaque event storage.
    pub fn private_reply(&self) -> bool {
        matches!(
            self,
            Self::BackgroundCommandProgress { .. }
                | Self::BackgroundCommandResponse { .. }
                | Self::BackgroundCommandTerminal { .. }
                | Self::Browser { .. }
                | Self::PluginUninstallStep { .. }
                | Self::PluginInstallationStep { .. }
                | Self::PluginInstallationTarget { .. }
                | Self::ManagedCall { .. }
                | Self::MemoryRelayRequest { .. }
                | Self::MemoryRelayResponse { .. }
                | Self::AdapterResponse { .. }
                | Self::NativeLogoutObserved { .. }
                | Self::NativeProfileCompleted { .. }
                | Self::NativeProfileObserved { .. }
                | Self::PluginHostResponse { .. }
                | Self::LoginState { .. }
                | Self::LoginChallenge { .. }
                | Self::CommandResult { .. }
                | Self::ServiceAuthCandidate { .. }
                | Self::ProviderAuthRefreshCandidate { .. }
                | Self::ProviderAuthReceipt { .. }
        )
    }
}
