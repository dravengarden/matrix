//! RFC 8785 on the policy schema's integer-only I-JSON subset.
use super::{EffectivePolicy, Floor, Input, MAX_SAFE};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

pub(super) fn canonical(value: &impl Serialize) -> Result<String> {
    fn encode(out: &mut String, v: &Value) -> Result<()> {
        match v {
            Value::Object(map) => {
                let mut keys = map.keys().collect::<Vec<_>>();
                keys.sort_unstable_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
                out.push('{');
                for (i, k) in keys.into_iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&serde_json::to_string(k)?);
                    out.push(':');
                    encode(out, &map[k])?;
                }
                out.push('}');
            }
            Value::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    encode(out, item)?;
                }
                out.push(']');
            }
            Value::Number(n) => {
                ensure!(
                    n.as_i64().is_some_and(|v| v.unsigned_abs() <= MAX_SAFE),
                    "invalid policy number"
                );
                out.push_str(&n.to_string());
            }
            _ => out.push_str(&serde_json::to_string(v)?),
        }
        Ok(())
    }
    let mut out = String::new();
    encode(&mut out, &serde_json::to_value(value)?)?;
    Ok(out)
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Ord, PartialOrd)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    pub id: String,
    pub revision: i64,
    pub epoch: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub owner: String,
    pub session: String,
    pub incarnation: i64,
    pub agent_no: i32,
    pub agent: String,
    pub revision: i64,
    pub placement: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    schema: u8,
    scope: Scope,
    pins: BTreeSet<Pin>,
    inputs: Vec<Floor>,
    pub maximum: EffectivePolicy,
}
impl Snapshot {
    pub fn admit(scope: Scope, pins: BTreeSet<Pin>, mut inputs: Vec<Floor>) -> Result<Self> {
        ensure!(
            scope.revision > 0
                && scope.agent_no > 0
                && !scope.owner.is_empty()
                && !scope.session.is_empty()
                && !scope.agent.is_empty()
                && !scope.placement.is_empty(),
            "invalid policy scope"
        );
        let mut ids = BTreeSet::new();
        ensure!(
            pins.iter().all(|p| p.revision > 0
                && !p.id.is_empty()
                && ids.insert(&p.id)
                && p.epoch.as_ref().is_none_or(|v| !v.is_empty())),
            "invalid resource pin"
        );
        inputs.sort_by(|a, b| (a.kind, &a.id).cmp(&(b.kind, &b.id)));
        inputs.dedup();
        let maximum = EffectivePolicy::resolve(&inputs)
            .map_err(|reason| anyhow::anyhow!("policy refused {reason:?}"))?;
        ensure!(
            maximum
                .placements
                .as_ref()
                .is_none_or(|ps| ps.contains(&scope.placement)),
            "placement refused"
        );
        Ok(Self {
            schema: 1,
            scope,
            pins,
            inputs,
            maximum,
        })
    }
    pub fn encode(&self) -> Result<(String, String)> {
        let json = canonical(self)?;
        Ok((crate::digest::hex_sha256(json.as_bytes()), json))
    }
    pub fn verify(scope: &Scope, digest: &str, json: &str) -> Result<Self> {
        let stored: Self = serde_json::from_str(json)
            .map_err(|error| anyhow::anyhow!("invalid policy snapshot at {}", error.column()))?;
        let expected = Self::admit(scope.clone(), stored.pins, stored.inputs)?;
        let (hash, bytes) = expected.encode()?;
        ensure!(digest == hash && json == bytes, "policy mismatch");
        Ok(expected)
    }
    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    /// Check the signed selection as a whole. Dropping a disallowed source
    /// here would silently change the already admitted process profile.
    pub fn admits_mcp(
        &self,
        name: &str,
        epoch: &str,
        tools: &[String],
        sources: &[String],
        method: Option<&str>,
    ) -> bool {
        self.pins
            .iter()
            .any(|p| p.id == name && p.epoch.as_deref() == Some(epoch))
            && self
                .maximum
                .tools
                .as_ref()
                .is_some_and(|allowed| tools.iter().all(|t| allowed.contains(t)))
            && self
                .maximum
                .sources
                .as_ref()
                .is_some_and(|allowed| sources.iter().all(|s| allowed.contains(s)))
            && self
                .maximum
                .methods
                .as_ref()
                .is_none_or(|allowed| method.is_some_and(|m| allowed.contains(m)))
    }
    pub fn enforce(&self, mut current: Vec<Floor>) -> Result<EffectivePolicy, super::Refusal> {
        current.push(Floor {
            kind: Input::Frozen,
            id: self.scope.session.clone(),
            revision: 1,
            policy: self.maximum.clone(),
        });
        EffectivePolicy::resolve(&current)
    }
}
