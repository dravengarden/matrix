//! Pure P10-A shadow admission. No dispatch, reservation, writer or live probe.
mod budget;
mod lifetime;
mod profiles;
mod shadow;
mod sites;
use crate::matrix_policy_floor::*;
use crate::store::policy_profiles::{EffectivePolicy, Floor};
pub use budget::*;
pub use lifetime::*;
pub use profiles::*;
pub use shadow::*;
pub use sites::*;
use std::collections::BTreeSet;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    Context,
    Policy,
    Recovery,
    Binding,
    Quota,
    Budget,
    UnknownBound,
    Disconnected,
    Evidence,
    Stale,
    Driver,
    Environment,
    Taint,
    Affinity,
    Capacity,
    Workspace,
    Network,
    Guard,
    Supply,
    Floor,
    NoCandidate,
    Approval,
    Lineage,
    ReviewLimit,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Topology {
    Colocated,
    Split,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Eligible,
    Deny,
    Defer,
}
#[derive(Debug, serde::Serialize)]
pub struct PlacementExplain {
    pub decision: Decision,
    pub topology: Option<Topology>,
    pub runtime: Option<String>,
    pub execution: Option<String>,
    pub excluded: Vec<Refusal>,
    pub refusal_code: Option<Refusal>,
}
#[derive(Debug)]
pub struct AdmissionDecision {
    pub explain: PlacementExplain,
    pub plan: Option<Plan>,
}
#[derive(Debug)]
pub struct Plan {
    pub binding: ExecutionBinding,
    pub network: Roles<EffectiveNetwork>,
    pub demand: Vec<Demand>,
    pub local_root_residual: bool,
    pub score: u32,
    pub revisions: Vec<(String, u64)>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Definition,
    Placement,
    Effect,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvocationKind {
    Direct,
    Managed,
    DesignReview,
    ImplementationReview,
    Delegate,
    Spawn,
    Create,
    Deliver,
    Route,
    Subagent,
    Automation,
    Tool,
    Account,
    Recovery,
    Fork,
    Switch,
    Duplicate,
    Continuation,
    Fallback,
}
pub struct InvocationIntent {
    pub scope: EffectScope,
    pub kind: InvocationKind,
    pub root_turn: String,
    pub parent: Option<String>,
    pub agent: String,
    pub route: String,
    pub task: String,
    pub tier: String,
    pub risk: String,
    pub effort: String,
    pub target: String,
    pub lineage: String,
    pub offering: String,
    pub workspace: String,
    pub depth: u32,
    pub task_rounds: u32,
    pub root_rounds: u32,
    pub placement: PlacementScope,
    pub inherited: Roles<PlacementRequirements>,
    pub restrictions: Restrictions,
    pub required_mounts: Roles<Names>,
    pub data: Names,
    pub distinct: bool,
}
pub struct Candidate {
    pub runtime: CandidateSite,
    pub execution: CandidateSite,
    pub controller: Verified,
    pub machine: Verified,
    pub guard_a: Condition,
    pub guard_b: Condition,
    pub floors: Vec<Floor>,
    pub compatibility: Condition,
}
pub struct AdmissionEvaluator {
    pub now: u64,
    pub stage: Stage,
    pub call: Revision<CallPolicy>,
    pub budgets: Vec<Budget>,
    pub authority: Condition,
    pub ancestry: Condition,
    pub profiles: Condition,
    pub approval: Condition,
    pub prior_non_dispatch: Condition,
    pub binding: Option<ExecutionBinding>,
    pub reservation: Condition,
}
impl AdmissionEvaluator {
    fn context(&self, i: &InvocationIntent) -> Result<(), Refusal> {
        let p = &self.call.value;
        if self.call.version != 1
            || self.call.revision == 0
            || self.call.owner != i.scope.identity.owner
            || (i.kind == InvocationKind::Automation
                && i.scope.initiation != Initiation::Automation)
            || [self.authority, self.profiles]
                .iter()
                .any(|c| *c != Condition::Verified)
            || [&i.root_turn, &i.agent, &i.route, &i.task, &i.workspace]
                .iter()
                .any(|s| s.is_empty())
            || (i.depth > 0
                || i.parent.is_some()
                || matches!(
                    i.kind,
                    InvocationKind::Delegate | InvocationKind::Subagent | InvocationKind::Fork
                ))
                && (i.parent.as_ref().is_none_or(String::is_empty)
                    || self.ancestry != Condition::Verified
                    || i.depth == 0)
        {
            return Err(Refusal::Context);
        }
        if self.approval != Condition::Verified
            || i.kind == InvocationKind::Fallback && self.prior_non_dispatch != Condition::Verified
        {
            return Err(Refusal::Approval);
        }
        if i.lineage.is_empty() || !p.lineages.contains(&i.lineage) {
            return Err(Refusal::Lineage);
        }
        if !p.classes.contains(&i.scope.initiation)
            || !p.targets.contains(&i.target)
            || !p.tiers.contains(&i.tier)
            || !p.risks.contains(&i.risk)
            || !p.efforts.contains(&i.effort)
            || !p.offerings.contains(&i.offering)
            || i.depth > p.max_depth
        {
            return Err(Refusal::Policy);
        }
        let limit = match i.kind {
            InvocationKind::DesignReview => Some(p.design_rounds),
            InvocationKind::ImplementationReview => Some(p.implementation_rounds),
            _ => None,
        };
        if limit.is_some_and(|n| i.task_rounds.max(i.root_rounds) >= n) {
            return Err(Refusal::ReviewLimit);
        }
        if !i.data.is_disjoint(&i.restrictions.workspace.denied_data) {
            return Err(Refusal::Workspace);
        }
        Ok(())
    }

