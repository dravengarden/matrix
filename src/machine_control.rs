//! Live command channels for authenticated Machine hosts.
//!
//! Connection identity, inventory, request correlation and enqueue share one
//! lock. No lock survives an await. Transport scope is NOT session ownership.

#![warn(clippy::pedantic)]
#![allow(clippy::assert_is_empty)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate
)]

use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use parking_lot::RwLock;
use tokio::sync::{mpsc, oneshot};

mod account_fence;
mod account_use;
pub mod background_command;
mod browser;
mod code_buffer_navigation;
mod code_buffer_sync;
pub mod colocated;
mod execution;
mod hibernation;
mod installation;
pub mod local_roots;
mod mcp_transport;
mod native_mcp;
mod native_purge;
mod native_reset;
pub mod workflow;
pub use native_mcp::{
    NativeMcpLaunchPlan, NativeMcpLaunchPreparation, NativeMcpPreparation,
    NativeMcpSessionPreparation,
};
pub use native_purge::NativePurgeRpcError;
pub use native_reset::NativeResetFailure;
mod native_promotion;
#[cfg(test)]
mod projects_tests;
mod reply;
mod session_agents;
mod session_reads;
mod site;
mod telemetry_export;
mod telemetry_recovery;
mod telemetry_resolution;
mod workspace;

pub use background_command::BackgroundCommandRpcError;
pub use browser::{BrowserCommandError, BrowserInventory, BrowserObserver, BrowserResultObserver};
pub use execution::GatewayInstall;
pub use reply::{Reply, ReplyKind};
pub use session_agents::AgentRequest;
pub use session_reads::SessionReadScope;
pub use telemetry_resolution::TelemetryInstallationLease;
pub use workflow::WorkflowRpcError;
pub use workspace::WorkspaceCodeScope;

use crate::machine_protocol::plugin_recovery::RecoveryObservation;
use crate::machine_protocol::plugin_step::{StepLookup, StepObservation, UninstallStep};
use crate::machine_protocol::telemetry_binding::{
    BindingCommitResult, BindingObservation, BindingStep,
};
use crate::machine_protocol::{
    MachineCommand, MachineEvent, PluginHostOperation, PluginInstallationState, PluginInventory,
};

const DEFAULT_ADAPTER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(40);
// Ten sequential Git commands may each take 30 seconds on the Machine.
pub const WORKSPACE_ADAPTER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(330);
const PROVIDER_STATUS_ADAPTER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
const PROVIDER_COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);
const PLUGIN_HOST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(45);
const MAX_PENDING: usize = 4096;
const MAX_PENDING_PER_MACHINE: usize = 256;

mod connection_token;
mod deferred_waiter;
pub use connection_token::ConnectionToken;
pub use deferred_waiter::DeferredAdapterClaim;

/// Core-originated login projection, never a remote RPC response or inventory.
pub struct ServiceLoginNotice {
    pub request_id: String,
    pub provider: String,
    pub state: crate::machine_protocol::AuthState,
    pub account_label: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug)]
pub struct PluginHostRequestError {
    /// Conservative: true after enqueue means execution may have started.
    /// Losing a connection/receipt is not evidence that an effect was undone.
    pub started: bool,
    pub detail: String,
}

/// Receipt certainty, not an assumption that a rejected command had no effects.
#[derive(Debug, PartialEq, Eq)]
pub enum CommandFailure {
    NotSent,
    Rejected,
    Unknown,
}

#[derive(Debug)]
pub struct CommandRequestError {
    pub certainty: CommandFailure,
    pub detail: String,
}

#[derive(Clone, Copy)]
pub enum RequestBinding<'a> {
    Plugin(&'a PluginHostBinding),
    Workspace(&'a WorkspaceCodeScope),
    Connection(&'a ConnectionToken),
    BrowserInventory(&'a ConnectionToken, &'a BrowserInventory),
    ExecutionConnections(&'a ConnectionToken, &'a ConnectionToken),
    Telemetry(
        &'a ConnectionToken,
        &'a BindingStep,
        Option<&'a TelemetryInstallationLease>,
    ),
    TelemetryExport(
        &'a ConnectionToken,
        &'a crate::machine_protocol::telemetry_export::ExportAttempt,
        &'a TelemetryInstallationLease,
    ),
}

#[derive(Debug, Clone)]
pub struct ConnectedPluginInventory {
    pub machine_id: String,
    pub plugin: PluginInventory,
}

/// A single local remote-port binding; contains no secret or serialized grant.
/// The Machine still independently authorizes and validates the exact release.
#[derive(Debug)]
pub struct PluginHostBinding {
    connection: ConnectionToken,
    inventory_revision: Arc<()>,
    plugin: PluginInventory,
    operation: PluginHostOperation,
}

/// One refused adapter request. `detail` stays a diagnostic string; only the
/// closed `refusal` may end a Controller observation.
#[derive(Debug, Clone)]
pub struct AdapterFailure {
    detail: String,
    refusal: Option<crate::machine_protocol::AdapterRefusal>,
}

impl AdapterFailure {
    fn local(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            refusal: None,
        }
    }

    pub fn workspace_root_identity_changed(&self) -> bool {
        self.refusal == Some(crate::machine_protocol::AdapterRefusal::WorkspaceRootIdentityChanged)
    }

    pub fn post_edit_capacity(&self) -> bool {
        self.refusal == Some(crate::machine_protocol::AdapterRefusal::PostEditCapacity)
    }
}

impl std::fmt::Display for AdapterFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

impl std::error::Error for AdapterFailure {}

impl From<AdapterFailure> for String {
    fn from(failure: AdapterFailure) -> Self {
        failure.detail
    }
}

pub struct PendingResponse {
    connection: ConnectionToken,
    kind: ReplyKind,
    ticket: Arc<()>,
    sender: oneshot::Sender<Reply>,
    requires_inventory_barrier: bool,
    deferred_cancel: Option<oneshot::Sender<()>>,
}

pub struct PendingRequestGuard<'a> {
    live: &'a RwLock<LiveState>,
    request_id: String,
    ticket: Arc<()>,
}

impl Drop for PendingRequestGuard<'_> {
    fn drop(&mut self) {
        let mut live = self.live.write();
        // A late finalizer cannot remove a newer waiter that reused the key.
        if live
            .pending
            .get(&self.request_id)
            .is_some_and(|entry| Arc::ptr_eq(&entry.ticket, &self.ticket))
        {
            live.pending.remove(&self.request_id);
        }
    }
}

fn adapter_timeout(adapter: &str) -> std::time::Duration {
    match adapter {
        "workspace" => WORKSPACE_ADAPTER_TIMEOUT,
        "provider-cache-status" | "provider-cache-revoke" => PROVIDER_STATUS_ADAPTER_TIMEOUT,
        _ => DEFAULT_ADAPTER_TIMEOUT,
    }
}

#[allow(clippy::struct_excessive_bools)] // Independent capabilities one connection declares.
struct Connection {
    token: ConnectionToken,
    colocated: bool,
    protocol: u16,
    account_admission: crate::machine_protocol::account_admission::Capabilities,
    hibernation_epoch: bool,
    managed_resume: bool,
    local_mcp: bool,
    background_commands: Option<crate::machine_protocol::background_command::Capability>,
    gateway_installs: Arc<execution::GatewayInstalls>,
    bg_control_lane: Arc<tokio::sync::Semaphore>,
    bg_wait_lane: Arc<tokio::sync::Semaphore>,
    workflows: Option<crate::machine_protocol::workflow::Capability>,
    wf_control_lane: Arc<tokio::sync::Semaphore>,
    tx: mpsc::UnboundedSender<MachineCommand>,
    connected_at: std::time::Instant,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.token.retire();
    }
}

struct PluginInventorySnapshot {
    plugins: Vec<PluginInventory>,
    // Local observation fence, NOT a durable Machine installation generation.
    revision: Arc<()>,
    // Finite resolved ports depend on their installation slot, not unrelated
    // Plugin upgrades or the arrival order of inventory entries.
    slot_revisions: HashMap<String, Arc<()>>,
}

fn unique_plugins(plugins: &[PluginInventory]) -> HashMap<&str, Option<&PluginInventory>> {
    let mut slots = HashMap::new();
    for plugin in plugins {
        slots
            .entry(plugin.plugin_id.as_str())
            .and_modify(|entry| *entry = None)
            .or_insert(Some(plugin));
    }
    slots
}

fn same_installation(left: &PluginInventory, right: &PluginInventory) -> bool {
    left.plugin_id == right.plugin_id
        && left.plugin_kind == right.plugin_kind
        && left.plugin_version == right.plugin_version
        && left.generation_digest == right.generation_digest
        && left.installation_revision == right.installation_revision
        && left.contract_fingerprint == right.contract_fingerprint
        && left.state == right.state
        && left.auth_generation == right.auth_generation
}

#[derive(Default)]
pub struct LiveState {
    connections: HashMap<String, Connection>,
    pub events: HashMap<String, Vec<MachineEvent>>,
    plugin_inventory: HashMap<String, PluginInventorySnapshot>,
    workspace_inventory: HashMap<String, HashMap<String, WorkspaceCodeScope>>,
    /// Worktrees admitted below a colocated workspace, by Machine, workspace
    /// and path. Each one ends with the workspace scope it was admitted under.
    worktree_scopes: HashMap<(String, String, String), WorkspaceCodeScope>,
    pub pending: HashMap<String, PendingResponse>,
}

impl LiveState {
    fn telemetry_target_matches(
        &self,
        connection: &ConnectionToken,
        step: &BindingStep,
        lease: Option<&TelemetryInstallationLease>,
    ) -> bool {
        let Ok(after) = step.after() else {
            return false;
        };
        match (after.selection.as_ref(), lease) {
            (None, None) => true, // Revocation never requires the removed Plugin.
            (Some(target), Some(lease)) => lease.matches(self, connection, target),
            _ => false,
        }
    }

    fn telemetry_installation_matches(
        &self,
        machine: &str,
        target: &crate::machine_protocol::telemetry_binding::BindingInstallation,
    ) -> bool {
        self.plugin_inventory.get(machine).is_some_and(|inventory| {
            let mut slot = inventory
                .plugins
                .iter()
                .filter(|p| p.plugin_id == target.plugin_id);
            slot.next().is_some_and(|plugin| {
                plugin.plugin_kind == cowboy_plugin_sdk::PluginKind::TelemetryBackend
                    && plugin.state == PluginInstallationState::Active
                    && plugin.auth_generation.is_none()
                    && plugin.plugin_version == target.plugin_version
                    && plugin.generation_digest == String::from(target.generation_digest.clone())
                    && plugin.contract_fingerprint
                        == String::from(target.contract_fingerprint.clone())
                    && plugin.installation_revision.as_ref() == Some(&target.installation_revision)
            }) && slot.next().is_none()
        })
    }

    fn is_current(&self, token: &ConnectionToken) -> bool {
        self.connections
            .get(&token.0.machine_id)
            .is_some_and(|connection| connection.token.same(token))
    }

    fn disconnect(&mut self, machine_id: &str) {
        if let Some(connection) = self.connections.remove(machine_id) {
            connection.token.retire();
        }
        self.plugin_inventory.remove(machine_id);
        self.workspace_inventory.remove(machine_id);
        // Drop only this channel's RPC observation resources. Do not cancel
        // Machine operations, remove workers, or delete a session/worktree.
        self.pending
            .retain(|_, request| request.connection.0.machine_id != machine_id);
    }

