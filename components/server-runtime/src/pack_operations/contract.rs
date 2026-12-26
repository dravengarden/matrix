//! The sole operation entry point. The caller is Rust ingress, never a Pack.
use super::{
    descriptor::{Descriptor, name},
    rows, turn,
};
use crate::actor_ledger::Ledger;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Registry {
    pub(super) components: BTreeMap<String, Descriptor>,
}

/// Supplied by authenticated Rust ingress. Each call consults current policy.
/// None checks the operation, Some additionally checks that exact candidate.
pub trait Authority {
    fn scope(&self) -> &str;
    fn permits(&self, component: &str, operation: &str, key: Option<&str>) -> bool;
}

pub struct Candidate {
    /// Stable host identity including generation. Never passed to the Pack.
    pub key: String,
    /// Only local, non-identifying facts suitable for this component.
    pub facts: Value,
}

/// Constructed by Rust after applying eligibility and capacity restrictions.
/// A query has neither candidates nor a fallback. The caller supplies the
/// current default by position, including no automatic choice.
pub struct Request<'a> {
    pub component: &'a str,
    pub operation: &'a str,
    pub id: &'a str,
    pub now_ms: i64,
    pub arguments: Value,
    pub allowed: &'a [Candidate],
    pub current: Option<usize>,
}

/// A preference, never a permit. The action owner must still authorize use.
#[derive(Debug, PartialEq)]
pub enum Answer {
    Data(Value),
    Choice(Option<String>),
}

/// Discovery and MCP resolve the same command against the same contract.
/// The selected command is the only input type exposed as callable.
#[derive(serde::Serialize)]
pub struct Operation<'a> {
    pub component: &'a str,
    pub operation: &'a str,
    pub command: &'a str,
    pub descriptor: &'a str,
}

impl Registry {
    /// Take a verified descriptor and the exact set approved by the host.
    /// No operations are registered at startup by this module.
    pub fn register(
        &mut self,
        component: &str,
        prefix: &str,
        descriptor: &[u8],
        ceiling: &[&str],
    ) -> Result<()> {
        ensure!(
            name(component) && !self.components.contains_key(component),
            "invalid component"
        );
        ensure!(
            prefix.strip_suffix(':').is_some_and(name)
                && self.components.values().all(|d| d.prefix != prefix),
            "invalid prefix"
        );
        let schema = Descriptor::read(prefix, descriptor)?;
        ensure!(
            schema
                .operations
                .keys()
                .all(|k| ceiling.contains(&k.as_str())),
            "operation outside ceiling"
        );
        self.components.insert(component.to_owned(), schema);
        Ok(())
    }

    pub fn discover(&self, authority: &impl Authority) -> Vec<Operation<'_>> {
        let mut result = Vec::new();
        if authority.scope().is_empty() {
            return result;
        }
        for (component, schema) in &self.components {
            for (operation, command) in &schema.operations {
                if authority.permits(component, operation, None) {
                    result.push(Operation {
                        component,
                        operation,
                        command,
                        descriptor: &schema.fingerprint,
                    });
                }
            }
        }
        result
    }

    /// A single MCP tool, with only the authorized component/operation pairs.
    /// Ingress resolves the facts itself. No tool exists without rights.
    pub fn mcp(&self, authority: &impl Authority) -> Option<Value> {
        let routes: Vec<_> = self.discover(authority).into_iter().map(|entry| json!({
            "type":"object", "additionalProperties":false,
            "required":["component","operation"],
            "properties":{"component":{"const":entry.component},"operation":{"const":entry.operation}}
        })).collect();
        (!routes.is_empty()).then(|| {
            json!({
                "name":"pack_operation",
                "inputSchema":{"type":"object","oneOf":routes}
            })
        })
    }

    /// Explicit, blocking installation on a test Home only.
    pub fn install(ledger: &Ledger) -> Result<()> {
        rows::install(ledger)
    }

    /// One route for native and MCP callers. The adapter runs the exact
    /// registered component in isolation. None means it is absent. If the
    /// Pack cannot answer, selections keep the reauthorized current choice
    /// without a receipt. Queries return an error.
    pub async fn route<F, Fut>(
        &self,
        ledger: &Ledger,
        authority: &impl Authority,
        request: Request<'_>,
        execute: F,
    ) -> Result<Answer>
    where
        F: FnOnce(Value) -> Fut,
        Fut: Future<Output = Result<Option<Vec<u8>>>>,
    {
        turn::run(self, ledger, authority, request, execute).await
    }
}
