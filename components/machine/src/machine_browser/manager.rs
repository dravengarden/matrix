//! The instance manager: one browser per Provider account, admitted through
//! the Device launch ledger, run in its own unit, verified from outside,
//! attached through leased display streams, persisted through published
//! snapshots and fenced by durable control records. Every mutation names the
//! incarnation it expects; a stale command is a recorded no-op.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use tokio::time::Instant;

use super::host::{self, BOOTSTRAP_PROFILE};
use super::launcher::{Control, FailureKind, LauncherEvent, LauncherRefusal, ReadyReport};
use super::settings::Settings;
use super::snapshot::{self, StagingLedger, StagingReservation};
use super::state_file::{
    self, CompletedOperation, ControlRecord, InstanceRecord, OperationKind, PendingOperation,
};
use super::stream::{Stream, StreamEnd};
use super::unit::{self, Launch, Limits};
use super::verify::{self, Expectations, Verified};
use crate::launch_ledger::{Admission, FLOOR_BYTES, LEDGER, Ledger};
use crate::machine_plugins::{MachineBrowserRuntimePlan, MachinePluginStore};
use crate::machine_protocol::MachineEvent;
use crate::machine_protocol::machine_browser::{
    BrowserNetwork, Capability, Command, Event, Geometry, InstanceRef, LEASE_EXPIRY_MS,
    PolicyVariant, Purpose, Reason, State, StateEvent, Viewport,
};
use crate::provider_account::ProviderAccountId;

mod attachments;
mod capacity;
mod drain;
mod eviction;
mod generations;
mod launch;
mod lifecycle;
mod reconcile;
mod resources;
mod snapshots;
mod supervision;
use supervision::{Recheck, claim_scan};
mod termination;
#[cfg(test)]
pub(crate) mod tests;
mod units;

use capacity::{CapacityGuard, CapacityLedger};
use drain::StartGate;
use generations::GenerationPins;
use launch::{VersionOrder, admitted_limits, compare_versions, launch_arguments};
use lifecycle::{LifecycleWait, StopMode, complete_fenced};
use snapshots::CopyJob;
use termination::{Leftover, Retained, StopOutcome, Unconfirmed};
use units::{Systemd, UnitControl};

/// Longest an open waits for memory headroom; an owner is waiting.
const MEMORY_WAIT: Duration = Duration::from_secs(15);
const MEMORY_POLL: Duration = Duration::from_secs(1);
/// Unit activation and control-socket appearance.
const UNIT_START_TIMEOUT: Duration = Duration::from_secs(20);
/// Ordinary launcher commands.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
/// A navigation: the launcher lets its helper run 20 s, kills it, and
/// replies within its kill grace; waiting past that means every reply
/// reports a settled navigation. No reply by then is an uncertain
/// outcome the instance cannot be reused across.
#[cfg(not(test))]
const NAVIGATE_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(test)]
const NAVIGATE_TIMEOUT: Duration = Duration::from_millis(500);
/// A frozen or stop-time profile copy.
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(90);
/// How long the launcher waits for the browser to exit on `SIGTERM` before a
/// stop-time copy; it must fit the unit's stop timeout with the copy.
const GRACEFUL_WAIT: Duration = Duration::from_secs(8);
const FREEZE_TIMEOUT: Duration = Duration::from_secs(3);
/// How long before the runtime cap an instance is stopped gracefully, so
/// that the browser flushes and its profile is snapshotted; the cap itself
/// only kills. The launcher's graceful stop (`unit::STOP_TIMEOUT`) and the
/// unit's termination fit in it.
const DEADLINE_STOP_WINDOW: Duration = Duration::from_secs(30);
const SUPERVISOR_TICK: Duration = Duration::from_secs(1);
const SOCKET_SCAN_INTERVAL: Duration = Duration::from_secs(10);
/// How often the advertised capability is recomputed while connected.
const CAPABILITY_WATCH_INTERVAL: Duration = Duration::from_secs(30);
const MAX_RECEIPTS: usize = 256;

/// The Controller connection events travel on, with the endpoint streams
/// are opened against.
struct Uplink {
    protocol: u16,
    id: u64,
    events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    endpoint: reqwest::Url,
}

/// Dropping it detaches the connection it was created for (and no later one).
pub struct UplinkGuard {
    manager: Weak<BrowserManager>,
    id: u64,
}

impl Drop for UplinkGuard {
    fn drop(&mut self) {
        if let Some(manager) = self.manager.upgrade() {
            let mut uplink = manager.uplink.lock();
            if uplink.as_ref().is_some_and(|current| current.id == self.id) {
                *uplink = None;
            }
        }
    }
}

struct AccountSlot {
    /// Serializes lifecycle mutations and snapshots of one account.
    lifecycle: Arc<tokio::sync::Mutex<()>>,
    instance: parking_lot::Mutex<Option<Arc<Instance>>>,
    /// How the account's last instance stopped. Written where `instance` is
    /// cleared and read with it, both under the `instance` lock, so a query
    /// never finds the browser gone without the stop that ended it. Kept
    /// in memory only: a restarted Machine knows the bare fact again.
    last_stop: parking_lot::Mutex<Option<LastStop>>,
    /// Completion of the account's most recently dispatched ordered command;
    /// the next one starts only after it.
    order: parking_lot::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
}

/// The terminal outcome of an account's last instance, for the profile
/// revision it ran with (a reset or revocation since makes it moot).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LastStop {
    profile_revision: u64,
    reason: Reason,
    unsaved: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Starting,
    Detached,
    Attached,
    Stopping,
}

struct Attachment {
    id: String,
    lease_expires: Instant,
    stream: Option<Stream>,
}

