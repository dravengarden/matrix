//! Pack output is just addressed messages, optional K2 intents and pinned
//! objects. No scheduler, dispatch, or persistent pack state lives here.
use std::collections::BTreeSet;

use anyhow::{Result, ensure};
use serde::Serialize;
use serde_json::json;

use crate::actor_ledger::{EffectClass, EffectIntent, LocalCas, Message, ObjectRef};

pub struct Spawn<'a> {
    pub member: &'a str,
    pub effect_id: &'a str,
    pub class: EffectClass,
    pub reserved_minor: i64,
    pub payload: &'a [u8],
}

pub struct MemberResult<'a> {
    pub member: &'a str,
    pub payload: &'a [u8],
}

struct Delivery<'a> {
    recipient: &'a str,
    payload: Vec<u8>,
    effect: Option<(&'a str, EffectClass, i64)>,
}

/// Keep the backing bytes and pins together while borrowing K1 inputs.
pub struct PackOutput<'a> {
    deliveries: Vec<Delivery<'a>>,
    objects: Vec<ObjectRef>,
}

impl<'a> PackOutput<'a> {
    pub fn fan_out(cas: &LocalCas, members: &[Spawn<'a>]) -> Result<Self> {
        let mut actors = BTreeSet::new();
        let mut effects = BTreeSet::new();
        ensure!(!members.is_empty(), "empty swarm");
        let mut output = Self {
            deliveries: vec![],
            objects: vec![],
        };
        for m in members {
            ensure!(
                !m.member.trim().is_empty()
                    && actors.insert(m.member)
                    && !m.effect_id.trim().is_empty()
                    && effects.insert(m.effect_id)
                    && (0..=9_007_199_254_740_991).contains(&m.reserved_minor),
                "invalid swarm member or reservation"
            );
            let pin = cas.stage(m.payload)?;
            output.deliveries.push(Delivery {
                recipient: m.member,
                payload: serde_json::to_vec(&json!({
                    "type":"swarm.spawn","member":m.member,"effectId":m.effect_id,"sha256":pin.digest()
                }))?,
                effect: Some((m.effect_id, m.class, m.reserved_minor)),
            });
            output.objects.push(pin);
        }
        Ok(output)
    }

    /// Aggregation is a local message. Only the original spawns incur holds.
    pub fn aggregate(
        cas: &LocalCas,
        recipient: &'a str,
        results: &[MemberResult<'_>],
    ) -> Result<Self> {
        ensure!(
            !recipient.trim().is_empty() && !results.is_empty(),
            "missing swarm results"
        );
        let mut members = std::collections::BTreeMap::new();
        let mut objects = Vec::new();
        for result in results {
            let pin = cas.stage(result.payload)?;
            ensure!(
                !result.member.trim().is_empty()
                    && members
                        .insert(result.member, pin.digest().to_owned())
                        .is_none(),
                "invalid result member"
            );
            objects.push(pin);
        }
        let payload = serde_json::to_vec(&json!({"type":"swarm.results","members":members}))?;
        Ok(Self {
            deliveries: vec![Delivery {
                recipient,
                payload,
                effect: None,
            }],
            objects,
        })
    }

    pub fn messages(&self) -> Vec<Message<'_>> {
        self.deliveries
            .iter()
            .map(|d| Message {
                recipient: d.recipient,
                payload: &d.payload,
            })
            .collect()
    }

    pub fn effects(&self) -> Vec<EffectIntent<'_>> {
        self.deliveries
            .iter()
            .filter_map(|d| {
                let (effect_id, class, reservation) = d.effect?;
                Some(EffectIntent {
                    effect_id,
                    class,
                    reservation,
                    payload: &d.payload,
                })
            })
            .collect()
    }

    pub fn objects(&self) -> &[ObjectRef] {
        &self.objects
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EvidenceSource {
    Evals,
    Vela,
    Zion,
}

#[derive(Serialize)]
#[serde(tag = "tool", content = "arguments")]
enum EvidenceIntent<'a> {
    #[serde(rename = "matrix_status")]
    Status {},
    #[serde(rename = "matrix_read")]
    Discover { help: &'static str },
    #[serde(rename = "matrix_execute")]
    Execute {
        action: &'static str,
        operation: &'a str,
        arguments: EvidenceQuery<'a>,
    },
    #[serde(rename = "matrix_receipt")]
    Receipt {
        domain: &'static str,
        operation: &'a str,
    },
}

/// A proposed provider read only. Ingress must discover support for the
/// exact action before execution. Never fall back to arbitrary tool input.
#[derive(Clone, Copy, Serialize)]
pub struct EvidenceQuery<'a> {
    source: EvidenceSource,
    scope: &'a str,
    limit: u16,
}

impl<'a> EvidenceQuery<'a> {
    pub fn new(source: EvidenceSource, scope: &'a str, limit: u16) -> Result<Self> {
        ensure!(
            !scope.trim().is_empty() && scope.len() <= 256 && (1..=100).contains(&limit),
            "invalid evidence selection"
        );
        Ok(Self {
            source,
            scope,
            limit,
        })
    }

    pub fn intents(self, operation: &'a str) -> Result<[impl Serialize + 'a; 4]> {
        ensure!(
            !operation.trim().is_empty() && operation.len() <= 128,
            "invalid operation"
        );
        Ok([
            EvidenceIntent::Status {},
            EvidenceIntent::Discover { help: "actions" },
            EvidenceIntent::Execute {
                action: "evidence.read",
                operation,
                arguments: self,
            },
            EvidenceIntent::Receipt {
                domain: "evidence",
                operation,
            },
        ])
    }

    /// Pin a bounded provider response with the selection that produced it.
    pub fn snapshot(self, cas: &LocalCas, rows: &[u8]) -> Result<ObjectRef> {
        const MAX_BYTES: usize = 16 * 1024;
        ensure!(rows.len() <= MAX_BYTES, "oversized evidence response");
        let rows: Vec<serde_json::Value> = serde_json::from_slice(rows)?;
        ensure!(
            rows.len() <= usize::from(self.limit),
            "too many evidence rows"
        );
        let mut snapshot = json!({"query": self, "rows":rows});
        snapshot.sort_all_objects();
        let bytes = serde_json::to_vec(&snapshot)?;
        ensure!(bytes.len() <= MAX_BYTES, "oversized evidence snapshot");
        cas.stage(&bytes)
    }
}