    fn evidence(&self, i: &InvocationIntent, c: &Candidate) -> Result<(), Refusal> {
        if c.guard_a != Condition::Verified || c.guard_b != Condition::Verified {
            return Err(Refusal::Guard);
        }
        if c.compatibility != Condition::Verified {
            return Err(Refusal::Supply);
        }
        let key = &c.runtime.facts.expected;
        if c.controller.boundary() != Boundary::Controller
            || c.machine.boundary() != Boundary::Machine
            || c.controller.supply() != c.machine.supply()
            || c.controller.scope() != c.machine.scope()
            || c.controller.transit() != c.machine.transit()
            || c.controller.floor().guarantees() != c.machine.floor().guarantees()
            || c.controller.floor().host() != c.machine.floor().host()
        {
            return Err(Refusal::Floor);
        }
        let q = c.controller.scope();
        let mut expected = i.scope.clone();
        if self.stage != Stage::Effect {
            expected.enrollment = key.enrollment.clone();
            expected.boot = key.boot.clone();
            expected.instance = q.instance.clone();
            expected.epoch = q.epoch;
        }
        if key.enrollment != c.runtime.facts.site.enrollment
            || &expected != q
            || q.enrollment != key.enrollment
            || q.boot != key.boot
            || q.generation != key.generation
            || [&c.controller, &c.machine]
                .iter()
                .any(|p| p.digest() != key.digest || p.challenge() != key.challenge)
        {
            return Err(Refusal::Binding);
        }
        if self.stage != Stage::Definition {
            c.runtime.ready(self.now)?;
            c.execution.ready(self.now)?;
            if !c.controller.fresh(self.now) || !c.machine.fresh(self.now) {
                return Err(Refusal::Stale);
            }
        }
        Ok(())
    }