struct Live {
    phase: Phase,
    geometry: Geometry,
    verified: Verified,
    attachment: Option<Attachment>,
    detached_since: Option<Instant>,
    last_snapshot: Option<(u64, i64)>,
    last_periodic: Instant,
    last_scan: Instant,
    /// Consecutive periodic socket scans the ptrace access check denied.
    scan_denied: u8,
    growth_retry: supervision::GrowthRetry,
    /// A navigation the launcher never answered may still land: the
    /// instance serves no further navigation and is on its way to a stop.
    /// Set under the navigation lock.
    navigation_unsettled: bool,
}

/// Everything an [`Instance`] is built from, at start or adoption.
struct InstanceParts {
    account_id: ProviderAccountId,
    instance_id: String,
    incarnation: u64,
    deadline_ms: i64,
    unit: String,
    runtime_dir: PathBuf,
    cgroup_dir: PathBuf,
    invocation_id: String,
    scale: u8,
    profile_revision: u64,
    plan: Arc<MachineBrowserRuntimePlan>,
    settings: Settings,
    report: ReadyReport,
    control: Control,
    phase: Phase,
    geometry: Geometry,
    last_snapshot: Option<(u64, i64)>,
    capacity: Option<CapacityGuard>,
    policy_variant: Option<PolicyVariant>,
    network: Option<BrowserNetwork>,
}

/// One running (or starting) browser instance.
pub struct Instance {
    account_id: ProviderAccountId,
    instance_id: String,
    incarnation: u64,
    /// When this Machine started (or adopted) the instance.
    started: Instant,
    /// The hard runtime cap (`browser.max_runtime` from the start).
    deadline: Instant,
    deadline_ms: i64,
    unit: String,
    runtime_dir: PathBuf,
    cgroup_dir: PathBuf,
    invocation_id: String,
    scale: u8,
    profile_revision: u64,
    plan: Arc<MachineBrowserRuntimePlan>,
    settings: Settings,
    report: ReadyReport,
    policy_variant: Option<PolicyVariant>,
    /// The network policy the unit enforces (R3-15).
    network: Option<BrowserNetwork>,
    control: tokio::sync::Mutex<Control>,
    /// Serializes navigations (liveness check, verification, launcher
    /// command) of one instance.
    navigation: tokio::sync::Mutex<()>,
    live: parking_lot::Mutex<Live>,
    /// The running snapshot copy, if any.
    copy: parking_lot::Mutex<Option<CopyJob>>,
    /// Navigations refusing new copies; changed under the `copy` lock.
    copy_holds: std::sync::atomic::AtomicUsize,
    /// A staging generation a copier of this unit may still be writing; it is
    /// removed and its budget released only once the unit's exit is
    /// confirmed.
    abandoned: parking_lot::Mutex<Option<(u64, StagingReservation)>>,
    /// The Machine-wide instance slot, released on confirmed exit.
    capacity: parking_lot::Mutex<Option<CapacityGuard>>,
    /// Nonblocking commit-vs-latch arbitration state (always locked before
    /// `latch`, never held across disk I/O): serializes whether a snapshot
    /// commit or a confinement latch linearized first without blocking Tokio.
    commit_state: parking_lot::Mutex<CommitArbitration>,
    /// Latched once a stop must be forced (repeatedly unverified
    /// confinement): every competing stop honours it, supervision enforces
    /// it, and no snapshot is published once it is set.
    latch: parking_lot::Mutex<Option<Reason>>,
    /// The terminal outcome of the stop that ended this instance: reason
    /// and whether unsaved state was lost, reported to every later caller.
    outcome: parking_lot::Mutex<Option<(Reason, bool)>>,
}

#[derive(Default)]
struct CommitArbitration {
    committing: bool,
    deferred_latch: Option<Reason>,
}

pub(super) struct PublishCommitGuard(Arc<Instance>);

impl Drop for PublishCommitGuard {
    fn drop(&mut self) {
        let mut commit = self.0.commit_state.lock();
        commit.committing = false;
        if let Some(reason) = commit.deferred_latch.take() {
            self.0.latch.lock().get_or_insert(reason);
        }
    }
}

impl Instance {
    fn new(parts: InstanceParts) -> Self {
        Self {
            account_id: parts.account_id,
            instance_id: parts.instance_id,
            incarnation: parts.incarnation,
            started: Instant::now(),
            deadline: Instant::now()
                + Duration::from_millis(
                    u64::try_from(parts.deadline_ms.saturating_sub(unix_ms())).unwrap_or(0),
                ),
            deadline_ms: parts.deadline_ms,
            unit: parts.unit,
            runtime_dir: parts.runtime_dir,
            cgroup_dir: parts.cgroup_dir,
            invocation_id: parts.invocation_id,
            scale: parts.scale,
            profile_revision: parts.profile_revision,
            plan: parts.plan,
            settings: parts.settings,
            report: parts.report,
            network: parts.network,
            policy_variant: parts.policy_variant,
            control: tokio::sync::Mutex::new(parts.control),
            navigation: tokio::sync::Mutex::new(()),
            live: parking_lot::Mutex::new(Live {
                phase: parts.phase,
                geometry: parts.geometry,
                verified: Verified::unpinned(),
                attachment: None,
                detached_since: Some(Instant::now()),
                last_snapshot: parts.last_snapshot,
                last_periodic: Instant::now(),
                last_scan: Instant::now(),
                scan_denied: 0,
                growth_retry: supervision::GrowthRetry::default(),
                navigation_unsettled: false,
            }),
            copy: parking_lot::Mutex::new(None),
            copy_holds: std::sync::atomic::AtomicUsize::new(0),
            abandoned: parking_lot::Mutex::new(None),
            capacity: parking_lot::Mutex::new(parts.capacity),
            commit_state: parking_lot::Mutex::new(CommitArbitration::default()),
            latch: parking_lot::Mutex::new(None),
            outcome: parking_lot::Mutex::new(None),
        }
    }

