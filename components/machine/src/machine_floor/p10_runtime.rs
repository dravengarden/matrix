//! Machine-side P10-B2 runtime bridge uniting:
//! - independent local `machine-floor.toml` verification (surviving forged
//!   positive Controller decisions),
//! - sealed [`MachineGate`] enforcement (`crate::matrix_policy_floor`),
//! - 90-second `CLOCK_BOOTTIME` [`LeaseEpochSupervisor`] leases with an
//!   independent 30-second resident renewal watchdog and immediate unit
//!   isolation on local confinement/route/floor drift or explicit revocation,
//! - strict `Option 2A` non-transferability (`req-v2a102`, `req-v2a105`).
//!
//! P10 live cutover remains default-off (`EnforcementMode::DefaultOff`),
//! preserving 100% of existing P3 `machine_floor` denials with zero latched
//! fences or blocks while `DefaultOff`.

use super::process::lease_watchdog::{
    BoottimeClock, FenceReason, LeaseEpochSupervisor, LeaseVendor, LinuxBoottimeClock,
    LocalOperationKind, LocalRevalidationProbe, MachineLeaseIdentity, Option2AGoogleContext,
    REVALIDATION_INTERVAL_SECS, WatchdogAction, validate_option_2a_google_worker,
    verify_independent_machine_floor_toml,
};
use crate::matrix_policy_floor::{
    EffectPermit, EnforcedEffect, EnforcementDenial, EnforcementMode, MachineGate,
    MachineLocalStatus, Option2AContext, SignedEvidence, Verifier,
};
use crate::provider_account::ProviderAccountId;
use crate::runtime_wire::StartSession;
use anyhow::{Result, bail, ensure};
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

const MODE_DEFAULT_OFF: u8 = 0;
const MODE_ACTIVE: u8 = 1;

static P10_MACHINE_MODE: AtomicU8 = AtomicU8::new(MODE_DEFAULT_OFF);
static WATCHDOG_STARTED: AtomicBool = AtomicBool::new(false);

type FenceIsolationHook = Arc<dyn Fn(&str, &str, FenceReason) + Send + Sync>;

#[cfg(test)]
tokio::task_local! {
    pub(crate) static TEST_P10_MACHINE_MODE: EnforcementMode;
}

/// Active Machine-side P10 enforcement mode. Defaults strictly to `DefaultOff`.
pub fn enforcement_mode() -> EnforcementMode {
    #[cfg(test)]
    if let Ok(mode) = TEST_P10_MACHINE_MODE.try_with(|mode| *mode) {
        return mode;
    }
    match P10_MACHINE_MODE.load(Ordering::Acquire) {
        MODE_ACTIVE => EnforcementMode::Active,
        _ => EnforcementMode::DefaultOff,
    }
}

/// Explicitly set the Machine-side P10 enforcement mode (never enabled by default;
/// activated from root-owned `machine-floor.toml` `p10_enforcement = true`).
pub fn set_enforcement_mode(mode: EnforcementMode) {
    let raw = match mode {
        EnforcementMode::DefaultOff => MODE_DEFAULT_OFF,
        EnforcementMode::Active => MODE_ACTIVE,
    };
    P10_MACHINE_MODE.store(raw, Ordering::Release);
}

/// Lease key naming convention for workers and browsers.
pub fn worker_lease_key(session_id: &str) -> String {
    format!("worker:{session_id}")
}

pub fn browser_lease_key(instance_id: &str) -> String {
    format!("browser:{instance_id}")
}

/// Classify a [`StartSession`] into the strict P10 [`Option2AContext`].
/// Option 2A can NEVER transfer to child sessions, browsers, Automations,
/// forks, managed children, `managed-read-only`, read-only subagents, or
/// swarm/workflow agents.
pub fn option_2a_context_for_worker(session: &StartSession) -> Option2AContext {
    let is_managed_child = session
        .execution_binding
        .as_ref()
        .is_some_and(|binding| binding.managed().is_some());
    let is_delegated = session.delegation_launch.is_some();
    let is_fork = session.native_fork.is_some();
    let is_read_only_subagent = session.subagent_policy.is_some();
    let is_swarm_or_workflow =
        session.swarm_policy.is_some() || session.workflow_agent_policy.is_some();
    let is_automation = session.system || session.session_id.starts_with("asess");
    let is_child_session =
        is_managed_child || is_delegated || is_read_only_subagent || is_swarm_or_workflow;
    Option2AContext {
        is_child_session,
        is_browser: false,
        is_automation,
        is_fork,
        is_managed_child,
        is_managed_read_only: is_managed_child || is_delegated,
        is_read_only_subagent,
        is_swarm_or_workflow,
    }
}

/// Browsers NEVER qualify for the interactive colocated Google Option 2A exception.
pub fn option_2a_context_for_browser() -> Option2AContext {
    Option2AContext {
        is_child_session: false,
        is_browser: true,
        is_automation: false,
        is_fork: false,
        is_managed_child: false,
        is_managed_read_only: false,
        is_read_only_subagent: false,
        is_swarm_or_workflow: false,
    }
}

/// Whether `ctx` is strictly eligible for interactive root Option 2A.
pub fn option_2a_context_is_root_interactive(ctx: &Option2AContext) -> bool {
    !(ctx.is_child_session
        || ctx.is_browser
        || ctx.is_automation
        || ctx.is_fork
        || ctx.is_managed_child
        || ctx.is_managed_read_only
        || ctx.is_read_only_subagent
        || ctx.is_swarm_or_workflow)
}

fn isolate_systemd_unit(key: &str, unit: &str, reason: FenceReason) {
    if unit.is_empty() {
        return;
    }
    tracing::warn!(
        lease = %key,
        unit = %unit,
        ?reason,
        "isolating fenced P10 Machine unit via systemd stop"
    );
    match std::process::Command::new("systemctl")
        .args(["--user", "stop", "--no-block", unit])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(_child) => {}
        Err(error) => {
            tracing::warn!(
                %error,
                lease = %key,
                unit = %unit,
                "failed to enqueue systemd stop for fenced P10 unit"
            );
        }
    }
}

#[derive(Default)]
struct RegistryInner {
    leases: BTreeMap<String, LeaseEpochSupervisor>,
    next_epoch: BTreeMap<String, u64>,
    units: BTreeMap<String, String>,
    isolation_hook: Option<FenceIsolationHook>,
}

impl RegistryInner {
    fn allocate_epoch(&mut self, key: &str, min_epoch: u64) -> u64 {
        let entry = self.next_epoch.entry(key.to_owned()).or_insert(0);
        let next = (*entry).saturating_add(1).max(min_epoch.max(1));
        *entry = next;
        next
    }

