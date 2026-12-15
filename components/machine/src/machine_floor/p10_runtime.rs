//! Machine-side P10-B2 runtime bridge uniting:
//! - independent local `machine-floor.toml` verification (surviving forged
//!   positive Controller decisions),
//! - sealed [`MachineGate`] enforcement (`crate::matrix_policy_floor`),
//! - 90-second `CLOCK_BOOTTIME` [`LeaseEpochSupervisor`] leases with 30-second
//!   local revalidation and immediate fencing on local confinement/route/floor
//!   drift or explicit revocation,
//! - strict `Option 2A` non-transferability (`req-v2a102`, `req-v2a105`).
//!
//! P10 live cutover remains default-off (`EnforcementMode::DefaultOff`),
//! preserving 100% of existing P3 `machine_floor` denials.

use super::process::lease_watchdog::{
    BoottimeClock, FenceReason, LeaseEpochSupervisor, LeaseVendor, LinuxBoottimeClock,
    LocalOperationKind, LocalRevalidationProbe, MachineLeaseIdentity, Option2AGoogleContext,
    WatchdogAction, validate_option_2a_google_worker, verify_independent_machine_floor_toml,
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
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU8, Ordering};

const MODE_DEFAULT_OFF: u8 = 0;
const MODE_ACTIVE: u8 = 1;

static P10_MACHINE_MODE: AtomicU8 = AtomicU8::new(MODE_DEFAULT_OFF);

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

/// Explicitly set the Machine-side P10 enforcement mode (never enabled by default).
#[allow(dead_code)]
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

/// Active Machine lease registry backed by [`LeaseEpochSupervisor`] on
/// monotonic `CLOCK_BOOTTIME`.
#[derive(Default)]
pub struct MachineLeaseRegistry {
    leases: Mutex<BTreeMap<String, LeaseEpochSupervisor>>,
}

impl MachineLeaseRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_lease(
        &self,
        key: String,
        identity: MachineLeaseIdentity,
        now_boottime: u64,
        earliest_authority_expiry: u64,
    ) -> Result<()> {
        let sup = LeaseEpochSupervisor::start(identity, now_boottime, earliest_authority_expiry)?;
        self.leases.lock().insert(key, sup);
        Ok(())
    }

    #[allow(dead_code)]
    pub fn revalidate_lease(
        &self,
        key: &str,
        clock: &dyn BoottimeClock,
        probe: &LocalRevalidationProbe,
    ) -> Option<WatchdogAction> {
        let mut leases = self.leases.lock();
        let sup = leases.get_mut(key)?;
        Some(sup.revalidate_with_clock(clock, probe))
    }

    #[allow(dead_code)]
    pub fn tick_watchdog(&self, key: &str, now_boottime: u64) -> Option<WatchdogAction> {
        let mut leases = self.leases.lock();
        let sup = leases.get_mut(key)?;
        Some(sup.check_watchdog_deadline(now_boottime))
    }

    /// Immediately fence one lease on explicit revocation without waiting for
    /// Controller expiry.
    pub fn revoke_lease(&self, key: &str) -> Option<WatchdogAction> {
        let mut leases = self.leases.lock();
        let sup = leases.get_mut(key)?;
        Some(sup.revoke())
    }

    /// Immediately fence every active lease whose confinement probe failed or
    /// whose pinned IPv4, route signature, or local floor digest drifted.
    ///
    /// Controller disconnect alone does NOT call this: active confined turns
    /// keep running via local 30s `CLOCK_BOOTTIME` revalidation while new
    /// admissions/launches/credential releases remain blocked.
    pub fn fence_on_local_drift(
        &self,
        now_boottime: u64,
        confinement_ok: bool,
        current_ipv4: Option<Ipv4Addr>,
        current_route_signature: Option<&str>,
        current_floor_digest: Option<&str>,
    ) -> Vec<(String, FenceReason)> {
        let mut fenced = Vec::new();
        let mut leases = self.leases.lock();
        for (key, sup) in leases.iter_mut() {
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
                current_floor_digest: current_floor_digest.unwrap_or(&id.floor_digest).to_owned(),
                authority_expiry_boottime_secs: sup.deadline_boottime().saturating_add(90),
                hard_limits_ok: true,
                grant_valid: true,
                controller_connected: false,
            };
            if let WatchdogAction::FencedIsolateIo { reason, .. } =
                sup.revalidate(now_boottime, &probe)
            {
                fenced.push((key.clone(), reason));
            }
        }
        fenced
    }

    pub fn authorize_operation(
        &self,
        key: &str,
        op: LocalOperationKind,
        now_boottime: u64,
    ) -> Result<(), FenceReason> {
        let leases = self.leases.lock();
        match leases.get(key) {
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
                LocalOperationKind::ContinueExistingStream => Ok(()),
            },
        }
    }

    pub fn is_fenced(&self, key: &str) -> bool {
        self.leases
            .lock()
            .get(key)
            .is_some_and(LeaseEpochSupervisor::is_fenced)
    }

    #[allow(dead_code)]
    pub fn io_isolated(&self, key: &str) -> bool {
        self.leases
            .lock()
            .get(key)
            .is_some_and(LeaseEpochSupervisor::io_isolated)
    }

    #[allow(dead_code)]
    pub fn remove_lease(&self, key: &str) {
        self.leases.lock().remove(key);
    }
}