    pub(super) fn begin_publish_commit(self: &Arc<Self>) -> Option<PublishCommitGuard> {
        let mut commit = self.commit_state.lock();
        if commit.committing || commit.deferred_latch.is_some() || self.latch.lock().is_some() {
            return None;
        }
        commit.committing = true;
        Some(PublishCommitGuard(Arc::clone(self)))
    }

    pub(super) fn record_latch(&self, reason: Reason) {
        let mut commit = self.commit_state.lock();
        if commit.committing {
            commit.deferred_latch.get_or_insert(reason);
        } else {
            self.latch.lock().get_or_insert(reason);
        }
    }

    pub(super) fn latched_reason(&self) -> Option<Reason> {
        let commit = self.commit_state.lock();
        self.latch.lock().or(commit.deferred_latch)
    }

    /// Record the stop's terminal outcome, with a latched forced reason
    /// taking precedence; returns the reason to report.
    fn finalize_outcome(&self, reason: Reason, unsaved: bool) -> Reason {
        let reason = self.latched_reason().unwrap_or(reason);
        *self.outcome.lock() = Some((reason, unsaved));
        reason
    }

    fn reference(&self) -> InstanceRef {
        InstanceRef {
            account_id: self.account_id.clone(),
            instance_id: self.instance_id.clone(),
            incarnation: self.incarnation,
        }
    }

    fn deadline(&self) -> Instant {
        self.deadline
    }

    /// When supervision stops the instance gracefully ahead of the cap.
    fn graceful_deadline(&self) -> Instant {
        self.deadline
            .checked_sub(DEADLINE_STOP_WINDOW)
            .unwrap_or(self.deadline)
    }

    /// When the Machine stops this instance if nothing changes, as the
    /// owner is shown it: the end of the detached grace while nobody views
    /// it, and never later than the graceful stop ahead of the runtime cap.
    fn stops_at_ms(&self, live: &Live) -> i64 {
        let millis = |duration: Duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
        let cap = self
            .deadline_ms
            .saturating_sub(millis(DEADLINE_STOP_WINDOW));
        match (live.phase, live.detached_since) {
            (Phase::Detached, Some(since)) => {
                let grace = (since + self.settings.hibernate_after)
                    .saturating_duration_since(Instant::now());
                cap.min(unix_ms().saturating_add(millis(grace)))
            }
            _ => cap,
        }
    }

    /// The durable record written once an instance is verified.
    fn record(&self, boot_id: &str) -> InstanceRecord {
        InstanceRecord {
            schema_version: 1,
            instance_id: self.instance_id.clone(),
            account_id: self.account_id.as_str().to_owned(),
            purpose: Purpose::Tab,
            plugin_id: self.plan.plugin_id.clone(),
            plugin_version: self.plan.plugin_version.clone(),
            generation_digest: self.plan.generation_digest.clone(),
            unit: self.unit.clone(),
            invocation_id: self.invocation_id.clone(),
            boot_id: boot_id.to_owned(),
            incarnation: self.incarnation,
            deadline_ms: self.deadline_ms,
            profile_revision: self.profile_revision,
            started_at_ms: unix_ms(),
            runtime_dir: self.runtime_dir.clone(),
            cgroup_dir: self.cgroup_dir.clone(),
            geometry: self.live.lock().geometry,
            scale: self.scale,
            ready: self.report.clone(),
            network: self.network,
            policy_variant: self.policy_variant,
        }
    }

    fn state(&self, request_id: Option<String>) -> StateEvent {
        let live = self.live.lock();
        let deadline_ms = self.stops_at_ms(&live);
        StateEvent {
            policy_variant: self.policy_variant,
            request_id,
            instance: self.reference(),
            state: match live.phase {
                Phase::Starting => State::Starting,
                Phase::Detached => State::Detached,
                Phase::Attached => State::Attached,
                Phase::Stopping => State::Stopping,
            },
            reason: None,
            geometry: Some(live.geometry),
            scale: Some(self.scale),
            deadline_ms: Some(deadline_ms),
            attachment_id: live
                .attachment
                .as_ref()
                .map(|attachment| attachment.id.clone()),
            snapshot_generation: live.last_snapshot.map(|(generation, _)| generation),
            snapshot_at_ms: live.last_snapshot.map(|(_, at)| at),
            profile_revision: Some(self.profile_revision),
            network: self.network,
            unsaved_state_lost: false,
            observed_at_ms: unix_ms(),
        }
    }
}