    fn isolation_target(&self, key: &str) -> (Option<String>, Option<FenceIsolationHook>) {
        (self.units.get(key).cloned(), self.isolation_hook.clone())
    }
}

fn invoke_isolation(
    key: &str,
    unit: Option<&str>,
    hook: Option<&FenceIsolationHook>,
    reason: FenceReason,
) {
    let unit = unit.unwrap_or("");
    if let Some(hook) = hook {
        hook(key, unit, reason);
    } else if !unit.is_empty() && !cfg!(test) {
        isolate_systemd_unit(key, unit, reason);
    }
}

/// Active Machine lease registry backed by [`LeaseEpochSupervisor`] on
/// monotonic `CLOCK_BOOTTIME`, with strictly incrementing epochs per lease key
/// and real unit isolation on `FencedIsolateIo`.
#[derive(Default)]
pub struct MachineLeaseRegistry {
    inner: Mutex<RegistryInner>,
}

impl MachineLeaseRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Install a custom fence-isolation callback (used by tests to assert real
    /// unit isolation executes immediately upon `FencedIsolateIo`).
    #[cfg(test)]
    pub fn set_isolation_hook(&self, hook: Option<FenceIsolationHook>) {
        self.inner.lock().isolation_hook = hook;
    }

    /// Start a freshly admitted launch with a strictly incrementing epoch,
    /// replacing any prior dead or stale fenced epoch and binding its unit name
    /// for real fence isolation.
    pub fn register_fresh_lease(
        &self,
        key: String,
        unit_name: Option<String>,
        mut identity: MachineLeaseIdentity,
        now_boottime: u64,
        earliest_authority_expiry: u64,
    ) -> Result<u64> {
        let mut inner = self.inner.lock();
        let epoch = inner.allocate_epoch(&key, identity.epoch);
        identity.epoch = epoch;
        let sup = LeaseEpochSupervisor::start(identity, now_boottime, earliest_authority_expiry)?;
        inner.leases.insert(key.clone(), sup);
        if let Some(unit) = unit_name {
            inner.units.insert(key, unit);
        }
        Ok(epoch)
    }

    /// Observe confinement for a connecting/reconnecting worker without ever
    /// overwriting an already-fenced lease with constant epoch 1.
    pub fn observe_worker_confinement(
        &self,
        key: &str,
        unit_name: Option<&str>,
        mut identity: Option<MachineLeaseIdentity>,
        verified: bool,
        now_boottime: u64,
        earliest_authority_expiry: u64,
    ) {
        let to_isolate = {
            let mut inner = self.inner.lock();
            if let Some(unit) = unit_name {
                inner.units.insert(key.to_owned(), unit.to_owned());
            }
            if !verified {
                let reason = if let Some(sup) = inner.leases.get_mut(key) {
                    match sup.revoke() {
                        WatchdogAction::FencedIsolateIo { reason, .. } => reason,
                        WatchdogAction::ContinueActive => FenceReason::ConfinementProbeFailed,
                    }
                } else {
                    FenceReason::ConfinementProbeFailed
                };
                let (unit, hook) = inner.isolation_target(key);
                Some((unit, hook, reason))
            } else if inner
                .leases
                .get(key)
                .is_some_and(LeaseEpochSupervisor::is_fenced)
            {
                // Never overwrite a fenced lease on worker reconnect; keep the
                // fence latched and re-enforce isolation until fresh admission.
                let (unit, hook) = inner.isolation_target(key);
                Some((unit, hook, FenceReason::ExplicitRevocation))
            } else if !inner.leases.contains_key(key) {
                if let Some(mut id) = identity.take() {
                    let epoch = inner.allocate_epoch(key, id.epoch);
                    id.epoch = epoch;
                    if let Ok(sup) =
                        LeaseEpochSupervisor::start(id, now_boottime, earliest_authority_expiry)
                    {
                        inner.leases.insert(key.to_owned(), sup);
                    }
                }
                None
            } else {
                None
            }
        };
        if let Some((unit, hook, reason)) = to_isolate {
            invoke_isolation(key, unit.as_deref(), hook.as_ref(), reason);
        }
    }

    /// Clear any stale fenced epoch prior to a freshly admitted launch while
    /// advancing the monotonic epoch counter so the new launch starts cleanly.
    pub fn clear_for_fresh_admitted_launch(&self, key: &str) {
        let mut inner = self.inner.lock();
        if let Some(sup) = inner.leases.remove(key) {
            let entry = inner.next_epoch.entry(key.to_owned()).or_insert(0);
            if sup.identity().epoch > *entry {
                *entry = sup.identity().epoch;
            }
        }
    }

    #[cfg(test)]
    pub fn current_epoch(&self, key: &str) -> Option<u64> {
        self.inner
            .lock()
            .leases
            .get(key)
            .map(|sup| sup.identity().epoch)
    }

    pub fn has_lease(&self, key: &str) -> bool {
        self.inner.lock().leases.contains_key(key)
    }

    pub fn has_active_leases(&self) -> bool {
        self.inner
            .lock()
            .leases
            .values()
            .any(|sup| !sup.is_fenced())
    }

    #[cfg(test)]
    pub fn revalidate_lease(
        &self,
        key: &str,
        clock: &dyn BoottimeClock,
        probe: &LocalRevalidationProbe,
    ) -> Option<WatchdogAction> {
        let (action, iso) = {
            let mut inner = self.inner.lock();
            let sup = inner.leases.get_mut(key)?;
            let action = sup.revalidate_with_clock(clock, probe);
            let iso = match action {
                WatchdogAction::FencedIsolateIo { reason, .. } => {
                    let (unit, hook) = inner.isolation_target(key);
                    Some((unit, hook, reason))
                }
                WatchdogAction::ContinueActive => None,
            };
            (action, iso)
        };
        if let Some((unit, hook, reason)) = iso {
            invoke_isolation(key, unit.as_deref(), hook.as_ref(), reason);
        }
        Some(action)
    }

    /// Immediately fence one lease on explicit revocation and isolate its unit
    /// without waiting for Controller expiry.
    #[cfg(test)]
    pub fn revoke_lease(&self, key: &str) -> Option<WatchdogAction> {
        let (action, iso) = {
            let mut inner = self.inner.lock();
            let sup = inner.leases.get_mut(key)?;
            let action = sup.revoke();
            let iso = match action {
                WatchdogAction::FencedIsolateIo { reason, .. } => {
                    let (unit, hook) = inner.isolation_target(key);
                    Some((unit, hook, reason))
                }
                WatchdogAction::ContinueActive => None,
            };
            (action, iso)
        };
        if let Some((unit, hook, reason)) = iso {
            invoke_isolation(key, unit.as_deref(), hook.as_ref(), reason);
        }
        Some(action)
    }

    /// Revalidate all active leases on `CLOCK_BOOTTIME` (called by the
    /// independent 30s resident watchdog and local drift handlers).
    ///
    /// Healthy confined leases renew locally even while `controller_connected`
    /// is `false` (surviving >90s Controller disconnect). Any probe failure,
    /// route/IPv4/floor drift, or deadline expiry fences immediately and
    /// isolates the affected unit.
    pub fn revalidate_all_active(
        &self,
        now_boottime: u64,
        confinement_ok: bool,
        current_ipv4: Option<Ipv4Addr>,
        current_route_signature: Option<&str>,
        current_floor_digest: Option<&str>,
        controller_connected: bool,
    ) -> Vec<(String, FenceReason)> {
        let mut fenced = Vec::new();
        let mut isolations = Vec::new();
        {
            let mut inner = self.inner.lock();
            let hook = inner.isolation_hook.clone();
            let units = inner.units.clone();
            for (key, sup) in inner.leases.iter_mut() {
                if sup.is_fenced() {
                    continue;
                }
                let id = sup.identity().clone();
                let probe = LocalRevalidationProbe {
                    boot_id: id.boot_id.clone(),
                    epoch: id.epoch,
                    confinement_ok,
                    current_ipv4: current_ipv4.unwrap_or(Ipv4Addr::UNSPECIFIED),
                    current_route_signature: current_route_signature
                        .unwrap_or(&id.route_signature)
                        .to_owned(),
                    current_floor_digest: current_floor_digest
                        .unwrap_or(&id.floor_digest)
                        .to_owned(),
                    authority_expiry_boottime_secs: u64::MAX,
                    hard_limits_ok: true,
                    grant_valid: true,
                    controller_connected,
                };
                if let WatchdogAction::FencedIsolateIo { reason, .. } =
                    sup.revalidate(now_boottime, &probe)
                {
                    fenced.push((key.clone(), reason));
                    isolations.push((key.clone(), units.get(key).cloned(), hook.clone(), reason));
                }
            }
        }
        for (key, unit, hook, reason) in isolations {
            invoke_isolation(&key, unit.as_deref(), hook.as_ref(), reason);
        }
        fenced
    }

    /// Immediately fence every active lease whose confinement probe failed or
    /// whose pinned IPv4, route signature, or local floor digest drifted.
    pub fn fence_on_local_drift(
        &self,
        now_boottime: u64,
        confinement_ok: bool,
        current_ipv4: Option<Ipv4Addr>,
        current_route_signature: Option<&str>,
        current_floor_digest: Option<&str>,
    ) -> Vec<(String, FenceReason)> {
        self.revalidate_all_active(
            now_boottime,
            confinement_ok,
            current_ipv4,
            current_route_signature,
            current_floor_digest,
            false,
        )
    }

    #[cfg(test)]
    pub fn authorize_operation(
        &self,
        key: &str,
        op: LocalOperationKind,
        now_boottime: u64,
    ) -> std::result::Result<(), FenceReason> {
        self.authorize_operation_in_mode(key, op, now_boottime, EnforcementMode::Active)
    }

    /// Authorize a local operation in the given enforcement mode.
    ///
    /// - `DefaultOff`: never blocks existing protected sessions.
    /// - `Active`: fails closed when no lease exists for non-cleanup operations
    ///   (`ContinueExistingStream`, `MintNewWork`, `RemoteLogout`) while always
    ///   preserving local cleanup (`LocalStop`, `LocalHibernate`, `LocalWipe`,
    ///   `LocalTombstoneCleanup`).
    pub fn authorize_operation_in_mode(
        &self,
        key: &str,
        op: LocalOperationKind,
        now_boottime: u64,
        mode: EnforcementMode,
    ) -> std::result::Result<(), FenceReason> {
        if mode == EnforcementMode::DefaultOff {
            return Ok(());
        }
        let inner = self.inner.lock();
        match inner.leases.get(key) {
            Some(sup) => sup.authorize_local_operation(op, now_boottime),
            None => match op {
                LocalOperationKind::LocalStop
                | LocalOperationKind::LocalHibernate
                | LocalOperationKind::LocalWipe
                | LocalOperationKind::LocalTombstoneCleanup => Ok(()),
                LocalOperationKind::MintNewWork => {
                    Err(FenceReason::NewWorkRequiresControllerAdmission)
                }
                LocalOperationKind::RemoteLogout => {
                    Err(FenceReason::RemoteLogoutRequiresFreshAdmission)
                }
                LocalOperationKind::ContinueExistingStream => Err(FenceReason::LeaseExpired),
            },
        }
    }

    pub fn is_fenced(&self, key: &str) -> bool {
        self.inner
            .lock()
            .leases
            .get(key)
            .is_some_and(LeaseEpochSupervisor::is_fenced)
    }

    #[cfg(test)]
    pub fn io_isolated(&self, key: &str) -> bool {
        self.inner
            .lock()
            .leases
            .get(key)
            .is_some_and(LeaseEpochSupervisor::io_isolated)
    }

    /// Remove an exited or hibernated lease while preserving its monotonic
    /// epoch counter so the next launch starts at `epoch + 1`.
    pub fn remove_lease(&self, key: &str) {
        let mut inner = self.inner.lock();
        inner.leases.remove(key);
        inner.units.remove(key);
    }
}

