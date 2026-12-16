//! Controller-side post-hello `egress_facts` evidence tracking (`req-v2a103`).
//!
//! Tracks authenticated `HostConditions` on Controller monotonic time:
//! - 30s refresh cadence (`EGRESS_REFRESH_CADENCE_SECS`),
//! - 90s hard expiry (`EGRESS_HARD_EXPIRY_SECS`),
//! - replay rejection on duplicate challenge nonces,
//! - immediate invalidation on disconnect, route, boot, enrollment,
//!   generation, or policy change.
//!
//! Live wire framing delegates to [`crate::project_placement::EgressConnection`]
//! so existing Guard A and Guard B behavior stays completely intact.

mod observation {
    use anyhow::Result;
    use base64::Engine;
    use serde::{Deserialize, Serialize};
    use sha2::{Digest, Sha256};
    use std::net::Ipv4Addr;

    pub const PREFIX: &str = "matrix.egress_facts.v1:";

    pub fn valid_address(ip: Ipv4Addr) -> bool {
        !(ip.is_unspecified()
            || ip.is_loopback()
            || ip.is_multicast()
            || ip.is_link_local()
            || ip.is_broadcast())
    }

    pub fn enrollment(key: &str) -> Result<String> {
        let normalized = crate::machine_auth::validate_public_key(key)?;
        let blob = base64::engine::general_purpose::STANDARD.decode(
            normalized
                .split_once(' ')
                .ok_or_else(|| anyhow::anyhow!("missing key"))?
                .1,
        )?;
        Ok(format!("{:x}", Sha256::digest(blob)))
    }

    #[derive(Serialize, Deserialize, Clone)]
    #[serde(deny_unknown_fields)]
    pub struct Facts {
        pub authorized: Authorization,
        pub ipv4_egress: Ipv4Addr,
        pub global_ipv6_route: bool,
        pub floor_file_digest: String,
        pub confinement_capable: bool,
        pub boot_id: String,
        pub observed_at_ms: i64,
    }

    #[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
    #[serde(deny_unknown_fields)]
    pub struct Authorization {
        pub anthropic: bool,
        pub google: bool,
    }

    impl Facts {
        pub fn proof(&self, epoch: &str, challenge: &str) -> Result<Vec<u8>> {
            Ok(serde_json::to_vec(&(PREFIX, epoch, challenge, self))?)
        }
    }

    #[derive(Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Reply {
        pub challenge: String,
        pub facts: Facts,
        pub signature: String,
    }
}

use crate::admission::{Capacity, HostStatus, ObservationKey, Proof};
use crate::machine_transport::RetirementFence;
use crate::matrix_policy_floor::{Condition, NetworkGuarantee};
use crate::project_placement::EgressConnection;
use anyhow::{Context as _, Result, ensure};
use parking_lot::Mutex;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::Ipv4Addr;
use std::sync::{Arc, LazyLock};
use std::time::Instant;

/// Expected post-hello `egress_facts` challenge refresh cadence.
pub const EGRESS_REFRESH_CADENCE_SECS: u64 = 30;
/// Hard expiry for authenticated `egress_facts` on Controller monotonic time.
/// Observations at age 89s pass; age >= 90s expires immediately.
pub const EGRESS_HARD_EXPIRY_SECS: u64 = 90;

/// Protected vendor class evaluated against authenticated egress facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EgressVendor {
    Anthropic,
    Google,
    Ordinary,
}

impl EgressVendor {
    /// Classify a provider or backend selector string for egress evidence checks.
    pub fn from_provider(provider: &str) -> Self {
        let lower = provider.trim().to_ascii_lowercase();
        if lower == "claude-code"
            || lower.starts_with("claude-code.")
            || lower == "matrix-pi-anthropic"
            || lower.starts_with("matrix-pi.anthropic")
            || lower.contains("anthropic")
        {
            Self::Anthropic
        } else if lower == "antigravity"
            || lower.starts_with("antigravity.")
            || lower == "pi-google-ai-ultra"
            || lower == "matrix-pi-gemini"
            || lower.starts_with("matrix-pi-gemini.")
            || lower == "matrix-pi.google"
            || lower.starts_with("matrix-pi.google.")
            || lower.starts_with("matrix-pi-google")
        {
            Self::Google
        } else {
            Self::Ordinary
        }
    }
}

