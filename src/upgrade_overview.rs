//! Read-only fleet upgrade evidence. The host CLI's pure Plugin planner owns
//! membership/version decisions; neither a snapshot nor an admission probe is
//! authority to execute any of those decisions.

use crate::analytical_query::{self as query, OperationKind, ResolvedUpgradeQuery};
pub use crate::analytical_query::{StatusFilter, UpgradeQuery as OverviewQuery};
use crate::core::{Hub, Status};
use crate::machine_convergence::{
    DesiredComponents, FreezeRecord, Generation, MachinePlugins, PluginDesiredState,
    plugin_plan::{
        CatalogRelease, ConvergeStep, InstalledPlugin, MachinePlan, MachineTarget, SkipReason,
        StepKind, compare_versions, latest_ready, plan_machine,
    },
};
use crate::machine_protocol::{
    ComponentConvergence, ComponentConvergenceState, ComponentId, ComponentInventory,
    ComponentKind, ComponentState, ComponentUpdate, MachineSummary, PluginInstallationState,
    PluginInventory, PluginLifecycleOwner,
};
use crate::plugin_catalog::{PluginCatalog, PluginCatalogEntry, PluginReleaseState};
use crate::plugin_operation::{
    Actor, Operation, Phase, Problem,
    installation::{InstallOperation, InstallPhase, InstallProblem},
};
use anyhow::{Result, ensure};
use cowboy_plugin_sdk::{PluginContractInventory, PluginKind};
use cowboy_provider_sdk::PlatformTarget;
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

mod view;
const NEXT_HINT: &str = "narrow machines/plugins/layers or use compact=false; repeat history filters with operations_next_cursor";

const OVERVIEW_SCHEMA: &str = "cowboy.upgrade-overview/v1";
pub const COMPACT_BYTES: usize = 10_240;

/// Only the authenticated transport constructs this scope. A product Owner
/// is still a product principal, not an admin-cookie identity. The user ID
/// also scopes the caller-relative operation initiator, even in local mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum PrincipalScope {
    Admin,
    Product {
        user_id: String,
        restrict_sessions: bool,
    },
}

impl PrincipalScope {
    fn session_visible(&self, owner: Option<&str>) -> bool {
        match self {
            Self::Product {
                user_id,
                restrict_sessions: true,
            } => owner == Some(user_id.as_str()),
            Self::Product {
                restrict_sessions: false,
                ..
            }
            | Self::Admin => true,
        }
    }

