//! Machine-side local `LeaseEpoch` supervisor (`CLOCK_BOOTTIME` monotonic clock),
//! Option 2A interactive colocated Google worker boundary, and independent local
//! floor refusal against forged positive Controller decisions (`req-v2a102`,
//! `req-v2a103`, `req-v2a105`).
//!
//! - 30-second local revalidation cadence, 90-second lease expiry, capped by
//!   earliest authority expiry.
//! - Continuing an already-admitted active lease requires no Controller
//!   connection and can never mint new work.
//! - Failed confinement probe, IPv4 address or route drift, local floor digest
//!   change, or explicit revocation immediately latches the fence, isolates I/O,
//!   and stops the process if isolation cannot be maintained.
//! - Local stop, hibernate, wipe, and tombstone cleanup remain permitted even
//!   after fencing; remote logout requires fresh admission.

// Kept default-off behind P10-B capability/freeze cutover; live resident
// supervisor wiring activates in the explicit cutover step.
#![allow(dead_code)]

use super::super::{Policy, Vendor, observation};
use anyhow::{Context as _, Result, ensure};
use std::net::Ipv4Addr;

/// Mandatory local revalidation interval on `CLOCK_BOOTTIME`.
pub const REVALIDATION_INTERVAL_SECS: u64 = 30;
/// Maximum lease lifetime on `CLOCK_BOOTTIME` without renewal.
pub const LEASE_EXPIRY_SECS: u64 = 90;

/// Monotonic `CLOCK_BOOTTIME` source (advances across host suspend; never wall-clock).
pub trait BoottimeClock: Send + Sync {
    fn now_boottime_secs(&self) -> Result<u64>;
}

/// Safe Linux `CLOCK_BOOTTIME` reader backed by `/proc/uptime`
/// (`ktime_get_boottime_ts64` in the Linux kernel).
#[derive(Clone, Copy, Debug, Default)]
pub struct LinuxBoottimeClock;

/// Parse integer seconds from `/proc/uptime` (first field is `CLOCK_BOOTTIME`).
pub fn parse_proc_uptime_boottime_secs(raw: &str) -> Result<u64> {
    let first = raw
        .split_whitespace()
        .next()
        .context("empty /proc/uptime")?;
    let (secs_part, frac_part) = first.split_once('.').unwrap_or((first, "0"));
    ensure!(
        !secs_part.is_empty()
            && secs_part.bytes().all(|b| b.is_ascii_digit())
            && !frac_part.is_empty()
            && frac_part.bytes().all(|b| b.is_ascii_digit()),
        "malformed /proc/uptime boottime value"
    );
    secs_part
        .parse::<u64>()
        .context("overflow parsing /proc/uptime boottime seconds")
}

impl BoottimeClock for LinuxBoottimeClock {
    fn now_boottime_secs(&self) -> Result<u64> {
        ensure!(
            cfg!(target_os = "linux"),
            "CLOCK_BOOTTIME unavailable on non-Linux host"
        );
        let raw = std::fs::read_to_string("/proc/uptime")
            .context("reading /proc/uptime for CLOCK_BOOTTIME")?;
        parse_proc_uptime_boottime_secs(&raw)
    }
}

/// Protected vendor family tracked on the Machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseVendor {
    Anthropic,
    Google,
    Deepseek,
    Ordinary,
}

impl LeaseVendor {
    fn floor_vendor(self) -> Option<Vendor> {
        match self {
            Self::Anthropic => Some(Vendor::Anthropic),
            Self::Google => Some(Vendor::Google),
            Self::Deepseek | Self::Ordinary => None,
        }
    }
}

/// Immutable identity pinned when a Machine lease epoch begins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineLeaseIdentity {
    pub instance_id: String,
    pub boot_id: String,
    pub epoch: u64,
    pub admission_id: String,
    pub floor_digest: String,
    pub pinned_ipv4: Ipv4Addr,
    pub route_signature: String,
    pub vendor: LeaseVendor,
    pub option_2a_eligible: bool,
}

/// Local Machine probe evaluated every <= 30s on `CLOCK_BOOTTIME`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalRevalidationProbe {
    pub boot_id: String,
    pub epoch: u64,
    pub confinement_ok: bool,
    pub current_ipv4: Ipv4Addr,
    pub current_route_signature: String,
    pub current_floor_digest: String,
    pub authority_expiry_boottime_secs: u64,
    pub hard_limits_ok: bool,
    pub grant_valid: bool,
    /// Intentionally NOT required to continue an already-admitted active lease;
    /// new work still requires fresh Controller admission.
    pub controller_connected: bool,
}