/// Reason an authenticated egress observation was immediately invalidated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EgressInvalidationReason {
    Disconnect,
    RouteChange,
    BootChange,
    EnrollmentChange,
    GenerationChange,
    PolicyChange,
    ConfinementFailed,
    InvalidReply,
    ReplayDetected,
    ChallengeExpired,
}

/// Authenticated post-hello `egress_facts` observation for one Machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EgressObservation {
    pub machine_id: String,
    pub enrollment: String,
    pub connection_epoch: String,
    pub challenge: String,
    pub boot_id: String,
    pub ipv4_egress: Ipv4Addr,
    pub global_ipv6_route: bool,
    pub floor_file_digest: String,
    pub confinement_capable: bool,
    pub authorized_anthropic: bool,
    pub authorized_google: bool,
    pub generation_digest: Option<String>,
    pub policy_revision: u64,
    pub sequence: u64,
    pub observed_monotonic_secs: u64,
}

struct MachineEgressState {
    connection_epoch: String,
    signing_public_key: String,
    enrollment: String,
    policy_revision: u64,
    generation_digest: Option<String>,
    pending_challenge: Option<(String, u64)>,
    used_challenges: HashSet<String>,
    pinned_boot_id: Option<String>,
    pinned_ipv4: Option<Ipv4Addr>,
    pinned_floor_digest: Option<String>,
    sequence: u64,
    observation: Option<EgressObservation>,
    last_invalidation: Option<EgressInvalidationReason>,
    challenge_wake: Arc<tokio::sync::Notify>,
}

/// Monotonic Controller-side registry of authenticated Machine `egress_facts`.
pub struct EgressEvidenceTracker {
    origin: Instant,
    machines: Mutex<HashMap<String, MachineEgressState>>,
}

