use super::*;
use std::collections::BTreeSet;

/// Assigned by trusted workload classification, independently of supply.
/// A Blueprint cannot assign its own class or toleration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkloadClass(pub std::num::NonZeroU64);

#[derive(Clone, Debug)]
pub enum HostTaint {
    RuntimeOnly,
    Reserved(WorkloadClass),
    Draining,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObservationKey {
    pub enrollment: String,
    pub challenge: String,
    pub boot: String,
    pub route: String,
    pub policy: u64,
    pub generation: String,
    pub digest: String,
}
#[derive(Clone, Debug)]
pub struct Capacity {
    pub total: Resources,
    pub carve_out: Resources,
    pub ceiling: Resources,
    pub reserved: Resources,
    pub headroom: Resources,
}
impl Capacity {
    pub fn available(&self) -> Resources {
        macro_rules! dim {
            ($d:ident) => {
                self.total
                    .$d
                    .saturating_sub(self.carve_out.$d)
                    .min(self.ceiling.$d)
                    .saturating_sub(self.reserved.$d)
                    .min(self.headroom.$d)
            };
        }
        Resources {
            cpu_millis: dim!(cpu_millis),
            memory_mib: dim!(memory_mib),
            slots: dim!(slots),
        }
    }
}
#[derive(Clone, Debug)]
pub struct HostFacts {
    pub site: Site,
    pub taints: Vec<HostTaint>,
    pub ceiling: Option<Network>,
    pub expected: ObservationKey,
    pub last_sequence: u64,
}
#[derive(Clone, Debug)]
pub struct HostStatus {
    pub observed: ObservationKey,
    pub sequence: u64,
    pub timestamp: u64,
    pub connected: bool,
    pub authenticated: Condition,
    pub healthy: Condition,
    pub local_floor: Condition,
    pub capacity: Option<Capacity>,
    pub guarantees: BTreeSet<NetworkGuarantee>,
    pub evidence: BTreeSet<Proof>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Proof {
    Unit,
    Isolation,
    MediatedEgress,
    GuestImage,
    GuestBoot,
    Instance,
    Network,
    DriverMachine,
    EpochRelay,
    ScopedMounts,
    Revocation,
    Destruction,
    ApiReceipt,
    CredentialFree,
    ReadOnly,
    SingleUserFirewall,
}
pub fn compatibility(site: &Site, role: Role) -> Option<&'static [Proof]> {
    use Driver::*;
    use EnvironmentClass::*;
    use Proof::*;
    match (site.class, site.driver, role) {
        (HostProcess, Systemd, _) => Some(&[Unit, Network]),
        (HostConfined, Systemd, _) => Some(&[Unit, Network, Isolation]),
        (GuestVM, Firecracker, Role::Execution) => {
            Some(&[GuestImage, GuestBoot, Instance, Isolation, Network])
        }
        (Isolate, E2b | CfSandbox, Role::Execution) => Some(&[
            DriverMachine,
            EpochRelay,
            ScopedMounts,
            Isolation,
            Network,
            MediatedEgress,
            Revocation,
            Destruction,
            ApiReceipt,
            Instance,
            CredentialFree,
        ]),
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub struct CandidateSite {
    pub facts: HostFacts,
    pub status: HostStatus,
}
impl CandidateSite {
    pub fn ready(&self, now: u64) -> Result<(), Refusal> {
        let s = &self.status;
        let key = &self.facts.expected;
        if !s.connected {
            return Err(Refusal::Disconnected);
        }
        if s.observed != *key
            || key.enrollment != self.facts.site.enrollment
            || key.policy == 0
            || [
                &key.enrollment,
                &key.boot,
                &key.challenge,
                &key.route,
                &key.digest,
                &key.generation,
            ]
            .iter()
            .any(|v| v.is_empty())
            || s.sequence <= self.facts.last_sequence
            || [s.authenticated, s.healthy, s.local_floor]
                .iter()
                .any(|p| *p != Condition::Verified)
        {
            return Err(Refusal::Evidence);
        }
        if now
            .checked_sub(s.timestamp)
            .is_none_or(|age| age >= LEASE_SECONDS)
        {
            return Err(Refusal::Stale);
        }
        Ok(())
    }
    pub fn check(
        &self,
        role: Role,
        workload: Option<WorkloadClass>,
        req: &PlacementRequirements,
        inherited: &PlacementRequirements,
        profile: Option<&EnvironmentEntry>,
        demand: Resources,
    ) -> Result<u32, Refusal> {
        let site = &self.facts.site;
        let s = &self.status;
        let proofs = compatibility(site, role).ok_or(Refusal::Driver)?;
        if proofs.iter().any(|p| !s.evidence.contains(p))
            || role == Role::Execution && !s.evidence.contains(&Proof::CredentialFree)
        {
            return Err(Refusal::Driver);
        }
        if profile.is_some_and(|e| {
            !e.classes.contains(&site.class)
                || !e.drivers.contains(&site.driver)
                || e.isolated && !s.evidence.contains(&Proof::Isolation)
                || e.mediated_egress && !s.evidence.contains(&Proof::MediatedEgress)
        }) {
            return Err(Refusal::Environment);
        }
        if self.facts.taints.iter().any(|t| match t {
            HostTaint::RuntimeOnly => !matches!(role, Role::Runtime | Role::Custody),
            HostTaint::Reserved(class) => workload != Some(*class),
            HostTaint::Draining => true,
        }) {
            return Err(Refusal::Taint);
        }
        if [req, inherited].iter().any(|r| {
            r.required
                .as_ref()
                .is_some_and(|set| !set.contains(&site.enrollment))
        }) {
            return Err(Refusal::Affinity);
        }
        if !demand.fits(s.capacity.as_ref().ok_or(Refusal::Capacity)?.available()) {
            return Err(Refusal::Capacity);
        }
        Ok(req
            .preferred
            .iter()
            .filter(|p| p.enrollment == site.enrollment)
            .map(|p| u32::from(p.weight))
            .sum())
    }
}
#[derive(Default, Clone, Debug)]
pub struct WorkspaceRestrictions {
    pub denied_supply: BTreeSet<Provider>,
    pub denied_data: Names,
    pub execution: Network,
}
#[derive(Clone, Debug)]
pub struct Restrictions {
    pub provider: Network,
    pub account: Network,
    pub workspace: WorkspaceRestrictions,
    pub inherited: Roles<Network>,
    pub environment: Option<EnvironmentProfile>,
}
pub type EffectiveNetwork = Network;
impl Restrictions {
    pub fn effective(
        &self,
        role: Role,
        host: &CandidateSite,
        floor: &SafetyFloor,
    ) -> Result<EffectiveNetwork, Refusal> {
        let mut net = host.facts.ceiling.clone().ok_or(Refusal::Evidence)?;
        if role == Role::Execution {
            net.restrict(&self.workspace.execution)
        } else {
            if self.workspace.denied_supply.contains(&floor.provider()) {
                return Err(Refusal::Workspace);
            }
            net.restrict(&self.provider);
            net.restrict(&self.account);
            net.require.extend(floor.guarantees());
        }
        if let Some(entry) = self
            .environment
            .as_ref()
            .and_then(|profile| profile.get(role).as_ref())
        {
            net.restrict(&entry.network)
        }
        net.restrict(self.inherited.get(role));
        if !net.require.is_subset(&host.status.guarantees) {
            return Err(Refusal::Network);
        }
        Ok(net)
    }
}