pub struct BrowserManager {
    state_dir: PathBuf,
    providers: Arc<MachinePluginStore>,
    device_config: Option<crate::config::Handle>,
    uid: u32,
    gid: u32,
    boot_id: String,
    uplink: parking_lot::Mutex<Option<Uplink>>,
    next_uplink: std::sync::atomic::AtomicU64,
    accounts: parking_lot::Mutex<HashMap<String, Arc<AccountSlot>>>,
    staging: Arc<StagingLedger>,
    /// Abandoned staging generations whose scoped removal failed; their
    /// budget stays reserved until a retry removes them.
    leftover_staging: parking_lot::Mutex<Vec<Leftover>>,
    /// Machine-wide instance slots, reserved before any asynchronous start.
    capacity: Arc<CapacityLedger>,
    /// Unit invocations whose exit could not be confirmed, by retention
    /// ticket (one unit name may stand for more than one invocation). Their
    /// accounts' reset and revocation fences stay raised until a retry
    /// confirms exit.
    unconfirmed: parking_lot::Mutex<HashMap<u64, Unconfirmed>>,
    next_retention: std::sync::atomic::AtomicU64,
    /// Raised while the restart inventory has not accounted for every live
    /// unit invocation: any unit may still run for any account, so every
    /// account's fences and opens are held.
    inventory_pending: std::sync::atomic::AtomicBool,
    /// Only a confirmed absence at startup exempts workers from waiting
    /// for inventory. The capability cache starts false even on browser hosts.
    no_browser_at_start: std::sync::atomic::AtomicBool,
    /// Whether the last capability observation (the hello and every
    /// capability watch tick) found a usable Machine browser runtime. The
    /// host resource report reads only this, never the Plugin store.
    runtime_installed: std::sync::atomic::AtomicBool,
    /// systemd, or a synthetic unit inventory in tests.
    units: Arc<dyn UnitControl>,
    /// Unit starts against Plugin-uninstall drains: opens are refused while
    /// a drain holds it, and a drain waits for admitted starts to settle.
    starts: Arc<StartGate>,
    /// Runtime generations pinned by opens that have not registered their
    /// instance yet; generation retirement runs under its lock.
    pins: Arc<GenerationPins>,
    /// Host paths every instance must hide behind a read-only mask.
    masks: Vec<PathBuf>,
    /// The network policy every unit runs with, whatever an open requests
    /// (`browser.ipv4_only`, read once at start: a restart setting).
    enforced_network: Option<BrowserNetwork>,
    per_unit: bool,
    receipts: parking_lot::Mutex<VecDeque<(String, StateEvent)>>,
    /// The capability the latest Machine hello carried; the next uplink's
    /// watcher compares its first sample against it.
    hello_capability: parking_lot::Mutex<Option<Option<Capability>>>,
    headroom: fn() -> Option<u64>,
    /// The Device launch ledger every instance's admitted memory budget is
    /// held in until its unit's exit is confirmed.
    ledger: &'static Ledger,
    this: Weak<BrowserManager>,
    /// Tests drive navigation against a fake launcher whose processes no
    /// confinement verification could pass.
    #[cfg(test)]
    trust_confinement: std::sync::atomic::AtomicBool,
}

/// Whether a unit with this network policy runs IPv4-only, under the
/// IPv4-only sealed profile.
fn ipv4_only(network: Option<BrowserNetwork>) -> bool {
    network == Some(BrowserNetwork::Ipv4OnlyV1)
}

/// The enforce-mode labels of a unit with this network policy: its
/// launcher's bootstrap profile and the sealed profile of its children.
fn confinement_labels(network: Option<BrowserNetwork>) -> (String, String) {
    (
        host::enforce_label(BOOTSTRAP_PROFILE),
        host::enforce_label(host::sealed_profile(ipv4_only(network))),
    )
}

impl BrowserManager {
    /// `headroom` reports the Device's current memory headroom for launch
    /// admission (the Machine passes its host-resource observer).
    ///
    /// # Errors
    /// Returns when the kernel boot identity is unreadable.
    pub fn new(
        state_dir: &Path,
        providers: Arc<MachinePluginStore>,
        device_config: Option<crate::config::Handle>,
        headroom: fn() -> Option<u64>,
    ) -> Result<Arc<Self>> {
        Self::build(
            state_dir,
            providers,
            device_config,
            headroom,
            &LEDGER,
            Arc::new(Systemd),
        )
    }

    fn build(
        state_dir: &Path,
        providers: Arc<MachinePluginStore>,
        device_config: Option<crate::config::Handle>,
        headroom: fn() -> Option<u64>,
        ledger: &'static Ledger,
        units: Arc<dyn UnitControl>,
    ) -> Result<Arc<Self>> {
        let boot_id = crate::boot_identity::current()?
            .context("kernel boot identity unavailable")?
            .to_string();
        let uid = rustix::process::getuid().as_raw();
        let settings = Settings::from_config(device_config.as_ref());
        let enforced_network = settings.ipv4_only.then_some(BrowserNetwork::Ipv4OnlyV1);
        let manager = Arc::new_cyclic(|this| Self {
            state_dir: state_dir.to_path_buf(),
            providers,
            device_config,
            uid,
            gid: rustix::process::getgid().as_raw(),
            boot_id,
            uplink: parking_lot::Mutex::new(None),
            next_uplink: std::sync::atomic::AtomicU64::new(1),
            accounts: parking_lot::Mutex::new(HashMap::new()),
            staging: Arc::new(StagingLedger::default()),
            leftover_staging: parking_lot::Mutex::new(Vec::new()),
            capacity: Arc::new(CapacityLedger::default()),
            unconfirmed: parking_lot::Mutex::new(HashMap::new()),
            next_retention: std::sync::atomic::AtomicU64::new(1),
            inventory_pending: std::sync::atomic::AtomicBool::new(false),
            no_browser_at_start: std::sync::atomic::AtomicBool::new(false),
            runtime_installed: std::sync::atomic::AtomicBool::new(false),
            units,
            starts: Arc::new(StartGate::default()),
            pins: Arc::default(),
            masks: sensitive_paths(state_dir, uid),
            enforced_network,
            per_unit: settings.ipv4_per_unit && enforced_network.is_none(),
            receipts: parking_lot::Mutex::new(VecDeque::new()),
            hello_capability: parking_lot::Mutex::new(None),
            headroom,
            ledger,
            this: this.clone(),
            #[cfg(test)]
            trust_confinement: std::sync::atomic::AtomicBool::new(false),
        });
        manager.register_drain();
        Ok(manager)
    }