impl Default for EgressEvidenceTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl EgressEvidenceTracker {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
            machines: Mutex::new(HashMap::new()),
        }
    }

    /// Monotonic Controller seconds since tracker creation.
    pub fn monotonic_secs(&self) -> u64 {
        self.origin.elapsed().as_secs()
    }

    /// Register or replace the active authenticated Machine connection.
    /// Any prior observation is immediately invalidated; enrollment changes are
    /// explicitly flagged.
    pub fn register_connection(
        &self,
        machine_id: &str,
        connection_epoch: &str,
        signing_public_key: &str,
        policy_revision: u64,
    ) -> Result<String> {
        self.register_connection_with_generation(
            machine_id,
            connection_epoch,
            signing_public_key,
            policy_revision,
            None,
        )
    }

    /// Register or replace the active authenticated Machine connection, seeding
    /// both the current policy revision and initial Provider generation digest.
    pub fn register_connection_with_generation(
        &self,
        machine_id: &str,
        connection_epoch: &str,
        signing_public_key: &str,
        policy_revision: u64,
        generation_digest: Option<String>,
    ) -> Result<String> {
        ensure!(
            !machine_id.is_empty() && !connection_epoch.is_empty(),
            "machine_id and connection_epoch must be non-empty"
        );
        let enrollment = observation::enrollment(signing_public_key)
            .context("invalid machine signing public key")?;
        let mut machines = self.machines.lock();
        let invalidation = machines.get(machine_id).map(|prev| {
            if prev.enrollment != enrollment {
                EgressInvalidationReason::EnrollmentChange
            } else {
                EgressInvalidationReason::Disconnect
            }
        });
        machines.insert(
            machine_id.to_owned(),
            MachineEgressState {
                connection_epoch: connection_epoch.to_owned(),
                signing_public_key: signing_public_key.to_owned(),
                enrollment: enrollment.clone(),
                policy_revision: policy_revision.max(1),
                generation_digest,
                pending_challenge: None,
                used_challenges: HashSet::new(),
                pinned_boot_id: None,
                pinned_ipv4: None,
                pinned_floor_digest: None,
                sequence: 0,
                observation: None,
                last_invalidation: invalidation,
                challenge_wake: Arc::new(tokio::sync::Notify::new()),
            },
        );
        Ok(enrollment)
    }

    /// Return the challenge wake handle for an active `(machine_id, epoch)`.
    pub fn challenge_notify(
        &self,
        machine_id: &str,
        connection_epoch: &str,
    ) -> Option<Arc<tokio::sync::Notify>> {
        self.machines
            .lock()
            .get(machine_id)
            .filter(|entry| entry.connection_epoch == connection_epoch)
            .map(|entry| Arc::clone(&entry.challenge_wake))
    }

    /// Record a freshly issued post-hello challenge nonce at monotonic `now_secs`.
    pub fn issue_challenge(
        &self,
        machine_id: &str,
        connection_epoch: &str,
        challenge: &str,
        now_secs: u64,
    ) -> Result<()> {
        ensure!(!challenge.is_empty(), "empty egress challenge");
        let mut machines = self.machines.lock();
        let entry = machines
            .get_mut(machine_id)
            .filter(|e| e.connection_epoch == connection_epoch)
            .context("machine connection not registered")?;
        ensure!(
            !entry.used_challenges.contains(challenge),
            "duplicate egress challenge nonce"
        );
        entry.pending_challenge = Some((challenge.to_owned(), now_secs));
        Ok(())
    }

    /// Validate and record a signed `matrix.egress_facts.v1:` reply at monotonic
    /// `now_secs` and wall clock `wall_now_ms`.
    ///
    /// Rejects replays, stale challenges, invalid signatures, non-UUID boot IDs,
    /// invalid IPv4 addresses, confinement failures, and boot/route/digest drift.
    /// Any failure immediately clears the active observation for this connection.
    pub fn record_signed_reply(
        &self,
        machine_id: &str,
        connection_epoch: &str,
        text: &str,
        wall_now_ms: i64,
        now_secs: u64,
    ) -> Result<EgressObservation, EgressInvalidationReason> {
        let Some(raw) = text.strip_prefix(observation::PREFIX) else {
            return Err(EgressInvalidationReason::InvalidReply);
        };
        let mut machines = self.machines.lock();
        let Some(entry) = machines
            .get_mut(machine_id)
            .filter(|e| e.connection_epoch == connection_epoch)
        else {
            return Err(EgressInvalidationReason::Disconnect);
        };
        let fail = |entry: &mut MachineEgressState, reason: EgressInvalidationReason| {
            entry.observation = None;
            entry.last_invalidation = Some(reason);
            Err(reason)
        };
        if raw.is_empty() || raw.len() >= 8192 {
            return fail(entry, EgressInvalidationReason::InvalidReply);
        }
        let Ok(reply) = serde_json::from_str::<observation::Reply>(raw) else {
            return fail(entry, EgressInvalidationReason::InvalidReply);
        };
        if entry.used_challenges.contains(&reply.challenge) {
            return fail(entry, EgressInvalidationReason::ReplayDetected);
        }
        let Some((expected_challenge, issued_secs)) = entry.pending_challenge.take() else {
            return fail(entry, EgressInvalidationReason::ReplayDetected);
        };
        if reply.challenge != expected_challenge {
            return fail(entry, EgressInvalidationReason::ReplayDetected);
        }
        if now_secs < issued_secs
            || now_secs.saturating_sub(issued_secs) >= EGRESS_REFRESH_CADENCE_SECS
        {
            return fail(entry, EgressInvalidationReason::ChallengeExpired);
        }
        if reply.facts.observed_at_ms.abs_diff(wall_now_ms) >= 30_000 {
            return fail(entry, EgressInvalidationReason::InvalidReply);
        }
        if !uuid::Uuid::parse_str(&reply.facts.boot_id).is_ok_and(|id| !id.is_nil()) {
            return fail(entry, EgressInvalidationReason::BootChange);
        }
        if !observation::valid_address(reply.facts.ipv4_egress) {
            return fail(entry, EgressInvalidationReason::RouteChange);
        }
        let Ok(proof) = reply
            .facts
            .proof(&entry.connection_epoch, &expected_challenge)
        else {
            return fail(entry, EgressInvalidationReason::InvalidReply);
        };
        let sig_ok =
            crate::machine_auth::verify(&entry.signing_public_key, &proof, &reply.signature)
                .unwrap_or(false);
        if !sig_ok {
            return fail(entry, EgressInvalidationReason::InvalidReply);
        }
        entry.used_challenges.insert(expected_challenge.clone());
        if let Some(prev_boot) = &entry.pinned_boot_id
            && prev_boot != &reply.facts.boot_id
        {
            return fail(entry, EgressInvalidationReason::BootChange);
        }
        if let Some(prev_ip) = entry.pinned_ipv4
            && prev_ip != reply.facts.ipv4_egress
        {
            return fail(entry, EgressInvalidationReason::RouteChange);
        }
        if let Some(prev_digest) = &entry.pinned_floor_digest
            && prev_digest != &reply.facts.floor_file_digest
        {
            return fail(entry, EgressInvalidationReason::PolicyChange);
        }
        if !reply.facts.confinement_capable {
            return fail(entry, EgressInvalidationReason::ConfinementFailed);
        }
        entry.pinned_boot_id = Some(reply.facts.boot_id.clone());
        entry.pinned_ipv4 = Some(reply.facts.ipv4_egress);
        entry.pinned_floor_digest = Some(reply.facts.floor_file_digest.clone());
        entry.sequence = entry.sequence.saturating_add(1);
        let obs = EgressObservation {
            machine_id: machine_id.to_owned(),
            enrollment: entry.enrollment.clone(),
            connection_epoch: entry.connection_epoch.clone(),
            challenge: expected_challenge,
            boot_id: reply.facts.boot_id,
            ipv4_egress: reply.facts.ipv4_egress,
            global_ipv6_route: reply.facts.global_ipv6_route,
            floor_file_digest: reply.facts.floor_file_digest,
            confinement_capable: reply.facts.confinement_capable,
            authorized_anthropic: reply.facts.authorized.anthropic,
            authorized_google: reply.facts.authorized.google,
            generation_digest: entry.generation_digest.clone(),
            policy_revision: entry.policy_revision,
            sequence: entry.sequence,
            observed_monotonic_secs: issued_secs,
        };
        entry.observation = Some(obs.clone());
        entry.last_invalidation = None;
        Ok(obs)
    }

    /// Immediately invalidate evidence when the active connection disconnects.
    /// Does not touch a newer connection epoch that already replaced this one.
    pub fn invalidate_on_disconnect(&self, machine_id: &str, connection_epoch: &str) {
        let mut machines = self.machines.lock();
        if let Some(entry) = machines.get_mut(machine_id)
            && entry.connection_epoch == connection_epoch
        {
            entry.observation = None;
            entry.pending_challenge = None;
            entry.last_invalidation = Some(EgressInvalidationReason::Disconnect);
        }
    }

    /// Immediately invalidate a machine's evidence for an explicit state change
    /// (route, boot, enrollment, generation, or policy change).
    pub fn invalidate(&self, machine_id: &str, reason: EgressInvalidationReason) {
        let mut machines = self.machines.lock();
        if let Some(entry) = machines.get_mut(machine_id) {
            entry.observation = None;
            entry.pending_challenge = None;
            entry.last_invalidation = Some(reason);
        }
    }

    /// Record a Provider/supply generation change on `machine_id`, immediately
    /// invalidating any cached egress evidence and waking the live challenge
    /// loop to request fresh evidence.
    pub fn note_generation_change(&self, machine_id: &str, new_generation_digest: &str) {
        let wake = {
            let mut machines = self.machines.lock();
            if let Some(entry) = machines.get_mut(machine_id)
                && entry.generation_digest.as_deref() != Some(new_generation_digest)
            {
                entry.generation_digest = Some(new_generation_digest.to_owned());
                entry.observation = None;
                entry.pending_challenge = None;
                entry.last_invalidation = Some(EgressInvalidationReason::GenerationChange);
                Some(Arc::clone(&entry.challenge_wake))
            } else {
                None
            }
        };
        if let Some(wake) = wake {
            wake.notify_one();
        }
    }

    /// Record a policy revision change on `machine_id`, immediately invalidating
    /// cached egress evidence and waking the live challenge loop.
    pub fn note_policy_change(&self, machine_id: &str, new_policy_revision: u64) {
        let wake = {
            let mut machines = self.machines.lock();
            if let Some(entry) = machines.get_mut(machine_id)
                && entry.policy_revision != new_policy_revision
            {
                entry.policy_revision = new_policy_revision;
                entry.observation = None;
                entry.pending_challenge = None;
                entry.last_invalidation = Some(EgressInvalidationReason::PolicyChange);
                Some(Arc::clone(&entry.challenge_wake))
            } else {
                None
            }
        };
        if let Some(wake) = wake {
            wake.notify_one();
        }
    }

    /// Advance the policy revision across all tracked machines (e.g. on a
    /// global placement/policy update), invalidating stale observations and
    /// immediately triggering fresh challenges.
    pub fn note_policy_change_all(&self, new_policy_revision: u64) {
        let wakes: Vec<Arc<tokio::sync::Notify>> = {
            let mut machines = self.machines.lock();
            let mut wakes = Vec::new();
            for entry in machines.values_mut() {
                if entry.policy_revision != new_policy_revision {
                    entry.policy_revision = new_policy_revision;
                    entry.observation = None;
                    entry.pending_challenge = None;
                    entry.last_invalidation = Some(EgressInvalidationReason::PolicyChange);
                    wakes.push(Arc::clone(&entry.challenge_wake));
                }
            }
            wakes
        };
        for wake in wakes {
            wake.notify_one();
        }
    }

    /// Read the machine's fresh authenticated observation at monotonic `now_secs`.
    /// Valid at age 89s; expires at age >= 90s (`EGRESS_HARD_EXPIRY_SECS`).
    pub fn observe_fresh(&self, machine_id: &str, now_secs: u64) -> Option<EgressObservation> {
        let machines = self.machines.lock();
        let obs = machines.get(machine_id)?.observation.as_ref()?;
        if !obs.confinement_capable
            || now_secs < obs.observed_monotonic_secs
            || now_secs.saturating_sub(obs.observed_monotonic_secs) >= EGRESS_HARD_EXPIRY_SECS
        {
            return None;
        }
        Some(obs.clone())
    }

    /// Last recorded invalidation reason for diagnostics and tests.
    pub fn last_invalidation(&self, machine_id: &str) -> Option<EgressInvalidationReason> {
        self.machines.lock().get(machine_id)?.last_invalidation
    }

    /// Evaluate authenticated egress evidence condition for P10 admission.
    pub fn egress_condition(
        &self,
        machine_id: &str,
        vendor: EgressVendor,
        expected_enrollment: Option<&str>,
        expected_floor_digest: Option<&str>,
        expected_ipv4: Option<Ipv4Addr>,
        now_secs: u64,
    ) -> Condition {
        if vendor == EgressVendor::Ordinary {
            return Condition::Verified;
        }
        let Some(obs) = self.observe_fresh(machine_id, now_secs) else {
            return match self.last_invalidation(machine_id) {
                Some(_) => Condition::Failed,
                None => Condition::Unknown,
            };
        };
        let vendor_ok = match vendor {
            EgressVendor::Anthropic => obs.authorized_anthropic,
            EgressVendor::Google => obs.authorized_google,
            EgressVendor::Ordinary => true,
        };
        if !vendor_ok
            || expected_enrollment.is_some_and(|e| obs.enrollment != e)
            || expected_floor_digest.is_some_and(|d| obs.floor_file_digest != d)
            || expected_ipv4.is_some_and(|ip| obs.ipv4_egress != ip)
        {
            return Condition::Failed;
        }
        Condition::Verified
    }

    /// Project the current machine egress observation into a P10 [`HostStatus`]
    /// for [`crate::admission::AdmissionEvaluator`].
    pub fn host_status(
        &self,
        machine_id: &str,
        generation: &str,
        capacity: Option<Capacity>,
        now_secs: u64,
    ) -> Option<HostStatus> {
        let obs = self.observe_fresh(machine_id, now_secs)?;
        let mut guarantees = BTreeSet::new();
        if obs.confinement_capable {
            guarantees.insert(NetworkGuarantee::NoInet6Sockets);
        }
        if observation::valid_address(obs.ipv4_egress) {
            guarantees.insert(NetworkGuarantee::StaticIpv4);
        }
        Some(HostStatus {
            observed: ObservationKey {
                enrollment: obs.enrollment,
                challenge: obs.challenge,
                boot: obs.boot_id,
                route: obs.ipv4_egress.to_string(),
                policy: obs.policy_revision,
                generation: obs
                    .generation_digest
                    .unwrap_or_else(|| generation.to_owned()),
                digest: obs.floor_file_digest,
            },
            sequence: obs.sequence,
            timestamp: obs.observed_monotonic_secs,
            connected: true,
            authenticated: Condition::Verified,
            healthy: Condition::Verified,
            local_floor: Condition::Verified,
            capacity,
            guarantees,
            evidence: BTreeSet::from([Proof::Unit, Proof::Network]),
        })
    }
}