    fn remember(&mut self, machine_id: &str, event: MachineEvent) {
        let history = self.events.entry(machine_id.to_owned()).or_default();
        history.push(event);
        if history.len() > 64 {
            history.drain(..history.len() - 64);
        }
    }

    fn complete(&mut self, token: &ConnectionToken, request_id: &str, reply: Reply) {
        if self.pending.get(request_id).is_some_and(|request| {
            request.connection.same(token)
                && request.kind == reply.kind()
                && request.deferred_cancel.is_none()
        }) && let Some(request) = self.pending.remove(request_id)
        {
            let _ = request.sender.send(reply);
        }
    }

    fn observe_plugins(&mut self, machine_id: &str, plugins: &[PluginInventory]) {
        let previous = self.plugin_inventory.get(machine_id);
        let old_slots = previous.map_or_default(|old| unique_plugins(&old.plugins));
        let slot_revisions = unique_plugins(plugins)
            .into_iter()
            .map(|(id, plugin)| {
                let retained = plugin.and_then(|plugin| {
                    old_slots
                        .get(id)
                        .copied()
                        .flatten()
                        .filter(|old| same_installation(old, plugin))
                        .and_then(|_| previous?.slot_revisions.get(id))
                });
                (
                    id.to_owned(),
                    retained.map_or_else(|| Arc::new(()), Arc::clone),
                )
            })
            .collect();
        let unchanged = previous.filter(|previous| {
            previous.plugins.len() == plugins.len()
                && previous
                    .plugins
                    .iter()
                    .zip(plugins)
                    .all(|(a, b)| same_installation(a, b))
        });
        let revision = unchanged.map_or_else(|| Arc::new(()), |old| Arc::clone(&old.revision));
        self.plugin_inventory.insert(
            machine_id.to_owned(),
            PluginInventorySnapshot {
                plugins: plugins.to_vec(),
                revision,
                slot_revisions,
            },
        );
    }

    /// Keep an untyped observation: inventories update the exact plugin and
    /// workspace state before the event joins the bounded history.
    fn observe_untyped(&mut self, token: &ConnectionToken, event: MachineEvent) {
        let machine_id = &token.0.machine_id;
        if let MachineEvent::PluginInventory { plugins, .. } = &event {
            self.observe_plugins(machine_id, plugins);
        }
        if let MachineEvent::Inventory {
            workspaces: Some(workspaces),
            workspace_identities,
            ..
        } = &event
        {
            self.observe_workspaces(token, workspaces, workspace_identities.as_deref());
        }
        self.remember(machine_id, event);
    }
}

pub struct MachineControl {
    service: crate::service_identity::ServiceIdentity,
    read_owner: Arc<()>,
    pub live: RwLock<LiveState>,
    next_request: AtomicU64,
    /// Latest host observation per Machine. Retained across reconnects so an
    /// offline Machine still shows when it was last observed.
    host_resources: RwLock<HashMap<String, crate::machine_protocol::ObservedHostResources>>,
    browser_observer: RwLock<Option<BrowserObserver>>,
    browser_result_observer: RwLock<Option<BrowserResultObserver>>,
    /// Test-only replacement for the binding and recovery commit ACK waits.
    telemetry_commit_timeout: Option<std::time::Duration>,
}

/// How long a telemetry binding commit waits for the Machine's ACK before the
/// outcome becomes uncertain and the coordinator queries the original request.
pub const TELEMETRY_BINDING_COMMIT_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(45);
/// The same ACK wait for a telemetry binding recovery commit.
pub const TELEMETRY_RECOVERY_COMMIT_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(15);

#[cfg(any(test, feature = "test-support"))]
impl Default for MachineControl {
    fn default() -> Self {
        Self::new(crate::service_identity::ServiceIdentity::fixture())
    }
}

impl MachineControl {
    pub fn new(service: crate::service_identity::ServiceIdentity) -> Self {
        Self {
            service,
            read_owner: Arc::new(()),
            live: RwLock::new(LiveState::default()),
            next_request: AtomicU64::new(0),
            host_resources: RwLock::default(),
            browser_observer: RwLock::new(None),
            browser_result_observer: RwLock::new(None),
            telemetry_commit_timeout: None,
        }
    }