    fn initiator(&self, actor: &Actor) -> Initiator {
        match actor {
            Actor::Product { user_id } => match self {
                Self::Product {
                    user_id: caller, ..
                } if caller == user_id => Initiator::SelfProduct,
                _ => Initiator::OtherProduct,
            },
            Actor::Admin { account } if account.starts_with("unix-uid:") => Initiator::HostOperator,
            Actor::Admin { .. } => Initiator::Admin,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Initiator {
    #[serde(rename = "self")]
    SelfProduct,
    OtherProduct,
    Admin,
    HostOperator,
}

/// Only closed problem codes, never the receipt, original intent, actor,
/// account/session IDs or a serialized journal row.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(untagged)]
enum OperationProblem {
    Install(InstallProblem),
    Uninstall(Problem),
}

#[derive(Debug, Clone, Serialize)]
struct OperationRow {
    kind: OperationKind,
    operation_id: String,
    machine_id: String,
    plugin_id: String,
    target_version: String,
    generation_digest: String,
    phase: &'static str,
    terminal: bool,
    needs_attention: bool,
    initiator: Initiator,
    problem: Option<OperationProblem>,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl OperationRow {
    fn install(op: InstallOperation, scope: &PrincipalScope) -> Self {
        Self {
            kind: OperationKind::Install,
            initiator: scope.initiator(&op.intent.actor),
            operation_id: op.intent.operation_id,
            machine_id: op.intent.machine_id,
            plugin_id: op.intent.plugin_id,
            target_version: op.intent.plugin_version,
            generation_digest: op.intent.generation_digest,
            phase: op.phase.as_str(),
            terminal: op.phase.terminal(),
            needs_attention: op.phase == InstallPhase::NeedsAttention,
            problem: op.problem.map(OperationProblem::Install),
            created_at_ms: op.created_at_ms,
            updated_at_ms: op.updated_at_ms,
        }
    }

    fn uninstall(op: Operation, scope: &PrincipalScope) -> Self {
        Self {
            kind: OperationKind::Uninstall,
            initiator: scope.initiator(&op.intent.actor),
            operation_id: op.intent.operation_id,
            machine_id: op.intent.machine_id,
            plugin_id: op.intent.plugin_id,
            target_version: op.intent.plugin_version,
            generation_digest: op.intent.generation_digest,
            phase: op.phase.as_str(),
            terminal: op.phase.terminal(),
            needs_attention: op.phase == Phase::NeedsAttention,
            problem: op.problem.map(OperationProblem::Uninstall),
            created_at_ms: op.created_at_ms,
            updated_at_ms: op.updated_at_ms,
        }
    }

    fn compact(&mut self) {
        shorten_digest(&mut self.generation_digest);
    }
}

fn operation_rows(
    installs: Vec<InstallOperation>,
    uninstalls: Vec<Operation>,
    scope: &PrincipalScope,
) -> Vec<OperationRow> {
    installs
        .into_iter()
        .map(|op| OperationRow::install(op, scope))
        .chain(
            uninstalls
                .into_iter()
                .map(|op| OperationRow::uninstall(op, scope)),
        )
        .collect()
}

#[derive(Debug, Default)]
pub struct UnresolvedOperations {
    total: usize,
    rows: Vec<OperationRow>,
}

impl UnresolvedOperations {
    #[must_use]
    pub fn new(
        installs: Vec<InstallOperation>,
        uninstalls: Vec<Operation>,
        scope: &PrincipalScope,
        total: usize,
    ) -> Self {
        let total = total.max(installs.len() + uninstalls.len());
        let mut rows = operation_rows(installs, uninstalls, scope);
        rows.sort_by(|a, b| {
            (b.updated_at_ms, b.created_at_ms, &b.operation_id, b.kind).cmp(&(
                a.updated_at_ms,
                a.created_at_ms,
                &a.operation_id,
                a.kind,
            ))
        });
        Self { total, rows }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DriftStatus {
    Current,
    UpdateAvailable,
    MissingDesired,
    ExtraUndesired,
    AheadOfCatalog,
    DrainingLeases,
    SdkIncompatible,
    NoAdmissionTarget,
    NoPlatformRelease,
    Unmanaged,
    DigestMismatch,
    Installing,
    Uninstalling,
    Failed,
    Incompatible,
}

impl DriftStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::UpdateAvailable => "update_available",
            Self::MissingDesired => "missing_desired",
            Self::ExtraUndesired => "extra_undesired",
            Self::AheadOfCatalog => "ahead_of_catalog",
            Self::DrainingLeases => "draining_leases",
            Self::SdkIncompatible => "sdk_incompatible",
            Self::NoAdmissionTarget => "no_admission_target",
            Self::NoPlatformRelease => "no_platform_release",
            Self::Unmanaged => "unmanaged",
            Self::DigestMismatch => "digest_mismatch",
            Self::Installing => "installing",
            Self::Uninstalling => "uninstalling",
            Self::Failed => "failed",
            Self::Incompatible => "incompatible",
        }
    }

    fn blocked(self) -> bool {
        matches!(
            self,
            Self::AheadOfCatalog
                | Self::SdkIncompatible
                | Self::NoAdmissionTarget
                | Self::NoPlatformRelease
                | Self::DigestMismatch
                | Self::Failed
                | Self::Incompatible
        )
    }

    fn live(installation: &PluginInventory) -> Option<Self> {
        match installation.state {
            PluginInstallationState::Installing => Some(Self::Installing),
            PluginInstallationState::Uninstalling => Some(Self::Uninstalling),
            PluginInstallationState::Failed => Some(Self::Failed),
            PluginInstallationState::Incompatible => Some(Self::Incompatible),
            PluginInstallationState::Active | PluginInstallationState::Missing => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Ready,
    NoTarget,
    Incompatible,
}

fn drift_status(
    plugin: &str,
    installation: Option<&PluginInventory>,
    plan: &MachinePlan,
    target: Option<&CatalogRelease>,
    admission: Admission,
) -> DriftStatus {
    if let Some(status) = installation.and_then(DriftStatus::live) {
        return status;
    }
    if let Some(step) = plan.steps.iter().find(|step| step.plugin == plugin) {
        return match admission {
            Admission::NoTarget => DriftStatus::NoAdmissionTarget,
            Admission::Incompatible => DriftStatus::SdkIncompatible,
            Admission::Ready => {
                if installation.is_some_and(|entry| entry.active_session_leases > 0) {
                    DriftStatus::DrainingLeases
                } else {
                    match step.kind {
                        StepKind::Install => DriftStatus::MissingDesired,
                        StepKind::Upgrade => DriftStatus::UpdateAvailable,
                    }
                }
            }
        };
    }
    if plan.removals.iter().any(|step| step.plugin == plugin) {
        return DriftStatus::ExtraUndesired;
    }
    if let Some(skip) = plan.skipped.iter().find(|skip| skip.plugin == plugin) {
        return match skip.skip_reason {
            SkipReason::Leases { .. } => DriftStatus::DrainingLeases,
            SkipReason::AheadOfCatalog => DriftStatus::AheadOfCatalog,
            SkipReason::NoPlatformRelease { .. } => DriftStatus::NoPlatformRelease,
            SkipReason::UnlistedKept => DriftStatus::Unmanaged,
        };
    }
    if let (Some(installed), Some(target)) = (installation, target)
        && compare_versions(&installed.plugin_version, &target.plugin_version) == Ordering::Equal
        && installed.generation_digest != target.artifact_digest
    {
        return DriftStatus::DigestMismatch;
    }
    if installation.is_none_or(|entry| entry.state == PluginInstallationState::Missing) {
        return DriftStatus::Unmanaged;
    }
    DriftStatus::Current
}

#[derive(Debug, Clone, Serialize)]
struct PluginRow {
    plugin_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    plugin_kind: Option<PluginKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    desired: Option<bool>,
    state: PluginInstallationState,
    #[serde(skip_serializing_if = "Option::is_none")]
    installed_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    generation_digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rollback_generation_digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    latest_ready_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    latest_ready_digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    min_plugin_sdk: Option<String>,
    active_session_leases: u64,
    drift_status: DriftStatus,
    requires_reconciliation: bool,
}

impl PluginRow {
    fn blocked(&self) -> bool {
        self.requires_reconciliation || self.drift_status.blocked()
    }

    fn current(&self) -> bool {
        self.drift_status == DriftStatus::Current && !self.requires_reconciliation
    }

    fn priority(&self) -> u8 {
        if self.requires_reconciliation {
            4
        } else if self.blocked() {
            3
        } else {
            match self.drift_status {
                DriftStatus::DrainingLeases
                | DriftStatus::Installing
                | DriftStatus::Uninstalling => 2,
                DriftStatus::Current => 0,
                _ => 1,
            }
        }
    }

    fn compact(&mut self) {
        for digest in [
            &mut self.generation_digest,
            &mut self.rollback_generation_digest,
            &mut self.latest_ready_digest,
        ]
        .into_iter()
        .flatten()
        {
            shorten_digest(digest);
        }
    }
}

fn ready(entry: &PluginCatalogEntry) -> bool {
    matches!(entry.release_state, PluginReleaseState::Ready)
        && entry
            .artifact_digest
            .as_ref()
            .is_some_and(|digest| !digest.is_empty())
}

fn exact_entry<'a>(
    entries: &'a [PluginCatalogEntry],
    plugin: &str,
    version: &str,
    digest: &str,
) -> Option<&'a PluginCatalogEntry> {
    entries.iter().find(|entry| {
        entry.plugin_id == plugin
            && entry.plugin_version == version
            && entry.artifact_digest.as_deref() == Some(digest)
            && ready(entry)
    })
}

fn min_sdk(entry: &PluginCatalogEntry) -> Option<String> {
    entry
        .compatibility_requirements
        .as_ref()?
        .plugin_sdk_version
        .clone()
}

fn machine_plan(
    machine: &MachineSummary,
    releases: &[CatalogRelease],
    declared: Option<&MachinePlugins>,
) -> MachinePlan {
    let target = MachineTarget {
        id: machine.id.clone(),
        platform: machine.platform.clone(),
        architecture: machine.architecture.clone(),
        connected: machine.connected,
    };
    let installed: Vec<_> = machine
        .plugins
        .iter()
        .filter(|plugin| plugin.state != PluginInstallationState::Missing)
        .map(|plugin| InstalledPlugin {
            plugin_id: plugin.plugin_id.clone(),
            plugin_version: plugin.plugin_version.clone(),
            active_session_leases: plugin.active_session_leases,
        })
        .collect();
    plan_machine(&target, releases, &installed, &[], declared)
}

fn plugin_rows(
    machine: &MachineSummary,
    plan: &MachinePlan,
    releases: &[CatalogRelease],
    entries: &[PluginCatalogEntry],
    declared: Option<&MachinePlugins>,
    admissions: &BTreeMap<(String, String), Admission>,
) -> Vec<PluginRow> {
    let latest = latest_ready(releases, &machine.platform, &machine.architecture);
    // Catalog-only Plugins that this Machine has never been asked to run
    // belong in catalog_plugins, not in the drift count (e.g. Service auth).
    let mut ids: BTreeSet<_> = machine
        .plugins
        .iter()
        .map(|entry| entry.plugin_id.as_str())
        .collect();
    if let Some(declared) = declared {
        ids.extend(declared.plugins.iter().map(String::as_str));
    }
    ids.into_iter()
        .map(|id| {
            let installation = machine.plugins.iter().find(|entry| entry.plugin_id == id);
            let target = latest.get(id).copied();
            let target_entry = target
                .and_then(|r| exact_entry(entries, id, &r.plugin_version, &r.artifact_digest));
            let known_kind = entries
                .iter()
                .find(|entry| entry.plugin_id == id)
                .map(|e| e.plugin_kind);
            let installed =
                installation.filter(|entry| entry.state != PluginInstallationState::Missing);
            let admission = admissions
                .get(&(machine.id.clone(), id.to_owned()))
                .copied()
                .unwrap_or(Admission::NoTarget);
            PluginRow {
                plugin_id: id.to_owned(),
                plugin_kind: installation.map(|e| e.plugin_kind).or(known_kind),
                desired: declared.map(|d| d.plugins.contains(id)),
                state: installation.map_or(PluginInstallationState::Missing, |entry| {
                    entry.state.clone()
                }),
                installed_version: installed.map(|entry| entry.plugin_version.clone()),
                generation_digest: installed.map(|entry| entry.generation_digest.clone()),
                rollback_generation_digest: installation
                    .and_then(|entry| entry.rollback_generation_digest.clone()),
                latest_ready_version: target.map(|entry| entry.plugin_version.clone()),
                latest_ready_digest: target.map(|entry| entry.artifact_digest.clone()),
                min_plugin_sdk: target_entry.and_then(min_sdk),
                active_session_leases: installation.map_or(0, |entry| entry.active_session_leases),
                drift_status: drift_status(id, installation, plan, target, admission),
                requires_reconciliation: false,
            }
        })
        .collect()
}

#[derive(Debug, Clone, Serialize)]
struct ComponentRow {
    id: ComponentId,
    state: ComponentState,
    version: String,
    generation: String,
    digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    rollback_generation: Option<String>,
    active_leases: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    update: Option<ComponentUpdate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    convergence: Option<ComponentConvergence>,
    attention: bool,
}

impl ComponentRow {
    fn from_inventory(component: &ComponentInventory, machine: &MachineSummary) -> Self {
        let mut convergence = machine
            .convergence
            .iter()
            .find(|row| row.id == component.id)
            .cloned();
        if let Some(detail) = convergence.as_mut().and_then(|row| row.detail.as_mut()) {
            *detail = crate::observability::redact_message(detail);
        }
        let attention = component.state != ComponentState::Active
            || convergence.is_some()
            || component
                .update
                .as_ref()
                .is_some_and(|update| update.available)
            || machine.pending_updates.contains(&component.id);
        Self {
            id: component.id.clone(),
            state: component.state.clone(),
            version: component.version.clone(),
            generation: component.generation.clone(),
            digest: component.digest.clone(),
            rollback_generation: component.rollback_generation.clone(),
            active_leases: component.active_leases,
            update: component.update.clone(),
            convergence,
            attention,
        }
    }

    fn priority(&self) -> u8 {
        match self.convergence.as_ref().map(|row| row.state) {
            Some(ComponentConvergenceState::Blocked | ComponentConvergenceState::Frozen) => 3,
            Some(_) => 2,
            None if self.state == ComponentState::Failed => 3,
            None if self.attention => 1,
            None => 0,
        }
    }

    fn compact(&mut self) {
        shorten_digest(&mut self.digest);
        if let Some(detail) = self.convergence.as_mut().and_then(|c| c.detail.as_mut()) {
            shorten_text(detail, 96);
        }
    }
}

fn component_rows(machine: &MachineSummary, desired: &DesiredComponents) -> Vec<ComponentRow> {
    let mut rows: Vec<_> = machine
        .components
        .iter()
        .filter(|c| c.superseded_by.is_none())
        .map(|c| ComponentRow::from_inventory(c, machine))
        .collect();
    // A desired but unreported component is not current. Its target still
    // comes from the signed manifest, not guessed from hostnames.
    for component in desired.iter().filter(|desired| {
        !machine
            .components
            .iter()
            .any(|current| current.id == desired.id)
    }) {
        let missing = ComponentInventory {
            id: component.id.clone(),
            state: ComponentState::Missing,
            version: String::new(),
            generation: String::new(),
            digest: String::new(),
            rollback_generation: None,
            active_leases: 0,
            auth: None,
            detail: None,
            update: Some(ComponentUpdate {
                latest_version: component.version.clone(),
                available: true,
                source: "signed Matrix manifest".into(),
                checked_at_ms: desired.loaded_at_ms,
                installable: true,
            }),
            superseded_by: None,
        };
        rows.push(ComponentRow::from_inventory(&missing, machine));
    }
    rows.sort_by_key(|row| (format!("{:?}", row.id.kind), row.id.slot.clone()));
    rows
}

#[derive(Debug, Clone, Serialize)]
struct SdkSummary {
    plugin_sdk_version: String,
    manifest_schema: [u16; 2],
    package_schema: [u16; 2],
    release_schema: [u16; 2],
}

impl From<PluginContractInventory> for SdkSummary {
    fn from(sdk: PluginContractInventory) -> Self {
        Self {
            plugin_sdk_version: sdk.plugin_sdk_version,
            manifest_schema: [sdk.min_manifest_schema, sdk.max_manifest_schema],
            package_schema: [sdk.min_package_schema, sdk.max_package_schema],
            release_schema: [sdk.min_release_schema, sdk.max_release_schema],
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct MachineRow {
    id: String,
    display_name: String,
    platform: String,
    architecture: String,
    local: bool,
    status: String,
    connected: bool,
    plugin_lifecycle: PluginLifecycleOwner,
    active_acp_generation: Option<String>,
    plugin_sdk: Option<SdkSummary>,
    active_sessions: u32,
    components: Vec<ComponentRow>,
    plugins: Vec<PluginRow>,
    summary: DriftSummary,
}

impl MachineRow {
    fn new(machine: MachineSummary, plugins: Vec<PluginRow>, desired: &DesiredComponents) -> Self {
        let components = component_rows(&machine, desired);
        let active_acp_generation = components
            .iter()
            .find(|c| c.id.kind == ComponentKind::AcpRuntime && c.state == ComponentState::Active)
            .map(|c| c.generation.clone());
        Self {
            id: machine.id,
            display_name: machine.display_name,
            platform: machine.platform,
            architecture: machine.architecture,
            local: machine.local,
            status: machine.status,
            connected: machine.connected,
            plugin_lifecycle: machine.plugin_lifecycle,
            active_acp_generation,
            plugin_sdk: machine.plugin_contracts.map(SdkSummary::from),
            active_sessions: machine.active_sessions,
            components,
            plugins,
            summary: DriftSummary::default(),
        }
    }

    fn compact(&mut self) {
        shorten_text(&mut self.display_name, 80);
        for row in &mut self.plugins {
            row.compact();
        }
        for row in &mut self.components {
            row.compact();
        }
    }
}

/// Runtime maps the Controller fence state explicitly. It is not part of a
/// cache entry, and a missing inventory row cannot hide a reconciliation fence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleObservation {
    Installing,
    Uninstalling,
    NeedsReconcile,
}

pub type LifecycleObservations = BTreeMap<(String, String), LifecycleObservation>;

fn attach_fences(machines: &mut [MachineRow], fences: &LifecycleObservations) {
    for machine in machines {
        for ((_, plugin), fence) in fences
            .range((machine.id.clone(), String::new())..)
            .take_while(|((id, _), _)| id == &machine.id)
        {
            let index = machine
                .plugins
                .iter()
                .position(|row| row.plugin_id == *plugin);
            let row = if let Some(index) = index {
                &mut machine.plugins[index]
            } else {
                machine.plugins.push(PluginRow {
                    plugin_id: plugin.clone(),
                    plugin_kind: None,
                    desired: None,
                    state: PluginInstallationState::Missing,
                    installed_version: None,
                    generation_digest: None,
                    rollback_generation_digest: None,
                    latest_ready_version: None,
                    latest_ready_digest: None,
                    min_plugin_sdk: None,
                    active_session_leases: 0,
                    drift_status: DriftStatus::Unmanaged,
                    requires_reconciliation: false,
                });
                machine.plugins.last_mut().expect("just inserted")
            };
            match fence {
                LifecycleObservation::NeedsReconcile => row.requires_reconciliation = true,
                LifecycleObservation::Installing => row.drift_status = DriftStatus::Installing,
                LifecycleObservation::Uninstalling => row.drift_status = DriftStatus::Uninstalling,
            }
        }
        machine.plugins.sort_by(|a, b| {
            b.priority()
                .cmp(&a.priority())
                .then(a.plugin_id.cmp(&b.plugin_id))
        });
    }
}

#[derive(Debug, Clone, Default, Serialize)]
struct DriftSummary {
    plugins_outdated: usize,
    plugins_missing: usize,
    plugins_extra: usize,
    components_attention: usize,
    blocked: usize,
    draining: usize,
    requires_reconciliation: usize,
}

impl DriftSummary {
    fn from_machine(machine: &MachineRow) -> Self {
        let mut counts = Self::default();
        for row in &machine.plugins {
            counts.requires_reconciliation += usize::from(row.requires_reconciliation);
            counts.blocked += usize::from(row.blocked());
            if row.requires_reconciliation {
                continue;
            }
            match row.drift_status {
                DriftStatus::UpdateAvailable => counts.plugins_outdated += 1,
                DriftStatus::MissingDesired => counts.plugins_missing += 1,
                DriftStatus::ExtraUndesired => counts.plugins_extra += 1,
                DriftStatus::DrainingLeases => counts.draining += 1,
                _ => {}
            }
        }
        for row in &machine.components {
            counts.components_attention += usize::from(row.attention);
            counts.blocked += usize::from(row.priority() == 3);
            counts.draining += usize::from(
                row.convergence
                    .as_ref()
                    .is_some_and(|c| c.state == ComponentConvergenceState::Draining),
            );
        }
        counts
    }

    fn add(&mut self, other: &Self) {
        self.plugins_outdated += other.plugins_outdated;
        self.plugins_missing += other.plugins_missing;
        self.plugins_extra += other.plugins_extra;
        self.components_attention += other.components_attention;
        self.blocked += other.blocked;
        self.draining += other.draining;
        self.requires_reconciliation += other.requires_reconciliation;
    }
}

#[derive(Debug, Clone, Serialize)]
struct CatalogPlugin {
    plugin_id: String,
    plugin_kind: PluginKind,
    latest_ready_version: Option<String>,
    latest_ready_digest: Option<String>,
    min_plugin_sdk: Option<String>,
    supported_platforms: Vec<PlatformTarget>,
}

fn catalog_plugins(entries: &[PluginCatalogEntry]) -> Vec<CatalogPlugin> {
    let mut latest = BTreeMap::<&str, &PluginCatalogEntry>::new();
    for entry in entries {
        latest
            .entry(&entry.plugin_id)
            .and_modify(|current| {
                if (ready(entry) && !ready(current))
                    || (ready(entry) == ready(current)
                        && compare_versions(&entry.plugin_version, &current.plugin_version)
                            == Ordering::Greater)
                {
                    *current = entry;
                }
            })
            .or_insert(entry);
    }
    latest
        .into_values()
        .map(|entry| CatalogPlugin {
            plugin_id: entry.plugin_id.clone(),
            plugin_kind: entry.plugin_kind,
            latest_ready_version: ready(entry).then(|| entry.plugin_version.clone()),
            latest_ready_digest: entry.artifact_digest.clone().filter(|_| ready(entry)),
            min_plugin_sdk: min_sdk(entry),
            supported_platforms: entry.supported_platforms.clone(),
        })
        .collect()
}

#[derive(Debug, Clone, Default, Serialize)]
struct CatalogCoverage {
    total: usize,
    ready: usize,
    expected: usize,
    covered: usize,
    missing_plugin_ids: Vec<String>,
}

fn catalog_coverage(
    catalog: &PluginCatalog,
    entries: &[PluginCatalogEntry],
    plugins: &[CatalogPlugin],
) -> CatalogCoverage {
    let mut coverage = CatalogCoverage {
        total: plugins.len(),
        ready: plugins
            .iter()
            .filter(|entry| entry.latest_ready_version.is_some())
            .count(),
        ..CatalogCoverage::default()
    };
    for manifest in crate::plugin::first_party_plugins()
        .iter()
        .filter(|manifest| catalog.plugin_enabled(&manifest.id))
    {
        coverage.expected += 1;
        if entries.iter().any(|entry| {
            entry.plugin_id == manifest.id
                && entry.plugin_version == manifest.version
                && entry.publisher == manifest.publisher
                && ready(entry)
        }) {
            coverage.covered += 1;
        } else {
            coverage.missing_plugin_ids.push(manifest.id.clone());
        }
    }
    coverage.missing_plugin_ids.sort();
    coverage
}

#[derive(Debug, Clone, Default, Serialize)]
struct FreezeOverview {
    frozen: bool,
    reason: Option<String>,
    frozen_at_ms: Option<i64>,
}

impl From<Option<FreezeRecord>> for FreezeOverview {
    fn from(record: Option<FreezeRecord>) -> Self {
        record.map_or_else(Self::default, |record| Self {
            frozen: true,
            reason: record
                .reason
                .map(|reason| crate::observability::redact_message(&reason)),
            frozen_at_ms: Some(record.frozen_at_ms),
        })
    }
}

#[derive(Debug, Clone, Default, Serialize)]
struct ManifestErrors {
    components: Option<String>,
    plugins: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
struct ServiceOverview {
    component_release: String,
    controller_version: String,
    convergence_freeze: FreezeOverview,
    desired_manifest_errors: ManifestErrors,
    catalog_coverage: CatalogCoverage,
}

#[derive(Debug, Clone, Serialize)]
struct TrailingSession {
    session_id: String,
    title: String,
    machine_id: String,
    provider: String,
    from_version: String,
    to_version: String,
    from_digest: String,
    to_digest: String,
    status: Status,
    when_idle: bool,
    on_open: bool,
}

fn trailing_sessions(hub: &Hub, scope: &PrincipalScope) -> Vec<TrailingSession> {
    // Hub derives provider_update_available under the same lock as its
    // authoritative provider_update_offers, including the update-in-progress
    // and already-adopted suppression. Do not recompute eligibility.
    let mut rows: Vec<_> = hub
        .session_list_filtered(|owner| scope.session_visible(owner))
        .into_iter()
        .filter_map(|session| {
            if session.system
                || session.closing
                || session.trashed_at_ms.is_some()
                || hub.is_managed_child(&session.id)
            {
                return None;
            }
            let offer = session.provider_update_available?;
            Some(TrailingSession {
                session_id: session.id,
                title: session.title,
                machine_id: session.machine_id,
                provider: session.provider,
                from_version: session.provider_version,
                to_version: offer.version,
                from_digest: session.provider_generation_digest,
                to_digest: offer.digest,
                status: session.status,
                when_idle: offer.when_idle,
                on_open: offer.on_open,
            })
        })
        .collect();
    rows.sort_by(|a, b| {
        (&a.machine_id, &a.provider, &a.session_id).cmp(&(
            &b.machine_id,
            &b.provider,
            &b.session_id,
        ))
    });
    rows
}

#[derive(Debug, Clone, Default, Serialize)]
struct TrailingOverview {
    total: usize,
    busy: usize,
    idle: usize,
    exited: usize,
    other: usize,
    when_idle: usize,
    items: Vec<TrailingSession>,
}

impl TrailingOverview {
    fn new(items: Vec<TrailingSession>) -> Self {
        let mut summary = Self {
            total: items.len(),
            items,
            ..Self::default()
        };
        for row in &summary.items {
            match row.status {
                Status::Busy | Status::Starting => summary.busy += 1,
                Status::Running => summary.idle += 1,
                Status::Exited => summary.exited += 1,
                Status::Crashed | Status::Interrupted => summary.other += 1,
            }
            summary.when_idle += usize::from(row.when_idle);
        }
        summary
    }
}

/// Cache only the expensive fleet snapshot. History, operation attention and
/// lifecycle fences are attached fresh by the handler.
#[derive(Debug, Clone, Default)]
pub struct OverviewSnapshot {
    generated_at_ms: i64,
    service: ServiceOverview,
    machines: Vec<MachineRow>,
    catalog_plugins: Vec<CatalogPlugin>,
    operations: Option<Vec<OperationRow>>,
    lookahead: Option<OperationRow>,
    inventory: Option<std::sync::Arc<serde_json::Value>>,
    history_more: bool,
    trailing: Vec<TrailingSession>,
}

/// Plan once from the same inventory and ready releases the CLI uses. The
/// runtime observes admission only for the candidate steps, then completes
/// the snapshot; read-only observations cannot rewrite the plan.
pub struct FleetPlan {
    machines: Vec<MachineSummary>,
    plans: Vec<MachinePlan>,
    releases: Vec<CatalogRelease>,
    entries: Vec<PluginCatalogEntry>,
}

impl FleetPlan {
    #[must_use]
    pub fn new(
        machines: Vec<MachineSummary>,
        entries: Vec<PluginCatalogEntry>,
        desired: &PluginDesiredState,
    ) -> Self {
        let releases: Vec<_> = entries.iter().map(CatalogRelease::from).collect();
        let plans = machines
            .iter()
            .map(|machine| machine_plan(machine, &releases, desired.machine(&machine.id)))
            .collect();
        Self {
            machines,
            plans,
            releases,
            entries,
        }
    }

    /// Materialize the borrowed candidates before the runtime awaits probes.
    pub fn candidates(&self) -> Vec<(&MachineSummary, &ConvergeStep, Option<&PluginCatalogEntry>)> {
        self.machines
            .iter()
            .zip(&self.plans)
            .flat_map(move |(machine, plan)| {
                plan.steps
                    .iter()
                    .filter(move |step| {
                        !machine
                            .plugins
                            .iter()
                            .any(|p| p.plugin_id == step.plugin && DriftStatus::live(p).is_some())
                    })
                    .map(move |step| {
                        (
                            machine,
                            step,
                            exact_entry(&self.entries, &step.plugin, &step.to, &step.digest),
                        )
                    })
            })
            .collect()
    }

    #[must_use]
    pub fn complete(
        self,
        catalog: &PluginCatalog,
        desired: &Generation<PluginDesiredState>,
        components: &DesiredComponents,
        freeze: Option<FreezeRecord>,
        admissions: &BTreeMap<(String, String), Admission>,
        collect_view: bool,
    ) -> OverviewSnapshot {
        let inventory = collect_view
            .then(|| std::sync::Arc::new(self.inventory(catalog, desired, components, admissions)));
        let Self {
            machines,
            plans,
            releases,
            entries,
        } = self;
        let mut machines: Vec<_> = machines
            .into_iter()
            .zip(plans)
            .map(|(machine, plan)| {
                let plugins = plugin_rows(
                    &machine,
                    &plan,
                    &releases,
                    &entries,
                    desired.value.machine(&machine.id),
                    admissions,
                );
                MachineRow::new(machine, plugins, components)
            })
            .collect();
        machines.sort_by(|a, b| a.id.cmp(&b.id));
        let catalog_plugins = catalog_plugins(&entries);
        OverviewSnapshot {
            generated_at_ms: crate::usage::now_ms(),
            service: ServiceOverview {
                component_release: crate::plugin::active_component_release().to_owned(),
                controller_version: env!("CARGO_PKG_VERSION").to_owned(),
                convergence_freeze: freeze.into(),
                desired_manifest_errors: ManifestErrors {
                    components: components
                        .error
                        .as_deref()
                        .map(crate::observability::redact_message),
                    plugins: desired
                        .error
                        .as_deref()
                        .map(crate::observability::redact_message),
                },
                catalog_coverage: catalog_coverage(catalog, &entries, &catalog_plugins),
            },
            machines,
            catalog_plugins,
            inventory,
            lookahead: None,
            operations: None,
            history_more: false,
            trailing: Vec::new(),
        }
    }
}

impl OverviewSnapshot {
    pub fn attach_trailing(&mut self, hub: &Hub, scope: &PrincipalScope) {
        self.trailing = trailing_sessions(hub, scope);
    }

    /// Fleet KPI counts are calculated before filters and trimming, so an
    /// attention-only view cannot make a blocked fleet look healthy.
    pub fn project(
        &self,
        query: &ResolvedUpgradeQuery,
        unresolved: UnresolvedOperations,
        fences: &LifecycleObservations,
    ) -> Result<serde_json::Value> {
        let mut snapshot = self.clone();
        attach_fences(&mut snapshot.machines, fences);
        let mut drift = DriftSummary::default();
        for machine in &mut snapshot.machines {
            machine.summary = DriftSummary::from_machine(machine);
            drift.add(&machine.summary);
        }
        // Fenced slots without a visible Machine row still count as attention.
        drift.requires_reconciliation = fences
            .values()
            .filter(|fence| **fence == LifecycleObservation::NeedsReconcile)
            .count();
        let summary = OverviewSummary {
            machines_total: snapshot.machines.len(),
            machines_online: snapshot
                .machines
                .iter()
                .filter(|machine| machine.connected)
                .count(),
            operations_attention: unresolved.total + drift.requires_reconciliation,
            unresolved_operations: unresolved.total,
            trailing_sessions: snapshot.trailing.len(),
            drift,
        };
        let history_more = query.operations.is_some() && snapshot.history_more;
        let omitted_unresolved = if query.filters.layer("operations") {
            unresolved.total.saturating_sub(unresolved.rows.len())
        } else {
            0
        };
        apply_filters(&mut snapshot, query);
        let mut view = OverviewView {
            schema: OVERVIEW_SCHEMA,
            generated_at_ms: snapshot.generated_at_ms,
            service: snapshot.service,
            summary,
            machines: snapshot.machines,
            catalog_plugins: (!query.compact && query.filters.layer("plugins"))
                .then_some(snapshot.catalog_plugins),
            operations: snapshot.operations.filter(|_| query.operations.is_some()),
            unresolved_operations: unresolved
                .rows
                .into_iter()
                .filter(|row| {
                    query.filters.layer("operations")
                        && query.filters.matches(&row.machine_id, &row.plugin_id)
                })
                .collect(),
            trailing_sessions: TrailingOverview::new(snapshot.trailing),
            history_more,
            operations_next_cursor: None,
            resolved_query: query.echo(),
            next_hint: None,
            truncated: omitted_unresolved > 0 || history_more,
            omitted: Omitted {
                operations: omitted_unresolved + usize::from(history_more),
                ..Omitted::default()
            },
        };
        if query.compact {
            view.make_compact()?;
        }
        if view.history_more {
            view.operations_next_cursor = query.operations.as_ref().and_then(|op| {
                view.operations
                    .as_ref()?
                    .last()
                    .map(|row| op.next_cursor(row.created_at_ms, &row.operation_id, row.kind))
            });
        }
        if view.truncated {
            view.next_hint = Some(NEXT_HINT);
        }
        Ok(serde_json::to_value(view)?)
    }
}

fn apply_filters(snapshot: &mut OverviewSnapshot, query: &ResolvedUpgradeQuery) {
    let filters = &query.filters;
    snapshot.machines.retain(|machine| {
        query::matches(&filters.machines, &machine.id)
            && (filters.layer("fleet") || filters.layer("plugins") || filters.layer("components"))
    });
    for machine in &mut snapshot.machines {
        machine.plugins.retain(|row| {
            filters.layer("plugins")
                && filters.matches(&machine.id, &row.plugin_id)
                && query::matches(&filters.drift_status, row.drift_status.as_str())
                && (!query.attention_only() || !row.current())
        });
        machine.components.retain(|row| {
            filters.layer("components") && (!query.attention_only() || row.attention)
        });
    }
    snapshot
        .catalog_plugins
        .retain(|row| query::matches(&filters.plugins, &row.plugin_id));
    if let Some(rows) = snapshot.operations.as_mut() {
        rows.retain(|row| filters.matches(&row.machine_id, &row.plugin_id));
    }
    snapshot
        .trailing
        .retain(|row| filters.layer("sessions") && filters.matches(&row.machine_id, &row.provider));
}

#[derive(Debug, Serialize)]
struct OverviewSummary {
    machines_total: usize,
    machines_online: usize,
    #[serde(flatten)]
    drift: DriftSummary,
    operations_attention: usize,
    unresolved_operations: usize,
    trailing_sessions: usize,
}

#[derive(Debug, Default, Serialize)]
struct Omitted {
    plugins: usize,
    components: usize,
    operations: usize,
    trailing_sessions: usize,
    // Normally only rows are removed. In a very large fleet even the
    // Machine headers may exceed the budget; report those omissions too.
    machines: usize,
    catalog_plugins: usize,
}

#[derive(Debug, Serialize)]
struct OverviewView {
    schema: &'static str,
    generated_at_ms: i64,
    service: ServiceOverview,
    summary: OverviewSummary,
    machines: Vec<MachineRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    catalog_plugins: Option<Vec<CatalogPlugin>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    operations: Option<Vec<OperationRow>>,
    unresolved_operations: Vec<OperationRow>,
    trailing_sessions: TrailingOverview,
    resolved_query: serde_json::Value,
    #[serde(skip)]
    history_more: bool,
    operations_next_cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_hint: Option<&'static str>,
    truncated: bool,
    omitted: Omitted,
}

fn shorten_digest(value: &mut String) {
    let short = value
        .strip_prefix("sha256:")
        .unwrap_or(value)
        .chars()
        .take(12)
        .collect();
    *value = short;
}

fn shorten_text(value: &mut String, max_chars: usize) {
    if let Some((at, _)) = value.char_indices().nth(max_chars) {
        value.truncate(at);
        value.push('…');
    }
}

fn limit_rows<T>(rows: &mut Vec<T>, max: usize, omitted: &mut usize) {
    *omitted += rows.len().saturating_sub(max);
    rows.truncate(max);
}

/// Remove the tail (of a deterministic ordering), measuring each row once
/// rather than re-serializing the entire fleet on every omission.
fn trim_rows<T: Serialize>(
    rows: &mut Vec<T>,
    remaining: &mut usize,
    omitted: &mut usize,
    eligible: impl Fn(&T) -> bool,
) -> Result<()> {
    for i in (0..rows.len()).rev() {
        if *remaining == 0 {
            break;
        }
        if eligible(&rows[i]) {
            let row = rows.remove(i);
            *remaining = remaining.saturating_sub(serde_json::to_vec(&row)?.len());
            *omitted += 1;
        }
    }
    Ok(())
}

impl OverviewView {
    fn make_compact(&mut self) -> Result<()> {
        for machine in &mut self.machines {
            machine.compact();
        }
        for text in [
            &mut self.service.convergence_freeze.reason,
            &mut self.service.desired_manifest_errors.components,
            &mut self.service.desired_manifest_errors.plugins,
        ]
        .into_iter()
        .flatten()
        {
            shorten_text(text, 160);
        }
        if let Some(ops) = self.operations.as_mut() {
            for row in ops {
                row.compact();
            }
        }
        // Keep NeedsAttention before in-flight receipts when applying the
        // compact limit; within each class keep newest first.
        self.unresolved_operations
            .sort_by_key(|row| !row.needs_attention);
        for row in &mut self.unresolved_operations {
            row.compact();
        }
        limit_rows(
            &mut self.unresolved_operations,
            10,
            &mut self.omitted.operations,
        );
        for row in &mut self.trailing_sessions.items {
            shorten_text(&mut row.title, 96);
            shorten_digest(&mut row.from_digest);
            shorten_digest(&mut row.to_digest);
        }
        limit_rows(
            &mut self.trailing_sessions.items,
            5,
            &mut self.omitted.trailing_sessions,
        );
        self.truncated |= self.omitted.operations > 0 || self.omitted.trailing_sessions > 0;
        self.fit_budget()
    }

    fn excess(&self) -> Result<usize> {
        let size = serde_json::to_vec(self)?.len();
        // Reserve room for the omission counts' decimal digits to grow.
        // Reserve the continuation and hint that are stamped after trimming.
        let cap = COMPACT_BYTES - if self.operations.is_some() { 640 } else { 160 };
        Ok(if size > cap { size - cap + 64 } else { 0 })
    }

    fn fit_budget(&mut self) -> Result<()> {
        let mut excess = self.excess()?;
        if excess == 0 {
            return Ok(());
        }
        self.truncated = true;
        // The four mandated stages. Keep full fleet counts even when a row
        // is left out. Never drop a Current row carrying a live fence.
        self.trim_machine_rows(&mut excess, |p| p.current(), |c| !c.attention)?;
        trim_rows(
            &mut self.trailing_sessions.items,
            &mut excess,
            &mut self.omitted.trailing_sessions,
            |_| true,
        )?;
        self.trim_operations(&mut excess, |op| op.terminal)?;
        self.trim_machine_rows(
            &mut excess,
            |p| !p.blocked() && p.drift_status == DriftStatus::UpdateAvailable,
            |_| false,
        )?;
        // Worst-case fleets can consist entirely of blocked slots. Prefer
        // in-progress rows over routine drift and keep fences/attention first.
        for priority in 1..=4 {
            if priority == 3 {
                self.trim_operations(&mut excess, |op| !op.needs_attention)?;
            }
            self.trim_machine_rows(
                &mut excess,
                |p| p.priority() == priority,
                |c| c.priority() == priority,
            )?;
            if excess == 0 {
                break;
            }
        }
        self.trim_operations(&mut excess, |_| true)?;
        let mut excess = self.excess()?;
        while excess > 0
            && let Some(machine) = self.machines.pop()
        {
            excess = excess.saturating_sub(serde_json::to_vec(&machine)?.len());
            self.omitted.machines += 1;
            self.omitted.plugins += machine.plugins.len();
            self.omitted.components += machine.components.len();
        }
        // Installed/desired rows and headers can be arbitrarily numerous;
        // coverage IDs are usually just a handful of first-party manifests.
        let mut excess = self.excess()?;
        trim_rows(
            &mut self.service.catalog_coverage.missing_plugin_ids,
            &mut excess,
            &mut self.omitted.catalog_plugins,
            |_| true,
        )?;
        ensure!(
            self.excess()? == 0,
            "compact upgrade overview exceeds its budget"
        );
        Ok(())
    }

    fn trim_operations(
        &mut self,
        excess: &mut usize,
        eligible: impl Fn(&OperationRow) -> bool,
    ) -> Result<()> {
        if let Some(rows) = self.operations.as_mut() {
            // History has an immutable keyset frontier. Only trim a suffix:
            // removing interior terminal receipts would skip them on page 2.
            while *excess > 0 && rows.last().is_some_and(&eligible) {
                let row = rows.pop().unwrap();
                *excess = excess.saturating_sub(serde_json::to_vec(&row)?.len());
                self.omitted.operations += 1;
                self.history_more = true;
            }
        }
        trim_rows(
            &mut self.unresolved_operations,
            excess,
            &mut self.omitted.operations,
            eligible,
        )
    }

    fn trim_machine_rows(
        &mut self,
        excess: &mut usize,
        plugin: impl Fn(&PluginRow) -> bool,
        component: impl Fn(&ComponentRow) -> bool,
    ) -> Result<()> {
        for machine in self.machines.iter_mut().rev() {
            trim_rows(
                &mut machine.plugins,
                excess,
                &mut self.omitted.plugins,
                &plugin,
            )?;
            trim_rows(
                &mut machine.components,
                excess,
                &mut self.omitted.components,
                &component,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{SessionOrigin, SessionRegistration};
    use crate::machine_convergence::UnlistedPolicy;
    use crate::machine_protocol::{MachineHealth, MachineHealthReason, MachineHealthState};
    use crate::model::ProviderUpdateOffer;
    use crate::plugin_operation::{self, installation};
    use cowboy_provider_sdk::{Architecture, OperatingSystem};
    use serde_json::json;

    fn resolve(query: OverviewQuery) -> ResolvedUpgradeQuery {
        query
            .resolve(1_796_820_000_000, &PrincipalScope::Admin)
            .unwrap()
    }

    fn digest(byte: char) -> String {
        format!("sha256:{}", byte.to_string().repeat(64))
    }

    fn machine(id: &str) -> MachineSummary {
        serde_json::from_value(json!({
            "id": id, "display_name": id, "platform":"linux", "architecture":"x86_64",
            "status":"online","local":false,"connected":true,"schedulable":true,
            "health": MachineHealth { state: MachineHealthState::Ready, reason: MachineHealthReason::RuntimeConnected,
                observed_at_ms: 1, last_seen_at_ms: Some(1) },
            "plugin_contracts": PluginContractInventory::current_machine(1),
            "plugin_lifecycle":"managed","active_sessions":3,
        })).unwrap()
    }

    fn installed(id: &str, version: &str, hash: char) -> PluginInventory {
        serde_json::from_value(json!({
            "plugin_id":id,"plugin_version":version,"generation_digest":digest(hash),
            "contract_fingerprint": digest('c'),"state":"active"
        }))
        .unwrap()
    }

    fn release(id: &str) -> PluginCatalogEntry {
        let mut manifest = crate::plugin::first_party_plugins()[0].clone();
        manifest.id = id.into();
        manifest.version = "2.0.0".into();
        manifest.kind = PluginKind::AgentProvider;
        PluginCatalogEntry {
            plugin_id: id.into(),
            plugin_version: "2.0.0".into(),
            plugin_kind: manifest.kind,
            package_digest: Some(digest('c')),
            artifact_digest: Some(digest('a')),
            release_state: PluginReleaseState::Ready,
            release_detail: None,
            publisher: manifest.publisher.clone(),
            contract_fingerprint: Some(digest('d')),
            component_release: manifest.component_release.clone(),
            supported_platforms: vec![
                PlatformTarget {
                    os: OperatingSystem::Linux,
                    architecture: Architecture::X86_64,
                },
                PlatformTarget {
                    os: OperatingSystem::Macos,
                    architecture: Architecture::Aarch64,
                },
            ],
            manifest,
            has_host_bundle: false,
            compatibility_requirements: None,
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Decision {
        None,
        Step(StepKind),
        Removal,
        Skip(SkipReason),
    }

    struct Parity {
        machine: MachineSummary,
        release: PluginCatalogEntry,
        declared: Option<MachinePlugins>,
        admission: Admission,
    }

    impl Parity {
        fn new() -> Self {
            let mut machine = machine("fixture");
            machine.plugins.push(installed("codex", "2.0.0", 'a'));
            Self {
                machine,
                release: release("codex"),
                declared: Some(MachinePlugins {
                    plugins: BTreeSet::from(["codex".into()]),
                    unlisted: UnlistedPolicy::Keep,
                }),
                admission: Admission::Ready,
            }
        }

        fn assert(self, decision: Decision, status: DriftStatus) {
            let releases = [CatalogRelease::from(&self.release)];
            let plan = machine_plan(&self.machine, &releases, self.declared.as_ref());
            let actual = match (&plan.steps[..], &plan.removals[..], &plan.skipped[..]) {
                ([step], [], []) => Decision::Step(step.kind),
                ([], [removal], []) => {
                    assert_eq!(removal.plugin, "codex");
                    Decision::Removal
                }
                ([], [], [skip]) => {
                    // The CLI's public JSON shape/reason string did not change.
                    let cli = serde_json::to_value(skip).unwrap();
                    assert_eq!(cli, json!({"plugin":"codex","reason":skip.reason}));
                    Decision::Skip(skip.skip_reason)
                }
                ([], [], []) => Decision::None,
                _ => panic!("planner produced conflicting decisions: {plan:?}"),
            };
            assert_eq!(actual, decision);
            let rows = plugin_rows(
                &self.machine,
                &plan,
                &releases,
                &[self.release],
                self.declared.as_ref(),
                &BTreeMap::from([((self.machine.id.clone(), "codex".into()), self.admission)]),
            );
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].drift_status, status);
        }
    }

    #[test]
    fn parity_current() {
        Parity::new().assert(Decision::None, DriftStatus::Current);
    }

    #[test]
    fn parity_update_available() {
        let mut fixture = Parity::new();
        fixture.machine.plugins[0].plugin_version = "1.0.0".into();
        fixture.assert(
            Decision::Step(StepKind::Upgrade),
            DriftStatus::UpdateAvailable,
        );
    }

    #[test]
    fn parity_missing_desired() {
        let mut fixture = Parity::new();
        fixture.machine.plugins.clear();
        fixture.assert(
            Decision::Step(StepKind::Install),
            DriftStatus::MissingDesired,
        );
        // Missing inventory placeholders are not installed generations.
        let mut fixture = Parity::new();
        fixture.machine.plugins[0].state = PluginInstallationState::Missing;
        fixture.assert(
            Decision::Step(StepKind::Install),
            DriftStatus::MissingDesired,
        );
    }

    #[test]
    fn parity_extra_undesired() {
        let mut fixture = Parity::new();
        let declared = fixture.declared.as_mut().unwrap();
        declared.plugins.clear();
        declared.unlisted = UnlistedPolicy::Uninstall;
        fixture.assert(Decision::Removal, DriftStatus::ExtraUndesired);
    }

    #[test]
    fn parity_ahead_of_catalog() {
        let mut fixture = Parity::new();
        fixture.machine.plugins[0].plugin_version = "3.0.0".into();
        fixture.assert(
            Decision::Skip(SkipReason::AheadOfCatalog),
            DriftStatus::AheadOfCatalog,
        );
    }

    #[test]
    fn parity_draining_leases() {
        let mut fixture = Parity::new();
        fixture.machine.plugins[0].plugin_version = "1.0.0".into();
        fixture.machine.plugins[0].active_session_leases = 3;
        fixture.assert(
            Decision::Skip(SkipReason::Leases { count: 3 }),
            DriftStatus::DrainingLeases,
        );
    }

    #[test]
    fn parity_sdk_incompatible() {
        let mut fixture = Parity::new();
        fixture.machine.plugins[0].plugin_version = "1.0.0".into();
        fixture.admission = Admission::Incompatible;
        fixture.assert(
            Decision::Step(StepKind::Upgrade),
            DriftStatus::SdkIncompatible,
        );
    }

    #[test]
    fn parity_no_admission_target() {
        let mut fixture = Parity::new();
        fixture.machine.plugins.clear();
        fixture.admission = Admission::NoTarget;
        fixture.assert(
            Decision::Step(StepKind::Install),
            DriftStatus::NoAdmissionTarget,
        );
    }

    #[test]
    fn parity_no_platform_release_precedes_missing() {
        let mut fixture = Parity::new();
        fixture.machine.plugins.clear();
        fixture.release.supported_platforms.clear();
        fixture.assert(
            Decision::Skip(SkipReason::NoPlatformRelease { declared: true }),
            DriftStatus::NoPlatformRelease,
        );
        let mut fixture = Parity::new();
        fixture.declared = None;
        fixture.release.release_state = PluginReleaseState::Unbound;
        fixture.assert(
            Decision::Skip(SkipReason::NoPlatformRelease { declared: false }),
            DriftStatus::NoPlatformRelease,
        );
    }

    #[test]
    fn parity_unmanaged_keep() {
        let mut fixture = Parity::new();
        fixture.declared.as_mut().unwrap().plugins.clear();
        fixture.assert(
            Decision::Skip(SkipReason::UnlistedKept),
            DriftStatus::Unmanaged,
        );
    }

    #[test]
    fn parity_digest_mismatch_is_not_an_upgrade() {
        let mut fixture = Parity::new();
        fixture.machine.plugins[0].generation_digest = digest('b');
        fixture.assert(Decision::None, DriftStatus::DigestMismatch);
    }

    macro_rules! live_parity {
        ($name:ident, $state:ident, $status:ident) => {
            #[test]
            fn $name() {
                let mut fixture = Parity::new();
                fixture.machine.plugins[0].plugin_version = "1.0.0".into();
                fixture.machine.plugins[0].state = PluginInstallationState::$state;
                fixture.admission = Admission::NoTarget;
                fixture.assert(Decision::Step(StepKind::Upgrade), DriftStatus::$status);
            }
        };
    }
    live_parity!(parity_installing, Installing, Installing);
    live_parity!(parity_uninstalling, Uninstalling, Uninstalling);
    live_parity!(parity_failed, Failed, Failed);
    live_parity!(parity_incompatible, Incompatible, Incompatible);

    fn product_scope(user: &str) -> PrincipalScope {
        PrincipalScope::Product {
            user_id: user.into(),
            restrict_sessions: true,
        }
    }

    fn install_op(id: &str, actor: Actor, phase: InstallPhase) -> InstallOperation {
        let mut intent = installation::fixture(id);
        intent.actor = actor;
        InstallOperation {
            intent,
            phase,
            problem: (phase == InstallPhase::NeedsAttention).then_some(InstallProblem::Interrupted),
            attention_from: (phase == InstallPhase::NeedsAttention)
                .then_some(InstallPhase::Installing),
            created_at_ms: 1,
            updated_at_ms: 2,
            machine_receipt: None,
        }
    }

    fn uninstall_op(id: &str, actor: Actor, phase: Phase) -> Operation {
        let mut intent = plugin_operation::fixture(id);
        intent.actor = actor;
        Operation {
            intent,
            phase,
            problem: (phase == Phase::NeedsAttention).then_some(Problem::Interrupted),
            cause: None,
            attention_from: (phase == Phase::NeedsAttention).then_some(Phase::Uninstalling),
            created_at_ms: 1,
            updated_at_ms: 3,
        }
    }

    #[test]
    fn private_evidence_actor_is_only_caller_relative_in_both_projections() {
        let scope = product_scope("owner-private-user");
        let installs = vec![
            install_op(
                "self",
                Actor::Product {
                    user_id: "owner-private-user".into(),
                },
                InstallPhase::NeedsAttention,
            ),
            install_op(
                "other",
                Actor::Product {
                    user_id: "other-private-user".into(),
                },
                InstallPhase::NeedsAttention,
            ),
        ];
        let uninstalls = vec![
            uninstall_op(
                "admin",
                Actor::Admin {
                    account: "admin-private-account".into(),
                },
                Phase::NeedsAttention,
            ),
            uninstall_op(
                "host",
                Actor::Admin {
                    account: "unix-uid:424242".into(),
                },
                Phase::NeedsAttention,
            ),
        ];
        let mut snapshot = OverviewSnapshot::default();
        snapshot.service.convergence_freeze = Some(FreezeRecord {
            schema: 1,
            actor: "unix-uid:424242".into(),
            reason: Some("rollout stop".into()),
            frozen_at_ms: 11,
        })
        .into();
        snapshot.attach_history(installs.clone(), uninstalls.clone(), &scope, 25);
        let unresolved = UnresolvedOperations::new(installs, uninstalls, &scope, 4);
        let view = snapshot
            .project(
                &resolve(OverviewQuery {
                    compact: false,
                    ..OverviewQuery::default()
                }),
                unresolved,
                &LifecycleObservations::new(),
            )
            .unwrap();
        for field in ["operations", "unresolved_operations"] {
            let initiators: BTreeSet<_> = view[field]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row["initiator"].as_str().unwrap())
                .collect();
            assert_eq!(
                initiators,
                BTreeSet::from(["self", "other_product", "admin", "host_operator"])
            );
        }
        let bytes = view.to_string();
        for private in [
            "\"actor\"",
            "owner-private-user",
            "other-private-user",
            "admin-private-account",
            "unix-uid:",
        ] {
            assert!(
                !bytes.contains(private),
                "private evidence escaped: {private}"
            );
        }
    }

    fn add_session(hub: &Hub, id: &str, machine: &str, owner: Option<&str>, managed: bool) {
        let execution_binding = managed.then(|| {
            crate::execution_environment::ExecutionBinding::from_record(json!({
                "schema":1,"phase":"managed_child","session_id":id,"parent_session_id":"parent-1",
                "machine_id":machine,"workspace_id":"matrix","cwd":"/task","profile":"read_only_v1"
            }))
        });
        hub.create_session(SessionRegistration {
            id: id.into(),
            provider: "codex".into(),
            provider_account_id: Default::default(),
            provider_version: "1.0.0".into(),
            provider_generation_digest: digest('b'),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: machine.into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding,
            cwd: "/task".into(),
            title: format!("Work on {id}"),
            origin: SessionOrigin::Api,
            system: false,
            owner_user_id: owner.map(str::to_owned),
            owner_username: None,
        });
        hub.set_status(id, Status::Running, None);
    }

    fn offer() -> ProviderUpdateOffer {
        ProviderUpdateOffer {
            version: "2.0.0".into(),
            digest: digest('a'),
            when_idle: true,
            automatic_after: None,
            on_open: false,
        }
    }

    #[test]
    fn provider_update_offer_privacy_uses_hub_authority_not_versions() {
        let hub = Hub::new();
        for (id, owner, managed) in [
            ("mine", Some("user-private-one"), false),
            ("other", Some("user-private-two"), false),
            ("unowned", None, false),
            ("managed", Some("user-private-one"), true),
            ("no-offer", Some("user-private-one"), false),
        ] {
            add_session(&hub, id, "hawk", owner, managed);
        }
        assert!(hub.is_managed_child("managed"));
        hub.publish_provider_update_offers(
            ["mine", "other", "unowned", "managed"]
                .into_iter()
                .map(|id| (id.into(), offer()))
                .collect(),
        );
        let mut snapshot = OverviewSnapshot::default();
        snapshot.attach_trailing(&hub, &product_scope("user-private-one"));
        let view = snapshot
            .project(
                &resolve(OverviewQuery::default()),
                UnresolvedOperations::default(),
                &LifecycleObservations::new(),
            )
            .unwrap();
        assert_eq!(view["summary"]["trailing_sessions"], 1);
        assert_eq!(view["trailing_sessions"]["total"], 1);
        assert_eq!(view["trailing_sessions"]["items"][0]["session_id"], "mine");
        assert_eq!(view["trailing_sessions"]["items"][0]["when_idle"], true);
        for private in [
            "user-private-one",
            "user-private-two",
            "no-offer",
            "unowned",
            "Work on other",
            "Work on managed",
        ] {
            assert!(!view.to_string().contains(private));
        }
        snapshot.attach_trailing(&hub, &PrincipalScope::Admin);
        assert_eq!(snapshot.trailing.len(), 3);
        assert!(
            snapshot
                .trailing
                .iter()
                .all(|row| row.session_id != "managed")
        );
    }

    fn component(kind: ComponentKind, attention: bool) -> ComponentInventory {
        ComponentInventory {
            id: ComponentId {
                kind,
                slot: String::new(),
            },
            state: ComponentState::Active,
            version: "3.10.14".into(),
            generation: "worker-generation-20261209".into(),
            digest: digest('a'),
            rollback_generation: Some("worker-generation-20261208".into()),
            active_leases: 0,
            auth: None,
            detail: None,
            update: attention.then(|| ComponentUpdate {
                latest_version: "3.10.15".into(),
                source: "signed Matrix manifest".into(),
                available: true,
                installable: true,
                checked_at_ms: 1_797_000_000_000,
            }),
            superseded_by: None,
        }
    }

    fn fleet_fixture() -> (
        OverviewSnapshot,
        UnresolvedOperations,
        LifecycleObservations,
    ) {
        let root = tempfile::tempdir().unwrap();
        let catalog = PluginCatalog::inspect(root.path(), None).unwrap();
        let machines = ["falcon", "hawk", "macbook-air", "ovh"];
        let plugins = [
            "antigravity",
            "claude-code",
            "claude-deepseek",
            "claude-remote",
            "codex",
            "codex-deepseek",
            "grok",
            "grok-http",
            "matrix-tools",
            "memory",
            "victoria",
            "workspace-extensions",
            "zed",
        ];
        let entries: Vec<_> = plugins.iter().map(|id| release(id)).collect();
        let membership = MachinePlugins {
            plugins: plugins.iter().map(|id| (*id).into()).collect(),
            unlisted: UnlistedPolicy::Keep,
        };
        let desired = Generation {
            generation: 1,
            loaded_at_ms: 1,
            error: None,
            value: PluginDesiredState {
                schema: 1,
                machines: machines
                    .iter()
                    .map(|id| ((*id).into(), membership.clone()))
                    .collect(),
            },
        };
        let mut admissions = BTreeMap::new();
        let mut inventory = Vec::new();
        for (m, id) in machines.iter().enumerate() {
            let mut machine = machine(id);
            if *id == "macbook-air" {
                machine.platform = "macos".into();
                machine.architecture = "aarch64".into();
            }
            machine.display_name = format!("{id} (enrolled Machine)");
            for (p, plugin) in plugins.iter().enumerate() {
                let version = if (5..10).contains(&p) || p == 11 {
                    "1.0.0"
                } else {
                    "2.0.0"
                };
                let mut installed =
                    installed(plugin, version, if version == "2.0.0" { 'a' } else { 'b' });
                if p == 9 {
                    installed.active_session_leases = 2;
                }
                if p == 10 && m == 0 {
                    installed.generation_digest = digest('b');
                }
                if p == 12 && m == 2 {
                    installed.state = PluginInstallationState::Failed;
                }
                if !(p == 4 && m == 1) {
                    machine.plugins.push(installed);
                }
                admissions.insert(
                    ((*id).into(), (*plugin).into()),
                    if p == 11 && m == 3 {
                        Admission::Incompatible
                    } else {
                        Admission::Ready
                    },
                );
            }
            for (i, kind) in [
                ComponentKind::MachineHost,
                ComponentKind::AcpRuntime,
                ComponentKind::CodeAdapter,
                ComponentKind::ZedServer,
                ComponentKind::ZedAdapter,
                ComponentKind::ManagedNode,
            ]
            .into_iter()
            .enumerate()
            {
                let row = component(kind, i == 1 || i == 5);
                if i == 1 {
                    machine.convergence.push(ComponentConvergence {
                        id: row.id.clone(),
                        state: if m == 1 {
                            ComponentConvergenceState::Blocked
                        } else {
                            ComponentConvergenceState::Draining
                        },
                        attempts: 2,
                        next_attempt_at_ms: None,
                        detail: Some("leased worker generation".into()),
                    });
                }
                machine.components.push(row);
            }
            inventory.push(machine);
        }
        let fleet = FleetPlan::new(inventory, entries, &desired.value);
        let mut snapshot = fleet.complete(
            &catalog,
            &desired,
            &DesiredComponents::default(),
            None,
            &admissions,
            true,
        );
        let hub = Hub::new();
        let mut offers = std::collections::HashMap::new();
        for id in machines {
            for s in 0..5 {
                let session_id = format!("session-{id}-{s}");
                add_session(&hub, &session_id, id, Some("owner"), false);
                if s % 2 == 0 {
                    hub.set_status(&session_id, Status::Busy, None);
                }
                offers.insert(session_id, offer());
            }
        }
        hub.publish_provider_update_offers(offers);
        let scope = product_scope("owner");
        snapshot.attach_trailing(&hub, &scope);
        let mut installs = Vec::new();
        let mut uninstalls = Vec::new();
        for i in 0..6 {
            let mut op = install_op(
                &format!("install{i}"),
                Actor::Product {
                    user_id: "owner".into(),
                },
                if i == 0 {
                    InstallPhase::NeedsAttention
                } else {
                    InstallPhase::Installing
                },
            );
            op.intent.machine_id = machines[i % 4].into();
            op.intent.plugin_id = plugins[i].into();
            installs.push(op);
            let mut op = uninstall_op(
                &format!("removal{i}"),
                Actor::Admin {
                    account: "unix-uid:42".into(),
                },
                if i == 0 {
                    Phase::NeedsAttention
                } else {
                    Phase::Uninstalling
                },
            );
            op.intent.machine_id = machines[i % 4].into();
            op.intent.plugin_id = plugins[7 + i].into();
            uninstalls.push(op);
        }
        snapshot.attach_history(installs.clone(), uninstalls.clone(), &scope, 25);
        let unresolved = UnresolvedOperations::new(installs, uninstalls, &scope, 12);
        let fences = BTreeMap::from([
            (
                ("hawk".into(), "claude-code".into()),
                LifecycleObservation::NeedsReconcile,
            ),
            (
                ("ovh".into(), "grok".into()),
                LifecycleObservation::NeedsReconcile,
            ),
        ]);
        (snapshot, unresolved, fences)
    }

    #[test]
    fn compact_realistic_fleet_budget_and_attention_order() {
        let (snapshot, unresolved, fences) = fleet_fixture();
        let full = snapshot
            .project(
                &resolve(OverviewQuery {
                    compact: false,
                    ..OverviewQuery::default()
                }),
                UnresolvedOperations {
                    total: unresolved.total,
                    rows: unresolved.rows.clone(),
                },
                &fences,
            )
            .unwrap();
        let machines = full["machines"].as_array().unwrap();
        assert_eq!(machines.len(), 4);
        assert!(
            machines
                .iter()
                .all(|m| m["plugins"].as_array().unwrap().len() == 13
                    && m["components"].as_array().unwrap().len() == 6)
        );
        assert_eq!(full["catalog_plugins"].as_array().unwrap().len(), 13);
        assert_eq!(
            full["trailing_sessions"]["items"].as_array().unwrap().len(),
            20
        );

        // Default compact path doesn't fetch history.
        let compact = snapshot
            .project(&resolve(OverviewQuery::default()), unresolved, &fences)
            .unwrap();
        let size = serde_json::to_vec(&compact).unwrap().len();
        println!(
            "compact 4-machine × 13-plugin × 6-component × 20-session fleet payload: {size} bytes"
        );
        assert!(size <= COMPACT_BYTES);
        assert!(compact.get("catalog_plugins").is_none());
        assert!(compact.get("operations").is_none());
        let machines = compact["machines"].as_array().unwrap();
        assert_eq!(machines.len(), 4);
        let plugins: Vec<_> = machines
            .iter()
            .flat_map(|m| m["plugins"].as_array().unwrap())
            .collect();
        assert!(
            plugins
                .iter()
                .all(|p| p["drift_status"] != "current" || p["requires_reconciliation"] == true)
        );
        assert_eq!(
            plugins
                .iter()
                .filter(|p| p["requires_reconciliation"] == true)
                .count(),
            2
        );
        assert!(
            plugins
                .iter()
                .any(|p| p["drift_status"] == "sdk_incompatible")
        );
        assert!(
            plugins
                .iter()
                .any(|p| p["drift_status"] == "digest_mismatch")
        );
        assert!(
            plugins
                .iter()
                .filter_map(|p| p["generation_digest"].as_str())
                .all(|digest| digest.len() <= 12)
        );
        assert_eq!(compact["summary"]["operations_attention"], 14);
        assert_eq!(compact["trailing_sessions"]["total"], 20);
        assert!(compact["unresolved_operations"].as_array().unwrap().len() <= 10);
        assert!(
            compact["trailing_sessions"]["items"]
                .as_array()
                .unwrap()
                .len()
                <= 5
        );
        assert_eq!(compact["truncated"], true);
        assert!(compact["omitted"]["trailing_sessions"].as_u64().unwrap() >= 15);
        assert!(compact["omitted"]["plugins"].as_u64().unwrap() > 0);
        assert!(
            compact["unresolved_operations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|op| op["needs_attention"] == true)
        );
    }

    #[test]
    fn full_filters_and_fence_absent_from_inventory() {
        let (snapshot, unresolved, mut fences) = fleet_fixture();
        fences.insert(
            ("hawk".into(), "absent-plugin".into()),
            LifecycleObservation::NeedsReconcile,
        );
        let query = OverviewQuery {
            compact: false,
            machine: Some("hawk".into()),
            plugin: Some("absent-plugin".into()),
            ..OverviewQuery::default()
        };
        let view = snapshot
            .project(&resolve(query), unresolved, &fences)
            .unwrap();
        assert_eq!(view["machines"].as_array().unwrap().len(), 1);
        let rows = view["machines"][0]["plugins"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["plugin_id"], "absent-plugin");
        assert_eq!(rows[0]["requires_reconciliation"], true);
        assert_eq!(view["summary"]["operations_attention"], 15);
    }

    #[test]
    fn even_all_blocked_and_large_headers_fit_compact_budget() {
        let (mut snapshot, unresolved, fences) = fleet_fixture();
        for machine in &mut snapshot.machines {
            machine.display_name = "\u{1f980}".repeat(400);
            for row in &mut machine.plugins {
                row.drift_status = DriftStatus::SdkIncompatible;
            }
        }
        let seed = snapshot.machines[0].clone();
        for i in 0..48 {
            let mut machine = seed.clone();
            machine.id = format!("additional-machine-{i}");
            snapshot.machines.push(machine);
        }
        let view = snapshot
            .project(
                &resolve(OverviewQuery {
                    status: Some(StatusFilter::All),
                    include_operations: Some(true),
                    ..OverviewQuery::default()
                }),
                unresolved,
                &fences,
            )
            .unwrap();
        assert!(serde_json::to_vec(&view).unwrap().len() <= COMPACT_BYTES);
        assert_eq!(view["truncated"], true);
        assert!(view["omitted"]["machines"].as_u64().unwrap() > 0);
    }
    #[test]
    fn analytical_upgrade_layers_and_csv_filters_keep_population_summary() {
        let (snapshot, unresolved, fences) = fleet_fixture();
        let query = resolve(OverviewQuery {
            compact: false,
            machines: Some(" hawk,ovh,hawk ".into()),
            plugins: Some("codex,claude-code,grok".into()),
            drift_status: Some(
                "current,digest_mismatch,sdk_incompatible,draining_leases,update_available".into(),
            ),
            layers: Some("plugins".into()),
            ..Default::default()
        });
        let view = snapshot.project(&query, unresolved, &fences).unwrap();
        let machines = view["machines"].as_array().unwrap();
        assert_eq!(machines.len(), 2);
        for machine in machines {
            assert!(machine["components"].as_array().unwrap().is_empty());
            for row in machine["plugins"].as_array().unwrap() {
                assert!(query::matches(
                    &query.filters.plugins,
                    row["plugin_id"].as_str().unwrap()
                ));
                assert!(query::matches(
                    &query.filters.drift_status,
                    row["drift_status"].as_str().unwrap()
                ));
            }
        }
        assert_eq!(view["summary"]["machines_total"], 4);
        assert_eq!(view["summary"]["operations_attention"], 14);
        assert_eq!(view["summary"]["trailing_sessions"], 20);
        assert_eq!(view["trailing_sessions"]["total"], 0);
        assert!(view.get("operations").is_none());
        assert_eq!(view["unresolved_operations"], json!([]));
        assert_eq!(
            view["resolved_query"]["filters"]["machines"],
            json!(["hawk", "ovh"])
        );
        let now = 1_796_820_000_000;
        for raw in [
            OverviewQuery {
                machine: Some("hawk".into()),
                machines: Some("ovh".into()),
                ..Default::default()
            },
            OverviewQuery {
                plugin: Some("codex".into()),
                plugins: Some("grok".into()),
                ..Default::default()
            },
            OverviewQuery {
                layers: Some("all,plugins".into()),
                ..Default::default()
            },
            OverviewQuery {
                drift_status: Some("healthy".into()),
                ..Default::default()
            },
            OverviewQuery {
                operations_to_ms: Some(now.to_string()),
                ..Default::default()
            },
            OverviewQuery {
                operations_from_ms: Some("1".into()),
                ..Default::default()
            },
        ] {
            assert!(raw.resolve(now, &PrincipalScope::Admin).unwrap_err().len() <= 280);
        }
    }
    #[test]
    fn analytical_compact_operation_page_cursor_follows_the_retained_suffix_boundary() {
        let scope = PrincipalScope::Admin;
        let mut snapshot = OverviewSnapshot::default();
        let installs = (0..50)
            .map(|i| {
                let mut op = install_op(
                    &format!("compact-history-{i:02}"),
                    Actor::Admin {
                        account: "fixture".into(),
                    },
                    if i % 2 == 0 {
                        InstallPhase::Completed
                    } else {
                        InstallPhase::Installing
                    },
                );
                op.created_at_ms = 100 + i;
                op.updated_at_ms = 1000 - i;
                op
            })
            .collect::<Vec<_>>();
        snapshot.attach_history(installs.clone(), vec![], &scope, 50);
        let raw = OverviewQuery {
            layers: Some("operations".into()),
            operations_limit: 50,
            ..Default::default()
        };
        let resolved = resolve(raw.clone());
        let page = snapshot
            .project(
                &resolved,
                UnresolvedOperations::default(),
                &LifecycleObservations::new(),
            )
            .unwrap();
        assert!(serde_json::to_vec(&page).unwrap().len() <= COMPACT_BYTES);
        let rows = page["operations"].as_array().unwrap();
        assert!(!rows.is_empty() && rows.len() < 50);
        assert_eq!(page["truncated"], true);
        assert!(page["next_hint"].is_string());
        let mut expected = installs
            .iter()
            .map(|op| (op.created_at_ms, op.intent.operation_id.as_str()))
            .collect::<Vec<_>>();
        expected.sort_by(|a, b| b.cmp(a));
        for (row, (at, id)) in rows.iter().zip(&expected) {
            assert_eq!(row["created_at_ms"], *at);
            assert_eq!(row["operation_id"], *id);
        }
        let cursor = page["operations_next_cursor"].as_str().unwrap();
        let continuation = OverviewQuery {
            operations_cursor: Some(cursor.into()),
            ..raw
        }
        .resolve(1_796_820_000_100, &scope)
        .unwrap();
        let cursor = continuation.operations.unwrap().after.unwrap();
        assert_eq!(
            cursor.created_at_ms,
            rows.last().unwrap()["created_at_ms"].as_i64().unwrap()
        );
        assert_eq!(cursor.operation_id, rows.last().unwrap()["operation_id"]);
    }
}