static GLOBAL_EGRESS_TRACKER: LazyLock<EgressEvidenceTracker> =
    LazyLock::new(EgressEvidenceTracker::new);

/// Process-wide Controller egress evidence tracker fed by live Machine sockets.
pub fn global_egress_tracker() -> &'static EgressEvidenceTracker {
    &GLOBAL_EGRESS_TRACKER
}

/// Deterministic canonical generation digest over a Machine's installed
/// Plugin/Provider inventory for `EgressEvidenceTracker::note_generation_change`.
pub fn plugin_inventory_generation_digest(
    plugins: &[crate::machine_protocol::PluginInventory],
) -> String {
    use sha2::{Digest, Sha256};
    let mut entries: Vec<(&str, &str, &str)> = plugins
        .iter()
        .map(|p| {
            (
                p.plugin_id.as_str(),
                p.plugin_version.as_str(),
                p.generation_digest.as_str(),
            )
        })
        .collect();
    entries.sort_unstable();
    let mut hasher = Sha256::new();
    for (id, ver, dig) in entries {
        hasher.update((id.len() as u64).to_be_bytes());
        hasher.update(id.as_bytes());
        hasher.update((ver.len() as u64).to_be_bytes());
        hasher.update(ver.as_bytes());
        hasher.update((dig.len() as u64).to_be_bytes());
        hasher.update(dig.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

/// Convert a string policy revision (e.g., `ProjectPlacementPolicy::revision`)
/// into a stable positive `u64` revision for `EgressEvidenceTracker`.
pub fn numeric_policy_revision(revision: &str) -> u64 {
    use sha2::{Digest, Sha256};
    if let Ok(parsed) = revision.trim().parse::<u64>()
        && parsed > 0
    {
        return parsed;
    }
    let digest = Sha256::digest(revision.as_bytes());
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    u64::from_be_bytes(bytes).max(1)
}

/// Live Machine connection bridge wrapping [`EgressConnection`] (preserving
/// existing Guard A / Guard B) and feeding [`global_egress_tracker`] with
/// authenticated post-hello `egress_facts`, immediate disconnect invalidation,
/// and instant re-challenge wakeup on generation or policy revision changes.
pub struct EgressBridge {
    inner: EgressConnection,
    machine: String,
    epoch: String,
    wake: Option<Arc<tokio::sync::Notify>>,
}

impl EgressBridge {
    pub fn new(machine: &str, epoch: &str, token: Arc<RetirementFence>, key: String) -> Self {
        Self::new_with_state(machine, epoch, token, key, 1, None)
    }

    pub fn new_with_state(
        machine: &str,
        epoch: &str,
        token: Arc<RetirementFence>,
        key: String,
        policy_revision: u64,
        initial_generation: Option<String>,
    ) -> Self {
        let tracker = global_egress_tracker();
        let _ = tracker.register_connection_with_generation(
            machine,
            epoch,
            &key,
            policy_revision,
            initial_generation,
        );
        let wake = tracker.challenge_notify(machine, epoch);
        Self {
            inner: EgressConnection::new(machine, epoch, token, key),
            machine: machine.to_owned(),
            epoch: epoch.to_owned(),
            wake,
        }
    }

    pub async fn next_ping(&mut self) -> Vec<u8> {
        if let Some(cap) = self.inner.take_capability_ping() {
            return cap;
        }
        self.challenge().await
    }

    pub async fn challenge(&mut self) -> Vec<u8> {
        let payload = if let Some(wake) = &self.wake {
            tokio::select! {
                biased;
                _ = wake.notified() => self.inner.issue_now(),
                payload = self.inner.challenge() => payload,
            }
        } else {
            self.inner.challenge().await
        };
        if let Ok(text) = std::str::from_utf8(&payload)
            && let Some(nonce) = text.strip_prefix(observation::PREFIX)
        {
            let now = global_egress_tracker().monotonic_secs();
            let _ = global_egress_tracker().issue_challenge(&self.machine, &self.epoch, nonce, now);
        }
        payload
    }

    pub fn consume(&mut self, text: &str, now_ms: i64) -> bool {
        let handled = self.inner.consume(text, now_ms);
        if handled && text != crate::project_placement::observation::GOOGLE_REFRESH {
            let now = global_egress_tracker().monotonic_secs();
            let _ = global_egress_tracker().record_signed_reply(
                &self.machine,
                &self.epoch,
                text,
                now_ms,
                now,
            );
        }
        handled
    }
}

impl Drop for EgressBridge {
    fn drop(&mut self) {
        global_egress_tracker().invalidate_on_disconnect(&self.machine, &self.epoch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine_auth::MachineIdentity;

    #[test]
    fn egress_vendor_classifies_matrix_pi_gemini_as_google_and_gates_on_google_auth() {
        for provider in [
            "matrix-pi-gemini",
            "matrix-pi.google",
            "MATRIX-PI-GEMINI",
            " matrix-pi.google ",
            "matrix-pi.google.extra",
            "antigravity",
            "antigravity.google",
            "pi-google-ai-ultra",
        ] {
            assert_eq!(
                EgressVendor::from_provider(provider),
                EgressVendor::Google,
                "{provider}"
            );
        }
        for provider in ["matrix-pi-openai", "matrix-pi-deepseek", "codex"] {
            assert_eq!(
                EgressVendor::from_provider(provider),
                EgressVendor::Ordinary,
                "{provider}"
            );
        }
        for provider in ["claude-code", "matrix-pi-anthropic", "matrix-pi.anthropic"] {
            assert_eq!(
                EgressVendor::from_provider(provider),
                EgressVendor::Anthropic,
                "{provider}"
            );
        }

        // WARP outage on OVH flips authorized.google=false while authorized.anthropic stays true.
        let dir = tempfile::tempdir().unwrap();
        let id = MachineIdentity::load_or_create(dir.path()).unwrap();
        let tracker = EgressEvidenceTracker::new();
        tracker
            .register_connection("ovh", "ep-1", id.public_key(), 1)
            .unwrap();
        tracker
            .issue_challenge("ovh", "ep-1", "nonce-warp-down", 10)
            .unwrap();
        let facts = serde_json::json!({
            "authorized": { "anthropic": true, "google": false },
            "ipv4_egress": "40.160.141.233",
            "global_ipv6_route": false,
            "floor_file_digest": "b".repeat(64),
            "confinement_capable": true,
            "boot_id": uuid::Uuid::new_v4().to_string(),
            "observed_at_ms": 10_000i64,
        });
        let proof =
            serde_json::to_vec(&("matrix.egress_facts.v1:", "ep-1", "nonce-warp-down", &facts))
                .unwrap();
        let sig = id.sign(&proof).unwrap();
        let reply = format!(
            "matrix.egress_facts.v1:{}",
            serde_json::json!({ "challenge": "nonce-warp-down", "facts": facts, "signature": sig })
        );
        tracker
            .record_signed_reply("ovh", "ep-1", &reply, 10_000, 11)
            .unwrap();
        assert_eq!(
            tracker.egress_condition(
                "ovh",
                EgressVendor::from_provider("matrix-pi-gemini"),
                None,
                None,
                None,
                20,
            ),
            Condition::Failed
        );
        assert_eq!(
            tracker.egress_condition(
                "ovh",
                EgressVendor::from_provider("matrix-pi.google"),
                None,
                None,
                None,
                20,
            ),
            Condition::Failed
        );
        assert_eq!(
            tracker.egress_condition(
                "ovh",
                EgressVendor::from_provider("claude-code"),
                None,
                None,
                None,
                20,
            ),
            Condition::Verified
        );
    }
}