static RESIDENT_LEASES: LazyLock<MachineLeaseRegistry> = LazyLock::new(MachineLeaseRegistry::new);

/// Process-wide resident Machine lease registry.
pub fn resident_leases() -> &'static MachineLeaseRegistry {
    &RESIDENT_LEASES
}

/// Start the independent resident 30-second renewal & local-drift watchdog
/// task (idempotent). Runs independently of the Controller WebSocket so
/// disconnecting `witness::serve` on `tx.closed()` NEVER stops local 30s
/// `CLOCK_BOOTTIME` renewal or route/floor drift fencing.
pub(crate) fn ensure_resident_watchdog_started() {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    if WATCHDOG_STARTED
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    handle.spawn(run_resident_watchdog());
}

async fn run_resident_watchdog() {
    let mut tick = tokio::time::interval(Duration::from_secs(REVALIDATION_INTERVAL_SECS));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tick.tick().await;
    let mut previous_route = (
        super::witness::address().ok(),
        super::current_floor_digest(),
    );
    let mut route_poll = tokio::time::interval(Duration::from_secs(2));
    route_poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    route_poll.tick().await;
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if enforcement_mode() == EnforcementMode::Active
                    && resident_leases().has_active_leases()
                {
                    let confinement_ok = super::witness::probe().await.is_ok();
                    let current_ip = super::witness::address().ok();
                    let current_digest = super::current_floor_digest();
                    let now = LinuxBoottimeClock.now_boottime_secs().unwrap_or(u64::MAX);
                    let route_sig = current_ip.map(|ip| format!("ipv4:{ip}"));
                    let fenced = resident_leases().revalidate_all_active(
                        now,
                        confinement_ok,
                        current_ip,
                        route_sig.as_deref(),
                        current_digest.as_deref(),
                        super::witness::capable(),
                    );
                    for (key, reason) in fenced {
                        tracing::warn!(
                            lease = %key,
                            ?reason,
                            "independent Machine P10 watchdog fenced lease"
                        );
                    }
                    previous_route = (current_ip, current_digest);
                }
            }
            _ = route_poll.tick() => {
                if enforcement_mode() == EnforcementMode::Active
                    && resident_leases().has_active_leases()
                {
                    let current = (
                        super::witness::address().ok(),
                        super::current_floor_digest(),
                    );
                    if current != previous_route {
                        let (current_ip, current_digest) = current.clone();
                        on_local_drift_or_probe_failure(
                            true,
                            current_ip,
                            current_digest.as_deref(),
                        );
                        previous_route = current;
                    }
                }
            }
        }
    }
}