    /// Shorten the telemetry commit ACK waits so lost-ACK tests exercise the
    /// uncertain path without sleeping through the production timeouts. Reply
    /// queries keep their production deadlines.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_telemetry_commit_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.telemetry_commit_timeout = Some(timeout);
        self
    }

    fn telemetry_commit_wait(&self, production: std::time::Duration) -> std::time::Duration {
        self.telemetry_commit_timeout.unwrap_or(production)
    }

    /// Machines whose latest report shows less available disk than their
    /// declared low watermark, with that report.
    pub fn below_disk_watermark(
        &self,
    ) -> Vec<(String, crate::machine_protocol::ObservedHostResources)> {
        self.host_resources
            .read()
            .iter()
            .filter(|(_, observed)| observed.resources.below_disk_watermark())
            .map(|(machine, observed)| (machine.clone(), observed.clone()))
            .collect()
    }

    /// Every Machine's latest host resources.
    pub fn all_host_resources(
        &self,
    ) -> Vec<(String, crate::machine_protocol::ObservedHostResources)> {
        self.host_resources
            .read()
            .iter()
            .map(|(machine, observed)| (machine.clone(), observed.clone()))
            .collect()
    }

    /// Latest host resources a Machine reported, if any.
    pub fn host_resources(
        &self,
        machine_id: &str,
    ) -> Option<crate::machine_protocol::ObservedHostResources> {
        self.host_resources.read().get(machine_id).cloned()
    }

    pub fn install(
        &self,
        machine_id: String,
        epoch: String,
        colocated: bool,
        protocol: u16,
        tx: mpsc::UnboundedSender<MachineCommand>,
    ) -> ConnectionToken {
        self.install_with_account_admission(
            machine_id,
            epoch,
            colocated,
            protocol,
            tx,
            crate::machine_protocol::account_admission::Capabilities::default(),
        )
    }

    #[must_use]
    pub fn is_current(&self, token: &ConnectionToken) -> bool {
        self.live.read().is_current(token)
    }

    /// Age of the current authenticated transport, not of detached sessions.
    #[must_use]
    pub fn connection_age(&self, machine_id: &str) -> Option<std::time::Duration> {
        self.live
            .read()
            .connections
            .get(machine_id)
            .map(|connection| connection.connected_at.elapsed())
    }

    /// As if the current connection had begun earlier.
    #[cfg(any(test, feature = "test-support"))]
    pub fn age_connection(&self, machine_id: &str, by: std::time::Duration) {
        let mut live = self.live.write();
        let connection = live.connections.get_mut(machine_id).expect("connected");
        connection.connected_at = connection.connected_at.checked_sub(by).unwrap();
    }

    pub fn remove_if_current(&self, token: &ConnectionToken) {
        let mut live = self.live.write();
        if live.is_current(token) {
            live.disconnect(&token.0.machine_id);
        }
    }

    /// Revocation removes the channel and its waiters, not detached sessions.
    pub fn disconnect(&self, machine_id: &str) {
        self.live.write().disconnect(machine_id);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn send(&self, machine_id: &str, command: MachineCommand) -> Result<(), String> {
        self.send_on_connection(&self.operation_connection(machine_id)?, command)
    }

    pub fn send_on_connection(
        &self,
        token: &ConnectionToken,
        command: MachineCommand,
    ) -> Result<(), String> {
        let live = self.live.read();
        let connection = live
            .connections
            .get(&token.0.machine_id)
            .ok_or_else(|| "Machine is not connected".to_owned())?;
        if !connection.token.same(token) {
            return Err("Machine connection changed before command dispatch".to_owned());
        }
        self.check_command_site(&connection.token, &command)?;
        account_use::check(&command)?;
        Self::check_protocol(connection, &command)?;
        connection
            .tx
            .send(command)
            .map_err(|_| "Machine disconnected".to_owned())
    }

    pub fn record_service_login(&self, machine_id: &str, notice: ServiceLoginNotice) {
        self.live.write().remember(
            machine_id,
            MachineEvent::LoginState {
                busy: None,
                request_id: notice.request_id,
                provider: notice.provider,
                state: notice.state,
                account_label: notice.account_label,
                detail: notice.detail,
            },
        );
    }

    /// Remote callers cannot invent a source Machine/epoch. Late or mismatched
    /// replies are dropped before touching a waiter or retaining their payload.
    #[allow(clippy::too_many_lines)] // Keep the closed reply dispatch under one correlation lock.
    pub fn record_remote(&self, token: &ConnectionToken, event: MachineEvent) {
        let mut live = self.live.write();
        if !live.is_current(token) {
            return;
        }
        let Some(event) = live.complete_transport_reply(token, event) else {
            return;
        };
        let machine_id = &token.0.machine_id;
        if let MachineEvent::Browser { browser } = event {
            self.record_browser(live, token, &browser);
            return;
        }
        let event = match Reply::from_observation(event) {
            Ok((request_id, reply)) => {
                live.complete(token, &request_id, reply);
                return;
            }
            Err(event) => event,
        };
        match event {
            MachineEvent::ProviderAuthRefreshCandidate { .. }
            | MachineEvent::NativeProfileCompleted { .. }
            | MachineEvent::ServiceAuthCandidate { .. } => {}
            MachineEvent::PluginHostResponse {
                request_id,
                accepted,
                started,
                payload,
                detail,
                busy,
            } => {
                live.complete(
                    token,
                    &request_id,
                    Reply::PluginHost {
                        busy,
                        accepted,
                        started,
                        payload,
                        detail,
                    },
                );
            }
            MachineEvent::AdapterResponse {
                request_id,
                accepted,
                payload,
                detail,
                refusal,
            } => {
                let result = if accepted {
                    payload.ok_or_else(|| AdapterFailure::local("adapter response has no payload"))
                } else {
                    Err(AdapterFailure {
                        detail: detail.unwrap_or_else(|| "adapter request rejected".to_owned()),
                        refusal,
                    })
                };
                live.complete(token, &request_id, Reply::Adapter(result));
            }
            MachineEvent::CommandResult {
                request_id,
                accepted,
                detail,
                busy,
            } => {
                let detail = if busy.is_some() {
                    Some("account_busy".into())
                } else {
                    detail
                };
                if live.refuse_browser(token, &request_id, detail.as_deref()) {
                    drop(live);
                    let _ = self.notify_browser_result(token, &request_id);
                    return;
                }
                // Even after a browser command's HTTP wait timed out and its
                // waiter dropped, a delayed Machine refusal still settles any
                // coordinator fence tracking that request ID (without dropping
                // unrelated async login CommandResults).
                if !live.pending.contains_key(&request_id) {
                    drop(live);
                    if self.notify_browser_result(token, &request_id) {
                        return;
                    }
                    live = self.live.write();
                }
                // A generic ACK addressed to a different connection or typed
                // RPC is not an asynchronous login status. Drop its payload
                // before either waiter completion or UI history projection.
                if live.pending.get(&request_id).is_some_and(|request| {
                    !request.connection.same(token) || request.kind != ReplyKind::Command
                }) {
                    return;
                }
                let result = if accepted {
                    Ok(())
                } else {
                    Err(detail
                        .clone()
                        .unwrap_or_else(|| "Machine command rejected".to_owned()))
                };
                live.complete(token, &request_id, Reply::Command(result));
                // Login commands also have an asynchronous UI observer. Keep
                // their bounded status projection, never host/adapter payloads.
                live.remember(
                    machine_id,
                    MachineEvent::CommandResult {
                        busy,
                        request_id,
                        accepted,
                        detail,
                    },
                );
            }
            // A periodic observation replaces the previous value; keep it out
            // of the bounded event history it would otherwise flood.
            MachineEvent::HostResources {
                resources,
                observed_at_ms,
            } => {
                self.host_resources.write().insert(
                    machine_id.clone(),
                    crate::machine_protocol::ObservedHostResources {
                        resources,
                        observed_at_ms,
                    },
                );
            }
            event => live.observe_untyped(token, event),
        }
    }

    fn request_id(&self, prefix: &str) -> Result<String, String> {
        let sequence = self
            .next_request
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .map_err(|_| "Machine request identity exhausted".to_owned())?;
        Ok(format!("{prefix}-{}-{sequence}", std::process::id()))
    }

    pub fn begin_request<'a>(
        &'a self,
        machine_id: &str,
        request_id: &str,
        command: MachineCommand,
        kind: ReplyKind,
        binding: Option<RequestBinding<'_>>,
    ) -> Result<(oneshot::Receiver<Reply>, PendingRequestGuard<'a>), String> {
        let mut live = self.live.write();
        let connection = live
            .connections
            .get(machine_id)
            .ok_or_else(|| "Machine is not connected".to_owned())?;
        self.check_command_site(&connection.token, &command)?;
        account_use::check(&command)?;
        Self::check_protocol(connection, &command)?;
        if let Some(RequestBinding::Workspace(scope)) = binding
            && (scope.machine_id() != machine_id || !scope.matches(&live))
        {
            return Err("Workspace read scope ended before dispatch".to_owned());
        }
        if let Some(
            RequestBinding::Connection(token)
            | RequestBinding::BrowserInventory(token, _)
            | RequestBinding::ExecutionConnections(token, _)
            | RequestBinding::Telemetry(token, _, _)
            | RequestBinding::TelemetryExport(token, _, _),
        ) = binding
            && !connection.token.same(token)
        {
            return Err("Machine operation connection is no longer current".to_owned());
        }
        if let Some(RequestBinding::BrowserInventory(_, inventory)) = binding
            && !live.inventory_is_current(machine_id, &inventory.revision)
        {
            return Err("Browser Provider inventory changed before dispatch".to_owned());
        }
        if let Some(RequestBinding::ExecutionConnections(_, runtime)) = binding
            && !live
                .connections
                .get(runtime.machine_id())
                .is_some_and(|active| active.token.same(runtime))
        {
            return Err("Runtime Machine connection changed before execution dispatch".to_owned());
        }
        if let Some(RequestBinding::Telemetry(token, step, lease)) = binding
            && !live.telemetry_target_matches(token, step, lease)
        {
            return Err("Telemetry binding installation changed before dispatch".to_owned());
        }
        if let Some(RequestBinding::TelemetryExport(token, attempt, lease)) = binding
            && !attempt
                .binding
                .selection
                .as_ref()
                .is_some_and(|target| lease.matches(&live, token, target))
        {
            return Err("Managed telemetry installation changed before dispatch".to_owned());
        }
        if let Some(RequestBinding::Plugin(binding)) = binding
            && (!connection.token.same(&binding.connection)
                || !live.inventory_is_current(machine_id, &binding.inventory_revision)
                || !live.plugin_matches(machine_id, &binding.plugin))
        {
            return Err("Plugin binding is no longer current".to_owned());
        }
        if live.pending.contains_key(request_id) {
            return Err("Machine request id is already pending".to_owned());
        }
        if live.pending.len() >= MAX_PENDING
            || live
                .pending
                .values()
                .filter(|p| p.connection.same(&connection.token))
                .count()
                >= MAX_PENDING_PER_MACHINE
        {
            return Err("Machine pending request budget exceeded".to_owned());
        }
        let token = connection.token.clone();
        let outgoing = connection.tx.clone();
        let ticket = Arc::new(());
        let (sender, receiver) = oneshot::channel();
        let requires_inventory_barrier = deferred_waiter::requires_inventory_barrier(&command);
        live.pending.insert(
            request_id.to_owned(),
            PendingResponse {
                connection: token,
                kind,
                ticket: Arc::clone(&ticket),
                sender,
                requires_inventory_barrier,
                deferred_cancel: None,
            },
        );
        // Registration, binding validation and enqueue are atomic with replace/revoke.
        if outgoing.send(command).is_err() {
            live.pending.remove(request_id);
            return Err("Machine disconnected".to_owned());
        }
        drop(live);
        Ok((
            receiver,
            PendingRequestGuard {
                live: &self.live,
                request_id: request_id.to_owned(),
                ticket,
            },
        ))
    }

    pub async fn project_request(
        &self,
        machine_id: &str,
        request: crate::machine_protocol::projects::Request,
    ) -> Result<serde_json::Value, String> {
        let request_id = self.request_id("projects")?;
        let connection = self.operation_connection(machine_id)?;
        let (rx, _guard) = self.begin_request(
            machine_id,
            &request_id,
            MachineCommand::Projects {
                request_id: request_id.clone(),
                service_id: self.service.as_str().into(),
                machine_id: machine_id.into(),
                request,
            },
            ReplyKind::Adapter,
            Some(RequestBinding::Connection(&connection)),
        )?;
        let result = tokio::time::timeout(std::time::Duration::from_secs(30), rx).await;
        if !self.is_current(&connection) {
            return Err(
                "Project Machine reconnected; reload the registry before retrying a change".into(),
            );
        }
        match result {
            Ok(Ok(Reply::Adapter(result))) => result.map_err(String::from),
            _ => Err(
                "Project request interrupted; reload the registry before retrying a change".into(),
            ),
        }
    }

    pub async fn adapter_request(
        &self,
        machine_id: &str,
        adapter: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        self.adapter_request_bound(machine_id, adapter, payload, None, None)
            .await
            .map_err(String::from)
    }

    /// Keep a multi-call operation on its original authenticated connection.
    /// This is transport continuity, not Session/native resource authority.
    /// `workspace_incarnation` is the Machine-minted root identity the calling
    /// observation was resolved against, or `None` for reads that have no
    /// advertised root. It is never synthesised here.
    async fn adapter_request_bound(
        &self,
        machine_id: &str,
        adapter: &str,
        payload: serde_json::Value,
        workspace_incarnation: Option<String>,
        binding: Option<RequestBinding<'_>>,
    ) -> Result<serde_json::Value, AdapterFailure> {
        let request_id = self.request_id("adapter").map_err(AdapterFailure::local)?;
        let (rx, _pending) = self
            .begin_request(
                machine_id,
                &request_id,
                MachineCommand::AdapterRequest {
                    request_id: request_id.clone(),
                    adapter: adapter.to_owned(),
                    payload,
                    workspace_incarnation,
                },
                ReplyKind::Adapter,
                binding,
            )
            .map_err(AdapterFailure::local)?;
        match tokio::time::timeout(adapter_timeout(adapter), rx).await {
            Ok(Ok(Reply::Adapter(result))) => result,
            Ok(Ok(_)) => Err(AdapterFailure::local("Machine adapter reply kind mismatch")),
            Ok(Err(_)) => Err(AdapterFailure::local(
                "Machine adapter response channel closed",
            )),
            Err(_) => Err(AdapterFailure::local("Machine adapter request timed out")),
        }
    }

    /// Caller-generated command correlation IDs must be fresh per invocation;
    /// these are not persistent operation/idempotency IDs.
    pub async fn command_request_with_timeout(
        &self,
        machine_id: &str,
        request_id: String,
        command: MachineCommand,
        timeout: std::time::Duration,
    ) -> Result<(), String> {
        self.command_receipt(machine_id, request_id, command, timeout, None)
            .await
            .map_err(|error| error.detail)
    }

    pub fn operation_connection(&self, machine_id: &str) -> Result<ConnectionToken, String> {
        self.live
            .read()
            .connections
            .get(machine_id)
            .map(|connection| connection.token.clone())
            .ok_or_else(|| "Machine is not connected".to_owned())
    }

    /// Admit a Plugin uninstall on this exact connection. Every admitted
    /// Machine runs it as a leased, durable step (`MACHINE_PROTOCOL_FLOOR`).
    pub fn plugin_uninstall_preflight(
        &self,
        token: &ConnectionToken,
        step: &UninstallStep,
    ) -> Result<(), String> {
        step.validate()
            .map_err(|_| "Invalid Plugin uninstall intent".to_owned())?;
        if !self.matches_site(token, &step.service_id, &step.machine_id) {
            return Err("Plugin uninstall target mismatch".to_owned());
        }
        let live = self.live.read();
        let protocol = live
            .connections
            .get(&token.0.machine_id)
            .filter(|c| c.token.same(token))
            .map(|c| c.protocol)
            .ok_or_else(|| "Machine connection changed before Plugin preflight".to_owned())?;
        if protocol >= crate::machine_protocol::PLUGIN_EXECUTION_LEASE_PROTOCOL_VERSION {
            Ok(())
        } else {
            Err(
                "Update the Machine for bounded Plugin execution; no workers were stopped"
                    .to_owned(),
            )
        }
    }

    /// Historical receipt queries retain their original protocol floor.
    pub fn durable_plugin_steps(&self, token: &ConnectionToken) -> bool {
        self.connection_supports(token, crate::machine_protocol::PLUGIN_STEP_PROTOCOL_VERSION)
    }

    pub fn leased_plugin_steps(&self, token: &ConnectionToken) -> bool {
        self.connection_supports(
            token,
            crate::machine_protocol::PLUGIN_EXECUTION_LEASE_PROTOCOL_VERSION,
        )
    }

    fn connection_supports(&self, token: &ConnectionToken, minimum: u16) -> bool {
        self.live
            .read()
            .connections
            .get(&token.0.machine_id)
            .is_some_and(|c| c.token.same(token) && c.protocol >= minimum)
    }

    pub async fn plugin_uninstall_step(
        &self,
        token: &ConnectionToken,
        step: &UninstallStep,
        query_only: bool,
    ) -> Result<StepObservation, CommandRequestError> {
        let fail = |certainty, detail: &str| CommandRequestError {
            certainty,
            detail: detail.to_owned(),
        };
        step.validate()
            .map_err(|_| fail(CommandFailure::NotSent, "invalid Machine step"))?;
        if !self.matches_site(token, &step.service_id, &step.machine_id) {
            return Err(fail(
                CommandFailure::NotSent,
                "Machine step target mismatch",
            ));
        }
        if !query_only && !self.leased_plugin_steps(token) {
            return Err(fail(
                CommandFailure::NotSent,
                "Machine update required for bounded Plugin execution",
            ));
        }
        let request_id = self.request_id("plugin-step").map_err(|_| {
            fail(
                CommandFailure::NotSent,
                "Machine request identity unavailable",
            )
        })?;
        let command = if query_only {
            MachineCommand::QueryPluginUninstallStep {
                request_id: request_id.clone(),
                step: Box::new(step.clone()),
            }
        } else {
            MachineCommand::UninstallPluginStep {
                request_id: request_id.clone(),
                step: Box::new(step.clone()),
            }
        };
        let (rx, _pending) = self
            .begin_request(
                &token.0.machine_id,
                &request_id,
                command,
                ReplyKind::PluginStep,
                Some(RequestBinding::Connection(token)),
            )
            .map_err(|_| fail(CommandFailure::NotSent, "Machine step channel unavailable"))?;
        match tokio::time::timeout(PROVIDER_COMMAND_TIMEOUT, rx).await {
            Ok(Ok(Reply::PluginStep(observation))) => {
                if let StepLookup::Found { receipt } = &observation.result
                    && !receipt.matches(step)
                {
                    return Err(fail(
                        CommandFailure::Unknown,
                        "Machine step receipt identity mismatch",
                    ));
                }
                Ok(*observation)
            }
            _ => Err(fail(
                CommandFailure::Unknown,
                "Machine step receipt unavailable",
            )),
        }
    }

    pub async fn plugin_uninstall_recovery(
        &self,
        token: &ConnectionToken,
        step: &UninstallStep,
    ) -> Result<RecoveryObservation, CommandRequestError> {
        let fail = |certainty, detail: &str| CommandRequestError {
            certainty,
            detail: detail.to_owned(),
        };
        step.validate()
            .map_err(|_| fail(CommandFailure::NotSent, "invalid recovery query"))?;
        if !self.matches_site(token, &step.service_id, &step.machine_id) {
            return Err(fail(
                CommandFailure::NotSent,
                "recovery query target mismatch",
            ));
        }
        let request_id = self.request_id("plugin-recovery").map_err(|_| {
            fail(
                CommandFailure::NotSent,
                "recovery query identity unavailable",
            )
        })?;
        let (rx, _pending) = self
            .begin_request(
                &token.0.machine_id,
                &request_id,
                MachineCommand::QueryPluginUninstallRecovery {
                    request_id: request_id.clone(),
                    step: Box::new(step.clone()),
                },
                ReplyKind::PluginRecovery,
                Some(RequestBinding::Connection(token)),
            )
            .map_err(|_| {
                fail(
                    CommandFailure::NotSent,
                    "recovery query channel unavailable",
                )
            })?;
        match tokio::time::timeout(PROVIDER_COMMAND_TIMEOUT, rx).await {
            Ok(Ok(Reply::PluginRecovery(observation))) if observation.matches(step) => {
                Ok(*observation)
            }
            _ => Err(fail(
                CommandFailure::Unknown,
                "recovery query evidence unavailable",
            )),
        }
    }

    // Reader bridge for the forthcoming durable Service coordinator. No live
    // mutation endpoint can manufacture an operation or invoke this as a grant.
    pub async fn telemetry_binding_observation(
        &self,
        token: &ConnectionToken,
        step: &BindingStep,
    ) -> Result<BindingObservation, CommandRequestError> {
        let fail = |certainty, detail: &str| CommandRequestError {
            certainty,
            detail: detail.to_owned(),
        };
        step.validate()
            .map_err(|_| fail(CommandFailure::NotSent, "invalid telemetry binding query"))?;
        if !self.matches_site(token, &step.service_id, &step.machine_id) {
            return Err(fail(
                CommandFailure::NotSent,
                "telemetry binding query target mismatch",
            ));
        }
        let request_id = self.request_id("telemetry-binding").map_err(|_| {
            fail(
                CommandFailure::NotSent,
                "telemetry binding query identity unavailable",
            )
        })?;
        let (rx, _pending) = self
            .begin_request(
                &token.0.machine_id,
                &request_id,
                MachineCommand::QueryTelemetryBinding {
                    request_id: request_id.clone(),
                    step: Box::new(step.clone()),
                },
                ReplyKind::TelemetryBinding,
                Some(RequestBinding::Connection(token)),
            )
            .map_err(|_| {
                fail(
                    CommandFailure::NotSent,
                    "telemetry binding query channel unavailable",
                )
            })?;
        match tokio::time::timeout(std::time::Duration::from_secs(15), rx).await {
            Ok(Ok(Reply::TelemetryBinding(observation))) if observation.matches(step) => {
                Ok(*observation)
            }
            _ => Err(fail(
                CommandFailure::Unknown,
                "telemetry binding query evidence unavailable",
            )),
        }
    }

    pub fn telemetry_binding_target_current(
        &self,
        token: &ConnectionToken,
        step: &BindingStep,
        lease: Option<&TelemetryInstallationLease>,
    ) -> bool {
        let live = self.live.read();
        step.validate_commit().is_ok()
            && self.matches_site(token, &step.service_id, &step.machine_id)
            && live
                .connections
                .get(&token.0.machine_id)
                .is_some_and(|c| c.token.same(token))
            && live.telemetry_target_matches(token, step, lease)
    }

    pub async fn commit_telemetry_binding(
        &self,
        token: &ConnectionToken,
        step: &BindingStep,
        lease: Option<&TelemetryInstallationLease>,
    ) -> Result<BindingObservation, CommandRequestError> {
        let failure = |certainty, detail: &str| CommandRequestError {
            certainty,
            detail: detail.into(),
        };
        if step.validate_commit().is_err()
            || !self.matches_site(token, &step.service_id, &step.machine_id)
        {
            return Err(failure(
                CommandFailure::NotSent,
                "invalid telemetry binding mutation",
            ));
        }
        let request_id = self.request_id("telemetry-binding-commit").map_err(|_| {
            failure(
                CommandFailure::NotSent,
                "binding request identity unavailable",
            )
        })?;
        let (rx, _pending) = self
            .begin_request(
                &token.0.machine_id,
                &request_id,
                MachineCommand::CommitTelemetryBinding {
                    request_id: request_id.clone(),
                    step: Box::new(step.clone()),
                },
                ReplyKind::TelemetryBindingCommit,
                Some(RequestBinding::Telemetry(token, step, lease)),
            )
            .map_err(|_| {
                failure(
                    CommandFailure::NotSent,
                    "binding mutation channel or target unavailable",
                )
            })?;
        match tokio::time::timeout(
            self.telemetry_commit_wait(TELEMETRY_BINDING_COMMIT_TIMEOUT),
            rx,
        )
        .await
        {
            Ok(Ok(Reply::TelemetryBindingCommit(result))) => match *result {
                BindingCommitResult::Observed { observation } if observation.matches(step) => {
                    Ok(observation)
                }
                BindingCommitResult::Unavailable {
                    failure:
                        crate::machine_protocol::telemetry_binding::BindingCommitFailure::Unavailable(
                            crate::machine_protocol::telemetry_binding::BindingUnavailable::Storage,
                        ),
                } => Err(failure(
                    CommandFailure::Unknown,
                    "binding persistence outcome is uncertain",
                )),
                BindingCommitResult::Unavailable { .. } => Err(failure(
                    CommandFailure::Rejected,
                    "binding mutation returned a rejection",
                )),
                BindingCommitResult::Observed { .. } => Err(failure(
                    CommandFailure::Unknown,
                    "binding mutation evidence mismatch",
                )),
            },
            _ => Err(failure(
                CommandFailure::Unknown,
                "binding mutation receipt unavailable",
            )),
        }
    }

    pub async fn command_on_connection(
        &self,
        connection: &ConnectionToken,
        request_id: String,
        command: MachineCommand,
    ) -> Result<(), CommandRequestError> {
        self.command_receipt(
            &connection.0.machine_id,
            request_id,
            command,
            PROVIDER_COMMAND_TIMEOUT,
            Some(RequestBinding::Connection(connection)),
        )
        .await
    }

    /// Enqueue under the owner's current native-login transaction. The returned
    /// future owns only this request's waiter, not reusable account authority.
    pub fn begin_native_usage<'a>(
        &'a self,
        connection: &'a ConnectionToken,
        profile: &crate::provider_account::NativeProfileReceipt,
    ) -> Result<impl Future<Output = Result<serde_json::Value, String>> + 'a, String> {
        if profile.account_id.is_default() || profile.generation == 0 {
            return Err("named_native_profile_required".into());
        }
        let request_id = self.request_id("native-usage")?;
        let (rx, pending) = self.begin_request(
            &connection.0.machine_id,
            &request_id,
            MachineCommand::CollectNativeUsage {
                request_id: request_id.clone(),
                profile: Box::new(profile.clone()),
            },
            ReplyKind::PluginHost,
            Some(RequestBinding::Connection(connection)),
        )?;
        Ok(async move {
            let _pending = pending;
            let result = tokio::time::timeout(std::time::Duration::from_secs(35), rx).await;
            if !self.is_current(connection) {
                return Err("machine_connection_changed".into());
            }
            match result {
                Ok(Ok(Reply::PluginHost {
                    accepted: true,
                    payload: Some(value),
                    ..
                })) => Ok(value),
                Ok(Ok(Reply::PluginHost {
                    detail: Some(code), ..
                })) => Err(crate::machine_protocol::native_usage_error_code(&code).into()),
                _ => Err("native_usage_unavailable".into()),
            }
        })
    }

    /// Caller must admit the owner-scoped revocation and confirm session stops.
    /// A generic command ACK never completes this typed request.
    pub fn begin_native_logout<'a>(
        &'a self,
        connection: &'a ConnectionToken,
        machine: &str,
        logout: &'a crate::provider_account::NativeLogoutRequest,
    ) -> Result<
        impl Future<Output = Result<crate::provider_account::NativeLogoutObservation, String>> + 'a,
        String,
    > {
        if logout.account_id.is_default() || logout.generation == 0 {
            return Err("named_native_profile_required".into());
        }
        let request_id = format!("native-logout-{}", uuid::Uuid::new_v4());
        let (rx, pending) = self.begin_request(
            machine,
            &request_id,
            MachineCommand::NativeLogout {
                request_id: request_id.clone(),
                logout: logout.clone(),
            },
            ReplyKind::NativeLogout,
            Some(RequestBinding::Connection(connection)),
        )?;
        Ok(async move {
            let _pending = pending;
            let result = tokio::time::timeout(std::time::Duration::from_secs(125), rx).await;
            if !self.is_current(connection) {
                return Err("authentication_connection_changed".into());
            }
            match result {
                Ok(Ok(Reply::NativeLogout(Some(observation), None)))
                    if observation.request == *logout =>
                {
                    Ok(observation)
                }
                Ok(Ok(Reply::NativeLogout(_, Some(_)))) => Err("account_busy".into()),
                _ => Err("native_logout_unconfirmed".into()),
            }
        })
    }

    /// Preparation is not readmission. Require the exact typed receipt on the
    /// same authenticated connection, never a generic command acknowledgement.
    pub async fn prepare_native_binding(
        &self,
        connection: &ConnectionToken,
        machine: &str,
        binding: &crate::provider_account::PreparedBinding,
    ) -> Result<(), String> {
        if binding.target.account_id.is_default()
            || binding.target.account_id != binding.stopped.request.account_id
        {
            return Err("native_binding_scope_mismatch".into());
        }
        let request_id = format!("binding-prepare-{}", uuid::Uuid::new_v4());
        let (rx, _pending) = self.begin_request(
            machine,
            &request_id,
            MachineCommand::PrepareNativeBinding {
                request_id: request_id.clone(),
                binding: Box::new(binding.clone()),
            },
            ReplyKind::NativeBinding,
            Some(RequestBinding::Connection(connection)),
        )?;
        let result = tokio::time::timeout(std::time::Duration::from_secs(10), rx).await;
        if !self.is_current(connection) {
            return Err("authentication_connection_changed".into());
        }
        match result {
            Ok(Ok(Reply::NativeBinding(Some(observed)))) if *observed == *binding => Ok(()),
            _ => Err("native_binding_preparation_unconfirmed".into()),
        }
    }

    /// Read only retained evidence on the exact authenticated connection.
    pub async fn query_worker_exit(
        &self,
        connection: &ConnectionToken,
        machine: &str,
        worker: &crate::provider_account::WorkerExitRequest,
    ) -> Result<crate::provider_account::WorkerExitObservation, String> {
        if worker.account_id.is_default() {
            return Err("named_account_required".into());
        }
        let request_id = format!("worker-exit-{}", uuid::Uuid::new_v4());
        let (rx, _pending) = self.begin_request(
            machine,
            &request_id,
            MachineCommand::QueryWorkerExit {
                request_id: request_id.clone(),
                worker: worker.clone(),
            },
            ReplyKind::WorkerExit,
            Some(RequestBinding::Connection(connection)),
        )?;
        let result = tokio::time::timeout(std::time::Duration::from_secs(2), rx).await;
        if !self.is_current(connection) {
            return Err("authentication_connection_changed".into());
        }
        match result {
            Ok(Ok(Reply::WorkerExit(Some(observation))))
                if observation.request == *worker && !observation.launch_id.is_nil() =>
            {
                Ok(observation)
            }
            _ => Err("worker_exit_unconfirmed".into()),
        }
    }

    /// Read only retained evidence on the exact authenticated connection.
    pub async fn query_login_stop(
        &self,
        connection: &ConnectionToken,
        machine: &str,
        login: &crate::provider_account::LoginStopRequest,
    ) -> Result<crate::provider_account::LoginStopObservation, String> {
        if login.account_id.is_default() {
            return Err("named_account_required".into());
        }
        let request_id = format!("login-stop-{}", uuid::Uuid::new_v4());
        let (rx, _pending) = self.begin_request(
            machine,
            &request_id,
            MachineCommand::QueryLoginStop {
                request_id: request_id.clone(),
                login: login.clone(),
            },
            ReplyKind::LoginStop,
            Some(RequestBinding::Connection(connection)),
        )?;
        let result = tokio::time::timeout(std::time::Duration::from_secs(2), rx).await;
        if !self.is_current(connection) {
            return Err("authentication_connection_changed".into());
        }
        match result {
            Ok(Ok(Reply::LoginStop(Some(observation))))
                if observation.request == *login
                    && observation.process_started == observation.leader_exited
                    && (!observation.process_tree_exited || observation.leader_exited) =>
            {
                Ok(observation)
            }
            _ => Err("login_stop_unconfirmed".into()),
        }
    }

    async fn command_receipt(
        &self,
        machine_id: &str,
        request_id: String,
        command: MachineCommand,
        timeout: std::time::Duration,
        binding: Option<RequestBinding<'_>>,
    ) -> Result<(), CommandRequestError> {
        let (rx, _pending) = self
            .begin_request(
                machine_id,
                &request_id,
                command,
                ReplyKind::Command,
                binding,
            )
            .map_err(|detail| CommandRequestError {
                certainty: CommandFailure::NotSent,
                detail,
            })?;
        let unknown = |detail: &str| CommandRequestError {
            certainty: CommandFailure::Unknown,
            detail: detail.to_owned(),
        };
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Reply::Command(result))) => result.map_err(|detail| CommandRequestError {
                certainty: CommandFailure::Rejected,
                detail,
            }),
            Ok(Ok(_)) => Err(unknown("Machine command reply kind mismatch")),
            Ok(Err(_)) => Err(unknown("Machine command response channel closed")),
            Err(_) => Err(unknown("Machine command timed out")),
        }
    }

    pub fn bind_plugin_host(
        &self,
        machine_id: &str,
        plugin: &PluginInventory,
        operation: PluginHostOperation,
    ) -> Result<PluginHostBinding, PluginHostRequestError> {
        let live = self.live.read();
        let connection = live
            .connections
            .get(machine_id)
            .filter(|_| live.plugin_matches(machine_id, plugin))
            .ok_or_else(|| PluginHostRequestError {
                started: false,
                detail: "Exact active Plugin binding is unavailable".to_owned(),
            })?;
        Ok(PluginHostBinding {
            connection: connection.token.clone(),
            inventory_revision: Arc::clone(&live.plugin_inventory[machine_id].revision),
            plugin: plugin.clone(),
            operation,
        })
    }

    pub async fn plugin_host_request(
        &self,
        machine_id: &str,
        plugin: &PluginInventory,
        operation: PluginHostOperation,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, PluginHostRequestError> {
        let binding = self.bind_plugin_host(machine_id, plugin, operation)?;
        self.invoke_plugin_host(binding, payload).await
    }

    pub async fn invoke_plugin_host(
        &self,
        binding: PluginHostBinding,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, PluginHostRequestError> {
        let preflight = |detail| PluginHostRequestError {
            started: false,
            detail,
        };
        let request_id = self.request_id("plugin-host").map_err(preflight)?;
        let plugin = &binding.plugin;
        let (rx, _pending) = self
            .begin_request(
                &binding.connection.0.machine_id,
                &request_id,
                MachineCommand::InvokePluginHost {
                    request_id: request_id.clone(),
                    plugin_id: plugin.plugin_id.clone(),
                    plugin_version: plugin.plugin_version.clone(),
                    generation_digest: plugin.generation_digest.clone(),
                    auth_generation: plugin.auth_generation,
                    operation: binding.operation,
                    payload,
                },
                ReplyKind::PluginHost,
                Some(RequestBinding::Plugin(&binding)),
            )
            .map_err(preflight)?;
        match tokio::time::timeout(PLUGIN_HOST_TIMEOUT, rx).await {
            Ok(Ok(Reply::PluginHost {
                accepted,
                started,
                payload,
                detail,
                ..
            })) => {
                if !accepted {
                    return Err(PluginHostRequestError {
                        started,
                        detail: detail
                            .unwrap_or_else(|| "Machine rejected Plugin host request".to_owned()),
                    });
                }
                payload
                    .filter(|value| !value.is_null())
                    .ok_or_else(|| PluginHostRequestError {
                        started: true,
                        detail: "Machine Plugin host response has no payload".to_owned(),
                    })
            }
            Ok(Ok(_)) => Err(PluginHostRequestError {
                started: true,
                detail: "Machine Plugin host reply kind mismatch".to_owned(),
            }),
            Ok(Err(_)) => Err(PluginHostRequestError {
                started: true,
                detail: "Machine Plugin host response channel closed".to_owned(),
            }),
            Err(_) => Err(PluginHostRequestError {
                started: true,
                detail: "Machine Plugin host request timed out".to_owned(),
            }),
        }
    }

    #[must_use]
    pub fn connected_machine_ids(&self) -> Vec<String> {
        let mut ids: Vec<_> = self.live.read().connections.keys().cloned().collect();
        ids.sort();
        ids
    }

    #[must_use]
    pub fn connected_plugin_inventory(&self) -> Vec<ConnectedPluginInventory> {
        let live = self.live.read();
        let mut inventory = live
            .connections
            .keys()
            .filter_map(|machine_id| {
                live.plugin_inventory
                    .get(machine_id)
                    .map(|inventory| (machine_id, &inventory.plugins))
            })
            .flat_map(|(machine_id, plugins)| {
                plugins.iter().map(|plugin| ConnectedPluginInventory {
                    machine_id: machine_id.clone(),
                    plugin: plugin.clone(),
                })
            })
            .collect::<Vec<_>>();
        inventory.sort_by(|left, right| {
            left.machine_id
                .cmp(&right.machine_id)
                .then(left.plugin.plugin_id.cmp(&right.plugin.plugin_id))
        });
        inventory
    }

    #[must_use]
    pub fn events(&self, machine_id: &str) -> Vec<MachineEvent> {
        self.live
            .read()
            .events
            .get(machine_id)
            .cloned()
            .unwrap_or_default()
    }
}

#[cfg(test)]
#[path = "machine_control/site_tests.rs"]
mod site_tests;

#[cfg(test)]
mod adapter_scope_tests;

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::machine_protocol::{
        PluginInstallationState, ProviderMaterializationState, ProviderReplicaState,
    };

    fn plugin_inventory(id: &str) -> PluginInventory {
        PluginInventory {
            plugin_id: id.to_owned(),
            plugin_version: "1.2.3".to_owned(),
            plugin_kind: cowboy_plugin_sdk::PluginKind::AgentProvider,
            generation_digest: format!("sha256:{}", "ab".repeat(32)),
            installation_revision: None,
            contract_fingerprint: format!("sha256:{}", "cd".repeat(32)),
            state: PluginInstallationState::Active,
            rollback_generation_digest: None,
            active_session_leases: 0,
            auth_generation: Some(4),
            replica_state: ProviderReplicaState::Current,
            materialization_state: ProviderMaterializationState::Current,
            detail: None,
        }
    }

    #[test]
    fn workspace_requests_cover_the_complete_machine_preparation_envelope() {
        assert_eq!(
            adapter_timeout("workspace"),
            std::time::Duration::from_secs(330)
        );
        assert_eq!(adapter_timeout("zed"), std::time::Duration::from_secs(40));
        assert_eq!(
            adapter_timeout("provider-cache-status"),
            std::time::Duration::from_secs(3)
        );
    }

    fn connect(
        control: &MachineControl,
        id: &str,
    ) -> (ConnectionToken, mpsc::UnboundedReceiver<MachineCommand>) {
        let (tx, rx) = mpsc::unbounded_channel();
        // Deliberately reuse the external epoch: local identity must still fence.
        (
            control.install(id.to_owned(), "same-epoch".to_owned(), false, 9, tx),
            rx,
        )
    }

    #[tokio::test]
    async fn installation_cas_rejects_protocol_ten_without_enqueuing() {
        let control = MachineControl::default();
        let (tx, mut commands) = mpsc::unbounded_channel();
        let connection = control.install("machine-test".into(), "epoch".into(), false, 10, tx);
        let mut step = crate::machine_protocol::plugin_step::fixture();
        step.schema = 2;
        step.installation_revision = Some(
            format!("installation-{}", "a".repeat(64))
                .try_into()
                .unwrap(),
        );
        let error = control
            .plugin_uninstall_step(&connection, &step, true)
            .await
            .unwrap_err();
        assert_eq!(error.certainty, CommandFailure::NotSent);
        assert!(commands.try_recv().is_err());
    }

    #[tokio::test]
    async fn recovery_observation_rejects_older_peer_and_wrong_machine_without_enqueue() {
        for (protocol, machine) in [(11, "machine-test"), (12, "other-machine")] {
            let control = MachineControl::default();
            let (tx, mut commands) = mpsc::unbounded_channel();
            let connection = control.install(machine.into(), "epoch".into(), false, protocol, tx);
            let step = crate::machine_protocol::plugin_step::fixture();
            assert_eq!(
                control
                    .plugin_uninstall_recovery(&connection, &step)
                    .await
                    .unwrap_err()
                    .certainty,
                CommandFailure::NotSent
            );
            assert!(commands.try_recv().is_err());
            assert!(control.live.read().pending.is_empty());
        }
    }

    #[tokio::test]
    async fn recovery_observation_validates_missing_receipt_identity_and_reply_kind() {
        use crate::machine_protocol::plugin_recovery::{InstallationEvidence, RecoverySnapshot};
        let control = MachineControl::default();
        let (tx, mut commands) = mpsc::unbounded_channel();
        let connection = control.install("machine-test".into(), "epoch".into(), false, 12, tx);
        let step = crate::machine_protocol::plugin_step::fixture();
        for changed in [false, true] {
            let request = control.plugin_uninstall_recovery(&connection, &step);
            let respond = async {
                let MachineCommand::QueryPluginUninstallRecovery {
                    request_id,
                    step: received,
                } = commands.recv().await.unwrap()
                else {
                    panic!("read-only command required")
                };
                assert_eq!(*received, step);
                control.record_remote(
                    &connection,
                    MachineEvent::PluginUninstallStep {
                        request_id: request_id.clone(),
                        observation: Box::new(StepObservation {
                            admission_enabled: true,
                            result: StepLookup::NotFound {},
                        }),
                    },
                );
                assert!(control.live.read().pending.contains_key(&request_id));
                control.record_remote(
                    &connection,
                    MachineEvent::PluginUninstallRecovery {
                        request_id,
                        observation: Box::new(RecoveryObservation::Observed {
                            snapshot: Box::new(RecoverySnapshot {
                                request_digest: if changed {
                                    crate::machine_protocol::plugin_step::digest(b"other request")
                                } else {
                                    step.request_digest().unwrap()
                                },
                                receipt: None,
                                installation: InstallationEvidence::Untracked {},
                                slot_fenced: false,
                            }),
                        }),
                    },
                );
            };
            let (result, ()) = tokio::join!(request, respond);
            if changed {
                assert_eq!(result.unwrap_err().certainty, CommandFailure::Unknown);
            } else {
                assert!(result.is_ok());
            }
            assert!(control.live.read().pending.is_empty());
        }
        assert!(
            control.events("machine-test").is_empty(),
            "recovery replies are never event history"
        );
    }

    #[tokio::test]
    async fn recovery_observation_drops_old_connection_and_cancelled_observers() {
        use crate::machine_protocol::plugin_step::StepUnavailable;
        let control = MachineControl::default();
        let (tx, mut commands) = mpsc::unbounded_channel();
        let old = control.install("machine-test".into(), "epoch".into(), false, 12, tx);
        let step = crate::machine_protocol::plugin_step::fixture();
        let request = control.plugin_uninstall_recovery(&old, &step);
        let replace = async {
            let MachineCommand::QueryPluginUninstallRecovery { request_id, .. } =
                commands.recv().await.unwrap()
            else {
                panic!()
            };
            let (tx, _rx) = mpsc::unbounded_channel();
            control.install("machine-test".into(), "epoch".into(), false, 12, tx);
            control.record_remote(
                &old,
                MachineEvent::PluginUninstallRecovery {
                    request_id,
                    observation: Box::new(RecoveryObservation::Unavailable {
                        reason: StepUnavailable::Storage,
                    }),
                },
            );
        };
        let (result, ()) = tokio::join!(request, replace);
        assert_eq!(result.unwrap_err().certainty, CommandFailure::Unknown);
        let (tx, mut commands) = mpsc::unbounded_channel();
        let current = control.install("machine-test".into(), "epoch".into(), false, 12, tx);
        let mut pending = Box::pin(control.plugin_uninstall_recovery(&current, &step));
        let request_id = tokio::select! {
            _ = &mut pending => panic!("no response has arrived"),
            command = commands.recv() => {
                let Some(MachineCommand::QueryPluginUninstallRecovery { request_id, .. }) = command else { panic!() };
                request_id
            }
        };
        assert!(control.live.read().pending.contains_key(&request_id));
        drop(pending);
        assert!(control.live.read().pending.is_empty());
        control.record_remote(
            &current,
            MachineEvent::PluginUninstallRecovery {
                request_id,
                observation: Box::new(RecoveryObservation::Unavailable {
                    reason: StepUnavailable::Storage,
                }),
            },
        );
        assert!(control.events("machine-test").is_empty());
    }

    #[tokio::test]
    async fn durable_step_rejects_old_protocol_before_enqueue() {
        let control = MachineControl::default();
        let (connection, mut commands) = connect(&control, "machine-test");
        let error = control
            .plugin_uninstall_step(
                &connection,
                &crate::machine_protocol::plugin_step::fixture(),
                true,
            )
            .await
            .unwrap_err();
        assert_eq!(error.certainty, CommandFailure::NotSent);
        assert!(commands.try_recv().is_err());
        assert!(control.live.read().pending.is_empty());
    }

    #[tokio::test]
    async fn leased_uninstall_requires_current_capable_connection() {
        let control = MachineControl::default();
        let step = crate::machine_protocol::plugin_step::fixture();
        let mut tracked = step.clone();
        tracked.schema = 2;
        tracked.installation_revision = Some(
            format!("installation-{}", "a".repeat(64))
                .try_into()
                .unwrap(),
        );
        for protocol in [1, 9, 12, 13, 37] {
            let (sender, mut commands) = mpsc::unbounded_channel();
            let connection = control.install(
                "machine-test".into(),
                "epoch".into(),
                false,
                protocol,
                sender,
            );
            let leased = protocol >= 13;
            for admitted in [&step, &tracked] {
                assert_eq!(
                    control
                        .plugin_uninstall_preflight(&connection, admitted)
                        .is_ok(),
                    leased
                );
            }
            let mut wrong = step.clone();
            wrong.machine_id = "other-machine".into();
            assert!(
                control
                    .plugin_uninstall_preflight(&connection, &wrong)
                    .is_err()
            );
            let mut invalid = step.clone();
            invalid.schema = 3;
            assert!(
                control
                    .plugin_uninstall_preflight(&connection, &invalid)
                    .is_err()
            );
            if !leased {
                let result = control
                    .plugin_uninstall_step(
                        &connection,
                        &crate::machine_protocol::plugin_step::fixture(),
                        false,
                    )
                    .await;
                assert_eq!(result.unwrap_err().certainty, CommandFailure::NotSent);
                assert!(commands.try_recv().is_err());
                assert!(control.live.read().pending.is_empty());
            }
            control.disconnect("machine-test");
            assert!(
                control
                    .plugin_uninstall_preflight(&connection, &step)
                    .is_err()
            );
            assert!(!control.leased_plugin_steps(&connection));
            let (sender, _rx) = mpsc::unbounded_channel();
            let replacement =
                control.install("machine-test".into(), "epoch".into(), false, 13, sender);
            assert!(
                control
                    .plugin_uninstall_preflight(&connection, &step)
                    .is_err()
            );
            assert!(
                control
                    .plugin_uninstall_preflight(&replacement, &step)
                    .is_ok()
            );
        }
    }

    #[tokio::test]
    async fn durable_step_query_correlates_exact_evidence_and_drops_late_replies() {
        use crate::machine_protocol::plugin_step::{StepOutcome, StepReceipt, fixture};
        let control = MachineControl::default();
        let (sender, mut commands) = mpsc::unbounded_channel();
        let connection = control.install("machine-test".into(), "epoch".into(), false, 10, sender);
        let step = fixture();
        for changed in [false, true] {
            let request = control.plugin_uninstall_step(&connection, &step, true);
            let respond = async {
                let MachineCommand::QueryPluginUninstallStep {
                    request_id,
                    step: received,
                } = commands.recv().await.unwrap()
                else {
                    panic!("query must not mutate");
                };
                assert_eq!(*received, step);
                // Wrong reply union cannot complete the typed waiter.
                control.record_remote(
                    &connection,
                    MachineEvent::CommandResult {
                        busy: None,
                        request_id: request_id.clone(),
                        accepted: true,
                        detail: None,
                    },
                );
                assert!(control.live.read().pending.contains_key(&request_id));
                let mut receipt = StepReceipt {
                    step: step.clone(),
                    request_digest: step.request_digest().unwrap(),
                    outcome: StepOutcome::Applied {},
                };
                if changed {
                    receipt.step.plan_digest =
                        crate::machine_protocol::plugin_step::digest(b"other actor");
                }
                control.record_remote(
                    &connection,
                    MachineEvent::PluginUninstallStep {
                        request_id,
                        observation: Box::new(StepObservation {
                            admission_enabled: false,
                            result: StepLookup::Found {
                                receipt: Box::new(receipt),
                            },
                        }),
                    },
                );
            };
            let (result, ()) = tokio::join!(request, respond);
            if changed {
                assert_eq!(result.unwrap_err().certainty, CommandFailure::Unknown);
            } else {
                assert!(matches!(result.unwrap().result, StepLookup::Found { .. }));
            }
        }
        let (sender, mut commands) = mpsc::unbounded_channel();
        let connection = control.install("machine-test".into(), "epoch".into(), false, 13, sender);
        let request = control.plugin_uninstall_step(&connection, &step, false);
        let replace = async {
            let MachineCommand::UninstallPluginStep { request_id, .. } =
                commands.recv().await.unwrap()
            else {
                panic!();
            };
            let (sender, _commands) = mpsc::unbounded_channel();
            control.install("machine-test".into(), "epoch".into(), false, 13, sender);
            control.record_remote(
                &connection,
                MachineEvent::PluginUninstallStep {
                    request_id,
                    observation: Box::new(StepObservation {
                        admission_enabled: true,
                        result: StepLookup::NotFound {},
                    }),
                },
            );
        };
        let (result, ()) = tokio::join!(request, replace);
        assert_eq!(result.unwrap_err().certainty, CommandFailure::Unknown);
        assert!(control.live.read().pending.is_empty());
        assert!(
            !control
                .events("machine-test")
                .iter()
                .any(|e| matches!(e, MachineEvent::PluginUninstallStep { .. }))
        );
    }

    fn observe(
        control: &MachineControl,
        connection: &ConnectionToken,
        plugins: Vec<PluginInventory>,
    ) {
        control.record_remote(
            connection,
            MachineEvent::PluginInventory {
                plugins,
                observed_at_ms: 1,
            },
        );
    }

    fn refresh(id: &str) -> MachineCommand {
        MachineCommand::RefreshInventory {
            request_id: id.to_owned(),
        }
    }

    fn command_reply(id: &str) -> MachineEvent {
        MachineEvent::CommandResult {
            busy: None,
            request_id: id.to_owned(),
            accepted: true,
            detail: None,
        }
    }

    #[tokio::test]
    async fn lifecycle_receipt_distinguishes_not_sent_rejected_and_unknown() {
        let control = MachineControl::default();
        let (old, mut rx) = connect(&control, "hawk");
        let request = control.command_on_connection(&old, "reject".to_owned(), refresh("reject"));
        let (result, ()) = tokio::join!(request, async {
            rx.recv().await.unwrap();
            control.record_remote(
                &old,
                MachineEvent::CommandResult {
                    busy: None,
                    request_id: "reject".to_owned(),
                    accepted: false,
                    detail: Some("known failure".to_owned()),
                },
            );
        });
        assert_eq!(result.unwrap_err().certainty, CommandFailure::Rejected);
        let request = control.command_on_connection(&old, "lost".to_owned(), refresh("lost"));
        let (result, ()) = tokio::join!(request, async {
            rx.recv().await.unwrap();
            control.disconnect("hawk");
        });
        assert_eq!(result.unwrap_err().certainty, CommandFailure::Unknown);
        let (_replacement, mut next_rx) = connect(&control, "hawk");
        let error = control
            .command_on_connection(&old, "restore".to_owned(), refresh("restore"))
            .await
            .unwrap_err();
        assert_eq!(error.certainty, CommandFailure::NotSent);
        assert!(
            next_rx.try_recv().is_err(),
            "a recovery command cannot migrate to the new connection"
        );
    }

    #[tokio::test]
    async fn lifecycle_timeout_is_unknown_and_does_not_leave_a_waiter() {
        let control = MachineControl::default();
        let (connection, _rx) = connect(&control, "hawk");
        let result = control
            .command_receipt(
                "hawk",
                "timeout".to_owned(),
                refresh("timeout"),
                std::time::Duration::from_millis(1),
                Some(RequestBinding::Connection(&connection)),
            )
            .await;
        assert_eq!(result.unwrap_err().certainty, CommandFailure::Unknown);
        assert!(control.live.read().pending.is_empty());
    }

    #[test]
    fn replacement_fences_late_replies_inventory_and_cleanup_even_with_reused_epoch() {
        let control = MachineControl::default();
        let (old, _old_rx) = connect(&control, "hawk");
        let (mut abandoned, old_guard) = control
            .begin_request(
                "hawk",
                "same-id",
                refresh("same-id"),
                ReplyKind::Command,
                None,
            )
            .unwrap();
        observe(&control, &old, vec![plugin_inventory("old")]);
        let (current, _rx) = connect(&control, "hawk");
        assert!(matches!(
            abandoned.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
        assert!(control.connected_plugin_inventory().is_empty());
        let (mut reply, _guard) = control
            .begin_request(
                "hawk",
                "same-id",
                refresh("same-id"),
                ReplyKind::Command,
                None,
            )
            .unwrap();
        drop(old_guard);
        control.remove_if_current(&old);
        observe(&control, &old, vec![plugin_inventory("old")]);
        control.record_remote(&old, command_reply("same-id"));
        assert!(control.is_current(&current));
        assert!(!control.is_current(&old));
        assert!(control.connected_plugin_inventory().is_empty());
        assert!(matches!(
            reply.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        control.record_remote(&current, command_reply("same-id"));
        assert!(matches!(reply.try_recv(), Ok(Reply::Command(Ok(())))));
        assert!(control.live.read().pending.is_empty());
    }

    #[test]
    fn duplicate_ids_and_wrong_reply_kinds_preserve_the_original_waiter() {
        let control = MachineControl::default();
        let (connection, mut outgoing) = connect(&control, "hawk");
        let (mut reply, _guard) = control
            .begin_request("hawk", "one", refresh("one"), ReplyKind::Command, None)
            .unwrap();
        outgoing.try_recv().unwrap();
        assert!(
            control
                .begin_request("hawk", "one", refresh("one"), ReplyKind::Command, None)
                .is_err()
        );
        assert!(outgoing.try_recv().is_err());
        for event in [
            MachineEvent::AdapterResponse {
                request_id: "one".to_owned(),
                accepted: true,
                payload: Some(serde_json::json!({})),
                detail: None,
                refusal: None,
            },
            MachineEvent::PluginHostResponse {
                busy: None,
                request_id: "one".to_owned(),
                accepted: true,
                started: true,
                payload: Some(serde_json::json!({})),
                detail: None,
            },
        ] {
            control.record_remote(&connection, event);
            assert!(matches!(
                reply.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ));
        }
        control.record_remote(&connection, command_reply("one"));
        assert!(matches!(reply.try_recv(), Ok(Reply::Command(Ok(())))));
        assert!(
            control
                .events("hawk")
                .iter()
                .all(|event| matches!(event, MachineEvent::CommandResult { .. }))
        );
    }

    #[test]
    fn disconnect_releases_only_its_machine_waiters() {
        let control = MachineControl::default();
        let (_hawk, _hawk_rx) = connect(&control, "hawk");
        let (falcon, _falcon_rx) = connect(&control, "falcon");
        let (mut hawk_reply, _hawk_guard) = control
            .begin_request("hawk", "one", refresh("one"), ReplyKind::Command, None)
            .unwrap();
        let (mut falcon_reply, _falcon_guard) = control
            .begin_request("falcon", "two", refresh("two"), ReplyKind::Command, None)
            .unwrap();
        control.disconnect("hawk");
        assert!(matches!(
            hawk_reply.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
        assert!(matches!(
            falcon_reply.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        control.record_remote(&falcon, command_reply("two"));
        assert!(matches!(
            falcon_reply.try_recv(),
            Ok(Reply::Command(Ok(())))
        ));
        assert!(control.live.read().pending.is_empty());
    }

    #[test]
    fn send_failure_and_request_id_exhaustion_leave_no_waiter() {
        let control = MachineControl::default();
        let (_connection, rx) = connect(&control, "hawk");
        drop(rx);
        assert!(
            control
                .begin_request("hawk", "one", refresh("one"), ReplyKind::Command, None)
                .is_err()
        );
        assert!(control.live.read().pending.is_empty());
        assert_ne!(
            control.request_id("adapter").unwrap(),
            control.request_id("adapter").unwrap()
        );
        control.next_request.store(u64::MAX, Ordering::Relaxed);
        assert!(control.request_id("adapter").is_err());
        assert_eq!(control.next_request.load(Ordering::Relaxed), u64::MAX);
    }

    #[test]
    fn pending_budgets_fail_before_enqueue_and_guards_release_every_entry() {
        let control = MachineControl::default();
        let ids = (0..MAX_PENDING)
            .map(|i| format!("request-{i}"))
            .collect::<Vec<_>>();
        let machines = (0..=MAX_PENDING / MAX_PENDING_PER_MACHINE)
            .map(|i| format!("machine-{i}"))
            .collect::<Vec<_>>();
        let mut outgoing = machines
            .iter()
            .map(|id| connect(&control, id).1)
            .collect::<Vec<_>>();
        let mut pending = Vec::new();
        for (index, id) in ids.iter().enumerate() {
            let machine = index / MAX_PENDING_PER_MACHINE;
            pending.push(
                control
                    .begin_request(
                        &machines[machine],
                        id,
                        refresh(id),
                        ReplyKind::Command,
                        None,
                    )
                    .unwrap(),
            );
            outgoing[machine].try_recv().unwrap();
            if index == MAX_PENDING_PER_MACHINE - 1 {
                assert!(
                    control
                        .begin_request(
                            &machines[0],
                            "excess",
                            refresh("excess"),
                            ReplyKind::Command,
                            None
                        )
                        .is_err()
                );
                assert!(outgoing[0].try_recv().is_err());
            }
        }
        assert!(
            control
                .begin_request(
                    machines.last().unwrap(),
                    "excess",
                    refresh("excess"),
                    ReplyKind::Command,
                    None
                )
                .is_err()
        );
        assert!(outgoing.last_mut().unwrap().try_recv().is_err());
        drop(pending);
        assert!(control.live.read().pending.is_empty());
    }

    #[test]
    fn plugin_binding_requires_one_exact_active_inventory_entry() {
        let control = MachineControl::default();
        let (connection, _rx) = connect(&control, "hawk");
        let expected = plugin_inventory("codex");
        let bind =
            || control.bind_plugin_host("hawk", &expected, PluginHostOperation::CollectUsage);
        assert!(!bind().unwrap_err().started);
        for field in 0..8 {
            let mut changed = expected.clone();
            match field {
                0 => changed.plugin_id = "other".to_owned(),
                1 => changed.plugin_version = "1.2.4".to_owned(),
                2 => changed.generation_digest = format!("sha256:{}", "ef".repeat(32)),
                3 => changed.contract_fingerprint = format!("sha256:{}", "ef".repeat(32)),
                4 => changed.auth_generation = Some(5),
                5 => changed.plugin_kind = cowboy_plugin_sdk::PluginKind::TelemetryBackend,
                6 => {
                    changed.installation_revision = Some(
                        format!("installation-{}", "a".repeat(64))
                            .try_into()
                            .unwrap(),
                    );
                }
                _ => changed.state = PluginInstallationState::Uninstalling,
            }
            observe(&control, &connection, vec![changed]);
            assert!(!bind().unwrap_err().started);
        }
        observe(
            &control,
            &connection,
            vec![expected.clone(), expected.clone()],
        );
        assert!(!bind().unwrap_err().started);
        observe(&control, &connection, vec![expected]);
        assert!(
            control
                .bind_plugin_host(
                    "hawk",
                    &plugin_inventory("codex"),
                    PluginHostOperation::CollectUsage
                )
                .is_ok()
        );
    }

    #[tokio::test]
    async fn binding_cannot_retarget_after_reconnect_or_observed_inventory_aba() {
        for reconnect in [false, true] {
            let control = MachineControl::default();
            let (connection, mut rx) = connect(&control, "hawk");
            let plugin = plugin_inventory("codex");
            observe(&control, &connection, vec![plugin.clone()]);
            let binding = control
                .bind_plugin_host("hawk", &plugin, PluginHostOperation::CollectUsage)
                .unwrap();
            if reconnect {
                let (replacement, replacement_rx) = connect(&control, "hawk");
                observe(&control, &replacement, vec![plugin]);
                rx = replacement_rx;
            } else {
                observe(&control, &connection, vec![]);
                observe(&control, &connection, vec![plugin]);
            }
            let error = control
                .invoke_plugin_host(binding, serde_json::json!({}))
                .await
                .unwrap_err();
            assert!(!error.started);
            assert!(rx.try_recv().is_err());
            assert!(control.live.read().pending.is_empty());
        }
    }

    #[tokio::test]
    async fn lease_observations_preserve_binding_but_a_lost_or_null_receipt_is_unknown() {
        for outcome in [0, 1, 2] {
            let control = MachineControl::default();
            let (connection, mut rx) = connect(&control, "hawk");
            let mut plugin = plugin_inventory("codex");
            observe(&control, &connection, vec![plugin.clone()]);
            let binding = control
                .bind_plugin_host("hawk", &plugin, PluginHostOperation::CollectUsage)
                .unwrap();
            plugin.active_session_leases = 10;
            observe(&control, &connection, vec![plugin]);
            let (result, ()) = tokio::join!(
                control.invoke_plugin_host(binding, serde_json::json!({})),
                async {
                    let MachineCommand::InvokePluginHost { request_id, .. } =
                        rx.recv().await.unwrap()
                    else {
                        panic!("wrong command");
                    };
                    if outcome == 0 {
                        control.disconnect("hawk");
                    } else {
                        control.record_remote(
                            &connection,
                            MachineEvent::PluginHostResponse {
                                busy: None,
                                request_id,
                                accepted: true,
                                started: true,
                                detail: None,
                                payload: (outcome == 1).then_some(serde_json::Value::Null),
                            },
                        );
                    }
                }
            );
            assert!(result.unwrap_err().started);
            assert!(control.live.read().pending.is_empty());
        }
    }

    #[tokio::test]
    async fn a_different_machine_cannot_complete_an_adapter_request() {
        let control = Arc::new(MachineControl::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let hawk = control.install("hawk".to_owned(), "hawk-epoch".to_owned(), false, 9, tx);
        let (other, _other_rx) = mpsc::unbounded_channel();
        let falcon = control.install(
            "falcon".to_owned(),
            "falcon-epoch".to_owned(),
            false,
            9,
            other,
        );
        let requester = Arc::clone(&control);
        let mut request = tokio::spawn(async move {
            requester
                .adapter_request("hawk", "zed", serde_json::json!({}))
                .await
        });
        let MachineCommand::AdapterRequest { request_id, .. } = rx.recv().await.unwrap() else {
            panic!("command");
        };
        let response = MachineEvent::AdapterResponse {
            request_id,
            accepted: true,
            payload: Some(serde_json::json!({"source":"fixture"})),
            detail: None,
            refusal: None,
        };
        control.record_remote(&falcon, response.clone());
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut request)
                .await
                .is_err()
        );
        control.record_remote(&hawk, response);
        request.await.unwrap().unwrap();
    }

    #[test]
    fn provider_refresh_credentials_never_enter_machine_event_history() {
        let control = MachineControl::default();
        let (tx, _rx) = mpsc::unbounded_channel();
        let connection = control.install("hawk".to_owned(), "epoch".to_owned(), false, 9, tx);
        control.record_remote(
            &connection,
            MachineEvent::ProviderAuthRefreshCandidate {
                native_identity: None,
                request_id: "refresh-1".to_owned(),
                provider_id: "grok".to_owned(),
                account_id: crate::provider_account::ProviderAccountId::default(),
                expected_generation: 3,
                provider_version: "1.1.8".to_owned(),
                generation_digest: format!("sha256:{}", "ab".repeat(32)),
                auth_contract_fingerprint: format!("sha256:{}", "cd".repeat(32)),
                portable_schema: "grok-auth-v1".to_owned(),
                auth_method: "xai-account".to_owned(),
                bundle: std::collections::BTreeMap::from([(
                    "auth_json".to_owned(),
                    "c2VjcmV0".to_owned(),
                )]),
            },
        );

        assert!(
            control
                .events("hawk")
                .iter()
                .all(|event| matches!(event, MachineEvent::PluginInventory { .. }))
        );
    }

    #[tokio::test]
    async fn plugin_host_payload_is_correlated_without_entering_event_history() {
        let control = Arc::new(MachineControl::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let connection = control.install("hawk".to_owned(), "epoch".to_owned(), false, 7, tx);
        let plugin = plugin_inventory("codex");
        control.record_remote(
            &connection,
            MachineEvent::PluginInventory {
                plugins: vec![plugin.clone()],
                observed_at_ms: 1,
            },
        );
        let requester = Arc::clone(&control);
        let request = tokio::spawn(async move {
            requester
                .plugin_host_request(
                    "hawk",
                    &plugin,
                    PluginHostOperation::CollectUsage,
                    serde_json::json!({ "provider": "openai" }),
                )
                .await
        });
        let MachineCommand::InvokePluginHost { request_id, .. } =
            rx.recv().await.expect("Plugin host command")
        else {
            panic!("wrong command");
        };
        control.record_remote(
            &connection,
            MachineEvent::PluginHostResponse {
                busy: None,
                request_id,
                accepted: true,
                started: true,
                payload: Some(serde_json::json!({ "account": { "email": "private" } })),
                detail: None,
            },
        );
        assert_eq!(
            request.await.expect("request task").expect("host response")["account"]["email"],
            "private"
        );
        assert!(
            control
                .events("hawk")
                .iter()
                .all(|event| matches!(event, MachineEvent::PluginInventory { .. }))
        );
    }

    #[tokio::test]
    async fn plugin_host_preflight_rejection_preserves_not_started() {
        let control = Arc::new(MachineControl::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let connection = control.install("hawk".to_owned(), "epoch".to_owned(), false, 7, tx);
        let plugin = plugin_inventory("codex");
        control.record_remote(
            &connection,
            MachineEvent::PluginInventory {
                plugins: vec![plugin.clone()],
                observed_at_ms: 1,
            },
        );
        let requester = Arc::clone(&control);
        let request = tokio::spawn(async move {
            requester
                .plugin_host_request(
                    "hawk",
                    &plugin,
                    PluginHostOperation::ResetUsage,
                    serde_json::json!({}),
                )
                .await
        });
        let MachineCommand::InvokePluginHost { request_id, .. } =
            rx.recv().await.expect("Plugin host command")
        else {
            panic!("wrong command");
        };
        control.record_remote(
            &connection,
            MachineEvent::PluginHostResponse {
                busy: None,
                request_id,
                accepted: false,
                started: false,
                payload: None,
                detail: Some("exact generation changed".to_owned()),
            },
        );
        let error = request
            .await
            .expect("request task")
            .expect_err("preflight rejection");
        assert!(!error.started);
        assert_eq!(error.detail, "exact generation changed");
        assert!(
            control
                .events("hawk")
                .iter()
                .all(|event| matches!(event, MachineEvent::PluginInventory { .. }))
        );
    }

    #[test]
    fn exact_host_inventory_is_independent_of_bounded_history() {
        let control = MachineControl::default();
        let (current_tx, _) = mpsc::unbounded_channel();
        let connection = control.install(
            "current".to_owned(),
            "current-epoch".to_owned(),
            false,
            7,
            current_tx,
        );
        control.record_remote(
            &connection,
            MachineEvent::PluginInventory {
                plugins: vec![plugin_inventory("codex")],
                observed_at_ms: 1,
            },
        );
        for index in 0..70 {
            control.record_remote(
                &connection,
                MachineEvent::CommandResult {
                    busy: None,
                    request_id: format!("unmatched-{index}"),
                    accepted: true,
                    detail: None,
                },
            );
        }
        let inventory = control.connected_plugin_inventory();
        assert_eq!(inventory.len(), 1);
        assert_eq!(inventory[0].machine_id, "current");
        assert_eq!(inventory[0].plugin.plugin_id, "codex");
    }

    #[test]
    fn explicit_disconnect_removes_the_active_command_channel() {
        let control = MachineControl::default();
        let (tx, _rx) = mpsc::unbounded_channel();
        control.install("macbook-air".to_owned(), "epoch".to_owned(), false, 3, tx);

        control.disconnect("macbook-air");

        assert!(
            control
                .send(
                    "macbook-air",
                    MachineCommand::RefreshInventory {
                        request_id: "refresh".to_owned(),
                    },
                )
                .is_err()
        );
    }

    #[tokio::test]
    async fn adapter_response_is_correlated_without_entering_another_machine() {
        let control = Arc::new(MachineControl::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let connection = control.install("mac".to_owned(), "epoch".to_owned(), false, 3, tx);
        let requester = Arc::clone(&control);
        let request = tokio::spawn(async move {
            requester
                .adapter_request("mac", "zed", serde_json::json!({ "type": "health" }))
                .await
        });
        let command = rx.recv().await.expect("command");
        let MachineCommand::AdapterRequest { request_id, .. } = command else {
            panic!("wrong command");
        };
        control.record_remote(
            &connection,
            MachineEvent::AdapterResponse {
                request_id,
                accepted: true,
                payload: Some(serde_json::json!({ "type": "health", "apiVersion": 1 })),
                detail: None,
                refusal: None,
            },
        );
        assert_eq!(
            request.await.expect("task").expect("response")["type"],
            "health"
        );
    }

    #[tokio::test]
    async fn command_response_is_correlated_without_polling_event_history() {
        let control = Arc::new(MachineControl::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let connection = control.install("mac".to_owned(), "epoch".to_owned(), false, 3, tx);
        let requester = Arc::clone(&control);
        let request = tokio::spawn(async move {
            requester
                .command_request_with_timeout(
                    "mac",
                    "refresh-1".to_owned(),
                    MachineCommand::RefreshInventory {
                        request_id: "refresh-1".to_owned(),
                    },
                    std::time::Duration::from_secs(1),
                )
                .await
        });

        assert_eq!(
            rx.recv().await.expect("command"),
            MachineCommand::RefreshInventory {
                request_id: "refresh-1".to_owned(),
            }
        );
        control.record_remote(
            &connection,
            MachineEvent::CommandResult {
                busy: None,
                request_id: "refresh-1".to_owned(),
                accepted: true,
                detail: None,
            },
        );

        request.await.expect("task").expect("response");
        assert!(control.live.read().pending.is_empty());
    }

    #[tokio::test]
    async fn command_timeout_removes_the_pending_correlation() {
        let control = MachineControl::default();
        let (tx, _rx) = mpsc::unbounded_channel();
        control.install("mac".to_owned(), "epoch".to_owned(), false, 3, tx);

        let error = control
            .command_request_with_timeout(
                "mac",
                "refresh-timeout".to_owned(),
                MachineCommand::RefreshInventory {
                    request_id: "refresh-timeout".to_owned(),
                },
                std::time::Duration::from_millis(1),
            )
            .await
            .expect_err("timeout");

        assert_eq!(error, "Machine command timed out");
        assert!(control.live.read().pending.is_empty());
    }

    #[tokio::test]
    async fn cancelled_command_wait_removes_the_pending_correlation() {
        let control = Arc::new(MachineControl::default());
        let (tx, mut rx) = mpsc::unbounded_channel();
        control.install("mac".to_owned(), "epoch".to_owned(), false, 3, tx);
        let requester = Arc::clone(&control);
        let request = tokio::spawn(async move {
            requester
                .command_request_with_timeout(
                    "mac",
                    "refresh-cancelled".to_owned(),
                    MachineCommand::RefreshInventory {
                        request_id: "refresh-cancelled".to_owned(),
                    },
                    std::time::Duration::from_mins(1),
                )
                .await
        });
        let _ = rx.recv().await.expect("command");

        request.abort();
        let _ = request.await;

        assert!(control.live.read().pending.is_empty());
    }

    #[test]
    fn colocated_state_belongs_to_the_current_machine_connection() {
        let control = MachineControl::default();
        let (first, _) = mpsc::unbounded_channel();
        let first = control.install("hawk".to_owned(), "old".to_owned(), true, 3, first);
        assert!(control.live.read().connections["hawk"].colocated);

        let (current, _) = mpsc::unbounded_channel();
        let current = control.install("hawk".to_owned(), "current".to_owned(), false, 3, current);
        control.remove_if_current(&first);
        assert!(!control.live.read().connections["hawk"].colocated);

        control.remove_if_current(&current);
        assert!(!control.live.read().connections.contains_key("hawk"));
    }

    #[test]
    fn provider_commands_fail_before_crossing_an_old_machine_protocol() {
        let control = MachineControl::default();
        let (tx, mut rx) = mpsc::unbounded_channel();
        control.install("old".to_owned(), "epoch".to_owned(), false, 2, tx);
        let error = control
            .send(
                "old",
                MachineCommand::BeginLogin {
                    request_id: "request".to_owned(),
                    account_id: crate::provider_account::ProviderAccountId::default(),
                    provider: "grok".to_owned(),
                    auth_method: Some("xai-account".to_owned()),
                },
            )
            .unwrap_err();
        assert!(error.contains("requires 3"));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn plugin_uninstall_and_compensation_require_machine_protocol_five() {
        let control = MachineControl::default();
        let (tx, mut rx) = mpsc::unbounded_channel();
        control.install("old".to_owned(), "epoch".to_owned(), false, 3, tx);
        let digest = format!("sha256:{}", "ab".repeat(32));
        for command in [
            MachineCommand::UninstallPlugin {
                request_id: "uninstall".to_owned(),
                plugin_id: "grok".to_owned(),
                generation_digest: digest.clone(),
            },
            MachineCommand::ReactivatePlugin {
                request_id: "reactivate".to_owned(),
                plugin_id: "grok".to_owned(),
                generation_digest: digest.clone(),
            },
        ] {
            let error = control.send("old", command).unwrap_err();
            assert!(error.contains("requires 5"));
        }
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn plugin_host_execution_requires_machine_protocol_seven() {
        let control = MachineControl::default();
        let (tx, mut rx) = mpsc::unbounded_channel();
        control.install("old".to_owned(), "epoch".to_owned(), false, 6, tx);
        let plugin = plugin_inventory("codex");
        let error = control
            .send(
                "old",
                MachineCommand::InvokePluginHost {
                    request_id: "usage".to_owned(),
                    plugin_id: plugin.plugin_id,
                    plugin_version: plugin.plugin_version,
                    generation_digest: plugin.generation_digest,
                    auth_generation: plugin.auth_generation,
                    operation: PluginHostOperation::CollectUsage,
                    payload: serde_json::json!({}),
                },
            )
            .unwrap_err();
        assert!(error.contains("requires 7"));
        assert!(rx.try_recv().is_err());
    }
}