    /// Verification expectations for `instance` against `main_pid`.
    fn expectations<'a>(
        &'a self,
        instance: &'a Instance,
        main_pid: u32,
        bootstrap: &'a str,
        sealed: &'a str,
    ) -> Expectations<'a> {
        Expectations {
            uid: self.uid,
            gid: self.gid,
            runtime_root: &instance.plan.runtime_root,
            runtime_dir: &instance.runtime_dir,
            cgroup_dir: &instance.cgroup_dir,
            main_pid,
            profile_bytes: instance.settings.profile_max_bytes,
            instance_bytes: instance.settings.instance_max_bytes,
            policy_directory: &instance.plan.contract.runtime.policy.directory,
            policy_file: &instance.plan.contract.runtime.policy.file,
            masks: &self.masks,
            bootstrap_label: Some(bootstrap),
            sealed_label: Some(sealed),
        }
    }

    /// Bind the Controller connection whose events and stream endpoint this
    /// manager uses from now on; running instances report their state to it
    /// at once.
    pub(crate) fn attach(
        self: &Arc<Self>,
        events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
        endpoint: reqwest::Url,
        protocol: u16,
    ) -> UplinkGuard {
        let report_network =
            self.per_unit && protocol >= crate::machine_protocol::BROWSER_PER_UNIT_PROTOCOL_VERSION;
        // Never send new fields before Welcome. Use the hello sample as
        // the watcher's baseline, including when no Plugin was installed.
        if report_network && let Some(Some(capability)) = self.hello_capability.lock().as_ref() {
            let _ = events.send(MachineEvent::Browser {
                browser: Event::Capability(capability.clone()),
            });
        }
        let id = self
            .next_uplink
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if protocol < crate::machine_protocol::MACHINE_BROWSER_PROTOCOL_VERSION {
            // Supervisors outlive the Controller connection. Retire the old
            // uplink without installing an event sink for a pre-browser peer.
            *self.uplink.lock() = None;
            return UplinkGuard {
                manager: Arc::downgrade(self),
                id,
            };
        }
        *self.uplink.lock() = Some(Uplink {
            protocol,
            id,
            events: events.clone(),
            endpoint,
        });
        for instance in self.running() {
            self.send_state(instance.state(None));
        }
        if !self.per_unit || report_network {
            self.watch_capability(id, events);
        }
        UplinkGuard {
            manager: Arc::downgrade(self),
            id,
        }
    }

    /// Re-announce the browser capability whenever it changes while this
    /// uplink is current: a Plugin installed, upgraded or removed, or the host
    /// policy appearing or disappearing, must not wait for a reconnect.
    fn watch_capability(
        self: &Arc<Self>,
        uplink: u64,
        events: tokio::sync::mpsc::UnboundedSender<MachineEvent>,
    ) {
        // Seeded with what the hello carried, so a host change between the
        // hello and the first sample is published, not adopted silently.
        let hello = self.hello_capability.lock().take();
        let manager = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut announced: Option<Option<Capability>> = hello;
            let mut tick = tokio::time::interval(CAPABILITY_WATCH_INTERVAL);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let Some(manager) = manager.upgrade() else {
                    return;
                };
                if !manager
                    .uplink
                    .lock()
                    .as_ref()
                    .is_some_and(|current| current.id == uplink)
                {
                    return;
                }
                let current = manager.capability_async().await;
                // Without a recorded hello the first sample is the baseline.
                let changed = announced
                    .as_ref()
                    .is_some_and(|previous| *previous != current);
                if announced.is_none() {
                    announced = Some(current);
                    continue;
                }
                if changed {
                    let event = match &current {
                        Some(capability) => Event::Capability(capability.clone()),
                        None => Event::CapabilityLost,
                    };
                    if events
                        .send(MachineEvent::Browser { browser: event })
                        .is_err()
                    {
                        return;
                    }
                    announced = Some(current);
                }
            }
        });
    }

    /// The capability for a Machine hello, recorded so the next uplink's
    /// capability watcher publishes any change since.
    #[must_use]
    pub fn hello_capability(&self) -> Option<Capability> {
        // The capability watcher compares the runtime right after connecting.
        let capability =
            self.planned_capability(self.providers.hello_view().machine_browser_runtime());
        *self.hello_capability.lock() = Some(capability.clone());
        if self.per_unit { None } else { capability }
    }

    /// Offload [`Self::hello_capability`] to Tokio's blocking pool.
    #[must_use]
    pub async fn hello_capability_async(self: &Arc<Self>) -> Option<Capability> {
        let manager = Arc::clone(self);
        tokio::task::spawn_blocking(move || manager.hello_capability())
            .await
            .unwrap_or(None)
    }

    /// Offload [`Self::capability`] to Tokio's blocking pool so the periodic
    /// capability watcher never stalls Tokio async worker threads.
    #[must_use]
    pub async fn capability_async(self: &Arc<Self>) -> Option<Capability> {
        let manager = Arc::clone(self);
        tokio::task::spawn_blocking(move || manager.capability())
            .await
            .unwrap_or(None)
    }

    /// Whether this Machine can run browsers, and with which Plugin
    /// generation. `None` when no Machine browser Plugin is installed.
    #[must_use]
    pub fn capability(&self) -> Option<Capability> {
        self.planned_capability(self.providers.machine_browser_runtime())
    }

    fn planned_capability(
        &self,
        plan: anyhow::Result<Option<MachineBrowserRuntimePlan>>,
    ) -> Option<Capability> {
        let plan = match plan {
            Ok(plan) => plan,
            Err(error) => {
                tracing::warn!(%error, "Machine browser runtime is not usable");
                None
            }
        };
        self.runtime_installed
            .store(plan.is_some(), std::sync::atomic::Ordering::Relaxed);
        Some(self.runtime_capability(plan?, Path::new("/")))
    }

    fn runtime_capability(&self, plan: MachineBrowserRuntimePlan, root: &Path) -> Capability {
        let settings = self.settings();
        let (available, reason) = match host::check_in(
            root,
            &plan.contract.host_requirements,
            ipv4_only(self.enforced_network),
        ) {
            Ok(()) => (true, None),
            Err(unmet) => {
                tracing::info!(detail = %unmet.0, "Machine browser host requirements unmet");
                (false, Some(Reason::HostRequirements))
            }
        };
        Capability {
            guarded_policy: Some(
                available && launch::policy_path(&plan, PolicyVariant::Guarded).is_ok(),
            ),
            plugin_id: plan.plugin_id,
            plugin_version: plan.plugin_version,
            generation_digest: plan.generation_digest,
            available,
            reason,
            max_instances: settings.max_instances,
            supports_ipv4_only: self.per_unit.then(|| {
                available && host::check_in(root, &plan.contract.host_requirements, true).is_ok()
            }),
            // Only an available browser runtime may vouch for the policy: a
            // Controller admits IPv4-only shares on the reported network
            // alone, so a host that cannot open one reports none.
            network: self.enforced_network.filter(|_| available),
        }
    }

    /// Run one Controller command in the background. Lifecycle commands
    /// (open, hibernate, reset, revoke, query) of one account run strictly
    /// in arrival order, so an open and a revocation the Controller sent in
    /// that order are applied in that order; leases, attachments and other
    /// per-instance commands never wait behind a slow lifecycle step.
    pub fn dispatch(self: &Arc<Self>, request_id: String, command: Command, protocol: u16) {
        // A legacy Controller cannot distinguish shares from ordinary
        // opens on this Device. Allow only observation and cleanup.
        if self.per_unit
            && protocol < crate::machine_protocol::BROWSER_PER_UNIT_PROTOCOL_VERSION
            && !matches!(
                command,
                Command::Query { .. }
                    | Command::Hibernate { .. }
                    | Command::Detach { .. }
                    | Command::Reset { .. }
                    | Command::Revoke { .. }
            )
        {
            self.send_result(
                request_id,
                false,
                Some("browser requires per-unit policy support".into()),
            );
            return;
        }
        let ordered = match &command {
            Command::Open { account_id, .. }
            | Command::Reset { account_id, .. }
            | Command::Revoke { account_id, .. }
            | Command::Query { account_id } => Some(account_id.clone()),
            Command::Hibernate { instance } => Some(instance.account_id.clone()),
            _ => None,
        };
        let turn = ordered.map(|account| {
            let (done, next) = tokio::sync::oneshot::channel::<()>();
            let previous = self.slot(&account).order.lock().replace(next);
            (previous, done)
        });
        let manager = Arc::clone(self);
        tokio::spawn(async move {
            let _done = match turn {
                Some((previous, done)) => {
                    if let Some(previous) = previous {
                        // Resolves when the previous command's sender drops.
                        let _ = previous.await;
                    }
                    Some(done)
                }
                None => None,
            };
            manager.handle(request_id, command).await;
        });
    }

    /// Dispatch one Controller command. Replays answer with their original
    /// receipt; everything else answers with a state observation or a
    /// command result.
    pub async fn handle(self: &Arc<Self>, request_id: String, command: Command) {
        if let Err(error) = command.validate() {
            self.send_result(
                request_id,
                false,
                Some(format!("malformed browser command: {error}")),
            );
            return;
        }
        if let Some(receipt) = self.receipt(&request_id) {
            self.send_state(receipt);
            return;
        }
        let fenced = matches!(command, Command::Reset { .. } | Command::Revoke { .. });
        let outcome = match command {
            Command::Open {
                policy_variant,
                account_id,
                instance_id,
                purpose,
                viewport,
                network,
            } => Some(
                self.open(
                    &request_id,
                    account_id,
                    instance_id,
                    purpose,
                    viewport,
                    (network, policy_variant.unwrap_or(PolicyVariant::Default)),
                )
                .await,
            ),
            Command::Attach {
                instance,
                attachment_id,
                stream_token,
                viewport,
            } => Some(
                self.attach_viewer(&request_id, instance, attachment_id, stream_token, viewport)
                    .await,
            ),
            Command::Lease {
                instance,
                attachment_id,
                expires_at_ms,
            } => self.lease(&request_id, &instance, &attachment_id, expires_at_ms),
            Command::Detach {
                instance,
                attachment_id,
            } => Some(self.detach(&request_id, &instance, &attachment_id)),
            Command::Resize {
                instance,
                attachment_id,
                width,
                height,
            } => Some(
                self.resize(&request_id, &instance, &attachment_id, width, height)
                    .await,
            ),
            Command::Navigate {
                instance,
                url,
                attachment_id,
            } => {
                match self
                    .navigate(&request_id, &instance, &url, attachment_id.as_deref())
                    .await
                {
                    Ok(event) => Some(event),
                    Err(detail) => {
                        self.send_result(request_id, false, Some(detail));
                        return;
                    }
                }
            }
            Command::Snapshot { instance } => Some(self.snapshot_now(&request_id, &instance).await),
            Command::Hibernate { instance } => Some(self.hibernate(&request_id, &instance).await),
            Command::Reset {
                account_id,
                expected_profile_revision,
            } => Some(
                self.reset_or_revoke(
                    &request_id,
                    account_id,
                    OperationKind::Reset,
                    &request_id.clone(),
                    Some(expected_profile_revision),
                )
                .await,
            ),
            Command::Revoke {
                account_id,
                operation_id,
            } => Some(
                self.reset_or_revoke(
                    &request_id,
                    account_id,
                    OperationKind::Revoke,
                    &operation_id,
                    None,
                )
                .await,
            ),
            Command::Query { account_id } => Some(self.query(&request_id, &account_id)),
        };
        if let Some(event) = outcome {
            // A reset or revocation that failed (its fence, if raised, is
            // retained) or found another operation in progress is not a
            // result: a replay of the same request id runs it again against
            // the durable operation state instead of replaying the refusal.
            if !(fenced && unsettled(&event)) {
                self.record_receipt(&request_id, &event);
            }
            self.send_state(event);
        }
    }

    /// Reconcile persisted instance records and live units at Machine start:
    /// clear records of another boot, stop retired sign-in records and
    /// unrecorded units, adopt `Tab` instances whose unit survived and
    /// re-verifies,
    /// resume fenced operations and remove abandoned staging.
    pub async fn reconcile_at_start(self: &Arc<Self>) {
        if let Err(error) = self.reconcile_units().await {
            tracing::warn!(%error, "browser unit reconciliation incomplete");
            let providers = Arc::clone(&self.providers);
            let absent = tokio::task::spawn_blocking(move || {
                matches!(providers.machine_browser_runtime(), Ok(None))
            })
            .await
            .unwrap_or(false);
            self.no_browser_at_start
                .store(absent, std::sync::atomic::Ordering::SeqCst);
        }
        if let Err(error) = self.reconcile_accounts().await {
            tracing::warn!(%error, "browser account reconciliation incomplete");
        }
    }

    /// Whether a unit started with `network` may serve on this Device: any
    /// unit when the Device enforces no policy, else only one started with
    /// the enforced policy.
    fn complies(&self, network: Option<BrowserNetwork>) -> bool {
        self.enforced_network
            .is_none_or(|enforced| network == Some(enforced))
    }

    fn settings(&self) -> Settings {
        Settings::from_config(self.device_config.as_ref())
    }

    fn slot(&self, account_id: &ProviderAccountId) -> Arc<AccountSlot> {
        Arc::clone(
            self.accounts
                .lock()
                .entry(account_id.as_str().to_owned())
                .or_insert_with(|| {
                    Arc::new(AccountSlot {
                        lifecycle: Arc::new(tokio::sync::Mutex::new(())),
                        instance: parking_lot::Mutex::new(None),
                        last_stop: parking_lot::Mutex::new(None),
                        order: parking_lot::Mutex::new(None),
                    })
                }),
        )
    }

    fn running(&self) -> Vec<Arc<Instance>> {
        self.accounts
            .lock()
            .values()
            .filter_map(|slot| slot.instance.lock().clone())
            .collect()
    }

    /// The running instance `reference` names, or the hibernated or
    /// superseded observation to answer with. An incarnation retained until
    /// its exit is confirmed answers as `stopping`, never as absent.
    fn current(&self, reference: &InstanceRef) -> Result<Arc<Instance>, Box<StateEvent>> {
        let slot = self.slot(&reference.account_id);
        let instance = slot.instance.lock().clone();
        match instance {
            Some(instance)
                if instance.instance_id == reference.instance_id
                    && instance.incarnation == reference.incarnation =>
            {
                Ok(instance)
            }
            Some(instance) => Err(Box::new(
                instance.state(None).with_reason(Reason::Superseded),
            )),
            None => Err(Box::new(
                self.unresolved_state(&reference.account_id)
                    .filter(|unresolved| unresolved.instance == *reference)
                    .unwrap_or_else(|| {
                        hibernated_event(
                            "",
                            &reference.account_id,
                            &reference.instance_id,
                            Reason::Superseded,
                            None,
                        )
                    }),
            )),
        }
    }

    /// `provider-auth/accounts/<key>`: a named account's directory or a
    /// legacy default card's browser-only directory. Only the directory is
    /// prepared, never a Provider credential scope (`providers/`), so a card
    /// key never appears as a credential account, and the legacy default's
    /// native credentials under `provider-auth/` are never touched.
    fn account_dir(&self, account_id: &ProviderAccountId) -> Result<PathBuf> {
        ensure!(
            !account_id.is_default(),
            "browser requires a browser account key"
        );
        let root = self.providers.accounts_root();
        let dir = root.join(account_id.as_str());
        for directory in [&root, &dir] {
            crate::provider_account::prepare_private_directory(directory)?;
        }
        Ok(dir)
    }

    fn send_state(&self, mut event: StateEvent) {
        if let Some(uplink) = self.uplink.lock().as_ref() {
            if !self.per_unit
                || uplink.protocol < crate::machine_protocol::BROWSER_PER_UNIT_PROTOCOL_VERSION
            {
                event.network = None;
            }
            if uplink.protocol < crate::machine_protocol::machine_browser::POLICY_VARIANT_PROTOCOL {
                event.policy_variant = None;
            }
            let _ = uplink.events.send(MachineEvent::Browser {
                browser: Event::State(event),
            });
        }
    }

    fn send_result(&self, request_id: String, accepted: bool, detail: Option<String>) {
        if let Some(uplink) = self.uplink.lock().as_ref() {
            let _ = uplink.events.send(MachineEvent::CommandResult {
                busy: None,
                request_id,
                accepted,
                detail,
            });
        }
    }

    fn receipt(&self, request_id: &str) -> Option<StateEvent> {
        self.receipts
            .lock()
            .iter()
            .find(|(id, _)| id == request_id)
            .map(|(_, event)| event.clone())
    }

    fn record_receipt(&self, request_id: &str, event: &StateEvent) {
        let mut receipts = self.receipts.lock();
        receipts.push_back((request_id.to_owned(), event.clone()));
        while receipts.len() > MAX_RECEIPTS {
            receipts.pop_front();
        }
    }
}

