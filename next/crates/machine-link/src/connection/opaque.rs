//! Compatibility for event kinds outside the protocol subset. Remove when
//! machine-wire exposes opaque events. Only entered on a shape rejection.
use machine_wire::{MAX_FRAME_BYTES, Rule, SpanRecord};
use serde::{
    Deserialize,
    de::{self, DeserializeSeed, Visitor},
};
use std::{collections::HashSet, fmt};

pub(super) enum Observation {
    Machine,
    Worker {
        agent_no: Option<u32>,
        session_id: String,
        worker_epoch: String,
        runtime_seq: u64,
    },
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Outer {
    Event { event: Kind },
    Runtime { frame: Worker },
}
#[derive(Deserialize)]
struct Kind {
    event: String,
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Worker {
    WorkerEvent {
        agent_no: Option<u32>,
        session_id: String,
        worker_epoch: String,
        runtime_seq: u64,
        #[serde(default)]
        diagnostics: Vec<SpanRecord>,
        event: Kind,
    },
}

// A malformed known event must never be downgraded to an observation.
pub(super) fn decode(text: &str) -> Option<Observation> {
    check_json(text).ok()?;
    match serde_json::from_str(text).ok()? {
        Outer::Event { event }
            if !event.event.trim().is_empty()
                && !matches!(
                    event.event.as_str(),
                    "host_resources"
                        | "background_command_capability"
                        | "plugin_installation_step"
                        | "plugin_installation_target"
                        | "plugin_inventory"
                        | "command_result"
                        | "login_challenge"
                        | "login_state"
                        | "service_auth_candidate"
                        | "provider_auth_refresh_candidate"
                        | "provider_auth_receipt"
                ) =>
        {
            Some(Observation::Machine)
        }
        Outer::Runtime {
            frame:
                Worker::WorkerEvent {
                    agent_no,
                    session_id,
                    worker_epoch,
                    runtime_seq,
                    diagnostics,
                    event,
                },
        } if runtime_seq > 0
            && !session_id.is_empty()
            && !worker_epoch.is_empty()
            && diagnostics.len() <= 4
            && !event.event.trim().is_empty()
            && !matches!(
                event.event.as_str(),
                "turn_started"
                    | "update"
                    | "permission_request"
                    | "permission_resolved"
                    | "turn_ended"
                    | "undelivered_prompt"
                    | "command_rejected"
                    | "error"
                    | "ready"
                    | "status"
                    | "agent_session_id"
            ) =>
        {
            Some(Observation::Worker {
                agent_no,
                session_id,
                worker_epoch,
                runtime_seq,
            })
        }
        _ => None,
    }
}

// Same duplicate-key and resource checks as machine-wire 05a238a399.
// Its private scan reports duplicate fields as Shape too.
fn check_json(text: &str) -> Result<(), Rule> {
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
