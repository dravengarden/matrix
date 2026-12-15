//! V1 Portolan B readers. There are deliberately no extension maps, host
//! facts, tolerations, approvals, secrets or evidence fields in these schemas.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvironmentClass {
    HostProcess,
    HostConfined,
    GuestVM,
    Isolate,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Driver {
    Systemd,
    Firecracker,
    E2b,
    CfSandbox,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Roles<T> {
    pub runtime: T,
    pub execution: T,
}
impl<T> Roles<T> {
    pub fn get(&self, role: Role) -> &T {
        if role == Role::Execution {
            &self.execution
        } else {
            &self.runtime
        }
    }
}
pub type Names = BTreeSet<String>;
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Network {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow: Option<Names>,
    pub deny: Names,
    pub require: BTreeSet<NetworkGuarantee>,
}
impl Network {
    pub fn restrict(&mut self, overlay: &Self) {
        if let Some(set) = &overlay.allow {
            if let Some(allowed) = &mut self.allow {
                allowed.retain(|id| set.contains(id))
            } else {
                self.allow = Some(set.clone())
            }
        }
        self.deny.extend(overlay.deny.iter().cloned());
        self.require.extend(&overlay.require);
    }
    pub fn permits(&self, id: &str) -> bool {
        !self.deny.contains(id) && self.allow.as_ref().is_none_or(|a| a.contains(id))
    }
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlacementRequirements {
    pub required: Option<Names>,
    pub preferred: Vec<Preference>,
    pub resources: Resources,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preference {
    pub enrollment: String,
    pub weight: u8,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Resources {
    pub cpu_millis: u64,
    pub memory_mib: u64,
    pub slots: u64,
}
impl Resources {
    pub fn fits(self, limit: Self) -> bool {
        self.cpu_millis <= limit.cpu_millis
            && self.memory_mib <= limit.memory_mib
            && self.slots <= limit.slots
    }
    pub fn checked_sum(self, rhs: Self) -> Option<Self> {
        Some(Self {
            cpu_millis: self.cpu_millis.checked_add(rhs.cpu_millis)?,
            memory_mib: self.memory_mib.checked_add(rhs.memory_mib)?,
            slots: self.slots.checked_add(rhs.slots)?,
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementScope {
    pub runtime: PlacementRequirements,
    pub execution: PlacementRequirements,
    pub descendants: Roles<PlacementRequirements>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentEntry {
    pub classes: BTreeSet<EnvironmentClass>,
    pub drivers: BTreeSet<Driver>,
    pub isolated: bool,
    pub mounts: Names,
    pub network: Network,
    pub mediated_egress: bool,
}
pub type EnvironmentProfile = Roles<Option<EnvironmentEntry>>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallPolicy {
    pub classes: BTreeSet<Initiation>,
    pub targets: Names,
    pub tiers: Names,
    pub risks: Names,
    pub efforts: Names,
    pub lineages: Names,
    pub offerings: Names,
    pub max_depth: u32,
    pub design_rounds: u32,
    pub implementation_rounds: u32,
    pub defer_above_used_percent: Option<u8>,
    pub remaining_floor_percent: Option<u8>,
    pub max_age_seconds: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revision<T> {
    pub version: u32,
    pub revision: u64,
    pub owner: String,
    pub value: T,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ProfileError {
    Malformed { line: usize, column: usize },
    Invalid,
    Stale,
    ExceedsCeiling,
}
fn valid(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b))
}
fn names(set: &Names) -> bool {
    set.len() <= 128 && set.iter().all(|s| valid(s))
}
fn read<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
    owner: &str,
    revision: u64,
) -> Result<Revision<T>, ProfileError> {
    if bytes.len() > 65536 || !valid(owner) || revision == 0 {
        return Err(ProfileError::Invalid);
    }
    let record: Revision<T> =
        serde_json::from_slice(bytes).map_err(|error| ProfileError::Malformed {
            line: error.line(),
            column: error.column(),
        })?;
    if record.version != 1 {
        return Err(ProfileError::Invalid);
    }
    if record.owner != owner || record.revision != revision {
        return Err(ProfileError::Stale);
    }
    Ok(record)
}
pub fn placement_profile(
    bytes: &[u8],
    owner: &str,
    revision: u64,
    limit: Resources,
) -> Result<Revision<PlacementScope>, ProfileError> {
    let record = read::<PlacementScope>(bytes, owner, revision)?;
    let v = &record.value;
    for req in [
        &v.runtime,
        &v.execution,
        &v.descendants.runtime,
        &v.descendants.execution,
    ] {
        if req.required.as_ref().is_some_and(|s| !names(s))
            || req.preferred.len() > 64
            || req
                .preferred
                .iter()
                .any(|p| !valid(&p.enrollment) || p.weight > 100)
        {
            return Err(ProfileError::Invalid);
        }
        if !req.resources.fits(limit) {
            return Err(ProfileError::ExceedsCeiling);
        }
    }
    Ok(record)
}
pub fn environment_profile(
    bytes: &[u8],
    owner: &str,
    revision: u64,
) -> Result<Revision<EnvironmentProfile>, ProfileError> {
    let record = read::<EnvironmentProfile>(bytes, owner, revision)?;
    for e in [&record.value.runtime, &record.value.execution]
        .into_iter()
        .flatten()
    {
        if e.classes.is_empty()
            || e.drivers.is_empty()
            || !names(&e.mounts)
            || !names(&e.network.deny)
            || e.network.allow.as_ref().is_some_and(|s| !names(s))
        {
            return Err(ProfileError::Invalid);
        }
    }
    Ok(record)
}

/// Pure structural validation for a `PlacementScope` value (used by Portolan B
/// blueprint compilation and HTTP/MCP writers).
pub fn validate_placement_scope(
    v: &PlacementScope,
    limit: Option<Resources>,
) -> Result<(), ProfileError> {
    for req in [
        &v.runtime,
        &v.execution,
        &v.descendants.runtime,
        &v.descendants.execution,
    ] {
        if req.required.as_ref().is_some_and(|s| !names(s))
            || req.preferred.len() > 64
            || req
                .preferred
                .iter()
                .any(|p| !valid(&p.enrollment) || p.weight > 100)
        {
            return Err(ProfileError::Invalid);
        }
        if let Some(ceiling) = limit
            && !req.resources.fits(ceiling)
        {
            return Err(ProfileError::ExceedsCeiling);
        }
    }
    Ok(())
}

/// Pure structural validation for an `EnvironmentProfile` value.
pub fn validate_environment_profile(v: &EnvironmentProfile) -> Result<(), ProfileError> {
    for e in [&v.runtime, &v.execution].into_iter().flatten() {
        if e.classes.is_empty()
            || e.drivers.is_empty()
            || !names(&e.mounts)
            || !names(&e.network.deny)
            || e.network.allow.as_ref().is_some_and(|s| !names(s))
        {
            return Err(ProfileError::Invalid);
        }
    }
    Ok(())
}

/// Pure structural validation for a `CallPolicy` value (with optional ceiling check).
pub fn validate_call_policy(
    v: &CallPolicy,
    ceiling: Option<&CallPolicy>,
) -> Result<(), ProfileError> {
    for items in [
        &v.targets,
        &v.tiers,
        &v.risks,
        &v.efforts,
        &v.lineages,
        &v.offerings,
    ] {
        if !names(items) {
            return Err(ProfileError::Invalid);
        }
    }
    if v.max_age_seconds.is_some_and(|s| s == 0 || s > 900)
        || [v.defer_above_used_percent, v.remaining_floor_percent]
            .into_iter()
            .flatten()
            .any(|p| p > 100)
    {
        return Err(ProfileError::Invalid);
    }
    if let Some(max) = ceiling {
        for (items, cap) in [
            (&v.targets, &max.targets),
            (&v.tiers, &max.tiers),
            (&v.risks, &max.risks),
            (&v.efforts, &max.efforts),
            (&v.lineages, &max.lineages),
            (&v.offerings, &max.offerings),
        ] {
            if !items.is_subset(cap) {
                return Err(ProfileError::ExceedsCeiling);
            }
        }
        if !v.classes.is_subset(&max.classes)
            || v.max_depth > max.max_depth
            || v.design_rounds > max.design_rounds
            || v.implementation_rounds > max.implementation_rounds
            || v.defer_above_used_percent.unwrap_or(101)
                > max.defer_above_used_percent.unwrap_or(101)
            || v.remaining_floor_percent.unwrap_or(0) < max.remaining_floor_percent.unwrap_or(0)
            || v.max_age_seconds.unwrap_or(900) > max.max_age_seconds.unwrap_or(900)
        {
            return Err(ProfileError::ExceedsCeiling);
        }
    }
    Ok(())
}

/// Semantic comparison of a candidate P10 Portolan B profile against its previous
/// head revision and optional authorized ceiling (`req-v2a108`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileComparison {
    NarrowingOrEqual,
    WideningOrIncomparable,
    OutOfBounds,
}

fn req_narrows(before: &PlacementRequirements, after: &PlacementRequirements) -> bool {
    let required_ok = match (&before.required, &after.required) {
        (None, None) | (None, Some(_)) => true,
        (Some(_), None) => false,
        (Some(prev), Some(next)) => next.is_subset(prev),
    };
    let resources_ok = after.resources.fits(before.resources);
    let preferred_ok = after.preferred == before.preferred
        || after.preferred.iter().all(|next_p| {
            before.preferred.iter().any(|prev_p| {
                prev_p.enrollment == next_p.enrollment && next_p.weight <= prev_p.weight
            })
        });
    required_ok && resources_ok && preferred_ok
}

pub fn compare_placement_scope(
    before: Option<&PlacementScope>,
    after: &PlacementScope,
    ceiling: Option<Resources>,
) -> ProfileComparison {
    if validate_placement_scope(after, ceiling).is_err() {
        return ProfileComparison::OutOfBounds;
    }
    let Some(prev) = before else {
        return ProfileComparison::WideningOrIncomparable;
    };
    if req_narrows(&prev.runtime, &after.runtime)
        && req_narrows(&prev.execution, &after.execution)
        && req_narrows(&prev.descendants.runtime, &after.descendants.runtime)
        && req_narrows(&prev.descendants.execution, &after.descendants.execution)
    {
        ProfileComparison::NarrowingOrEqual
    } else {
        ProfileComparison::WideningOrIncomparable
    }
}

pub fn compare_call_policy(
    before: Option<&CallPolicy>,
    after: &CallPolicy,
    ceiling: Option<&CallPolicy>,
) -> ProfileComparison {
    if validate_call_policy(after, ceiling).is_err() {
        return ProfileComparison::OutOfBounds;
    }
    let Some(prev) = before else {
        return ProfileComparison::WideningOrIncomparable;
    };
    if validate_call_policy(after, Some(prev)).is_ok() {
        ProfileComparison::NarrowingOrEqual
    } else {
        ProfileComparison::WideningOrIncomparable
    }
}

fn env_entry_narrows(before: &Option<EnvironmentEntry>, after: &Option<EnvironmentEntry>) -> bool {
    match (before, after) {
        (None, None) | (None, Some(_)) => true,
        (Some(_), None) => false,
        (Some(prev), Some(next)) => {
            let allow_ok = match (&prev.network.allow, &next.network.allow) {
                (None, None) | (None, Some(_)) => true,
                (Some(_), None) => false,
                (Some(p), Some(n)) => n.is_subset(p),
            };
            next.classes.is_subset(&prev.classes)
                && next.drivers.is_subset(&prev.drivers)
                && next.mounts.is_subset(&prev.mounts)
                && (!prev.isolated || next.isolated)
                && (!prev.mediated_egress || next.mediated_egress)
                && allow_ok
                && prev.network.deny.is_subset(&next.network.deny)
                && prev.network.require.is_subset(&next.network.require)
        }
    }
}

pub fn compare_environment_profile(
    before: Option<&EnvironmentProfile>,
    after: &EnvironmentProfile,
) -> ProfileComparison {
    if validate_environment_profile(after).is_err() {
        return ProfileComparison::OutOfBounds;
    }
    let Some(prev) = before else {
        return ProfileComparison::WideningOrIncomparable;
    };
    if env_entry_narrows(&prev.runtime, &after.runtime)
        && env_entry_narrows(&prev.execution, &after.execution)
    {
        ProfileComparison::NarrowingOrEqual
    } else {
        ProfileComparison::WideningOrIncomparable
    }
}
pub fn call_policy(
    bytes: &[u8],
    owner: &str,
    revision: u64,
    ceiling: &CallPolicy,
) -> Result<Revision<CallPolicy>, ProfileError> {
    let record = read::<CallPolicy>(bytes, owner, revision)?;
    let v = &record.value;
    for (items, max) in [
        (&v.targets, &ceiling.targets),
        (&v.tiers, &ceiling.tiers),
        (&v.risks, &ceiling.risks),
        (&v.efforts, &ceiling.efforts),
        (&v.lineages, &ceiling.lineages),
        (&v.offerings, &ceiling.offerings),
    ] {
        if !names(items) || !items.is_subset(max) {
            return Err(ProfileError::ExceedsCeiling);
        }
    }
    if !v.classes.is_subset(&ceiling.classes)
        || v.max_depth > ceiling.max_depth
        || v.design_rounds > ceiling.design_rounds
        || v.implementation_rounds > ceiling.implementation_rounds
        || v.defer_above_used_percent.unwrap_or(101)
            > ceiling.defer_above_used_percent.unwrap_or(101)
        || v.remaining_floor_percent < ceiling.remaining_floor_percent
        || v.max_age_seconds.unwrap_or(900) > ceiling.max_age_seconds.unwrap_or(900)
    {
        return Err(ProfileError::ExceedsCeiling);
    }
    if v.max_age_seconds.is_some_and(|v| v == 0 || v > 900)
        || [v.defer_above_used_percent, v.remaining_floor_percent]
            .into_iter()
            .flatten()
            .any(|p| p > 100)
    {
        return Err(ProfileError::Invalid);
    }
    Ok(record)
}

impl Resources {
    pub(super) fn minimum(self, other: Self) -> Self {
        Self {
            cpu_millis: self.cpu_millis.max(other.cpu_millis),
            memory_mib: self.memory_mib.max(other.memory_mib),
            slots: self.slots.max(other.slots),
        }
    }
}
impl PlacementScope {
    /// Only explicit descendants predicates flow down. Current-site selection,
    /// preferences and provider permissions are never inherited.
    pub fn for_child(
        &self,
        ancestors: &Roles<PlacementRequirements>,
    ) -> Roles<PlacementRequirements> {
        let narrow = |role| {
            let parent = self.descendants.get(role);
            let inherited = ancestors.get(role);
            let required = match (&parent.required, &inherited.required) {
                (Some(a), Some(b)) => Some(a.intersection(b).cloned().collect()),
                (a, b) => a.clone().or_else(|| b.clone()),
            };
            PlacementRequirements {
                required,
                preferred: vec![],
                resources: parent.resources.minimum(inherited.resources),
            }
        };
        Roles {
            runtime: narrow(Role::Runtime),
            execution: narrow(Role::Execution),
        }
    }
}

impl EnvironmentProfile {
    /// Missing entries are the identity, including after a profile was
    /// removed. Explicit empty sets remain absorbing.
    pub(super) fn restrict(&mut self, other: &Self) {
        for (selected, overlay) in [
            (&mut self.runtime, &other.runtime),
            (&mut self.execution, &other.execution),
        ] {
            let Some(limit) = overlay else { continue };
            if let Some(entry) = selected {
                entry.classes.retain(|c| limit.classes.contains(c));
                entry.drivers.retain(|d| limit.drivers.contains(d));
                entry.mounts.retain(|m| limit.mounts.contains(m));
                entry.isolated |= limit.isolated;
                entry.mediated_egress |= limit.mediated_egress;
                entry.network.restrict(&limit.network);
            } else {
                *selected = Some(limit.clone());
            }
        }
    }
}