/// Terminal reason a Machine lease epoch latched its fence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FenceReason {
    LeaseExpired,
    ConfinementProbeFailed,
    AddressOrRouteDrift,
    LocalFloorChanged,
    ExplicitRevocation,
    BootOrEpochMismatch,
    AuthorityExpired,
    HardLimitOrGrantInvalid,
    ClockUnavailable,
    NewWorkRequiresControllerAdmission,
    RemoteLogoutRequiresFreshAdmission,
}

/// Watchdog decision emitted after revalidation, deadline check, or revocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchdogAction {
    ContinueActive,
    FencedIsolateIo {
        reason: FenceReason,
        stop_if_unisolatable: bool,
    },
}

/// Local operations evaluated against an active or fenced Machine lease.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalOperationKind {
    ContinueExistingStream,
    MintNewWork,
    LocalStop,
    LocalHibernate,
    LocalWipe,
    LocalTombstoneCleanup,
    RemoteLogout,
}

/// Local Machine `LeaseEpoch` supervisor backed by `CLOCK_BOOTTIME`.
///
/// Once fenced, the latch is permanent for this epoch even if local conditions
/// later recover; a fresh admission and incremented epoch are required.
#[derive(Clone, Debug)]
pub struct LeaseEpochSupervisor {
    identity: MachineLeaseIdentity,
    last_revalidated_at: u64,
    deadline: u64,
    earliest_authority_expiry: u64,
    fenced_reason: Option<FenceReason>,
    io_isolated: bool,
    process_stopped: bool,
}

impl LeaseEpochSupervisor {
    /// Start monitoring a newly admitted lease epoch at `now_boottime`.
    pub fn start(
        identity: MachineLeaseIdentity,
        now_boottime: u64,
        earliest_authority_expiry: u64,
    ) -> Result<Self> {
        ensure!(
            !identity.instance_id.is_empty()
                && !identity.boot_id.is_empty()
                && !identity.admission_id.is_empty()
                && !identity.floor_digest.is_empty()
                && !identity.route_signature.is_empty()
                && identity.epoch > 0
                && observation::valid_address(identity.pinned_ipv4),
            "invalid machine lease identity"
        );
        ensure!(
            earliest_authority_expiry > now_boottime,
            "authority already expired before lease start"
        );
        let deadline = now_boottime
            .saturating_add(LEASE_EXPIRY_SECS)
            .min(earliest_authority_expiry);
        Ok(Self {
            identity,
            last_revalidated_at: now_boottime,
            deadline,
            earliest_authority_expiry,
            fenced_reason: None,
            io_isolated: false,
            process_stopped: false,
        })
    }

    pub fn identity(&self) -> &MachineLeaseIdentity {
        &self.identity
    }

    pub fn deadline_boottime(&self) -> u64 {
        self.deadline
    }

    pub fn next_revalidation_boottime(&self) -> u64 {
        self.last_revalidated_at
            .saturating_add(REVALIDATION_INTERVAL_SECS)
            .min(self.deadline)
    }

    pub fn is_fenced(&self) -> bool {
        self.fenced_reason.is_some()
    }

    pub fn fenced_reason(&self) -> Option<FenceReason> {
        self.fenced_reason
    }

    pub fn io_isolated(&self) -> bool {
        self.io_isolated
    }

    pub fn process_stopped(&self) -> bool {
        self.process_stopped
    }

    fn latch_fence(&mut self, reason: FenceReason) -> WatchdogAction {
        let latched = *self.fenced_reason.get_or_insert(reason);
        self.deadline = 0;
        self.io_isolated = true;
        WatchdogAction::FencedIsolateIo {
            reason: latched,
            stop_if_unisolatable: true,
        }
    }

    /// Revalidate using an injected [`BoottimeClock`]. Clock failure fails closed.
    pub fn revalidate_with_clock(
        &mut self,
        clock: &dyn BoottimeClock,
        probe: &LocalRevalidationProbe,
    ) -> WatchdogAction {
        let Ok(now) = clock.now_boottime_secs() else {
            return self.latch_fence(FenceReason::ClockUnavailable);
        };
        self.revalidate(now, probe)
    }