/// Notify active resident leases when local confinement probe, route/IPv4, or
/// local `machine-floor.toml` digest actually drifts.
///
/// Strictly a no-op in `DefaultOff` mode so benign route churn never latches a
/// fence or disrupts existing protected sessions prior to cutover.
pub(crate) fn on_local_drift_or_probe_failure(
    confinement_ok: bool,
    current_ipv4: Option<Ipv4Addr>,
    current_floor_digest: Option<&str>,
) {
    if enforcement_mode() == EnforcementMode::DefaultOff {
        return;
    }
    let now = LinuxBoottimeClock.now_boottime_secs().unwrap_or(u64::MAX);
    let route_sig = current_ipv4.map(|ip| format!("ipv4:{ip}"));
    let fenced = resident_leases().fence_on_local_drift(
        now,
        confinement_ok,
        current_ipv4,
        route_sig.as_deref(),
        current_floor_digest,
    );
    for (key, reason) in fenced {
        tracing::warn!(
            lease = %key,
            ?reason,
            "Machine P10 lease immediately fenced on local confinement/route/floor drift"
        );
    }
}

/// Gate a sealed Machine-side effect through [`MachineGate`] while ignoring any
/// forged positive Controller decision (`controller_claimed_allow`).
#[allow(dead_code)]
pub fn enforce_sealed_machine_launch(
    verifier: &mut Verifier,
    permit: EffectPermit<crate::matrix_policy_floor::Launch>,
    raw: SignedEvidence<'_>,
    now: u64,
    lease_fenced: bool,
    controller_claimed_allow: bool,
    option_2a: &Option2AContext,
) -> std::result::Result<EnforcedEffect<crate::matrix_policy_floor::Launch>, EnforcementDenial> {
    let mode = enforcement_mode();
    let gate = MachineGate::new(mode);
    let local = MachineLocalStatus {
        mode,
        lease_fenced,
        controller_claimed_allow,
    };
    gate.enforce_launch(verifier, permit, raw, now, &local, option_2a)
}

/// Gate a sealed Machine-side credential apply/projection or browser effect
/// through [`MachineGate`], verifying local floor independently of Controller.
#[allow(dead_code)]
pub fn verify_independent_machine_effect(
    verifier: &Verifier,
    raw: SignedEvidence<'_>,
    now: u64,
    lease_fenced: bool,
    controller_claimed_allow: bool,
    option_2a: &Option2AContext,
) -> std::result::Result<crate::matrix_policy_floor::Verified, EnforcementDenial> {
    let mode = enforcement_mode();
    let gate = MachineGate::new(mode);
    let local = MachineLocalStatus {
        mode,
        lease_fenced,
        controller_claimed_allow,
    };
    gate.verify_independent_floor(verifier, raw, now, &local, option_2a)
}

/// Worker launch gate wired into `worker_launch.rs`.
///
/// Always preserves 100% of existing P3 `machine_floor` checks.
/// - In `DefaultOff` mode: returns `Ok(())` immediately (never latches or
///   checks fences).
/// - In `Active` mode: enforces local floor, confinement, and Option 2A
///   boundary, then clears any stale fenced epoch so the freshly admitted
///   launch starts on a new strictly incrementing epoch.
pub(crate) fn check_worker_launch(
    session: &StartSession,
    has_ipv4_network_policy: bool,
) -> Result<()> {
    if enforcement_mode() == EnforcementMode::DefaultOff {
        return Ok(());
    }
    let ctx = option_2a_context_for_worker(session);
    if super::required(&session.provider) {
        super::check(&session.provider)?;
        ensure!(
            has_ipv4_network_policy,
            "machine_floor_missing_network_confinement"
        );
        if !option_2a_context_is_root_interactive(&ctx) {
            ensure!(
                !session.provider_generation_digest.is_empty(),
                "machine_floor_option_2a_restricted_role"
            );
        }
    }
    // Freshly admitted launch starts a new incrementing epoch instead of being
    // permanently blocked by a prior stale/fenced epoch.
    let key = worker_lease_key(&session.session_id);
    resident_leases().clear_for_fresh_admitted_launch(&key);
    Ok(())
}

/// Session-agent declaration gate wired into `session_agents.rs`.
pub(crate) fn check_session_agent_declaration(session: &StartSession) -> Result<()> {
    if enforcement_mode() == EnforcementMode::DefaultOff {
        return Ok(());
    }
    if super::required(&session.provider) {
        super::check(&session.provider)?;
    }
    Ok(())
}

