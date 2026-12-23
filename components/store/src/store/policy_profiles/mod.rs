pub(in crate::store) mod catalog;
mod defaults;
pub mod pins;
pub use defaults::project as legacy_defaults_policy;
mod editor;
mod signed;
// A missing overlay is the identity. An explicitly empty set is absorbing.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
pub(in crate::store) mod fence;
pub use fence::Reservation;
pub mod registry;
pub(in crate::store) mod rules;
pub mod snapshot;
#[cfg(test)]
mod tests;

pub type Names = BTreeSet<String>;
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Input {
    Global,
    Vendor,
    Identity,
    Credential,
    Grant,
    RuntimeMachine,
    WorkspaceMachine,
    RuntimeCapabilities,
    WorkspaceCapabilities,
    Runtime,
    User,
    Profile,
    Agent,
    Route,
    Workspace,
    Parent,
    Trigger,
    Caller,
    Session,
    Call,
    Frozen,
    Signed,
}
pub(in crate::store) const REQUIRED: &[Input] = &[
    Input::Global,
    Input::Vendor,
    Input::Identity,
    Input::Credential,
    Input::Grant,
    Input::RuntimeMachine,
    Input::WorkspaceMachine,
    Input::RuntimeCapabilities,
    Input::WorkspaceCapabilities,
    Input::Runtime,
    Input::User,
    Input::Agent,
    Input::Workspace,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sandbox {
    ReadOnly,
    WorkspaceWrite,
    Unrestricted,
}

#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EffectivePolicy {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp: Option<Vec<crate::mcp_binding::Binding>>,
    pub actions: Option<Names>,
    pub tools: Option<Names>,
    pub methods: Option<Names>,
    pub sources: Option<Names>,
    pub targets: Option<Names>,
    /// Qualified by purpose; a context exception does not confer a general
    /// provider grant. Absent on pre-existing snapshots.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call_eligibility: Option<Names>,
    pub placements: Option<Names>,
    pub denials: Names,
    pub approvals: Names,
    pub spend_micros: Option<u64>,
    pub concurrency: Option<u32>,
    pub delegation: Option<u32>,
    pub sandboxes: Option<BTreeSet<Sandbox>>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Floor {
    pub kind: Input,
    pub id: String,
    pub revision: u64,
    pub policy: EffectivePolicy,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    MissingFloor,
    InvalidInput,
    SandboxConflict,
    Escalation,
    RollbackMismatch,
}
fn intersect<T: Ord + Clone>(left: &mut Option<BTreeSet<T>>, right: Option<&BTreeSet<T>>) {
    if let Some(rhs) = right {
        match left {
            None => *left = Some(rhs.clone()),
            Some(lhs) => lhs.retain(|v| rhs.contains(v)),
        }
    }
}
fn lower<T: Ord + Copy>(left: &mut Option<T>, right: Option<T>) {
    if let Some(v) = right {
        *left = Some(left.map_or(v, |l| l.min(v)));
    }
}
impl EffectivePolicy {
    pub fn permits_tool(&self, op: &str) -> bool {
        self.tools.as_ref().is_none_or(|tools| tools.contains(op))
            && !self.denials.contains(op)
            && self.spend_micros.is_none()
    }
    /// The bound this policy puts on a session's concurrent managed calls.
    /// Every generated Agent revision carries a concurrency of one that nobody
    /// chose, and it wins every intersection. Read one as "no bound here": the
    /// Tools setting `max_concurrent` owns the limit, including a limit of one.
    pub fn call_concurrency(&self) -> Option<u32> {
        self.concurrency.filter(|limit| *limit != 1)
    }
    pub fn restrict(&mut self, rhs: &Self) {
        self.restrict_signed(rhs);
        intersect(&mut self.actions, rhs.actions.as_ref());
        intersect(&mut self.tools, rhs.tools.as_ref());
        intersect(&mut self.methods, rhs.methods.as_ref());
        intersect(&mut self.sources, rhs.sources.as_ref());
        intersect(&mut self.targets, rhs.targets.as_ref());
        intersect(&mut self.call_eligibility, rhs.call_eligibility.as_ref());
        intersect(&mut self.placements, rhs.placements.as_ref());
        intersect(&mut self.sandboxes, rhs.sandboxes.as_ref());
        self.denials.extend(rhs.denials.iter().cloned());
        self.approvals.extend(rhs.approvals.iter().cloned());
        lower(&mut self.spend_micros, rhs.spend_micros);
        lower(&mut self.concurrency, rhs.concurrency);
        lower(&mut self.delegation, rhs.delegation);
    }
    pub fn resolve(inputs: &[Floor]) -> Result<Self, Refusal> {
        Self::resolve_with(inputs, REQUIRED)
    }
    /// Account editor only. Dispatch and admission always require every floor.
    pub fn preview_concurrency(inputs: &[Floor]) -> Result<u32, Refusal> {
        Self::resolve_with(inputs, &[Input::Global, Input::Agent, Input::Profile])?
            .concurrency
            .ok_or(Refusal::MissingFloor)
    }
    fn resolve_with(inputs: &[Floor], required: &[Input]) -> Result<Self, Refusal> {
        let mut seen = BTreeMap::new();
        let mut result = Self::default();
        for f in inputs {
            if f.id.is_empty()
                || (f.kind == Input::Signed
                    && (f.policy.mcp.is_none() || !crate::mcp_binding::valid_epoch(&f.id)))
                || f.policy
                    .mcp
                    .as_ref()
                    .is_some_and(|bs| crate::mcp_binding::validate_bindings(bs).is_err())
                || (matches!(f.kind, Input::Signed) || REQUIRED.contains(&f.kind))
                    && seen
                        .keys()
                        .any(|(kind, id)| *kind == f.kind && *id != &f.id)
                || f.revision == 0
                || f.revision > MAX_SAFE
                || f.policy.spend_micros.is_some_and(|s| s > MAX_SAFE)
                || seen.insert((f.kind, &f.id), f).is_some_and(|old| old != f)
            {
                return Err(Refusal::InvalidInput);
            }
            if !matches!(f.kind, Input::Caller | Input::Call | Input::Session) {
                result.restrict(&f.policy);
            }
        }
        if !required.iter().all(|k| inputs.iter().any(|f| f.kind == *k)) {
            return Err(Refusal::MissingFloor);
        }
        let ceiling = result.clone();
        for f in inputs
            .iter()
            .filter(|f| matches!(f.kind, Input::Caller | Input::Call | Input::Session))
        {
            let p = &f.policy;
            let mut narrowed = ceiling.clone();
            narrowed.restrict(p);
            macro_rules! check {($($field:ident),*)=>{if $(p.$field.is_some() && p.$field!=narrowed.$field)||* {return Err(Refusal::Escalation)}}}
            check!(
                mcp,
                actions,
                tools,
                methods,
                sources,
                targets,
                call_eligibility,
                placements,
                spend_micros,
                concurrency,
                delegation,
                sandboxes
            );
            result.restrict(p);
        }
        if result.sandboxes.as_ref().is_some_and(BTreeSet::is_empty) {
            return Err(Refusal::SandboxConflict);
        }
        if let Some(actions) = &mut result.actions {
            actions.retain(|a| !result.denials.contains(a));
        }
        Ok(result)
    }
    /// A predecessor knows only the inline Agent revision. Compare the full
    /// decision, including inherited restrictions, before using the shadow.
    pub fn resolve_shadowed(inputs: &[Floor]) -> Result<Self, Refusal> {
        let decision = Self::resolve(inputs)?;
        let inline = inputs
            .iter()
            .filter(|f| f.kind != Input::Profile)
            .cloned()
            .collect::<Vec<_>>();
        decision.rollback_parity(&Self::resolve(&inline)?)?;
        Ok(decision)
    }
    pub fn rollback_parity(&self, legacy: &Self) -> Result<(), Refusal> {
        if self == legacy {
            Ok(())
        } else {
            Err(Refusal::RollbackMismatch)
        }
    }
}
const MAX_SAFE: u64 = 9_007_199_254_740_991;
