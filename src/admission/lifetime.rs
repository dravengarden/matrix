use super::*;
use crate::store::policy_profiles::snapshot::{Scope, Snapshot};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Site {
    pub enrollment: String,
    pub environment: String,
    pub class: EnvironmentClass,
    pub driver: Driver,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionBinding {
    pub sites: Roles<Site>,
    pub supply: Supply,
    pub workspace: String,
    pub account: Identity,
    pub maximum: EffectivePolicy,
    pub network: Roles<Network>,
    pub environment: EnvironmentProfile,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseEpoch {
    site: Site,
    pub epoch: u64,
    pub instance: String,
    pub boot: String,
    pub driver_release: String,
    pub floor_digest: String,
    pub admission: String,
    pub checked: u64,
    pub deadline: u64,
    pub authority_expiry: u64,
}
pub const REFRESH_SECONDS: u64 = 30;
pub const LEASE_SECONDS: u64 = 90;
#[derive(Debug, PartialEq, Eq)]
pub enum Lifetime {
    Continue,
    Fence,
    Terminated,
}
pub struct LeaseInstance {
    pub instance: String,
    pub boot: String,
    pub driver_release: String,
    pub floor_digest: String,
    pub admission: String,
}
impl LeaseEpoch {
    pub fn start(
        site: Site,
        epoch: u64,
        instance: LeaseInstance,
        now: u64,
        authority_expiry: u64,
    ) -> Self {
        Self {
            site,
            epoch,
            instance: instance.instance,
            boot: instance.boot,
            driver_release: instance.driver_release,
            floor_digest: instance.floor_digest,
            admission: instance.admission,
            checked: now,
            deadline: now.saturating_add(LEASE_SECONDS).min(authority_expiry),
            authority_expiry,
        }
    }
    pub fn site(&self) -> &Site {
        &self.site
    }

    /// Local CLOCK_BOOTTIME only. Loss of the Controller is intentionally not
    /// a parameter. `REFRESH_SECONDS` (30s) is the scheduled revalidation
    /// cadence while `self.deadline` (90s, capped by `authority_expiry`) is the
    /// fencing limit. Failure latches the fence even if proof later recovers.
    pub fn renew(
        &mut self,
        now: u64,
        boot: &str,
        epoch: u64,
        local: Condition,
        expiry: u64,
    ) -> Lifetime {
        if boot != self.boot
            || epoch != self.epoch
            || local != Condition::Verified
            || now < self.checked
            || now >= self.deadline
            || boot.is_empty()
            || epoch == 0
        {
            self.deadline = 0;
            return Lifetime::Fence;
        }
        self.authority_expiry = self.authority_expiry.min(expiry);
        self.deadline = now.saturating_add(LEASE_SECONDS).min(self.authority_expiry);
        self.checked = now;
        if now >= self.deadline {
            self.deadline = 0;
            Lifetime::Fence
        } else {
            Lifetime::Continue
        }
    }
    pub fn lost(
        &self,
        fresh_boot: Option<(&str, &str)>,
        destruction: Option<(&Site, &str, u64)>,
    ) -> Lifetime {
        let site = &self.site;
        if site.enrollment.is_empty() || self.epoch == 0 || self.instance.is_empty() {
            return Lifetime::Fence;
        }
        if destruction == Some((site, &self.instance, self.epoch))
            || (site.class == EnvironmentClass::HostProcess
                && site.driver == Driver::Systemd
                && fresh_boot.is_some_and(|(host, boot)| {
                    host == site.enrollment
                        && !boot.is_empty()
                        && !self.boot.is_empty()
                        && boot != self.boot
                }))
        {
            Lifetime::Terminated
        } else {
            Lifetime::Fence
        }
    }
}

pub struct CreationRow<'a> {
    pub required_policy_schema: Option<i64>,
    pub recorded_legacy: Option<&'a EffectivePolicy>,
    pub active_agent: Option<&'a Scope>,
    pub policy_digest: Option<&'a str>,
    pub policy_snapshot: Option<&'a str>,
}
/// Both store projections use sessions.required_policy_schema. A missing row
/// cannot become SQL NULL through an outer join on session_agents.
pub fn recover(
    row: Option<CreationRow<'_>>,
    current: &[Floor],
) -> Result<EffectivePolicy, Refusal> {
    let row = row.ok_or(Refusal::Recovery)?;
    match row.required_policy_schema {
        None => {
            let mut policy = EffectivePolicy::resolve(current).map_err(policy_refusal)?;
            policy.restrict(row.recorded_legacy.ok_or(Refusal::Recovery)?);
            Ok(policy)
        }
        Some(1) => Snapshot::verify(
            row.active_agent.ok_or(Refusal::Recovery)?,
            row.policy_digest.ok_or(Refusal::Recovery)?,
            row.policy_snapshot.ok_or(Refusal::Recovery)?,
        )
        .map_err(|error| {
            if error.is::<serde_json::Error>() {
                Refusal::Evidence
            } else {
                Refusal::Recovery
            }
        })?
        .enforce(current.to_vec())
        .map_err(policy_refusal),
        _ => Err(Refusal::Recovery),
    }
}
impl ExecutionBinding {
    pub fn relaunch(
        &self,
        candidate: &Self,
        current_floor: &EffectivePolicy,
        required_tools: &Names,
    ) -> Result<EffectivePolicy, Refusal> {
        if self.sites != candidate.sites
            || self.account != candidate.account
            || self.supply != candidate.supply
            || self.workspace != candidate.workspace
        {
            return Err(Refusal::Binding);
        }
        // The candidate must have passed placement with the full effective
        // ceiling. Never accept a wider candidate and discard the difference.
        let mut ceiling = candidate.environment.clone();
        ceiling.restrict(&self.environment);
        if candidate.environment != ceiling {
            return Err(Refusal::Environment);
        }
        for (site, entry) in [
            (&candidate.sites.runtime, &ceiling.runtime),
            (&candidate.sites.execution, &ceiling.execution),
        ] {
            if entry.as_ref().is_some_and(|e| {
                !e.classes.contains(&site.class) || !e.drivers.contains(&site.driver)
            }) {
                return Err(Refusal::Environment);
            }
        }
        let mut result = self.maximum.clone();
        result.restrict(current_floor);
        result.restrict(&candidate.maximum);
        if required_tools.iter().any(|t| {
            result.denials.contains(t) || result.tools.as_ref().is_some_and(|s| !s.contains(t))
        }) || result.sandboxes.as_ref().is_some_and(BTreeSet::is_empty)
        {
            return Err(Refusal::Policy);
        }
        Ok(result)
    }
}

/// Only a completed cohort check can supply this maximum. Keep the exact
/// binding with it so replacing the evaluator's pin invalidates the proof.
#[derive(Debug)]
pub struct RecoveryContext {
    binding: ExecutionBinding,
    maximum: EffectivePolicy,
    scope: Option<Scope>,
}
impl RecoveryContext {
    fn check_scope(
        binding: &ExecutionBinding,
        intent: &InvocationIntent,
        scope: Option<&Scope>,
    ) -> Result<(), Refusal> {
        if intent.kind != InvocationKind::Recovery
            || intent.expected_p7_scope.as_ref() != scope
            || scope.is_some_and(|s| {
                s.owner != binding.account.owner
                    || s.owner != intent.scope.identity.owner
                    || s.placement != binding.sites.runtime.enrollment
                    || s.agent != intent.agent
            })
        {
            return Err(Refusal::Recovery);
        }
        Ok(())
    }

    pub fn verify(
        binding: &ExecutionBinding,
        intent: &InvocationIntent,
        row: CreationRow<'_>,
        current: &[Floor],
    ) -> Result<Self, Refusal> {
        let scope = match row.required_policy_schema {
            Some(1) => Some(row.active_agent.ok_or(Refusal::Recovery)?),
            None => None,
            _ => return Err(Refusal::Recovery),
        };
        Self::check_scope(binding, intent, scope)?;
        let maximum = recover(Some(row), current)?;
        Ok(Self {
            binding: binding.clone(),
            maximum,
            scope: scope.cloned(),
        })
    }

    pub(super) fn maximum(
        &self,
        binding: Option<&ExecutionBinding>,
        intent: &InvocationIntent,
    ) -> Result<&EffectivePolicy, Refusal> {
        if binding != Some(&self.binding) {
            return Err(Refusal::Recovery);
        }
        Self::check_scope(&self.binding, intent, self.scope.as_ref())?;
        Ok(&self.maximum)
    }
}
