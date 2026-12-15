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
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseEpoch {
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
impl LeaseEpoch {
    /// Local CLOCK_BOOTTIME only. Loss of the Controller is intentionally not
    /// a parameter. Failure latches the fence even if proof later recovers.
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
            || now >= self.deadline
            || now
                .checked_sub(self.checked)
                .is_none_or(|age| age > REFRESH_SECONDS)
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
            Lifetime::Fence
        } else {
            Lifetime::Continue
        }
    }
    pub fn lost(
        &self,
        site: &Site,
        fresh_boot: Option<(&str, &str)>,
        destruction: Option<(&str, u64)>,
    ) -> Lifetime {
        if destruction == Some((&self.instance, self.epoch))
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