    /// Perform local revalidation on monotonic `CLOCK_BOOTTIME`.
    ///
    /// `REVALIDATION_INTERVAL_SECS` (30s) is the scheduled revalidation cadence
    /// while `self.deadline` (90s, capped by `earliest_authority_expiry`) is
    /// the fencing limit, so normal timer jitter does not fence a healthy lease.
    /// Controller disconnection does NOT fence an already-admitted confined
    /// lease; local confinement failure, address/route drift, floor digest
    /// change, authority expiry, or reaching the deadline immediately latches.
    pub fn revalidate(
        &mut self,
        now_boottime: u64,
        probe: &LocalRevalidationProbe,
    ) -> WatchdogAction {
        if let Some(reason) = self.fenced_reason {
            return WatchdogAction::FencedIsolateIo {
                reason,
                stop_if_unisolatable: true,
            };
        }
        let _controller_not_required_for_continuation = probe.controller_connected;
        if probe.boot_id != self.identity.boot_id || probe.epoch != self.identity.epoch {
            return self.latch_fence(FenceReason::BootOrEpochMismatch);
        }
        if !probe.confinement_ok {
            return self.latch_fence(FenceReason::ConfinementProbeFailed);
        }
        if !observation::valid_address(probe.current_ipv4)
            || probe.current_ipv4 != self.identity.pinned_ipv4
            || probe.current_route_signature != self.identity.route_signature
        {
            return self.latch_fence(FenceReason::AddressOrRouteDrift);
        }
        if probe.current_floor_digest != self.identity.floor_digest {
            return self.latch_fence(FenceReason::LocalFloorChanged);
        }
        if !probe.hard_limits_ok || !probe.grant_valid {
            return self.latch_fence(FenceReason::HardLimitOrGrantInvalid);
        }
        if now_boottime < self.last_revalidated_at {
            return self.latch_fence(FenceReason::ClockUnavailable);
        }
        if now_boottime >= self.deadline {
            return self.latch_fence(FenceReason::LeaseExpired);
        }
        self.earliest_authority_expiry = self
            .earliest_authority_expiry
            .min(probe.authority_expiry_boottime_secs);
        self.deadline = now_boottime
            .saturating_add(LEASE_EXPIRY_SECS)
            .min(self.earliest_authority_expiry);
        self.last_revalidated_at = now_boottime;
        if now_boottime >= self.deadline {
            return self.latch_fence(FenceReason::AuthorityExpired);
        }
        WatchdogAction::ContinueActive
    }

    /// Independent local watchdog tick that fences I/O at expiry even if the
    /// resident stops driving revalidations.
    pub fn check_watchdog_deadline(&mut self, now_boottime: u64) -> WatchdogAction {
        if let Some(reason) = self.fenced_reason {
            return WatchdogAction::FencedIsolateIo {
                reason,
                stop_if_unisolatable: true,
            };
        }
        if now_boottime < self.last_revalidated_at || now_boottime >= self.deadline {
            return self.latch_fence(FenceReason::LeaseExpired);
        }
        WatchdogAction::ContinueActive
    }

    /// Immediately fence the lease on explicit revocation without waiting for expiry.
    pub fn revoke(&mut self) -> WatchdogAction {
        self.latch_fence(FenceReason::ExplicitRevocation)
    }

    /// Record whether I/O isolation succeeded after fencing; if isolation cannot
    /// be maintained, immediately stop the process.
    pub fn enforce_isolation(&mut self, isolation_maintained: bool) {
        if self.is_fenced() && !isolation_maintained {
            self.process_stopped = true;
        }
    }

    /// Check whether a local operation is allowed under this lease epoch.
    ///
    /// Local stop, hibernate, wipe, and tombstone cleanup are ALWAYS preserved.
    /// Continuing a lease can NEVER mint new work or perform remote logout.
    pub fn authorize_local_operation(
        &self,
        op: LocalOperationKind,
        now_boottime: u64,
    ) -> Result<(), FenceReason> {
        match op {
            LocalOperationKind::LocalStop
            | LocalOperationKind::LocalHibernate
            | LocalOperationKind::LocalWipe
            | LocalOperationKind::LocalTombstoneCleanup => Ok(()),
            LocalOperationKind::MintNewWork => Err(FenceReason::NewWorkRequiresControllerAdmission),
            LocalOperationKind::RemoteLogout => {
                Err(FenceReason::RemoteLogoutRequiresFreshAdmission)
            }
            LocalOperationKind::ContinueExistingStream => {
                if let Some(reason) = self.fenced_reason {
                    return Err(reason);
                }
                if now_boottime < self.last_revalidated_at || now_boottime >= self.deadline {
                    return Err(FenceReason::LeaseExpired);
                }
                Ok(())
            }
        }
    }
}