/// Observe worker unit confinement result in `worker_launch.rs::observe_worker_floor`.
///
/// - In `DefaultOff` mode: returns immediately (no leases registered or fenced).
/// - Non-protected providers (where `!crate::machine_floor::required(provider)`)
///   or unidentified workers (`provider == None`) return immediately and are
///   NEVER isolated.
/// - In `Active` mode for protected providers: accepts either unit-level
///   `RestrictAddressFamilies=` (`unit_verified`) or verified host-cgroup IPv6
///   firewall confinement (`host_cgroup_verified`). Registers with a strictly
///   incrementing epoch (never overwriting a fenced lease on reconnect) and
///   isolates ONLY when a protected worker's confinement verification genuinely
///   failed.
pub(crate) fn observe_worker_unit_confinement(
    session_id: &str,
    unit_name: &str,
    provider: Option<&str>,
    unit_verified: bool,
    host_cgroup_verified: bool,
) {
    if enforcement_mode() == EnforcementMode::DefaultOff {
        return;
    }
    let Some(provider) = provider.filter(|p| super::required(p)) else {
        return;
    };
    let verified = unit_verified || host_cgroup_verified;
    ensure_resident_watchdog_started();
    let key = worker_lease_key(session_id);
    let identity = if verified {
        super::vendor_of(provider).and_then(|vendor| {
            let digest = super::current_floor_digest()?;
            let ip = resolve_local_ipv4_for_lease()?;
            let boot_id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
            Some(MachineLeaseIdentity {
                instance_id: session_id.to_owned(),
                boot_id: boot_id.trim().to_owned(),
                epoch: 1,
                admission_id: format!("adm-worker-{session_id}"),
                floor_digest: digest,
                pinned_ipv4: ip,
                route_signature: format!("ipv4:{ip}"),
                vendor,
                option_2a_eligible: false,
            })
        })
    } else {
        None
    };
    let now = LinuxBoottimeClock.now_boottime_secs().unwrap_or(0);
    resident_leases().observe_worker_confinement(
        &key,
        Some(unit_name),
        identity,
        verified,
        now,
        u64::MAX,
    );
}

fn resolve_local_ipv4_for_lease() -> Option<Ipv4Addr> {
    if let Ok(ip) = super::witness::address() {
        return Some(ip);
    }
    #[cfg(test)]
    if super::TEST_ADMITTED_VENDOR.try_with(|_| ()).is_ok() {
        return Some(Ipv4Addr::new(192, 0, 2, 10));
    }
    None
}

/// Remove a worker's active lease on exit, recycle, hibernation, or cleanup.
pub(crate) fn remove_worker_lease(session_id: &str) {
    let key = worker_lease_key(session_id);
    resident_leases().remove_lease(&key);
}

/// Prompt delivery check wired into `worker_launch.rs::floor_prompt_allowed`.
///
/// - In `DefaultOff` mode: always returns `true` (never blocks existing
///   protected sessions).
/// - In `Active` mode: fails closed if the lease is missing, expired, or fenced.
pub(crate) fn worker_lease_allows_prompt(session_id: &str, provider: &str) -> bool {
    let mode = enforcement_mode();
    if mode == EnforcementMode::DefaultOff {
        return true;
    }
    let key = worker_lease_key(session_id);
    if resident_leases().is_fenced(&key) {
        return false;
    }
    if super::required(provider) {
        let Ok(now) = LinuxBoottimeClock.now_boottime_secs() else {
            return false;
        };
        if resident_leases()
            .authorize_operation_in_mode(
                &key,
                LocalOperationKind::ContinueExistingStream,
                now,
                mode,
            )
            .is_err()
        {
            return false;
        }
    }
    true
}

/// Credential apply / projection / wipe check wired into `custody.rs`.
///
/// Local wipe (`is_wipe = true`) is ALWAYS preserved even when fenced or during
/// Controller outage (`req-v2a103`). New credential applies/projections require
/// valid local floor and witness when P10 enforcement is `Active`.
pub(crate) fn check_custody_operation(
    provider: &str,
    _account_id: &ProviderAccountId,
    is_wipe: bool,
) -> Result<()> {
    if is_wipe || enforcement_mode() == EnforcementMode::DefaultOff {
        return Ok(());
    }
    if super::required(provider) {
        super::check(provider)?;
    }
    Ok(())
}

/// Browser launch and reuse check wired into `machine_browser/manager/lifecycle.rs`.
///
/// Browsers NEVER receive the Option 2A exception (`is_browser = true`).
/// - In `DefaultOff` mode: returns `Ok(())` immediately.
/// - In `Active` mode: reusing an existing browser fails closed if its lease is
///   missing, expired, or fenced; opening a new confined browser requires live
///   confinement witness evidence and clears any stale fenced epoch for a fresh
///   incrementing epoch.
pub(crate) fn check_browser_admission(
    instance_id: &str,
    floor_confined_required: bool,
    is_reuse: bool,
) -> Result<()> {
    let mode = enforcement_mode();
    if mode == EnforcementMode::DefaultOff {
        return Ok(());
    }
    let ctx = option_2a_context_for_browser();
    debug_assert!(!option_2a_context_is_root_interactive(&ctx));
    let key = browser_lease_key(instance_id);
    if is_reuse {
        if resident_leases().is_fenced(&key) {
            bail!("machine_floor_browser_lease_fenced");
        }
        if floor_confined_required {
            let now = LinuxBoottimeClock
                .now_boottime_secs()
                .map_err(|e| anyhow::anyhow!("clock_boottime unavailable: {e}"))?;
            resident_leases()
                .authorize_operation_in_mode(
                    &key,
                    LocalOperationKind::ContinueExistingStream,
                    now,
                    mode,
                )
                .map_err(|reason| anyhow::anyhow!("machine_floor_browser_lease_{reason:?}"))?;
        }
        return Ok(());
    }
    if floor_confined_required && !super::witness::capable() {
        bail!("machine_floor_browser_missing_confinement_evidence");
    }
    resident_leases().clear_for_fresh_admitted_launch(&key);
    Ok(())
}

/// Register a browser instance's P10 lease with its systemd unit name and a
/// strictly incrementing epoch when P10 enforcement is `Active`.
pub(crate) fn register_browser_lease(
    instance_id: &str,
    unit_name: &str,
    floor_confined_required: bool,
) {
    if enforcement_mode() == EnforcementMode::DefaultOff || !floor_confined_required {
        return;
    }
    ensure_resident_watchdog_started();
    if let (Some(digest), Some(ip), Ok(boot_id), Ok(now)) = (
        super::current_floor_digest(),
        resolve_local_ipv4_for_lease(),
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id"),
        LinuxBoottimeClock.now_boottime_secs(),
    ) {
        let key = browser_lease_key(instance_id);
        let identity = MachineLeaseIdentity {
            instance_id: instance_id.to_owned(),
            boot_id: boot_id.trim().to_owned(),
            epoch: 1,
            admission_id: format!("adm-browser-{instance_id}"),
            floor_digest: digest,
            pinned_ipv4: ip,
            route_signature: format!("ipv4:{ip}"),
            vendor: LeaseVendor::Google,
            option_2a_eligible: false,
        };
        if let Err(error) = resident_leases().register_fresh_lease(
            key,
            Some(unit_name.to_owned()),
            identity,
            now,
            u64::MAX,
        ) {
            tracing::warn!(%error, instance_id, "failed to register P10 browser lease");
        }
    }
}