/// Whether a reset or revocation answer leaves its operation unsettled.
fn unsettled(event: &StateEvent) -> bool {
    matches!(event.reason, Some(Reason::Failed | Reason::Busy))
}

struct Failure {
    reason: Reason,
    detail: String,
}

impl Failure {
    fn internal(error: anyhow::Error) -> Self {
        Self {
            reason: Reason::Failed,
            detail: format!("{error:#}"),
        }
    }

    fn launcher(error: anyhow::Error) -> Self {
        match error.downcast_ref::<LauncherRefusal>() {
            Some(refusal) => Self {
                reason: match refusal.kind {
                    Some(FailureKind::Sandbox) => Reason::SandboxUnavailable,
                    Some(FailureKind::Host) => Reason::HostRequirements,
                    Some(FailureKind::Internal) | None => Reason::Failed,
                },
                detail: refusal.message.clone(),
            },
            None => Self::internal(error),
        }
    }
}

trait StateEventExt {
    fn with_reason(self, reason: Reason) -> Self;
    fn with_request(self, request_id: &str) -> Self;
}

impl StateEventExt for StateEvent {
    fn with_reason(mut self, reason: Reason) -> Self {
        self.reason = Some(reason);
        self
    }

    fn with_request(mut self, request_id: &str) -> Self {
        self.request_id = Some(request_id.to_owned());
        self
    }
}