/// Machine-side Option 2A interactive colocated Google worker attestation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Option2AGoogleContext {
    pub vendor: LeaseVendor,
    pub host_is_hawk_or_falcon: bool,
    pub opted_in_single_user: bool,
    pub direct_native_colocated: bool,
    pub interactive: bool,
    pub is_child_session: bool,
    pub is_browser: bool,
    pub is_automation: bool,
    pub is_fork: bool,
    pub is_managed_child: bool,
    pub is_managed_read_only: bool,
    pub is_read_only_subagent: bool,
    pub is_swarm_or_workflow: bool,
    pub cgroup_v2_ipv6_firewall_verified: bool,
    pub membership_verified: bool,
    pub negative_probe_verified: bool,
    pub bound_owner: String,
    pub requested_owner: String,
    pub bound_account: String,
    pub requested_account: String,
    pub bound_custody_home: String,
    pub requested_custody_home: String,
}

/// Verify whether a Machine launch qualifies for the narrow `Option 2A`
/// `NoPublicIpv6` interactive colocated Google worker exception (`req-v2a102`,
/// `req-v2a105`). Refuses any transfer to child sessions, browsers, Automations,
/// forks, managed children, `managed-read-only`, or swapped owner/Account/home.
pub fn validate_option_2a_google_worker(ctx: &Option2AGoogleContext) -> Result<(), &'static str> {
    if ctx.vendor != LeaseVendor::Google {
        return Err("option_2a_non_google_vendor");
    }
    if !ctx.host_is_hawk_or_falcon {
        return Err("option_2a_host_ineligible");
    }
    if !(ctx.opted_in_single_user && ctx.direct_native_colocated && ctx.interactive) {
        return Err("option_2a_requires_interactive_colocated_opt_in");
    }
    if ctx.is_child_session
        || ctx.is_browser
        || ctx.is_automation
        || ctx.is_fork
        || ctx.is_managed_child
        || ctx.is_managed_read_only
        || ctx.is_read_only_subagent
        || ctx.is_swarm_or_workflow
    {
        return Err("option_2a_cannot_transfer_to_isolated_or_child_role");
    }
    if !(ctx.cgroup_v2_ipv6_firewall_verified
        && ctx.membership_verified
        && ctx.negative_probe_verified)
    {
        return Err("option_2a_missing_no_public_ipv6_proof");
    }
    if ctx.bound_owner.is_empty()
        || ctx.bound_account.is_empty()
        || ctx.bound_custody_home.is_empty()
        || ctx.bound_owner != ctx.requested_owner
        || ctx.bound_account != ctx.requested_account
        || ctx.bound_custody_home != ctx.requested_custody_home
    {
        return Err("option_2a_custody_binding_substitution_refused");
    }
    Ok(())
}