/// Remove a browser instance's P10 lease on stop or hibernation.
pub(crate) fn remove_browser_lease(instance_id: &str) {
    let key = browser_lease_key(instance_id);
    resident_leases().remove_lease(&key);
}

/// Re-export validation helpers for Machine unit tests and cross-boundary checks.
#[allow(dead_code)]
pub fn validate_google_option_2a(
    ctx: &Option2AGoogleContext,
) -> std::result::Result<(), &'static str> {
    validate_option_2a_google_worker(ctx)
}

#[allow(dead_code)]
pub fn verify_machine_floor_ignoring_controller_allow(
    machine_floor_toml: &str,
    enrollment_key_sha256: &str,
    vendor: LeaseVendor,
    observed_ipv4: Ipv4Addr,
    controller_claimed_allow: bool,
) -> Result<()> {
    verify_independent_machine_floor_toml(
        machine_floor_toml,
        enrollment_key_sha256,
        vendor,
        observed_ipv4,
        controller_claimed_allow,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct MockClock(AtomicU64);
    impl BoottimeClock for MockClock {
        fn now_boottime_secs(&self) -> Result<u64> {
            Ok(self.0.load(Ordering::SeqCst))
        }
    }

    fn sample_identity(instance: &str, vendor: LeaseVendor) -> MachineLeaseIdentity {
        MachineLeaseIdentity {
            instance_id: instance.into(),
            boot_id: "boot-1111".into(),
            epoch: 1,
            admission_id: format!("adm-{instance}"),
            floor_digest: "a".repeat(64),
            pinned_ipv4: Ipv4Addr::new(40, 160, 141, 233),
            route_signature: "ipv4:40.160.141.233".into(),
            vendor,
            option_2a_eligible: false,
        }
    }

    fn sample_start_session(session_id: &str, provider: &str) -> StartSession {
        serde_json::from_value(serde_json::json!({
            "session_id": session_id,
            "provider": provider,
            "cwd": "/tmp",
            "system": false,
            "generation": "",
        }))
        .unwrap()
    }

    #[test]
    fn default_off_preserves_existing_machine_callsites_without_disruption() {
        assert_eq!(enforcement_mode(), EnforcementMode::DefaultOff);
        let session = sample_start_session("sess-default-off", "codex");
        assert!(check_worker_launch(&session, false).is_ok());
        assert!(check_session_agent_declaration(&session).is_ok());
        assert!(worker_lease_allows_prompt("sess-default-off", "codex"));
        assert!(check_custody_operation("codex", &ProviderAccountId::default(), false).is_ok());
        assert!(check_browser_admission("brw-default-off", true, false).is_ok());
    }

    #[test]
    fn default_off_never_latches_fence_after_90s_and_benign_route_event() {
        assert_eq!(enforcement_mode(), EnforcementMode::DefaultOff);
        let session = sample_start_session("sess-r1-default-off", "claude-code");
        let unit = "matrix-worker-sess-r1-default-off.service";
        observe_worker_unit_confinement(
            &session.session_id,
            unit,
            Some("claude-code"),
            true,
            false,
        );
        // Simulate >90s elapsed + a benign ip monitor route event / drift call.
        on_local_drift_or_probe_failure(
            false,
            Some(Ipv4Addr::new(198, 51, 100, 11)),
            Some(&"b".repeat(64)),
        );
        // Prompts, relaunch, and browser reuse must all remain completely unblocked.
        assert!(worker_lease_allows_prompt(
            &session.session_id,
            "claude-code"
        ));
        assert!(check_worker_launch(&session, true).is_ok());
        assert!(check_session_agent_declaration(&session).is_ok());
        assert!(check_browser_admission("brw-r1-default-off", true, true).is_ok());
        remove_worker_lease(&session.session_id);
    }

    #[test]
    fn machine_floor_toml_p10_enforcement_defaults_off_and_supports_root_activation() {
        let key = "a".repeat(64);
        let legacy_v1 = format!(
            "version = 1\nenrollment_key_sha256 = \"{key}\"\ndeny_vendors = [\"anthropic\"]\n\
             [vendor.google]\nrequire_network = \"ipv4_only_v1\"\n"
        );
        assert!(
            !super::super::parse_p10_enforcement_for_test(&legacy_v1, &key)
                .expect("legacy v1 floor must remain compatible")
        );
        let active_v1 = format!("p10_enforcement = true\n{legacy_v1}");
        assert!(
            super::super::parse_p10_enforcement_for_test(&active_v1, &key)
                .expect("root-owned p10_enforcement=true must parse")
        );
    }

    #[test]
    fn active_confined_turn_survives_controller_disconnect_over_90s_but_fences_and_isolates_on_drift()
     {
        let registry = MachineLeaseRegistry::new();
        let isolated = Arc::new(Mutex::new(Vec::<(String, String, FenceReason)>::new()));
        let isolated_ref = Arc::clone(&isolated);
        registry.set_isolation_hook(Some(Arc::new(move |key, unit, reason| {
            isolated_ref
                .lock()
                .push((key.to_owned(), unit.to_owned(), reason));
        })));

        let clock = MockClock(AtomicU64::new(1000));
        let key = worker_lease_key("sess-claude-turn");
        let unit = "matrix-worker-sess-claude-turn.service";
        let ep1 = registry
            .register_fresh_lease(
                key.clone(),
                Some(unit.to_owned()),
                sample_identity("sess-claude-turn", LeaseVendor::Anthropic),
                1000,
                1300,
            )
            .unwrap();
        assert_eq!(ep1, 1);

        // Simulate >90s Controller disconnect with 30s local CLOCK_BOOTTIME renewals.
        let healthy_offline_probe = LocalRevalidationProbe {
            boot_id: "boot-1111".into(),
            epoch: ep1,
            confinement_ok: true,
            current_ipv4: Ipv4Addr::new(40, 160, 141, 233),
            current_route_signature: "ipv4:40.160.141.233".into(),
            current_floor_digest: "a".repeat(64),
            authority_expiry_boottime_secs: 1300,
            hard_limits_ok: true,
            grant_valid: true,
            controller_connected: false,
        };
        for t in [1030, 1060, 1090, 1120] {
            clock.0.store(t, Ordering::SeqCst);
            assert_eq!(
                registry.revalidate_lease(&key, &clock, &healthy_offline_probe),
                Some(WatchdogAction::ContinueActive)
            );
            assert_eq!(
                registry.authorize_operation(&key, LocalOperationKind::ContinueExistingStream, t),
                Ok(())
            );
            // New work is blocked without fresh Controller admission.
            assert_eq!(
                registry.authorize_operation(&key, LocalOperationKind::MintNewWork, t),
                Err(FenceReason::NewWorkRequiresControllerAdmission)
            );
        }
        assert!(isolated.lock().is_empty());

        // Inject local IPv4 route drift -> immediate fence + real unit isolation!
        let fenced = registry.fence_on_local_drift(
            1135,
            true,
            Some(Ipv4Addr::new(198, 51, 100, 9)),
            Some("ipv4:198.51.100.9"),
            Some(&"a".repeat(64)),
        );
        assert_eq!(
            fenced,
            vec![(key.clone(), FenceReason::AddressOrRouteDrift)]
        );
        assert!(registry.is_fenced(&key));
        assert!(registry.io_isolated(&key));
        assert_eq!(
            isolated.lock().as_slice(),
            &[(
                key.clone(),
                unit.to_owned(),
                FenceReason::AddressOrRouteDrift
            )]
        );
        assert_eq!(
            registry.authorize_operation(&key, LocalOperationKind::ContinueExistingStream, 1136),
            Err(FenceReason::AddressOrRouteDrift)
        );
        // Reconnect MUST NOT overwrite the fenced lease with epoch 1.
        registry.observe_worker_confinement(
            &key,
            Some(unit),
            Some(sample_identity("sess-claude-turn", LeaseVendor::Anthropic)),
            true,
            1137,
            1500,
        );
        assert!(registry.is_fenced(&key));
        assert_eq!(registry.current_epoch(&key), Some(1));

        // Freshly admitted launch starts a new strictly incrementing epoch (2).
        registry.clear_for_fresh_admitted_launch(&key);
        let ep2 = registry
            .register_fresh_lease(
                key.clone(),
                Some(unit.to_owned()),
                sample_identity("sess-claude-turn", LeaseVendor::Anthropic),
                1140,
                1600,
            )
            .unwrap();
        assert_eq!(ep2, 2);
        assert!(!registry.is_fenced(&key));

        // Worker exit removes lease; Active mode fails closed when no lease exists!
        registry.remove_lease(&key);
        assert_eq!(
            registry.authorize_operation_in_mode(
                &key,
                LocalOperationKind::ContinueExistingStream,
                1141,
                EnforcementMode::Active,
            ),
            Err(FenceReason::LeaseExpired)
        );
        // Local cleanup operations stay permitted even without an active lease.
        for op in [
            LocalOperationKind::LocalStop,
            LocalOperationKind::LocalHibernate,
            LocalOperationKind::LocalWipe,
            LocalOperationKind::LocalTombstoneCleanup,
        ] {
            assert_eq!(registry.authorize_operation(&key, op, 1141), Ok(()));
        }
    }

    #[test]
    fn option_2a_classification_blocks_every_restricted_worker_and_browser_role() {
        let root = sample_start_session("sess-interactive-root", "antigravity");
        assert!(option_2a_context_is_root_interactive(
            &option_2a_context_for_worker(&root)
        ));
        assert!(!option_2a_context_is_root_interactive(
            &option_2a_context_for_browser()
        ));

        let mut automation = root.clone();
        automation.session_id = "asess-auto-1".into();
        assert!(!option_2a_context_is_root_interactive(
            &option_2a_context_for_worker(&automation)
        ));

        let mut system = root.clone();
        system.system = true;
        assert!(!option_2a_context_is_root_interactive(
            &option_2a_context_for_worker(&system)
        ));

        let mut forked = root.clone();
        forked.native_fork = Some(Box::new(crate::runtime_wire::NativeFork {
            agent_session_id: "native-1".into(),
            message_id: None,
        }));
        assert!(!option_2a_context_is_root_interactive(
            &option_2a_context_for_worker(&forked)
        ));

        let mut subagent = root.clone();
        subagent.subagent_policy = Some(crate::runtime_wire::SubagentLaunchPolicy {
            parent_session_id: "parent".into(),
            enable_write_tools: false,
            enable_mcp_tools: false,
        });
        assert!(!option_2a_context_is_root_interactive(
            &option_2a_context_for_worker(&subagent)
        ));

        let mut delegated = root.clone();
        delegated.delegation_launch =
            Some(serde_json::from_value(serde_json::json!({"profile": "executor_v1"})).unwrap());
        assert!(!option_2a_context_is_root_interactive(
            &option_2a_context_for_worker(&delegated)
        ));
    }

    #[test]
    fn forged_positive_controller_decision_survives_independent_machine_denial() {
        let key = "a".repeat(64);
        let hawk_floor = format!(
            "version = 1\nenrollment_key_sha256 = \"{key}\"\ndeny_vendors = [\"anthropic\"]\n\
             [vendor.google]\nrequire_network = \"ipv4_only_v1\"\n"
        );
        // Forged positive Controller decision (controller_claimed_allow = true) MUST fail locally.
        assert!(
            verify_machine_floor_ignoring_controller_allow(
                &hawk_floor,
                &key,
                LeaseVendor::Anthropic,
                Ipv4Addr::new(192, 168, 0, 96),
                true,
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn active_mode_fenced_browser_or_worker_blocks_reuse_and_prompts_while_default_off_allows()
     {
        let key = browser_lease_key("brw-fenced-1");
        let wkey = worker_lease_key("sess-fenced-1");
        let now = LinuxBoottimeClock.now_boottime_secs().unwrap_or(500);
        resident_leases()
            .register_fresh_lease(
                key.clone(),
                Some("matrix-browser-brw-fenced-1.service".into()),
                sample_identity("brw-fenced-1", LeaseVendor::Google),
                now,
                now + 400,
            )
            .unwrap();
        resident_leases()
            .register_fresh_lease(
                wkey.clone(),
                Some("matrix-worker-sess-fenced-1.service".into()),
                sample_identity("sess-fenced-1", LeaseVendor::Anthropic),
                now,
                now + 400,
            )
            .unwrap();

        TEST_P10_MACHINE_MODE
            .scope(EnforcementMode::Active, async {
                assert!(check_browser_admission("brw-fenced-1", true, true).is_ok());
                resident_leases().revoke_lease(&key);
                assert!(check_browser_admission("brw-fenced-1", true, true).is_err());

                assert!(worker_lease_allows_prompt("sess-fenced-1", "claude-code"));
                resident_leases().revoke_lease(&wkey);
                assert!(!worker_lease_allows_prompt("sess-fenced-1", "claude-code"));
                // Missing lease also fails closed in Active mode.
                resident_leases().remove_lease(&key);
                assert!(check_browser_admission("brw-fenced-1", true, true).is_err());
            })
            .await;

        resident_leases().remove_lease(&key);
        resident_leases().remove_lease(&wkey);
    }

    #[test]
    fn healthy_lease_survives_over_one_hour_of_30s_revalidations() {
        let reg = MachineLeaseRegistry::new();
        let isolated = Arc::new(Mutex::new(Vec::new()));
        let isolated_sink = Arc::clone(&isolated);
        reg.set_isolation_hook(Some(Arc::new(move |key, unit, reason| {
            isolated_sink
                .lock()
                .push((key.to_owned(), Some(unit.to_owned()), reason));
        })));

        let ip = Ipv4Addr::new(40, 160, 141, 233);
        let floor_digest = "a".repeat(64);
        let t0 = 1_000_u64;
        reg.register_fresh_lease(
            "worker:long-turn".into(),
            Some("matrix-worker-long-turn.service".into()),
            sample_identity("long-turn", LeaseVendor::Anthropic),
            t0,
            u64::MAX,
        )
        .unwrap();
        reg.register_fresh_lease(
            "browser:long-tab".into(),
            Some("matrix-browser-long-tab.service".into()),
            sample_identity("long-tab", LeaseVendor::Google),
            t0,
            u64::MAX,
        )
        .unwrap();

        // Drive 130 ticks x 30s = 3,900s (> 1 hour) while Controller is disconnected.
        let mut now = t0;
        for _tick in 0..130 {
            now += 30;
            let fenced = reg.revalidate_all_active(
                now,
                true,
                Some(ip),
                Some("ipv4:40.160.141.233"),
                Some(&floor_digest),
                false,
            );
            assert!(
                fenced.is_empty(),
                "healthy leases must never fence at t={now} (fenced={fenced:?})"
            );
        }
        assert!(isolated.lock().is_empty());
        assert!(!reg.is_fenced("worker:long-turn"));
        assert!(!reg.is_fenced("browser:long-tab"));
        assert!(
            reg.authorize_operation_in_mode(
                "worker:long-turn",
                LocalOperationKind::ContinueExistingStream,
                now + 30,
                EnforcementMode::Active,
            )
            .is_ok()
        );
        assert!(
            reg.authorize_operation_in_mode(
                "browser:long-tab",
                LocalOperationKind::ContinueExistingStream,
                now + 30,
                EnforcementMode::Active,
            )
            .is_ok()
        );
    }

    #[tokio::test]
    async fn active_mode_never_isolates_ordinary_or_host_cgroup_confined_workers() {
        let isolated = Arc::new(Mutex::new(
            Vec::<(String, Option<String>, FenceReason)>::new(),
        ));
        let sink = Arc::clone(&isolated);
        resident_leases().set_isolation_hook(Some(Arc::new(move |key, unit, reason| {
            sink.lock()
                .push((key.to_owned(), Some(unit.to_owned()), reason));
        })));

        let ord_id = "sess-r2-ordinary-codex";
        let cgroup_id = "sess-r2-cgroup-protected";
        let bad_id = "sess-r2-unconfined-protected";

        TEST_P10_MACHINE_MODE
            .scope(EnforcementMode::Active, async {
                super::super::TEST_ADMITTED_VENDOR
                    .scope("anthropic", async {
                        // 1. Ordinary worker (codex) with unit_verified=false must NOT be isolated.
                        observe_worker_unit_confinement(
                            ord_id,
                            "matrix-worker-ord.service",
                            Some("codex"),
                            false,
                            false,
                        );
                        assert!(worker_lease_allows_prompt(ord_id, "codex"));

                        // 2. Protected worker with verified host-cgroup confinement (omitting
                        //    unit RestrictAddressFamilies) must register its lease and NOT isolate.
                        observe_worker_unit_confinement(
                            cgroup_id,
                            "matrix-worker-cgroup.service",
                            Some("claude-code"),
                            false,
                            true,
                        );
                        assert!(worker_lease_allows_prompt(cgroup_id, "claude-code"));

                        // 3. Protected worker with BOTH unit and host-cgroup confinement failed MUST isolate.
                        observe_worker_unit_confinement(
                            bad_id,
                            "matrix-worker-bad.service",
                            Some("claude-code"),
                            false,
                            false,
                        );
                        assert!(!worker_lease_allows_prompt(bad_id, "claude-code"));
                    })
                    .await;
            })
            .await;

        let events = isolated.lock().clone();
        assert!(
            !events.iter().any(|(k, _, _)| k.contains(ord_id)),
            "ordinary codex worker must never be isolated: {events:?}"
        );
        assert!(
            !events.iter().any(|(k, _, _)| k.contains(cgroup_id)),
            "host-cgroup-confined worker must never be isolated: {events:?}"
        );
        assert!(
            events
                .iter()
                .any(|(k, _, r)| k.contains(bad_id) && *r == FenceReason::ConfinementProbeFailed),
            "unconfined protected worker must be isolated: {events:?}"
        );

        resident_leases().set_isolation_hook(None);
        remove_worker_lease(ord_id);
        remove_worker_lease(cgroup_id);
        remove_worker_lease(bad_id);
    }

    #[tokio::test]
    async fn active_mode_adopted_browser_registers_lease_and_reopens_cleanly() {
        let instance_id = "brw-r2-adopted-1";
        let unit = "matrix-browser-adopted-1.service";
        remove_browser_lease(instance_id);

        TEST_P10_MACHINE_MODE
            .scope(EnforcementMode::Active, async {
                super::super::TEST_ADMITTED_VENDOR
                    .scope("google", async {
                        // Before adoption registers a lease, Active reuse fails closed.
                        assert!(check_browser_admission(instance_id, true, true).is_err());

                        // Adoption registers the surviving browser's lease.
                        register_browser_lease(instance_id, unit, true);

                        // Reopen now succeeds in Active mode and stays covered by the watchdog.
                        assert!(check_browser_admission(instance_id, true, true).is_ok());
                        assert!(resident_leases().has_lease(&browser_lease_key(instance_id)));

                        // Explicit revocation fences the adopted browser immediately.
                        resident_leases().revoke_lease(&browser_lease_key(instance_id));
                        assert!(check_browser_admission(instance_id, true, true).is_err());
                    })
                    .await;
            })
            .await;

        remove_browser_lease(instance_id);
    }
}