    fn pair(&self, i: &InvocationIntent, c: &Candidate) -> Result<Plan, Refusal> {
        self.evidence(i, c)?;
        let role = i.scope.role;
        let r = &c.runtime;
        let e = &c.execution;
        let floor = c.controller.floor();
        let colocated = r.facts.site.enrollment == e.facts.site.enrollment;
        if colocated && (i.distinct || r.facts.expected.boot != e.facts.expected.boot) {
            return Err(Refusal::Binding);
        }
        if !colocated && !e.status.evidence.contains(&Proof::ReadOnly) {
            return Err(Refusal::Workspace);
        }
        if floor.local_root_residual()
            && (!colocated
                || i.parent.is_some()
                || i.kind != InvocationKind::Direct
                || r.facts.site.class != EnvironmentClass::HostProcess
                || e.facts.site.class != EnvironmentClass::HostProcess
                || !e.status.evidence.contains(&Proof::SingleUserFirewall))
        {
            return Err(Refusal::Floor);
        }
        let placement = &i.placement;
        let rd = placement
            .runtime
            .resources
            .minimum(i.inherited.runtime.resources);
        let ed = placement
            .execution
            .resources
            .minimum(i.inherited.execution.resources);
        let sum = if colocated {
            Some(rd.checked_sum(ed).ok_or(Refusal::Capacity)?)
        } else {
            None
        };
        let mut score = 0;
        for (host, role, req, demand) in [
            (r, role, &placement.runtime, rd),
            (e, Role::Execution, &placement.execution, ed),
        ] {
            let profile = i
                .restrictions
                .environment
                .as_ref()
                .and_then(|p| p.get(role).as_ref());
            if profile.is_some_and(|p| !i.required_mounts.get(role).is_subset(&p.mounts)) {
                return Err(Refusal::Environment);
            }
            score += host.check(
                role,
                floor.provider(),
                req,
                i.inherited.get(role),
                profile,
                sum.unwrap_or(demand),
            )?;
        }
        let mut runtime = i.restrictions.effective(role, r, floor)?;
        let mut execution = i.restrictions.effective(Role::Execution, e, floor)?;
        if let Some(original) = &self.binding {
            runtime.restrict(&original.network.runtime);
            execution.restrict(&original.network.execution);
        }
        if !runtime.require.is_subset(&r.status.guarantees)
            || !execution.require.is_subset(&e.status.guarantees)
            || c.controller.transit().iter().any(|d| !runtime.permits(d))
        {
            return Err(Refusal::Network);
        }
        if !runtime.permits(&i.scope.destination) {
            return Err(Refusal::Network);
        }

        let mut policy = EffectivePolicy::resolve(&c.floors).map_err(policy_refusal)?;
        if let Some(original) = &self.binding {
            policy.restrict(&original.maximum)
        }
        if policy
            .targets
            .as_ref()
            .is_some_and(|s| !s.contains(&i.target))
            || policy.denials.contains(&i.target)
            || policy
                .placements
                .as_ref()
                .is_some_and(|s| !s.contains(&r.facts.site.enrollment))
            || policy.delegation.is_some_and(|n| i.depth > n)
        {
            return Err(Refusal::Policy);
        }
        let binding = ExecutionBinding {
            sites: Roles {
                runtime: r.facts.site.clone(),
                execution: e.facts.site.clone(),
            },
            supply: c.controller.supply().clone(),
            workspace: i.workspace.clone(),
            account: i.scope.identity.clone(),
            maximum: policy,
            network: Roles {
                runtime: runtime.clone(),
                execution: execution.clone(),
            },
        };
        if self.stage == Stage::Effect
            && (self.binding.is_none() || self.reservation != Condition::Verified)
        {
            return Err(Refusal::Binding);
        }
        if let Some(pinned) = &self.binding {
            pinned.relaunch(&binding, &binding.maximum, &Names::new())?;
        }
        let demand = if self.stage == Stage::Definition {
            vec![]
        } else {
            preview(&self.call.value, &self.budgets, self.now)?
        };
        enforce_limits(&binding.maximum, &demand, self.stage)?;
        let mut revisions: Vec<_> = c
            .floors
            .iter()
            .map(|f| (f.id.clone(), f.revision))
            .collect();
        revisions.push(("call".into(), self.call.revision));
        Ok(Plan {
            binding,
            network: Roles { runtime, execution },
            demand,
            score,
            local_root_residual: floor.local_root_residual(),
            revisions,
        })
    }

    pub fn evaluate(&self, i: &InvocationIntent, candidates: &[Candidate]) -> AdmissionDecision {
        let mut excluded = BTreeSet::new();
        let mut best = None;
        let context = self.context(i);
        if let Err(code) = context {
            excluded.insert(code);
        } else {
            for c in candidates {
                match self.pair(i, c) {
                    Err(code) => {
                        excluded.insert(code);
                    }
                    Ok(plan) => {
                        let sites = &plan.binding.sites;
                        let rank = (
                            std::cmp::Reverse(plan.score),
                            sites.runtime.enrollment.clone(),
                            sites.execution.enrollment.clone(),
                            sites.runtime.environment.clone(),
                            sites.execution.environment.clone(),
                        );
                        if best.as_ref().is_none_or(|(old, _)| rank < *old) {
                            best = Some((rank, plan))
                        }
                    }
                }
            }
        }
        let plan = best.map(|(_, plan)| plan);
        let sites = plan.as_ref().map(|p| &p.binding.sites);
        let refusal_code = plan
            .is_none()
            .then(|| excluded.first().copied().unwrap_or(Refusal::NoCandidate));
        let decision = match refusal_code {
            None => Decision::Eligible,
            Some(Refusal::Quota) if i.kind == InvocationKind::Automation => Decision::Defer,
            _ => Decision::Deny,
        };
        let explain = PlacementExplain {
            decision,
            topology: sites.map(|s| {
                if s.runtime.enrollment == s.execution.enrollment {
                    Topology::Colocated
                } else {
                    Topology::Split
                }
            }),
            runtime: sites.map(|s| s.runtime.enrollment.clone()),
            execution: sites.map(|s| s.execution.enrollment.clone()),
            excluded: excluded.into_iter().collect(),
            refusal_code,
        };
        AdmissionDecision { explain, plan }
    }
}

fn policy_refusal(error: crate::store::policy_profiles::Refusal) -> Refusal {
    use crate::store::policy_profiles::Refusal as P7;
    match error {
        P7::MissingFloor | P7::InvalidInput => Refusal::Context,
        P7::SandboxConflict => Refusal::Environment,
        P7::Escalation => Refusal::Policy,
        P7::RollbackMismatch => Refusal::Recovery,
    }
}