static RESIDENT_LEASES: LazyLock<MachineLeaseRegistry> = LazyLock::new(MachineLeaseRegistry::new);

/// Process-wide resident Machine lease registry.
pub fn resident_leases() -> &'static MachineLeaseRegistry {
    &RESIDENT_LEASES
}

/// Notify active resident leases when local confinement probe, route/IPv4, or
/// local `machine-floor.toml` digest drifts. Never called on ordinary Controller
/// WebSocket disconnect so active confined turns survive >90s Controller outage.
pub(crate) fn on_local_drift_or_probe_failure(
    confinement_ok: bool,
    current_ipv4: Option<Ipv4Addr>,
    current_floor_digest: Option<&str>,
) {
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
/// Always preserves 100% of existing P3 `machine_floor` checks. In `DefaultOff`
/// mode, only an explicitly fenced lease blocks launch. In `Active` mode,
/// additionally enforces local floor, witness freshness, and Option 2A boundary.
pub(crate) fn check_worker_launch(
    session: &StartSession,
    has_ipv4_network_policy: bool,
) -> Result<()> {
    let key = worker_lease_key(&session.session_id);
    if resident_leases().is_fenced(&key) {
        bail!("machine_floor_lease_fenced");
    }
    let ctx = option_2a_context_for_worker(session);
    if enforcement_mode() == EnforcementMode::DefaultOff {
        return Ok(());
    }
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
    Ok(())
}

/// Session-agent declaration gate wired into `session_agents.rs`.
pub(crate) fn check_session_agent_declaration(session: &StartSession) -> Result<()> {
    let key = worker_lease_key(&session.session_id);
    if resident_leases().is_fenced(&key) {
        bail!("machine_floor_lease_fenced");
    }
    if enforcement_mode() == EnforcementMode::DefaultOff {
        return Ok(());
    }
    if super::required(&session.provider) {
        super::check(&session.provider)?;
    }
    Ok(())
}

/// Observe worker unit confinement result in `worker_launch.rs::observe_worker_floor`.
/// If unit verification fails for a tracked lease, immediately fence it.
pub(crate) fn observe_worker_unit_confinement(
    session_id: &str,
    provider: Option<&str>,
    verified: bool,
) {
    let key = worker_lease_key(session_id);
    if !verified {
        let _ = resident_leases().revoke_lease(&key);
        return;
    }
    let Some(vendor) = provider.and_then(super::vendor_of) else {
        return;
    };
    if let (Some(digest), Ok(ip), Ok(boot_id), Ok(now)) = (
        super::current_floor_digest(),
        super::witness::address(),
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id"),
        LinuxBoottimeClock.now_boottime_secs(),
    ) {
        let identity = MachineLeaseIdentity {
            instance_id: session_id.to_owned(),
            boot_id: boot_id.trim().to_owned(),
            epoch: 1,
            admission_id: format!("adm-worker-{session_id}"),
            floor_digest: digest,
            pinned_ipv4: ip,
            route_signature: format!("ipv4:{ip}"),
            vendor,
            option_2a_eligible: false,
        };
        let _ = resident_leases().register_lease(key, identity, now, now.saturating_add(3600));
    }
}

/// Prompt delivery check wired into `worker_launch.rs::floor_prompt_allowed`.
/// Refuses delivery immediately if the worker's P10 lease is fenced.
pub(crate) fn worker_lease_allows_prompt(session_id: &str, provider: &str) -> bool {
    let key = worker_lease_key(session_id);
    if resident_leases().is_fenced(&key) {
        return false;
    }
    if enforcement_mode() == EnforcementMode::Active && super::required(provider) {
        if let Ok(now) = LinuxBoottimeClock.now_boottime_secs() {
            if resident_leases()
                .authorize_operation(&key, LocalOperationKind::ContinueExistingStream, now)
                .is_err()
            {
                return false;
            }
        } else {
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
    if is_wipe {
        return Ok(());
    }
    if enforcement_mode() == EnforcementMode::DefaultOff {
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
/// Reusing an existing browser instance whose lease was fenced is refused.
pub(crate) fn check_browser_admission(
    instance_id: &str,
    floor_confined_required: bool,
    is_reuse: bool,
) -> Result<()> {
    let key = browser_lease_key(instance_id);
    if resident_leases().is_fenced(&key) {
        bail!("machine_floor_browser_lease_fenced");
    }
    let ctx = option_2a_context_for_browser();
    debug_assert!(!option_2a_context_is_root_interactive(&ctx));
    if enforcement_mode() == EnforcementMode::DefaultOff {
        return Ok(());
    }
    if floor_confined_required && !super::witness::capable() && !is_reuse {
        bail!("machine_floor_browser_missing_confinement_evidence");
    }
    Ok(())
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
    fn active_confined_turn_survives_controller_disconnect_over_90s_but_fences_immediately_on_drift()
     {
        let registry = MachineLeaseRegistry::new();
        let clock = MockClock(AtomicU64::new(1000));
        let key = worker_lease_key("sess-claude-turn");
        registry
            .register_lease(
                key.clone(),
                sample_identity("sess-claude-turn", LeaseVendor::Anthropic),
                1000,
                1300,
            )
            .unwrap();

        // Simulate >90s Controller disconnect with 30s local CLOCK_BOOTTIME renewals.
        let healthy_offline_probe = LocalRevalidationProbe {
            boot_id: "boot-1111".into(),
            epoch: 1,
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

        // Inject local IPv4 route drift -> immediate fence + IO isolation.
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
            registry.authorize_operation(&key, LocalOperationKind::ContinueExistingStream, 1136),
            Err(FenceReason::AddressOrRouteDrift)
        );
        // Local cleanup operations stay permitted after fencing.
        for op in [
            LocalOperationKind::LocalStop,
            LocalOperationKind::LocalHibernate,
            LocalOperationKind::LocalWipe,
            LocalOperationKind::LocalTombstoneCleanup,
        ] {
            assert_eq!(registry.authorize_operation(&key, op, 1136), Ok(()));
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

    #[test]
    fn fenced_browser_or_worker_lease_immediately_blocks_reuse_and_prompts() {
        let key = browser_lease_key("brw-fenced-1");
        resident_leases()
            .register_lease(
                key.clone(),
                sample_identity("brw-fenced-1", LeaseVendor::Google),
                500,
                900,
            )
            .unwrap();
        assert!(check_browser_admission("brw-fenced-1", true, true).is_ok());
        resident_leases().revoke_lease(&key);
        assert!(check_browser_admission("brw-fenced-1", true, true).is_err());
        resident_leases().remove_lease(&key);

        let wkey = worker_lease_key("sess-fenced-1");
        resident_leases()
            .register_lease(
                wkey.clone(),
                sample_identity("sess-fenced-1", LeaseVendor::Anthropic),
                500,
                900,
            )
            .unwrap();
        assert!(worker_lease_allows_prompt("sess-fenced-1", "claude-code"));
        resident_leases().revoke_lease(&wkey);
        assert!(!worker_lease_allows_prompt("sess-fenced-1", "claude-code"));
        let session = sample_start_session("sess-fenced-1", "claude-code");
        assert!(check_worker_launch(&session, true).is_err());
        assert!(check_session_agent_declaration(&session).is_err());
        resident_leases().remove_lease(&wkey);
    }
}
