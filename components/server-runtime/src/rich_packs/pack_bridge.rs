//! Pack output is just addressed messages, optional K2 intents and pinned
//! objects. No scheduler, dispatch, or persistent pack state lives here.
use std::collections::BTreeSet;

use anyhow::{Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};

use crate::actor_ledger::{EffectClass, EffectIntent, LocalCas, Message, ObjectRef};
use crate::{actor_runtime::ActorSnapshot, agent_api};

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
    sizes: Vec<usize>,
}

impl<'a> PackOutput<'a> {
    pub fn fan_out(cas: &LocalCas, members: &[Spawn<'a>]) -> Result<Self> {
        let mut actors = BTreeSet::new();
        let mut effects = BTreeSet::new();
        ensure!(!members.is_empty(), "empty swarm");
        let mut output = Self {
            deliveries: vec![],
            objects: vec![],
            sizes: vec![],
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
            output.sizes.push(m.payload.len());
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
            sizes: results.iter().map(|r| r.payload.len()).collect(),
        })
    }

    /// SDK envelope for ProposalExecutor. Absent state preserves the actor
    /// snapshot. Hold this output through turn completion to retain the pins.
    pub fn proposal(&self, snapshot: &ActorSnapshot, op_id: &str) -> Result<Value> {
        let mut messages = vec![];
        let mut effects = vec![];
        let mut reservations = vec![];
        for delivery in &self.deliveries {
            let payload: Value = serde_json::from_slice(&delivery.payload)?;
            messages.push(json!({"recipient":delivery.recipient, "payload":payload}));
            if let Some((id, class, cost)) = delivery.effect {
                let class = match class {
                    EffectClass::Idempotent => "idempotent",
                    EffectClass::Authoritative => "authoritative",
                    EffectClass::Unverifiable => "unverifiable",
                };
                effects.push(json!({"effectId":id, "class":class, "payload":payload}));
                reservations.push(json!({"effectId":id, "reservedMinor":cost}));
            }
        }
        let objects: Vec<_> = self
            .objects
            .iter()
            .zip(&self.sizes)
            .map(|(pin, size)| json!({"sha256":pin.digest(),"sizeBytes":size}))
            .collect();
        Ok(json!({
            "actorId":snapshot.actor_id, "opId":op_id, "expectedVersion":snapshot.version,
            "messages":messages, "effects":effects, "reservations":reservations, "objects":objects,
            "wakes":[], "events":[], "resources":[]
        }))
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
    Read {
        language: &'static str,
        code: String,
    },
    #[serde(rename = "matrix_execute")]
    Execute {
        action: &'static str,
        operation: &'a str,
        arguments: Value,
    },
    #[serde(rename = "matrix_receipt")]
    Receipt {
        domain: &'static str,
        operation: &'a str,
    },
}

/// Scope is the Eval domain, Vela build, or Zion session ID.
#[derive(Clone, Copy, Serialize)]
pub struct EvidenceQuery<'a> {
    source: EvidenceSource,
    scope: &'a str,
    limit: u16,
}

impl<'a> EvidenceQuery<'a> {
    pub fn new(source: EvidenceSource, scope: &'a str, limit: u16) -> Result<Self> {
        // Admit a single catalog filter token, never an unscoped CSV.
        let max_len = match source {
            EvidenceSource::Evals => 24,
            EvidenceSource::Vela => 64,
            EvidenceSource::Zion => 128,
        };
        let valid = scope.bytes().all(|b| match source {
            EvidenceSource::Evals => {
                b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b)
            }
            _ => b.is_ascii_alphanumeric() || b"._-:".contains(&b),
        });
        ensure!(
            valid && !scope.is_empty() && scope.len() <= max_len && (1..=100).contains(&limit),
            "invalid evidence selection"
        );
        Ok(Self {
            source,
            scope,
            limit,
        })
    }

    /// Read-only discovery and selection. Only JSON literals from the
    /// typed selection enter the program, never caller-supplied source.
    pub fn intents(self) -> Result<[impl Serialize; 3]> {
        let (name, query, path) = match self.source {
            EvidenceSource::Evals => ("evals.overview", json!({"domain":self.scope}), "/domains"),
            EvidenceSource::Vela => (
                "diagnostics.observability_overview",
                json!({"build":self.scope}),
                "/slo_rows",
            ),
            EvidenceSource::Zion => (
                "diagnostics.logs",
                json!({"session":self.scope,"limit":self.limit}),
                "/items",
            ),
        };
        ensure!(
            agent_api::control::find(name).is_some_and(|op| !op.write),
            "unavailable evidence read"
        );
        let input = json!({"query":query});
        let selection = json!({"path":path,"limit":self.limit,"describe":false});
        Ok([
            EvidenceIntent::Status {},
            EvidenceIntent::Read {
                language: "js",
                code: format!("return matrix.control.describe({name:?});"),
            },
            EvidenceIntent::Read {
                language: "js",
                code: format!(
                    "const result = await matrix.control.read({name:?},{input},{selection}); return result.page.data;"
                ),
            },
        ])
    }

    /// Optional, explicit follow-up for an authorized existing draft. This
    /// proposes writing the committed snapshot reference, never the rows.
    pub fn draft_intents(
        pin: &ObjectRef,
        document_id: &'a str,
        body_revision: i64,
        operation: &'a str,
    ) -> Result<[impl Serialize + 'a; 2]> {
        ensure!(
            crate::managed_calls::valid_id(operation)
                && !operation.starts_with("sa-")
                && crate::managed_calls::valid_id(document_id)
                && body_revision > 0,
            "invalid draft operation"
        );
        Ok([
            EvidenceIntent::Execute {
                action: "documents.mutate",
                operation,
                arguments: json!({"document_id":document_id,"expected_revision":body_revision,
                    "change":{"type":"write_text","body":format!("sha256:{}",pin.digest())}}),
            },
            EvidenceIntent::Receipt {
                domain: "documents",
                operation,
            },
        ])
    }

    /// Pin a bounded provider response with the selection that produced it.
    pub fn snapshot(self, cas: &LocalCas, rows: &[u8]) -> Result<ObjectRef> {
        const MAX_BYTES: usize = agent_api::MAX_RESULT_BYTES;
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