/// Independently validate a Machine's local `machine-floor.toml` policy against
/// a requested vendor and observed route IPv4, deliberately ignoring any forged
/// positive Controller decision (`controller_claimed_allow`).
pub fn verify_independent_machine_floor_toml(
    machine_floor_toml: &str,
    enrollment_key_sha256: &str,
    vendor: LeaseVendor,
    observed_ipv4: Ipv4Addr,
    controller_claimed_allow: bool,
) -> Result<()> {
    let _ignored_controller_allow = controller_claimed_allow;
    let policy = Policy::parse(machine_floor_toml, enrollment_key_sha256)?;
    if let Some(floor_vendor) = vendor.floor_vendor() {
        ensure!(
            policy.allows(floor_vendor, observed_ipv4),
            "machine_floor_local_denial_overrides_controller_allow"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct FakeBoottimeClock(AtomicU64);

    impl FakeBoottimeClock {
        fn new(initial: u64) -> Self {
            Self(AtomicU64::new(initial))
        }
        fn set(&self, secs: u64) {
            self.0.store(secs, Ordering::SeqCst);
        }
    }

    impl BoottimeClock for FakeBoottimeClock {
        fn now_boottime_secs(&self) -> Result<u64> {
            Ok(self.0.load(Ordering::SeqCst))
        }
    }

    fn base_identity() -> MachineLeaseIdentity {
        MachineLeaseIdentity {
            instance_id: "inst-1".into(),
            boot_id: "boot-aaa".into(),
            epoch: 1,
            admission_id: "adm-1".into(),
            floor_digest: "a".repeat(64),
            pinned_ipv4: Ipv4Addr::new(192, 0, 2, 42),
            route_signature: "eth0:192.0.2.1".into(),
            vendor: LeaseVendor::Anthropic,
            option_2a_eligible: false,
        }
    }

    fn base_probe() -> LocalRevalidationProbe {
        LocalRevalidationProbe {
            boot_id: "boot-aaa".into(),
            epoch: 1,
            confinement_ok: true,
            current_ipv4: Ipv4Addr::new(192, 0, 2, 42),
            current_route_signature: "eth0:192.0.2.1".into(),
            current_floor_digest: "a".repeat(64),
            authority_expiry_boottime_secs: 500,
            hard_limits_ok: true,
            grant_valid: true,
            controller_connected: false,
        }
    }

    #[test]
    fn parse_proc_uptime_boottime_strict() {
        assert_eq!(
            parse_proc_uptime_boottime_secs("12345.67 98765.43\n").unwrap(),
            12345
        );
        assert_eq!(parse_proc_uptime_boottime_secs("0.00 0.00").unwrap(), 0);
        assert!(parse_proc_uptime_boottime_secs("").is_err());
        assert!(parse_proc_uptime_boottime_secs("-5.00 0.00").is_err());
        assert!(parse_proc_uptime_boottime_secs("abc.12 0.00").is_err());
        if cfg!(target_os = "linux") {
            assert!(LinuxBoottimeClock.now_boottime_secs().is_ok());
        }
    }

    #[test]
    fn controller_outage_over_90s_survives_via_30s_local_revalidation_without_minting_new_work() {
        let clock = FakeBoottimeClock::new(100);
        let mut sup = LeaseEpochSupervisor::start(base_identity(), 100, 260).unwrap();
        assert_eq!(sup.deadline_boottime(), 190);
        let probe = base_probe(); // controller_connected = false

        // Revalidate every 30s across >90s of Controller outage (t = 130, 160, 190, 220).
        for t in [130, 160, 190, 220] {
            clock.set(t);
            assert_eq!(
                sup.revalidate_with_clock(&clock, &probe),
                WatchdogAction::ContinueActive
            );
            assert_eq!(
                sup.authorize_local_operation(LocalOperationKind::ContinueExistingStream, t),
                Ok(())
            );
            // Continuing an active lease can NEVER mint new work or remote logout.
            assert_eq!(
                sup.authorize_local_operation(LocalOperationKind::MintNewWork, t),
                Err(FenceReason::NewWorkRequiresControllerAdmission)
            );
            assert_eq!(
                sup.authorize_local_operation(LocalOperationKind::RemoteLogout, t),
                Err(FenceReason::RemoteLogoutRequiresFreshAdmission)
            );
        }
        // Deadline is capped at earliest authority expiry (260), not 220 + 90 = 310.
        assert_eq!(sup.deadline_boottime(), 260);

        // At t = 250, still valid; at t = 260 (authority expiry), watchdog fences immediately.
        clock.set(250);
        assert_eq!(
            sup.revalidate_with_clock(&clock, &probe),
            WatchdogAction::ContinueActive
        );
        assert_eq!(sup.deadline_boottime(), 260);
        clock.set(260);
        assert_eq!(
            sup.check_watchdog_deadline(260),
            WatchdogAction::FencedIsolateIo {
                reason: FenceReason::LeaseExpired,
                stop_if_unisolatable: true,
            }
        );
        assert!(sup.is_fenced());
        assert_eq!(sup.fenced_reason(), Some(FenceReason::LeaseExpired));
        assert_eq!(sup.identity().admission_id, "adm-1");
        assert!(sup.io_isolated());
        // Local cleanup operations remain permitted after fencing.
        for cleanup in [
            LocalOperationKind::LocalStop,
            LocalOperationKind::LocalHibernate,
            LocalOperationKind::LocalWipe,
            LocalOperationKind::LocalTombstoneCleanup,
        ] {
            assert_eq!(sup.authorize_local_operation(cleanup, 260), Ok(()));
        }
        assert_eq!(
            sup.authorize_local_operation(LocalOperationKind::ContinueExistingStream, 260),
            Err(FenceReason::LeaseExpired)
        );
    }

    #[test]
    fn late_revalidation_jitter_within_90s_renews_cleanly_while_deadline_fences() {
        let mut sup = LeaseEpochSupervisor::start(base_identity(), 100, 300).unwrap();
        assert_eq!(sup.next_revalidation_boottime(), 130);
        assert_eq!(sup.deadline_boottime(), 190);
        let probe = base_probe();

        // Normal timer jitter: +31s and +45s elapsed while still < 90s deadline renew cleanly.
        assert_eq!(sup.revalidate(131, &probe), WatchdogAction::ContinueActive);
        assert_eq!(sup.deadline_boottime(), 221);
        assert_eq!(sup.next_revalidation_boottime(), 161);

        assert_eq!(sup.revalidate(176, &probe), WatchdogAction::ContinueActive);
        assert_eq!(sup.deadline_boottime(), 266);

        // Even +89s elapsed (< 90s deadline) still renews cleanly and caps at authority_expiry (300).
        assert_eq!(sup.revalidate(265, &probe), WatchdogAction::ContinueActive);
        assert_eq!(sup.deadline_boottime(), 300);

        // At authority_expiry (now == deadline == 300), revalidation fences immediately.
        assert_eq!(
            sup.revalidate(300, &probe),
            WatchdogAction::FencedIsolateIo {
                reason: FenceReason::LeaseExpired,
                stop_if_unisolatable: true,
            }
        );

        // Separate lease reaching the 90s lease deadline without revalidation fences immediately.
        let mut sup90 = LeaseEpochSupervisor::start(base_identity(), 100, 500).unwrap();
        assert_eq!(
            sup90.revalidate(190, &probe),
            WatchdogAction::FencedIsolateIo {
                reason: FenceReason::LeaseExpired,
                stop_if_unisolatable: true,
            }
        );

        // Backward clock jump fences immediately.
        let mut sup_back = LeaseEpochSupervisor::start(base_identity(), 100, 500).unwrap();
        assert_eq!(
            sup_back.revalidate(99, &probe),
            WatchdogAction::FencedIsolateIo {
                reason: FenceReason::ClockUnavailable,
                stop_if_unisolatable: true,
            }
        );
    }

    #[test]
    fn watchdog_fences_at_90s_if_resident_dies_and_stops_when_isolation_fails() {
        let mut sup = LeaseEpochSupervisor::start(base_identity(), 1000, 5000).unwrap();
        assert_eq!(
            sup.check_watchdog_deadline(1089),
            WatchdogAction::ContinueActive
        );
        assert_eq!(
            sup.check_watchdog_deadline(1090),
            WatchdogAction::FencedIsolateIo {
                reason: FenceReason::LeaseExpired,
                stop_if_unisolatable: true,
            }
        );
        assert!(!sup.process_stopped());
        sup.enforce_isolation(false);
        assert!(sup.process_stopped());
    }

    #[test]
    fn drift_probe_failure_floor_change_and_revocation_latch_fence_permanently() {
        // 1. Confinement probe failure
        let mut sup = LeaseEpochSupervisor::start(base_identity(), 10, 500).unwrap();
        let mut bad = base_probe();
        bad.confinement_ok = false;
        assert_eq!(
            sup.revalidate(20, &bad),
            WatchdogAction::FencedIsolateIo {
                reason: FenceReason::ConfinementProbeFailed,
                stop_if_unisolatable: true,
            }
        );
        // Latch cannot clear even when probe later recovers.
        assert_eq!(
            sup.revalidate(25, &base_probe()),
            WatchdogAction::FencedIsolateIo {
                reason: FenceReason::ConfinementProbeFailed,
                stop_if_unisolatable: true,
            }
        );

        // 2. IPv4 / route drift
        let mut sup = LeaseEpochSupervisor::start(base_identity(), 10, 500).unwrap();
        let mut drift = base_probe();
        drift.current_ipv4 = Ipv4Addr::new(198, 51, 100, 9);
        assert_eq!(
            sup.revalidate(20, &drift),
            WatchdogAction::FencedIsolateIo {
                reason: FenceReason::AddressOrRouteDrift,
                stop_if_unisolatable: true,
            }
        );

        // 3. Local floor file digest change
        let mut sup = LeaseEpochSupervisor::start(base_identity(), 10, 500).unwrap();
        let mut changed = base_probe();
        changed.current_floor_digest = "b".repeat(64);
        assert_eq!(
            sup.revalidate(20, &changed),
            WatchdogAction::FencedIsolateIo {
                reason: FenceReason::LocalFloorChanged,
                stop_if_unisolatable: true,
            }
        );

        // 4. Explicit revocation
        let mut sup = LeaseEpochSupervisor::start(base_identity(), 10, 500).unwrap();
        assert_eq!(
            sup.revoke(),
            WatchdogAction::FencedIsolateIo {
                reason: FenceReason::ExplicitRevocation,
                stop_if_unisolatable: true,
            }
        );
    }

    #[test]
    fn option_2a_interactive_google_worker_never_transfers_to_restricted_roles() {
        let base = Option2AGoogleContext {
            vendor: LeaseVendor::Google,
            host_is_hawk_or_falcon: true,
            opted_in_single_user: true,
            direct_native_colocated: true,
            interactive: true,
            is_child_session: false,
            is_browser: false,
            is_automation: false,
            is_fork: false,
            is_managed_child: false,
            is_managed_read_only: false,
            is_read_only_subagent: false,
            is_swarm_or_workflow: false,
            cgroup_v2_ipv6_firewall_verified: true,
            membership_verified: true,
            negative_probe_verified: true,
            bound_owner: "alice".into(),
            requested_owner: "alice".into(),
            bound_account: "acct-google-1".into(),
            requested_account: "acct-google-1".into(),
            bound_custody_home: "/home/alice/google-1".into(),
            requested_custody_home: "/home/alice/google-1".into(),
        };
        assert_eq!(validate_option_2a_google_worker(&base), Ok(()));

        for mutate in [
            |c: &mut Option2AGoogleContext| c.is_child_session = true,
            |c: &mut Option2AGoogleContext| c.is_browser = true,
            |c: &mut Option2AGoogleContext| c.is_automation = true,
            |c: &mut Option2AGoogleContext| c.is_fork = true,
            |c: &mut Option2AGoogleContext| c.is_managed_child = true,
            |c: &mut Option2AGoogleContext| c.is_managed_read_only = true,
            |c: &mut Option2AGoogleContext| c.is_read_only_subagent = true,
            |c: &mut Option2AGoogleContext| c.is_swarm_or_workflow = true,
            |c: &mut Option2AGoogleContext| c.requested_owner = "bob".into(),
            |c: &mut Option2AGoogleContext| c.requested_account = "acct-google-2".into(),
            |c: &mut Option2AGoogleContext| c.requested_custody_home = "/home/alice/other".into(),
            |c: &mut Option2AGoogleContext| c.negative_probe_verified = false,
            |c: &mut Option2AGoogleContext| c.vendor = LeaseVendor::Anthropic,
        ] {
            let mut case = base.clone();
            mutate(&mut case);
            assert!(validate_option_2a_google_worker(&case).is_err());
        }
    }

    #[test]
    fn hawk_falcon_machine_floor_refuses_forged_positive_controller_anthropic_allow() {
        let key = "a".repeat(64);
        let hawk_floor = format!(
            "version = 1\nenrollment_key_sha256 = \"{key}\"\ndeny_vendors = [\"anthropic\"]\n\
             [vendor.google]\nrequire_network = \"ipv4_only_v1\"\n"
        );
        // Even with controller_claimed_allow = true, Hawk/Falcon MUST refuse Anthropic locally.
        assert!(
            verify_independent_machine_floor_toml(
                &hawk_floor,
                &key,
                LeaseVendor::Anthropic,
                Ipv4Addr::new(192, 168, 1, 10),
                true,
            )
            .is_err()
        );
        // Local Google remains allowed on Hawk/Falcon under the same floor.
        for allowed_vendor in [
            LeaseVendor::Google,
            LeaseVendor::Deepseek,
            LeaseVendor::Ordinary,
        ] {
            assert!(
                verify_independent_machine_floor_toml(
                    &hawk_floor,
                    &key,
                    allowed_vendor,
                    Ipv4Addr::new(192, 168, 1, 10),
                    true,
                )
                .is_ok()
            );
        }
    }
}