fn hibernated_event(
    request_id: &str,
    account_id: &ProviderAccountId,
    instance_id: &str,
    reason: Reason,
    profile_revision: Option<u64>,
) -> StateEvent {
    StateEvent {
        policy_variant: None,
        request_id: (!request_id.is_empty()).then(|| request_id.to_owned()),
        instance: InstanceRef {
            account_id: account_id.clone(),
            instance_id: instance_id.to_owned(),
            incarnation: 0,
        },
        state: State::Hibernated,
        reason: Some(reason),
        geometry: None,
        scale: None,
        deadline_ms: None,
        attachment_id: None,
        snapshot_generation: None,
        snapshot_at_ms: None,
        profile_revision,
        network: None,
        unsaved_state_lost: false,
        observed_at_ms: unix_ms(),
    }
}

/// The host paths an instance must not see: `/home`, the Machine user's
/// runtime directory and the Machine state root as the kernel resolves it
/// (the launcher's mask mount lands on the resolved path; a state root below
/// `/home` is covered by that mask).
fn sensitive_paths(state_dir: &Path, uid: u32) -> Vec<PathBuf> {
    vec![
        PathBuf::from("/home"),
        PathBuf::from(format!("/run/user/{uid}")),
        std::fs::canonicalize(state_dir).unwrap_or_else(|_| state_dir.to_path_buf()),
    ]
}

fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

// Guarded tabs cannot reach Claude/Anthropic. Every other variant on a
// floor-enabled Machine requires both verified kernel-enforced IPv4-only
// confinement (`host::SEALED_IPV4_PROFILE`) and live local Anthropic
// floor authorization (root-owned `machine-floor.toml`, pinned IPv4 egress
// and active Controller witness).
fn browser_floor_permits(variant: Option<PolicyVariant>, network: Option<BrowserNetwork>) -> bool {
    variant == Some(PolicyVariant::Guarded)
        || !crate::machine_floor::configured()
        || (ipv4_only(network) && crate::machine_floor::check("claude-code").is_ok())
}
#[cfg(test)]
#[test]
fn machine_floor_browser_requires_guard_or_authorized_verified_ipv4() {
    crate::machine_floor::TEST_ADMITTED_VENDOR.sync_scope("claude-code", || {
        assert!(crate::machine_floor::check("claude-code").is_ok());
        assert!(browser_floor_permits(Some(PolicyVariant::Guarded), None));
        assert!(browser_floor_permits(
            Some(PolicyVariant::Default),
            Some(BrowserNetwork::Ipv4OnlyV1)
        ));
        assert!(browser_floor_permits(
            None,
            Some(BrowserNetwork::Ipv4OnlyV1)
        ));
        assert!(!browser_floor_permits(None, None));
        assert!(!browser_floor_permits(Some(PolicyVariant::Default), None));
        assert_eq!(
            confinement_labels(Some(BrowserNetwork::Ipv4OnlyV1)).1,
            host::enforce_label(host::SEALED_IPV4_PROFILE)
        );
    });
    crate::machine_floor::TEST_ADMITTED_VENDOR.sync_scope("antigravity", || {
        assert!(browser_floor_permits(Some(PolicyVariant::Guarded), None));
        assert!(!browser_floor_permits(
            Some(PolicyVariant::Default),
            Some(BrowserNetwork::Ipv4OnlyV1)
        ));
        assert!(!browser_floor_permits(
            None,
            Some(BrowserNetwork::Ipv4OnlyV1)
        ));
    });
    crate::machine_floor::MISSING_POLICY.sync_scope((), || {
        assert!(browser_floor_permits(Some(PolicyVariant::Guarded), None));
        assert!(!browser_floor_permits(
            Some(PolicyVariant::Default),
            Some(BrowserNetwork::Ipv4OnlyV1)
        ));
        assert!(!browser_floor_permits(None, None));
    });
}
