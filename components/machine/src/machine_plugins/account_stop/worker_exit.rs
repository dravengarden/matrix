//! Per-launch containment journal. Intent and process exit are distinct facts.
use super::{MachinePluginStore, ProviderAccountId, marker_name, native_identity};
use crate::provider_account::SessionAgentKey;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};
mod backend;
mod scan;

/// Only an observed mismatch of prepared portable credentials is retryable.
#[derive(Debug)]
enum PortableLaunchCredentialsChanged {
    Preparation,
    Spawn,
    GateRelease,
}

impl std::fmt::Display for PortableLaunchCredentialsChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Preparation => {
                "portable Provider credentials changed during worker launch preparation"
            }
            Self::Spawn => "portable Provider credentials changed before worker spawn",
            Self::GateRelease => {
                "portable Provider credentials changed before worker launch gate release"
            }
        })
    }
}

impl std::error::Error for PortableLaunchCredentialsChanged {}

impl MachinePluginStore {
    pub(crate) fn portable_launch_credentials_changed(error: &anyhow::Error) -> bool {
        error.is::<PortableLaunchCredentialsChanged>()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerExit {
    #[serde(skip, default = "legacy_agent_number")]
    pub agent_no: u32,
    schema: u32,
    pub session: String,
    pub account: ProviderAccountId,
    pub launch: uuid::Uuid,
    pub tree_exited: bool,
    #[serde(default)]
    pub binding: Option<WorkerBinding>,
    #[serde(default)]
    pub readmission: Option<String>,
    #[serde(default)]
    pub boot: Option<uuid::Uuid>,
    #[serde(default)]
    pub rebooted_into: Option<uuid::Uuid>,
    #[serde(default)]
    pub systemd: Option<SystemdWorker>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub containment: Option<crate::cgroup::ContainmentIdentity>,
    /// Process identity of the broker that journaled this launch before
    /// capturing a systemd unit binding, enabling same-boot restart settlement
    /// when the pre-gate launcher exited before any gate token could open (R3-M3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher: Option<crate::cgroup::ProcessOwner>,
    /// No worker was ever journaled for this session on this Machine; the
    /// launch ID names this proof rather than a spawned process.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unlaunched: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerBinding {
    pub(super) provider: String,
    pub(super) version: String,
    pub(super) digest: String,
    pub(super) generation: u64,
}

/// Sibling rollback-safe sidecar recording the durable monotonic effective
/// credential generation floor and active donor launch bound to one named
/// session. Stored outside `WorkerExit` (which has `deny_unknown_fields`) in
/// `session-account-worker-donors/` so older `cowboy-machine` binaries never
/// fail to scan or deserialize exit receipts on rollback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkerDonorSidecar {
    #[serde(skip, default = "legacy_agent_number")]
    agent_no: u32,
    schema: u32,
    session: String,
    account: ProviderAccountId,
    provider: String,
    generation: u64,
    effective_generation_floor: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active_launch: Option<uuid::Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    active_credential_generation: Option<u64>,
}

const fn legacy_agent_number() -> u32 {
    1
}

impl WorkerExit {
    pub fn key(&self) -> SessionAgentKey {
        SessionAgentKey::new(&self.session, self.agent_no)
    }
}

impl WorkerBinding {
    /// The bound Provider id and its generation digest.
    pub(crate) fn provider_generation(&self) -> (&str, &str) {
        (&self.provider, &self.digest)
    }

    fn from_launch(launch: &crate::runtime_wire::StartSession) -> Result<Self> {
        let binding = Self {
            provider: launch.provider.clone(),
            version: launch.provider_version.clone(),
            digest: launch.provider_generation_digest.clone(),
            generation: launch.provider_auth_generation.unwrap_or_default(),
        };
        binding.validate()?;
        Ok(binding)
    }

    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.generation > 0
                && [&self.provider, &self.version, &self.digest]
                    .iter()
                    .all(|value| !value.is_empty() && value.len() <= 512 && !value.contains('\0')),
            "invalid worker native binding"
        );
        Ok(())
    }
}

#[test]
fn bound_launch_survives_restart_and_rejects_generation_changes() {
    let temp = tempfile::tempdir().unwrap();
    let open = || {
        MachinePluginStore::new(
            temp.path(),
            crate::machine_protocol::Platform::Linux,
            "x86_64".into(),
        )
        .unwrap()
    };
    let store = open();
    let launch: crate::runtime_wire::StartSession = serde_json::from_value(serde_json::json!({
        "session_id":"bound", "provider":"claude-code", "provider_account_id":uuid::Uuid::new_v4().to_string(),
        "provider_version":"1", "provider_generation_digest":"digest", "provider_auth_generation":7,
        "cwd":"/fixture", "generation":"worker"
    })).unwrap();
    let first = store.begin_bound_account_worker(&launch).unwrap();
    assert!(store.begin_bound_account_worker(&launch).is_err());
    store
        .record_account_worker_exit_current(&launch.session_id, &launch.provider_account_id, first)
        .unwrap();
    drop(store);
    let store = open();
    assert!(store.account_worker_binding_matches(&launch).unwrap());
    for field in 0..6 {
        let mut changed = launch.clone();
        match field {
            0 => changed.provider = "other".into(),
            1 => changed.provider_version = "2".into(),
            2 => changed.provider_generation_digest = "other".into(),
            3 => changed.provider_auth_generation = Some(8),
            4 => changed.provider_account_id = ProviderAccountId::default(),
            _ => changed.provider_auth_generation = None,
        }
        assert!(
            !store
                .account_worker_binding_matches(&changed)
                .unwrap_or(false)
        );
        assert!(store.begin_bound_account_worker(&changed).is_err());
    }
    assert!(
        store
            .begin_account_worker(&launch.session_id, &launch.provider_account_id)
            .is_err()
    );
    let next = store.begin_bound_account_worker(&launch).unwrap();
    assert_ne!(first, next);
    store
        .begin_account_worker("legacy", &launch.provider_account_id)
        .unwrap();
    let mut legacy = launch.clone();
    legacy.session_id = "legacy".into();
    assert!(!store.account_worker_binding_matches(&legacy).unwrap());
}

#[test]
fn an_unlaunched_session_is_fenced_and_observably_exited() {
    let temp = tempfile::tempdir().unwrap();
    let store = MachinePluginStore::new(
        temp.path(),
        crate::machine_protocol::Platform::Linux,
        "x86_64".into(),
    )
    .unwrap();
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let other: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let observe = |session: &str| {
        store
            .observe_account_worker_exit(&crate::provider_account::WorkerExitRequest {
                agent_no: None,
                stop_command_id: None,
                account_id: account.clone(),
                session_id: session.into(),
            })
            .unwrap()
    };
    store
        .fence_unlaunched_account_session("never", &account)
        .unwrap();
    let proof = observe("never").expect("absence is observable");
    assert!(!proof.launch_id.is_nil());
    // Exact retry keeps the original proof; the fence refuses every launch.
    store
        .fence_unlaunched_account_session("never", &account)
        .unwrap();
    assert_eq!(observe("never").unwrap().launch_id, proof.launch_id);
    assert!(store.account_session_stopped("never").unwrap());
    assert!(store.begin_account_worker("never", &account).is_err());
    assert!(
        store
            .fence_unlaunched_account_session("never", &other)
            .is_err()
    );
    // A journaled launch is never rewritten as unlaunched, exited or not.
    let launch = store.begin_account_worker("ran", &account).unwrap();
    assert!(
        store
            .fence_unlaunched_account_session("ran", &account)
            .is_err()
    );
    store
        .record_account_worker_exit_current("ran", &account, launch)
        .unwrap();
    assert!(
        store
            .fence_unlaunched_account_session("ran", &account)
            .is_err()
    );
    // A fence committed before its receipt still completes on retry.
    store
        .stop_account_session_scoped("partial", &account, "stop-1")
        .unwrap();
    store
        .fence_unlaunched_account_session("partial", &account)
        .unwrap();
    assert!(observe("partial").is_some());
    store
        .stop_account_session_scoped("foreign", &other, "stop-2")
        .unwrap();
    assert!(
        store
            .fence_unlaunched_account_session("foreign", &account)
            .is_err()
    );
}

#[test]
fn a_named_binding_carries_only_to_a_release_its_login_admits() {
    use super::super::native_profile::tests::{package, ready};
    let temp = tempfile::tempdir().unwrap();
    let store = MachinePluginStore::new(
        temp.path(),
        crate::machine_protocol::Platform::Linux,
        "x86_64".into(),
    )
    .unwrap();
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let scoped = store.for_account(&account).unwrap();
    let signed_in = package();
    ready(&scoped, &signed_in);
    let mut later = package();
    later.manifest.version = "999.0.0".into();
    let mut changed = package();
    changed.manifest.version = "999.1.0".into();
    changed.manifest.authentication.required = !changed.manifest.authentication.required;
    let retained = |_: &str, digest: &str| -> Result<super::super::ProviderPackage> {
        match digest {
            "fixture" => Ok(signed_in.clone()),
            "later" => Ok(later.clone()),
            "changed" => Ok(changed.clone()),
            _ => anyhow::bail!("not installed"),
        }
    };
    let binding = |version: &str, digest: &str, generation: u64| WorkerBinding {
        provider: "claude-code".into(),
        version: version.into(),
        digest: digest.into(),
        generation,
    };
    let old = binding(&signed_in.manifest.version, "fixture", 1);
    let carries = |account: &ProviderAccountId, incoming: &WorkerBinding| {
        store.release_carries_with(account, &old, incoming, &retained)
    };
    assert!(carries(&account, &old));
    assert!(carries(&account, &binding("999.0.0", "later", 1)));
    for refused in [
        binding("999.0.1", "later", 1), // declared version is not the retained package's
        binding("999.1.0", "changed", 1), // signed authentication changed
        binding("999.0.0", "later", 2), // another login generation
        binding("999.0.0", "missing", 1), // release not installed
    ] {
        assert!(!carries(&account, &refused), "{refused:?}");
    }
    let mut other_provider = binding("999.0.0", "later", 1);
    other_provider.provider = "codex".into();
    assert!(!carries(&account, &other_provider));
    assert!(!carries(
        &ProviderAccountId::default(),
        &binding("999.0.0", "later", 1)
    ));
    // A revoked login carries nowhere, while the exact binding is unaffected.
    scoped.revoke_native_profiles("claude-code").unwrap();
    assert!(!carries(&account, &binding("999.0.0", "later", 1)));
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemdWorker {
    pub unit: String,
    pub invocation: uuid::Uuid,
    pub boot: uuid::Uuid,
    pub cgroup: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ReleaseCarryEvidence {
    Native(super::super::native_profile::NativeProfileCarryEvidence),
    Portable(super::portable_carry::PortableReplicaCarryEvidence),
}

/// Proof that an incoming named-worker launch carries over from a specific
/// previously recorded exit binding, verified off the broker's Tokio threads.
pub struct VerifiedReleaseCarry {
    account: ProviderAccountId,
    previous_launch: uuid::Uuid,
    previous: WorkerBinding,
    incoming: WorkerBinding,
    evidence: ReleaseCarryEvidence,
}

impl MachinePluginStore {
    pub fn observe_account_worker_exit(
        &self,
        request: &crate::provider_account::WorkerExitRequest,
    ) -> Result<Option<crate::provider_account::WorkerExitObservation>> {
        let _guard = self.auth_candidates.lock();
        ensure!(!request.account_id.is_default(), "named account required");
        let key = self.current_agent_key(&request.session_id)?;
        if request.agent_no.unwrap_or(1) != key.agent_no() {
            return Ok(None);
        }
        if !self.account_stop_matches(&request.session_id, &request.account_id)? {
            return Ok(None);
        }
        if let Some(command) = &request.stop_command_id
            && self
                .account_stop_command(&request.session_id, &request.account_id)?
                .as_ref()
                != Some(command)
        {
            return Ok(None);
        }
        Ok(self
            .account_worker_exit(&key)?
            .filter(|receipt| receipt.account == request.account_id && receipt.tree_exited)
            .map(|receipt| crate::provider_account::WorkerExitObservation {
                request: request.clone(),
                launch_id: receipt.launch,
            }))
    }

    pub(in crate::machine_plugins) fn worker_exit_root(&self) -> PathBuf {
        self.auth_base.join("session-account-worker-exits")
    }

    fn worker_donor_root(&self) -> PathBuf {
        self.auth_base.join("session-account-worker-donors")
    }

    fn account_worker_donor_sidecar(
        &self,
        key: &SessionAgentKey,
    ) -> Result<Option<WorkerDonorSidecar>> {
        let session = key.session_id();
        let Some(mut sidecar): Option<WorkerDonorSidecar> = self.read_agent_record(
            key,
            "worker-donors",
            self.worker_donor_root(),
            &marker_name(session),
            8192,
        )?
        else {
            return Ok(None);
        };
        sidecar.agent_no = key.agent_no();
        let active_ok = match (sidecar.active_launch, sidecar.active_credential_generation) {
            (None, None) => true,
            (Some(launch), Some(cred)) => {
                !launch.is_nil()
                    && cred > sidecar.generation
                    && cred <= sidecar.effective_generation_floor
            }
            (Some(launch), None) => !launch.is_nil(),
            (None, Some(_)) => false,
        };
        ensure!(
            sidecar.schema == 1
                && sidecar.session == session
                && !sidecar.account.is_default()
                && sidecar.generation > 0
                && sidecar.effective_generation_floor >= sidecar.generation
                && active_ok
                && !sidecar.provider.is_empty()
                && sidecar.provider.len() <= 512
                && !sidecar.provider.contains('\0'),
            "worker donor sidecar scope mismatch"
        );
        Ok(Some(sidecar))
    }

    fn persist_worker_donor_sidecar(
        &self,
        key: &SessionAgentKey,
        sidecar: &WorkerDonorSidecar,
    ) -> Result<()> {
        ensure!(
            key.session_id() == sidecar.session && key.agent_no() == sidecar.agent_no,
            "donor sidecar scope mismatch"
        );
        self.write_agent_record(
            key,
            "worker-donors",
            self.worker_donor_root(),
            &marker_name(key.session_id()),
            sidecar,
            4096,
        )
    }

    fn clear_active_worker_donor_launch(&self, key: &SessionAgentKey, launch: uuid::Uuid) {
        let session = key.session_id();
        let Ok(Some(mut sidecar)) = self.account_worker_donor_sidecar(key) else {
            return;
        };
        if sidecar.active_launch != Some(launch) {
            return;
        }
        sidecar.active_launch = None;
        sidecar.active_credential_generation = None;
        if let Err(error) = self.persist_worker_donor_sidecar(key, &sidecar) {
            tracing::warn!(session, %error, "clearing active worker donor launch failed");
        }
    }

    /// Durable active launch donor generation for broker-restart snapshot
    /// validation: returns `Ok(Some((account, binding_(provider, gen), active_donor)))`
    /// when `session` has a live (`!tree_exited`) durable worker exit receipt.
    #[allow(clippy::type_complexity)]
    pub fn durable_active_worker_binding(
        &self,
        key: &SessionAgentKey,
    ) -> Result<Option<(ProviderAccountId, Option<(String, u64)>, Option<u64>)>> {
        let Some(exit) = self.account_worker_exit(key)? else {
            return Ok(None);
        };
        if exit.tree_exited || !self.binding_matches_scope(&exit, None)? {
            return Ok(None);
        }
        let active_donor = self
            .account_worker_donor_sidecar(key)?
            .filter(|sidecar| {
                sidecar.account == exit.account && sidecar.active_launch == Some(exit.launch)
            })
            .and_then(|sidecar| sidecar.active_credential_generation);
        let binding = exit.binding.map(|b| (b.provider, b.generation));
        Ok(Some((exit.account, binding, active_donor)))
    }

    pub(in crate::machine_plugins) fn retained_agent_auth_pins(
        &self,
        key: &SessionAgentKey,
    ) -> Result<Vec<u64>> {
        let mut pins = Vec::new();
        if let Some(exit) = self.account_worker_exit(key)?
            && let Some(binding) = exit.binding
        {
            pins.push(binding.generation);
        }
        if let Some(donor) = self.account_worker_donor_sidecar(key)? {
            pins.push(donor.effective_generation_floor);
            pins.extend(donor.active_credential_generation);
        }
        Ok(pins)
    }

    fn ensure_account_donor_admits(
        &self,
        launch: &crate::runtime_wire::StartSession,
    ) -> Result<()> {
        let Some(donor) = launch.provider_credential_auth_generation else {
            return Ok(());
        };
        let binding = WorkerBinding::from_launch(launch)?;
        ensure!(
            !launch.provider_account_id.is_default()
                && crate::provider_account::native_only(&binding.provider)
                && donor > binding.generation,
            "invalid native credential donor scope"
        );
        let (package, _) = self.package_for_generation(&binding.provider, &binding.digest)?;
        ensure!(
            package.manifest.id == binding.provider && package.manifest.version == binding.version,
            "native credential donor package mismatch"
        );
        let scoped = self.for_account(&launch.provider_account_id)?;
        scoped.verify_native_donor_admitted_with(
            &package,
            binding.generation,
            donor,
            &|provider, digest| {
                self.package_for_generation(provider, digest)
                    .map(|(package, _)| package)
            },
        )
    }

    fn binding_supports_native_donor_fence(&self, binding: &WorkerBinding) -> bool {
        crate::provider_account::native_only(&binding.provider)
            && self
                .package_for_generation(&binding.provider, &binding.digest)
                .is_ok_and(|(package, _)| {
                    super::super::native_profile::package_supports_native_donor(&package)
                })
    }

    /// Absence is unknown; reading never creates an exit observation.
    pub fn account_worker_exit_current(&self, session: &str) -> Result<Option<WorkerExit>> {
        self.account_worker_exit(&self.current_agent_key(session)?)
    }

    pub fn account_worker_exit(&self, key: &SessionAgentKey) -> Result<Option<WorkerExit>> {
        let session = key.session_id();
        let Some(mut receipt): Option<WorkerExit> = self.read_agent_record(
            key,
            "worker-exits",
            self.worker_exit_root(),
            &marker_name(session),
            8192,
        )?
        else {
            return Ok(None);
        };
        receipt.agent_no = key.agent_no();
        ensure!(
            receipt.schema == 1
                && receipt.session == session
                && !receipt.account.is_default()
                && !receipt.launch.is_nil()
                && receipt.boot.is_none_or(|boot| !boot.is_nil()),
            "worker exit receipt scope mismatch"
        );
        ensure!(
            receipt.rebooted_into.is_none_or(|current| !current.is_nil()
                && receipt.tree_exited
                && receipt.boot.is_some_and(|previous| previous != current)),
            "invalid worker reboot evidence"
        );
        if let Some(binding) = &receipt.binding {
            binding.validate()?;
        }
        if let Some(identity) = &receipt.containment {
            ensure!(
                receipt.systemd.is_none() && receipt.boot == Some(identity.boot()),
                "worker containment scope mismatch"
            );
        }
        ensure!(
            receipt
                .readmission
                .as_ref()
                .is_none_or(|operation| receipt.tree_exited
                    && receipt.binding.is_some()
                    && crate::managed_calls::valid_id(operation)),
            "invalid worker readmission record"
        );
        Ok(Some(receipt))
    }

    /// Serialize systemd launch-gate token release with durable account fence
    /// persistence under `auth_candidates`, rechecking session stop and
    /// named-account fence immediately before writing the token synchronously.
    pub fn release_systemd_launch_token(
        &self,
        session: &str,
        unit: &str,
        launch: uuid::Uuid,
        input: tokio::process::ChildStdin,
    ) -> Result<()> {
        let _guard = self.auth_candidates.lock();
        let receipt = self
            .account_worker_exit_current(session)?
            .ok_or_else(|| anyhow::anyhow!("worker launch missing"))?;
        ensure!(
            receipt.launch == launch
                && !receipt.tree_exited
                && receipt
                    .systemd
                    .as_ref()
                    .is_some_and(|binding| binding.unit == unit)
                && !self.account_session_stopped(session)?,
            "worker launch is no longer admitted"
        );
        if let Some(binding) = &receipt.binding {
            self.require_custody(&binding.provider)?;
            self.ensure_named_account_not_fenced(&receipt.account, &binding.provider)?;
            let expected = self
                .launch_portable_carry
                .lock()
                .get(&(session.to_owned(), launch))
                .cloned();
            if let Some(expected) = expected {
                let live = self
                    .for_account(&receipt.account)?
                    .portable_replica_local_carry_evidence_for(
                        &binding.provider,
                        binding.generation,
                        &expected.credential_relative_paths,
                    )?;
                ensure!(
                    live == expected,
                    PortableLaunchCredentialsChanged::GateRelease
                );
            }
            self.verify_native_launch_gate_locked(session, &receipt, binding)?;
        }
        let fd = input
            .into_owned_fd()
            .map_err(|error| anyhow::anyhow!("taking worker launch gate fd: {error}"))?;
        let token = format!("{launch}\n");
        let bytes = token.as_bytes();
        let mut written = 0;
        while written < bytes.len() {
            let n = rustix::io::write(&fd, &bytes[written..])
                .map_err(|error| anyhow::anyhow!("writing worker launch gate token: {error}"))?;
            ensure!(n > 0, "worker launch gate closed before token delivery");
            written += n;
        }
        self.launch_portable_carry
            .lock()
            .remove(&(session.to_owned(), launch));
        self.launch_native_carry
            .lock()
            .remove(&(session.to_owned(), launch));
        Ok(())
    }

    fn verify_native_launch_gate_locked(
        &self,
        session: &str,
        receipt: &WorkerExit,
        binding: &WorkerBinding,
    ) -> Result<()> {
        let expected_native = self
            .launch_native_carry
            .lock()
            .get(&(session.to_owned(), receipt.launch))
            .cloned();
        let scoped = self.for_account(&receipt.account)?;
        match expected_native {
            Some(super::super::native_profile::LaunchNativeEvidence::Exact {
                provider,
                generation,
            }) => {
                ensure!(
                    provider == binding.provider && generation == binding.generation,
                    "native launch evidence scope mismatch before launch gate release"
                );
                ensure!(
                    !scoped.has_newer_active_native_generation_locked(&provider, generation)?,
                    "a newer native sign-in supersedes this worker before launch gate release"
                );
            }
            Some(super::super::native_profile::LaunchNativeEvidence::Donor(expected)) => {
                ensure!(
                    expected.provider == binding.provider
                        && expected.session_generation == binding.generation,
                    "native donor launch evidence scope mismatch before launch gate release"
                );
                let sidecar = self
                    .account_worker_donor_sidecar(&self.current_agent_key(session)?)?
                    .ok_or_else(|| {
                        anyhow::anyhow!("native donor sidecar missing before launch gate release")
                    })?;
                ensure!(
                    sidecar.account == receipt.account
                        && sidecar.active_launch == Some(receipt.launch)
                        && sidecar.provider == binding.provider
                        && sidecar.generation == binding.generation
                        && sidecar.active_credential_generation == Some(expected.donor_generation),
                    "native donor sidecar mismatch before launch gate release"
                );
                scoped.verify_native_donor_local_carry_evidence(&expected)?;
            }
            None if scoped.native_profile_bound(&binding.provider, binding.generation)
                && self.binding_supports_native_donor_fence(binding) =>
            {
                let effective = self
                    .account_worker_donor_sidecar(&self.current_agent_key(session)?)?
                    .filter(|sidecar| {
                        sidecar.account == receipt.account
                            && sidecar.active_launch == Some(receipt.launch)
                    })
                    .and_then(|sidecar| sidecar.active_credential_generation)
                    .unwrap_or(binding.generation);
                ensure!(
                    !scoped
                        .has_newer_active_native_generation_locked(&binding.provider, effective,)?,
                    "a newer native sign-in supersedes this worker before launch gate release"
                );
            }
            None => {}
        }
        Ok(())
    }

    /// Durable binding comparison for restart/adoption. Missing old binding
    /// metadata is unknown and cannot authorize a named worker replacement.
    pub fn account_worker_binding_matches(
        &self,
        launch: &crate::runtime_wire::StartSession,
    ) -> Result<bool> {
        self.account_worker_binding_admits(launch, false)
    }

    /// Verify that a durable confirmed-exit receipt proves a retained broker
    /// launch declaration has no live writer (R4-F9): requires `tree_exited`,
    /// matching account, and either explicit never-launched proof (`unlaunched`
    /// with no binding) or a full recorded binding matching `launch` (or
    /// explicitly carried via [`Self::account_release_carries`]).
    pub fn account_worker_exit_matches_retained(
        &self,
        launch: &crate::runtime_wire::StartSession,
        receipt: &WorkerExit,
    ) -> Result<bool> {
        if !receipt.tree_exited
            || !self.binding_matches_scope(receipt, launch.account_scope.as_ref())?
            || receipt.account != launch.provider_account_id
            || receipt.agent_no != launch.agent_no.unwrap_or(1)
        {
            return Ok(false);
        }
        if receipt.unlaunched && receipt.binding.is_none() {
            return Ok(true);
        }
        let Some(binding) = &receipt.binding else {
            return Ok(false);
        };
        let declared = WorkerBinding::from_launch(launch)?;
        Ok(*binding == declared
            || self.account_release_carries(&receipt.account, binding, &declared))
    }

    /// [`Self::account_worker_binding_matches`], also admitting a release the
    /// same login carries over to ([`Self::account_release_carries`]). The
    /// previous tree must have exited unless `replacing`: a reset confirms the
    /// stop before its launch, whose journal entry rechecks the exit.
    pub fn account_worker_binding_admits(
        &self,
        launch: &crate::runtime_wire::StartSession,
        replacing: bool,
    ) -> Result<bool> {
        self.check_custody_session(
            &launch.provider,
            &launch.provider_account_id,
            &launch.agent_key(),
        )?;
        let previous = self.account_worker_exit(&launch.agent_key())?;
        if let Some(exit) = &previous
            && !self.binding_matches_scope(exit, launch.account_scope.as_ref())?
        {
            return Ok(false);
        }
        if launch.provider_account_id.is_default() {
            return Ok(previous.is_none() && launch.provider_credential_auth_generation.is_none());
        }
        let incoming = WorkerBinding::from_launch(launch)?;
        if let Some(donor) = launch.provider_credential_auth_generation {
            if donor <= incoming.generation {
                return Ok(false);
            }
            if let Err(error) = self.ensure_account_donor_admits(launch) {
                if crate::provider_behavior::is_provider_auth_required_error(&error.to_string()) {
                    return Err(error);
                }
                return Ok(false);
            }
        }
        let sidecar = self.account_worker_donor_sidecar(&launch.agent_key())?;
        let floor = sidecar
            .as_ref()
            .filter(|s| {
                s.account == launch.provider_account_id
                    && s.provider == incoming.provider
                    && s.generation == incoming.generation
            })
            .map_or(incoming.generation, |s| s.effective_generation_floor);
        let incoming_effective = launch
            .provider_credential_auth_generation
            .unwrap_or(incoming.generation);
        if incoming_effective < floor {
            return Ok(false);
        }
        let Some(old) = previous else {
            return Ok(true);
        };
        let binding_ok = old.account == launch.provider_account_id
            && old.binding.as_ref().is_some_and(|binding| {
                *binding == incoming
                    || ((replacing || old.tree_exited)
                        && self.account_release_carries(&old.account, binding, &incoming))
            });
        if !binding_ok {
            return Ok(false);
        }
        let old_donor = sidecar
            .filter(|s| s.account == old.account && s.active_launch == Some(old.launch))
            .and_then(|s| s.active_credential_generation);
        if old_donor == launch.provider_credential_auth_generation {
            return Ok(true);
        }
        let old_effective = old_donor
            .unwrap_or_else(|| old.binding.as_ref().map_or(0, |binding| binding.generation));
        Ok((replacing || old.tree_exited) && incoming_effective >= old_effective)
    }

    /// A named login carries one session's worker binding to another release
    /// in place: same account, Provider and login generation, and the login's
    /// native profile admits the release (identical signed authentication to
    /// its retained signed-in release; see `read_native_profile`). The native
    /// home and session are unchanged; this is never a new login.
    pub fn account_release_carries(
        &self,
        account: &ProviderAccountId,
        previous: &WorkerBinding,
        incoming: &WorkerBinding,
    ) -> bool {
        self.release_carries_with(account, previous, incoming, &|provider, digest| {
            self.package_for_generation(provider, digest)
                .map(|(package, _)| package)
        })
    }

    /// [`Self::account_release_carries`] with an explicit retained-package
    /// lookup (the verified installed generations in production).
    pub(super) fn release_carries_with(
        &self,
        account: &ProviderAccountId,
        previous: &WorkerBinding,
        incoming: &WorkerBinding,
        retained: &dyn Fn(&str, &str) -> Result<super::super::ProviderPackage>,
    ) -> bool {
        if *previous == *incoming {
            return true;
        }
        self.verify_release_carry_admitted_with(account, previous, incoming, retained)
            .is_ok()
    }

    fn verify_release_carry_admitted_with(
        &self,
        account: &ProviderAccountId,
        previous: &WorkerBinding,
        incoming: &WorkerBinding,
        retained: &dyn Fn(&str, &str) -> Result<super::super::ProviderPackage>,
    ) -> Result<()> {
        ensure!(
            !account.is_default()
                && previous.provider == incoming.provider
                && previous.generation == incoming.generation
                && incoming.generation > 0,
            "release carry requires same named account, provider, and auth generation"
        );
        self.ensure_named_account_not_fenced(account, &incoming.provider)?;
        let package = retained(&incoming.provider, &incoming.digest)?;
        ensure!(
            package.manifest.id == incoming.provider
                && package.manifest.version == incoming.version,
            "incoming release package identity mismatch"
        );
        let scoped = self.for_account(account)?;
        if scoped.native_session(&package, incoming.generation) {
            scoped.native_profile_home_with(&package, incoming.generation, retained)?;
            let _ =
                scoped.native_profile_carry_evidence(&incoming.provider, incoming.generation)?;
            Ok(())
        } else {
            scoped.portable_replica_carry_admitted_with(
                &package,
                previous,
                incoming.generation,
                retained,
            )
        }
    }

    fn verify_release_carry_with(
        &self,
        account: &ProviderAccountId,
        previous: &WorkerBinding,
        incoming: &WorkerBinding,
        retained: &dyn Fn(&str, &str) -> Result<super::super::ProviderPackage>,
    ) -> Result<ReleaseCarryEvidence> {
        ensure!(
            !account.is_default()
                && previous.provider == incoming.provider
                && previous.generation == incoming.generation
                && incoming.generation > 0,
            "release carry requires same named account, provider, and auth generation"
        );
        self.ensure_named_account_not_fenced(account, &incoming.provider)?;
        let package = retained(&incoming.provider, &incoming.digest)?;
        ensure!(
            package.manifest.id == incoming.provider
                && package.manifest.version == incoming.version,
            "incoming release package identity mismatch"
        );
        let scoped = self.for_account(account)?;
        if scoped.native_session(&package, incoming.generation) {
            scoped.native_profile_home_with(&package, incoming.generation, retained)?;
            Ok(ReleaseCarryEvidence::Native(
                scoped.native_profile_carry_evidence(&incoming.provider, incoming.generation)?,
            ))
        } else {
            Ok(ReleaseCarryEvidence::Portable(
                scoped.portable_replica_carry_evidence_with(
                    &package,
                    previous,
                    incoming.generation,
                    retained,
                )?,
            ))
        }
    }

    /// [`Self::account_release_carries`] for two launch declarations.
    pub fn account_launch_carries(
        &self,
        previous: &crate::runtime_wire::StartSession,
        incoming: &crate::runtime_wire::StartSession,
    ) -> bool {
        let account = &incoming.provider_account_id;
        if previous.provider_account_id != *account {
            return false;
        }
        let (Ok(old), Ok(new)) = (
            WorkerBinding::from_launch(previous),
            WorkerBinding::from_launch(incoming),
        ) else {
            return false;
        };
        if !self.account_release_carries(account, &old, &new) {
            return false;
        }
        let old_effective = previous
            .provider_credential_auth_generation
            .unwrap_or(old.generation);
        let new_effective = incoming
            .provider_credential_auth_generation
            .unwrap_or(new.generation);
        new_effective >= old_effective && self.ensure_account_donor_admits(incoming).is_ok()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn begin_bound_account_worker(
        &self,
        launch: &crate::runtime_wire::StartSession,
    ) -> Result<uuid::Uuid> {
        self.begin_contained_account_worker(launch, None)
    }

    /// Pre-verify on a blocking thread whether a named worker launch's release
    /// carries over from the session's recorded exit binding so the final
    /// synchronous spawn fence never verifies retained Provider runtimes inline.
    pub fn prepare_contained_account_worker_carry(
        &self,
        launch: &crate::runtime_wire::StartSession,
    ) -> Result<Option<VerifiedReleaseCarry>> {
        self.prepare_contained_account_worker_carry_inner(launch, None, false)
    }

    /// Launch-bound variant of [`Self::prepare_contained_account_worker_carry`]:
    /// binds any portable Service-vault carry proof to the exact sealed replica
    /// (`launch_portable`) that supplied the launch environment/home (R2-H4).
    pub fn prepare_contained_account_worker_carry_for_launch(
        &self,
        launch: &crate::runtime_wire::StartSession,
        launch_portable: Option<&super::PortableReplicaCarryEvidence>,
    ) -> Result<Option<VerifiedReleaseCarry>> {
        self.prepare_contained_account_worker_carry_inner(launch, launch_portable, true)
    }

    fn prepare_contained_account_worker_carry_inner(
        &self,
        launch: &crate::runtime_wire::StartSession,
        launch_portable: Option<&super::PortableReplicaCarryEvidence>,
        require_launch_portable: bool,
    ) -> Result<Option<VerifiedReleaseCarry>> {
        if launch.provider_account_id.is_default() {
            return Ok(None);
        }
        self.check_custody_session(
            &launch.provider,
            &launch.provider_account_id,
            &launch.agent_key(),
        )?;
        let incoming = WorkerBinding::from_launch(launch)?;
        let Some(old) = self.account_worker_exit(&launch.agent_key())? else {
            return Ok(None);
        };
        let Some(previous) = old.binding else {
            return Ok(None);
        };
        if previous == incoming {
            return Ok(None);
        }
        if let Ok(evidence) = self.verify_release_carry_with(
            &launch.provider_account_id,
            &previous,
            &incoming,
            &|provider, digest| {
                self.package_for_generation(provider, digest)
                    .map(|(package, _)| package)
            },
        ) {
            if require_launch_portable && let ReleaseCarryEvidence::Portable(expected) = &evidence {
                ensure!(
                    launch_portable == Some(expected),
                    PortableLaunchCredentialsChanged::Preparation
                );
            }
            return Ok(Some(VerifiedReleaseCarry {
                account: launch.provider_account_id.clone(),
                previous_launch: old.launch,
                previous,
                incoming,
                evidence,
            }));
        }
        Ok(None)
    }

    pub fn begin_contained_account_worker_with_carry(
        &self,
        launch: &crate::runtime_wire::StartSession,
        containment: Option<&crate::cgroup::ContainmentIdentity>,
        carry: Option<&VerifiedReleaseCarry>,
    ) -> Result<uuid::Uuid> {
        let ((), id) = self.begin_account_worker_binding_with_spawn(
            &launch.agent_key(),
            &launch.provider_account_id,
            Some(WorkerBinding::from_launch(launch)?),
            launch.provider_credential_auth_generation,
            containment.cloned(),
            carry,
            None,
            None,
            |_| Ok(()),
        )?;
        Ok(id)
    }

    /// Atomically recheck named-account admission, carried/projected portable
    /// replica evidence, native donor evidence, journal the launch, and invoke
    /// synchronous `spawn_fn` under `auth_candidates` so concurrent `apply_auth`
    /// or native login completion cannot rotate credentials between recheck and
    /// process spawn (R2-H4).
    pub fn begin_and_spawn_contained_account_worker<T, F>(
        &self,
        launch: &crate::runtime_wire::StartSession,
        containment: Option<&crate::cgroup::ContainmentIdentity>,
        carry: Option<&VerifiedReleaseCarry>,
        launch_portable: Option<&super::PortableReplicaCarryEvidence>,
        launch_native_donor: Option<&super::super::NativeDonorCarryEvidence>,
        spawn_fn: F,
    ) -> Result<(T, uuid::Uuid)>
    where
        F: FnOnce(uuid::Uuid) -> Result<T>,
    {
        self.begin_account_worker_binding_with_spawn(
            &launch.agent_key(),
            &launch.provider_account_id,
            Some(WorkerBinding::from_launch(launch)?),
            launch.provider_credential_auth_generation,
            containment.cloned(),
            carry,
            launch_portable,
            launch_native_donor,
            spawn_fn,
        )
    }

    pub fn begin_contained_account_worker(
        &self,
        launch: &crate::runtime_wire::StartSession,
        containment: Option<&crate::cgroup::ContainmentIdentity>,
    ) -> Result<uuid::Uuid> {
        let carry = self.prepare_contained_account_worker_carry(launch)?;
        self.begin_contained_account_worker_with_carry(launch, containment, carry.as_ref())
    }

    /// Persist before spawn. Unknown prior launches cannot be overwritten even
    /// after a broker restart. A new launch invalidates the previous exit proof.
    #[cfg(any(test, feature = "test-support"))]
    pub fn begin_account_worker(
        &self,
        session: &str,
        account: &ProviderAccountId,
    ) -> Result<uuid::Uuid> {
        let ((), id) = self.begin_account_worker_binding_with_spawn(
            &self.current_agent_key(session)?,
            account,
            None,
            None,
            None,
            None,
            None,
            None,
            |_| Ok(()),
        )?;
        Ok(id)
    }

    fn verify_previous_worker_exit_locked(
        &self,
        key: &SessionAgentKey,
        account: &ProviderAccountId,
        binding: Option<&WorkerBinding>,
        credential_auth_generation: Option<u64>,
        carry: Option<&VerifiedReleaseCarry>,
    ) -> Result<()> {
        let Some(old) = self.account_worker_exit(key)? else {
            return Ok(());
        };
        ensure!(
            old.account == *account && old.tree_exited,
            "previous worker tree exit unconfirmed"
        );
        let carry_valid = matches!(
            (&old.binding, binding, carry),
            (Some(previous), Some(incoming), Some(proof))
                if proof.account == *account
                    && proof.previous_launch == old.launch
                    && proof.previous == *previous
                    && proof.incoming == *incoming
                    && self
                        .for_account(account)
                        .and_then(|scoped| match &proof.evidence {
                            ReleaseCarryEvidence::Native(expected) => scoped
                                .native_profile_local_carry_evidence(
                                    &incoming.provider,
                                    incoming.generation,
                                )
                                .map(|live| live == *expected),
                            ReleaseCarryEvidence::Portable(expected) => scoped
                                .portable_replica_local_carry_evidence_for(
                                    &incoming.provider,
                                    incoming.generation,
                                    &expected.credential_relative_paths,
                                )
                                .map(|live| live == *expected),
                        })
                        .unwrap_or(false)
        );
        ensure!(
            old.binding.as_ref() == binding || carry_valid,
            "worker native binding changed without readmission"
        );
        if let Some(binding) = binding
            && let Some(previous_sidecar) =
                self.account_worker_donor_sidecar(key)?.filter(|sidecar| {
                    sidecar.account == *account
                        && sidecar.provider == binding.provider
                        && sidecar.generation == binding.generation
                })
        {
            let incoming_effective = credential_auth_generation.unwrap_or(binding.generation);
            ensure!(
                incoming_effective >= previous_sidecar.effective_generation_floor,
                "worker native credential donor generation cannot decrease below durable floor"
            );
        }
        Ok(())
    }

    fn verify_native_launch_fence_locked(
        &self,
        account: &ProviderAccountId,
        binding: Option<&WorkerBinding>,
        credential_auth_generation: Option<u64>,
        launch_native_donor: Option<&super::super::NativeDonorCarryEvidence>,
    ) -> Result<Option<super::super::native_profile::LaunchNativeEvidence>> {
        let Some(binding) = binding else {
            ensure!(
                credential_auth_generation.is_none() && launch_native_donor.is_none(),
                "native credential donor requires a bound worker launch"
            );
            return Ok(None);
        };
        let scoped = self.for_account(account)?;
        if let Some(donor_generation) = credential_auth_generation {
            let expected = launch_native_donor.ok_or_else(|| {
                anyhow::anyhow!("native credential donor evidence missing before worker spawn")
            })?;
            ensure!(
                expected.provider == binding.provider
                    && expected.session_generation == binding.generation
                    && expected.donor_generation == donor_generation,
                "native credential donor evidence scope mismatch before worker spawn"
            );
            scoped.verify_native_donor_local_carry_evidence(expected)?;
            return Ok(Some(
                super::super::native_profile::LaunchNativeEvidence::Donor(Box::new(
                    expected.clone(),
                )),
            ));
        }
        ensure!(
            launch_native_donor.is_none(),
            "unexpected native credential donor evidence for exact-generation worker"
        );
        if scoped.native_profile_bound(&binding.provider, binding.generation)
            && self.binding_supports_native_donor_fence(binding)
        {
            ensure!(
                !scoped.has_newer_active_native_generation_locked(
                    &binding.provider,
                    binding.generation,
                )?,
                "a newer native sign-in supersedes this worker before spawn"
            );
            return Ok(Some(
                super::super::native_profile::LaunchNativeEvidence::Exact {
                    provider: binding.provider.clone(),
                    generation: binding.generation,
                },
            ));
        }
        Ok(None)
    }

    fn verify_portable_launch_locked(
        &self,
        key: &SessionAgentKey,
        account: &ProviderAccountId,
        binding: Option<&WorkerBinding>,
        carry: Option<&VerifiedReleaseCarry>,
        launch_portable: Option<&super::PortableReplicaCarryEvidence>,
    ) -> Result<()> {
        let Some(binding) = binding else {
            return Ok(());
        };
        self.check_custody_session(&binding.provider, account, key)?;
        self.require_custody(&binding.provider)?;
        self.ensure_named_account_not_fenced(account, &binding.provider)?;
        if let Some(expected) = launch_portable {
            let live = self
                .for_account(account)?
                .portable_replica_local_carry_evidence_for(
                    &binding.provider,
                    binding.generation,
                    &expected.credential_relative_paths,
                )?;
            ensure!(live == *expected, PortableLaunchCredentialsChanged::Spawn);
            if let Some(proof) = carry
                && let ReleaseCarryEvidence::Portable(proof_ev) = &proof.evidence
            {
                ensure!(
                    proof_ev == expected,
                    "portable carry proof does not match launch credentials"
                );
            }
        }
        Ok(())
    }

    fn persist_worker_donor_sidecar_for_launch(
        &self,
        key: &SessionAgentKey,
        account: &ProviderAccountId,
        launch: uuid::Uuid,
        binding: Option<&WorkerBinding>,
        credential_auth_generation: Option<u64>,
    ) -> Result<()> {
        let Some(binding) = binding else {
            return Ok(());
        };
        let existing = self.account_worker_donor_sidecar(key)?;
        let prev_floor = existing
            .as_ref()
            .filter(|s| {
                s.account == *account
                    && s.provider == binding.provider
                    && s.generation == binding.generation
            })
            .map_or(binding.generation, |s| s.effective_generation_floor);
        let effective = credential_auth_generation.unwrap_or(binding.generation);
        ensure!(
            effective >= prev_floor,
            "worker native credential donor generation cannot decrease below durable floor"
        );
        if credential_auth_generation.is_some() || existing.is_some() {
            self.persist_worker_donor_sidecar(
                key,
                &WorkerDonorSidecar {
                    agent_no: key.agent_no(),
                    schema: 1,
                    session: key.session_id().into(),
                    account: account.clone(),
                    provider: binding.provider.clone(),
                    generation: binding.generation,
                    effective_generation_floor: prev_floor.max(effective),
                    active_launch: Some(launch),
                    active_credential_generation: credential_auth_generation,
                },
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn begin_account_worker_binding_with_spawn<T, F>(
        &self,
        key: &SessionAgentKey,
        account: &ProviderAccountId,
        binding: Option<WorkerBinding>,
        credential_auth_generation: Option<u64>,
        containment: Option<crate::cgroup::ContainmentIdentity>,
        carry: Option<&VerifiedReleaseCarry>,
        launch_portable: Option<&super::PortableReplicaCarryEvidence>,
        launch_native_donor: Option<&super::super::NativeDonorCarryEvidence>,
        spawn_fn: F,
    ) -> Result<(T, uuid::Uuid)>
    where
        F: FnOnce(uuid::Uuid) -> Result<T>,
    {
        let session = key.session_id();
        ensure!(
            self.current_agent_key(session)? == *key,
            "agent_identity_changed"
        );
        ensure!(
            !account.is_default()
                && !session.is_empty()
                && session.len() <= 512
                && !session.contains('\0'),
            "invalid worker exit scope"
        );
        let boot = current_boot()?;
        if let Some(identity) = &containment {
            ensure!(
                Some(identity.boot()) == boot
                    && *identity.owner() == crate::cgroup::ProcessOwner::current()?,
                "worker containment owner mismatch"
            );
        }
        self.reconcile_worker_boot(session, boot)?;
        let _guard = self.auth_candidates.lock();
        ensure!(
            !self.account_session_stopped(session)?,
            "account session is stopped"
        );
        self.verify_portable_launch_locked(key, account, binding.as_ref(), carry, launch_portable)?;
        let native_evidence = self.verify_native_launch_fence_locked(
            account,
            binding.as_ref(),
            credential_auth_generation,
            launch_native_donor,
        )?;
        self.verify_previous_worker_exit_locked(
            key,
            account,
            binding.as_ref(),
            credential_auth_generation,
            carry,
        )?;
        let launch = uuid::Uuid::new_v4();
        let mut receipt = WorkerExit {
            agent_no: key.agent_no(),
            schema: 1,
            session: session.into(),
            account: account.clone(),
            launch,
            tree_exited: false,
            binding,
            readmission: None,
            boot,
            rebooted_into: None,
            systemd: None,
            containment,
            launcher: crate::cgroup::ProcessOwner::current().ok(),
            unlaunched: false,
        };
        // Persist donor intent & monotonic floor BEFORE writing `WorkerExit`
        // (`tree_exited = false`) so a sidecar write/fsync failure never leaves
        // an unstarted worker durably recorded as live.
        self.persist_worker_donor_sidecar_for_launch(
            key,
            account,
            launch,
            receipt.binding.as_ref(),
            credential_auth_generation,
        )?;
        if let Err(error) = self.persist_worker_exit(&receipt.key(), &receipt) {
            self.clear_active_worker_donor_launch(&receipt.key(), launch);
            return Err(error);
        }
        match spawn_fn(launch) {
            Ok(spawned) => {
                let mut carry_map = self.launch_portable_carry.lock();
                carry_map.retain(|(sess, _), _| sess != session);
                if let Some(expected) = launch_portable {
                    carry_map.insert((session.to_owned(), launch), expected.clone());
                }
                let mut native_map = self.launch_native_carry.lock();
                native_map.retain(|(sess, _), _| sess != session);
                if let Some(evidence) = native_evidence {
                    native_map.insert((session.to_owned(), launch), evidence);
                }
                Ok((spawned, launch))
            }
            Err(error) => {
                self.launch_portable_carry
                    .lock()
                    .retain(|(sess, _), _| sess != session);
                self.launch_native_carry
                    .lock()
                    .retain(|(sess, _), _| sess != session);
                // Synchronous spawn failure did not start provider code; record
                // exit under the same `auth_candidates` guard so no reader sees
                // an unstarted process as active. Keep unknown state if recording
                // fails. Preserve durable `effective_generation_floor`.
                receipt.tree_exited = true;
                self.persist_worker_exit(&receipt.key(), &receipt)
                    .map_err(|record_err| {
                        anyhow::anyhow!(
                            "spawn failed ({error:#}); recording non-start failed: {record_err:#}"
                        )
                    })?;
                self.clear_active_worker_donor_launch(&receipt.key(), launch);
                Err(error)
            }
        }
    }

    /// Fence a named session this Machine never launched. Every named spawn
    /// journals its launch here before executing, under the same lock, so an
    /// absent journal proves no worker ran. The stop fence is written first;
    /// afterwards no launch can be journaled, so a retry after a partial
    /// commit still proves absence. The exited receipt makes that proof
    /// observable through the ordinary worker-exit query.
    pub fn fence_unlaunched_account_session(
        &self,
        session: &str,
        account: &ProviderAccountId,
    ) -> Result<()> {
        ensure!(
            !account.is_default()
                && !session.is_empty()
                && session.len() <= 512
                && !session.contains('\0'),
            "invalid worker exit scope"
        );
        let boot = current_boot()?;
        let _guard = self.auth_candidates.lock();
        if let Some(old) = self.account_worker_exit_current(session)? {
            ensure!(
                old.unlaunched && old.tree_exited && old.account == *account,
                "session has a worker launch journal"
            );
            return Ok(());
        }
        if self.account_session_stopped(session)? {
            ensure!(
                self.account_stop_matches(session, account)?,
                "account stop scope mismatch"
            );
        } else {
            self.persist_account_stop_locked(session, account, None)?;
        }
        self.persist_worker_exit(
            &self.current_agent_key(session)?,
            &WorkerExit {
                agent_no: self.current_agent_key(session)?.agent_no(),
                schema: 1,
                session: session.into(),
                account: account.clone(),
                launch: uuid::Uuid::new_v4(),
                tree_exited: true,
                binding: None,
                readmission: None,
                boot,
                rebooted_into: None,
                systemd: None,
                containment: None,
                launcher: None,
                unlaunched: true,
            },
        )
    }

    /// A new kernel boot ends every process from the recorded old boot. The
    /// journal remains scoped to this Machine's local state; moving journals
    /// between hosts is not a supported recovery mechanism.
    pub fn reconcile_account_worker_boot(&self, session: &str) -> Result<()> {
        self.reconcile_worker_boot(session, current_boot()?)
    }

    /// Explicit stop/recycle only; passive reads never kill an active worker.
    /// Reload the exact launch after the await so a stale recovery cannot mark
    /// a newer worker exited. Missing legacy containment remains unknown.
    pub async fn terminate_account_worker_tree(&self, session: &str) -> Result<()> {
        self.reconcile_account_worker_boot(session)?;
        let Some(receipt) = self.account_worker_exit_current(session)? else {
            return Ok(());
        };
        if !receipt.tree_exited
            && let Some(identity) = &receipt.containment
        {
            identity.terminate().await?;
            self.record_account_worker_exit(&receipt.key(), &receipt.account, receipt.launch)?;
        }
        Ok(())
    }

    fn reconcile_worker_boot(&self, session: &str, current: Option<uuid::Uuid>) -> Result<()> {
        ensure!(
            current.is_none_or(|boot| !boot.is_nil()),
            "invalid current boot"
        );
        let _guard = self.auth_candidates.lock();
        let Some(mut receipt) = self.account_worker_exit_current(session)? else {
            return Ok(());
        };
        if !receipt.tree_exited
            && let (Some(previous), Some(current)) = (receipt.boot, current)
            && previous != current
        {
            receipt.tree_exited = true;
            receipt.rebooted_into = Some(current);
            self.persist_worker_exit(&receipt.key(), &receipt)?;
        }
        Ok(())
    }

    /// The owning reaper needs child wait and cgroup-empty confirmation. The
    /// spawn owner may also record a synchronous spawn failure (no execution).
    /// Stale owners cannot complete a replacement launch.
    pub fn record_account_worker_exit_current(
        &self,
        session: &str,
        account: &ProviderAccountId,
        launch: uuid::Uuid,
    ) -> Result<()> {
        self.record_account_worker_exit(&self.current_agent_key(session)?, account, launch)
    }

    pub fn record_account_worker_exit(
        &self,
        key: &SessionAgentKey,
        account: &ProviderAccountId,
        launch: uuid::Uuid,
    ) -> Result<()> {
        let session = key.session_id();
        let _guard = self.auth_candidates.lock();
        let mut receipt = self
            .account_worker_exit(key)?
            .ok_or_else(|| anyhow::anyhow!("worker launch missing"))?;
        ensure!(
            receipt.account == *account && receipt.launch == launch,
            "worker exit scope mismatch"
        );
        receipt.tree_exited = true;
        self.launch_portable_carry
            .lock()
            .remove(&(session.to_owned(), launch));
        self.launch_native_carry
            .lock()
            .remove(&(session.to_owned(), launch));
        let persisted = self.persist_worker_exit(&receipt.key(), &receipt);
        if persisted.is_ok() {
            self.clear_active_worker_donor_launch(key, launch);
        }
        persisted
    }

    pub fn bind_account_worker_systemd(
        &self,
        session: &str,
        account: &ProviderAccountId,
        launch: uuid::Uuid,
        binding: SystemdWorker,
    ) -> Result<()> {
        let _guard = self.auth_candidates.lock();
        let mut receipt = self
            .account_worker_exit_current(session)?
            .ok_or_else(|| anyhow::anyhow!("worker launch missing"))?;
        ensure!(
            receipt.account == *account && receipt.launch == launch,
            "worker binding scope mismatch"
        );
        ensure!(
            !receipt.tree_exited && receipt.containment.is_none(),
            "worker already exited or bound to Direct containment"
        );
        ensure!(
            !binding.boot.is_nil() && receipt.boot.is_none_or(|boot| boot == binding.boot),
            "worker binding boot mismatch"
        );
        ensure!(
            receipt.systemd.as_ref().is_none_or(|old| old == &binding),
            "worker systemd binding conflict"
        );
        receipt.systemd = Some(binding);
        self.persist_worker_exit(&receipt.key(), &receipt)
    }

    pub(super) fn persist_worker_exit(
        &self,
        key: &SessionAgentKey,
        receipt: &WorkerExit,
    ) -> Result<()> {
        ensure!(*key == receipt.key(), "worker exit key mismatch");
        self.write_agent_record(
            key,
            "worker-exits",
            self.worker_exit_root(),
            &marker_name(key.session_id()),
            receipt,
            if key.agent_no() == 1 { 4096 } else { 8192 },
        )
    }
}

fn current_boot() -> Result<Option<uuid::Uuid>> {
    crate::boot_identity::current()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine_protocol::Platform;

    impl MachinePluginStore {
        /// Installed, signed releases with an identical native auth contract.
        /// Only synthetic profile receipts are prepared; no login is run.
        pub(crate) fn antigravity_release_carry_fixture(
            &self,
            session: &str,
        ) -> (
            crate::runtime_wire::StartSession,
            crate::runtime_wire::StartSession,
        ) {
            use super::super::super::native_profile::tests::install_test_antigravity_generation;
            use crate::{provider_account::NativeLoginSpec, runtime_wire::StartSession};

            let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
            let mut source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(
                include_str!("../../../../../plugins/antigravity/provider.json"),
            )
            .unwrap();
            source.version = "0.2.81".into();
            let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
            let old_digest = install_test_antigravity_generation(self, &package, true);
            let scoped = self.for_account(&account).unwrap();
            scoped
                .prepare_native_profile(
                    "antigravity",
                    "fixture-login",
                    &NativeLoginSpec {
                        generation: 53,
                        method: "google-subscription".into(),
                        provider_version: package.manifest.version.clone(),
                        generation_digest: old_digest.clone(),
                    },
                )
                .unwrap();
            scoped
                .record_native_login_tree_exit("antigravity", 53, "fixture-login", true)
                .unwrap();
            scoped
                .complete_native_profile("antigravity", 53, "fixture-login")
                .unwrap();

            let old: StartSession = serde_json::from_value(serde_json::json!({
                "session_id": session,
                "provider": "antigravity",
                "provider_account_id": account,
                "provider_auth_generation": 53,
                "provider_version": package.manifest.version,
                "provider_generation_digest": old_digest,
                "cwd": "/fixture",
                "generation": "gen-1",
            }))
            .unwrap();
            let mut next_manifest = package.manifest.clone();
            next_manifest.version = "0.2.84".into();
            let next_package = cowboy_provider_sdk::build_package(next_manifest).unwrap();
            let mut next = old.clone();
            next.provider_version = next_package.manifest.version.clone();
            next.provider_generation_digest =
                install_test_antigravity_generation(self, &next_package, true);
            assert!(self.account_launch_carries(&old, &next));
            (old, next)
        }

        /// Rewrite the recorded account, bypassing the reader's validation.
        pub(crate) fn set_worker_exit_account_for_test(
            &self,
            key: &SessionAgentKey,
            account: ProviderAccountId,
        ) {
            let mut receipt = self.account_worker_exit(key).unwrap().unwrap();
            receipt.account = account;
            self.persist_worker_exit(key, &receipt).unwrap();
        }

        pub(crate) fn set_worker_exit_boot_for_test(&self, session: &str, boot: uuid::Uuid) {
            let mut receipt = self.account_worker_exit_current(session).unwrap().unwrap();
            assert!(!receipt.tree_exited && receipt.containment.is_none());
            receipt.boot = Some(boot);
            if let Some(binding) = &mut receipt.systemd {
                binding.boot = boot;
            }
            if let Some(launcher) = &mut receipt.launcher {
                launcher.boot = boot;
            }
            self.persist_worker_exit(&receipt.key(), &receipt).unwrap();
        }

        pub(crate) fn retire_unbound_worker_launcher_for_test(&self, session: &str) {
            let mut receipt = self.account_worker_exit_current(session).unwrap().unwrap();
            assert!(!receipt.tree_exited && receipt.systemd.is_none());
            let launcher = receipt.launcher.as_mut().unwrap();
            // Simulate PID reuse, with the original boot and PID namespace.
            launcher.start += 1;
            assert!(launcher.exited().unwrap());
            self.persist_worker_exit(&receipt.key(), &receipt).unwrap();
        }

        #[cfg(target_os = "linux")]
        pub(crate) fn set_worker_launcher_for_test(
            &self,
            session: &str,
            launcher: crate::cgroup::ProcessOwner,
        ) {
            let mut receipt = self.account_worker_exit_current(session).unwrap().unwrap();
            assert!(!receipt.tree_exited && receipt.systemd.is_none());
            receipt.containment.as_mut().unwrap().owner = launcher.clone();
            receipt.launcher = Some(launcher);
            self.persist_worker_exit(&receipt.key(), &receipt).unwrap();
        }
    }

    #[test]
    fn worker_boot_recovery_requires_known_distinct_boots() {
        let temp = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(temp.path(), Platform::Linux, "x86_64".into()).unwrap();
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        store.begin_account_worker("s", &account).unwrap();
        let mut receipt = store.account_worker_exit_current("s").unwrap().unwrap();
        let old_boot = uuid::Uuid::new_v4();
        receipt.boot = Some(old_boot);
        store.persist_worker_exit(&receipt.key(), &receipt).unwrap();
        store.reconcile_worker_boot("s", Some(old_boot)).unwrap();
        store.reconcile_worker_boot("s", None).unwrap();
        assert!(
            !store
                .account_worker_exit_current("s")
                .unwrap()
                .unwrap()
                .tree_exited
        );
        assert!(
            store
                .reconcile_worker_boot("s", Some(uuid::Uuid::nil()))
                .is_err()
        );
        store
            .reconcile_worker_boot("s", Some(uuid::Uuid::new_v4()))
            .unwrap();
        drop(store);
        let store = MachinePluginStore::new(temp.path(), Platform::Linux, "x86_64".into()).unwrap();
        let recovered = store.account_worker_exit_current("s").unwrap().unwrap();
        assert!(recovered.tree_exited);
        assert!(recovered.rebooted_into.is_some());
        assert_eq!(recovered.boot, Some(old_boot));
        assert_eq!(recovered.launch, receipt.launch);
        let replacement = store.begin_account_worker("s", &account).unwrap();
        assert_ne!(replacement, receipt.launch);
        assert!(
            store
                .record_account_worker_exit_current("s", &account, receipt.launch)
                .is_err()
        );
        // Legacy journals without a boot stamp cannot infer a reboot.
        let mut unknown = store.account_worker_exit_current("s").unwrap().unwrap();
        unknown.boot = None;
        store.persist_worker_exit(&unknown.key(), &unknown).unwrap();
        store
            .reconcile_worker_boot("s", Some(uuid::Uuid::new_v4()))
            .unwrap();
        assert!(
            !store
                .account_worker_exit_current("s")
                .unwrap()
                .unwrap()
                .tree_exited
        );
        unknown.boot = Some(uuid::Uuid::nil());
        store.persist_worker_exit(&unknown.key(), &unknown).unwrap();
        assert!(store.reconcile_account_worker_boot("s").is_err());
    }

    #[test]
    fn worker_exit_journal_survives_restart_and_rejects_stale_reapers() {
        let temp = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(temp.path(), Platform::Linux, "x86_64".into()).unwrap();
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        assert!(store.account_worker_exit_current("s").unwrap().is_none());
        assert!(!store.worker_exit_root().exists());
        let first = store.begin_account_worker("s", &account).unwrap();
        drop(store);
        let store = MachinePluginStore::new(temp.path(), Platform::Linux, "x86_64".into()).unwrap();
        assert!(
            !store
                .account_worker_exit_current("s")
                .unwrap()
                .unwrap()
                .tree_exited
        );
        assert!(store.begin_account_worker("s", &account).is_err());
        let other = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        assert!(
            store
                .record_account_worker_exit_current("s", &other, first)
                .is_err()
        );
        store
            .record_account_worker_exit_current("s", &account, first)
            .unwrap();
        store
            .record_account_worker_exit_current("s", &account, first)
            .unwrap();
        let second = store.begin_account_worker("s", &account).unwrap();
        let request = crate::provider_account::WorkerExitRequest {
            agent_no: None,
            stop_command_id: None,
            account_id: account.clone(),
            session_id: "s".into(),
        };
        assert!(
            store
                .observe_account_worker_exit(&request)
                .unwrap()
                .is_none()
        );
        assert_ne!(first, second);
        assert!(
            store
                .record_account_worker_exit_current("s", &account, first)
                .is_err()
        );
        assert!(
            !store
                .account_worker_exit_current("s")
                .unwrap()
                .unwrap()
                .tree_exited
        );
        store.stop_account_session("s", &account).unwrap();
        assert!(
            store
                .observe_account_worker_exit(&request)
                .unwrap()
                .is_none()
        );
        store
            .record_account_worker_exit_current("s", &account, second)
            .unwrap();
        assert!(store.begin_account_worker("s", &account).is_err());
        drop(store);
        let store = MachinePluginStore::new(temp.path(), Platform::Linux, "x86_64".into()).unwrap();
        let receipt = store.account_worker_exit_current("s").unwrap().unwrap();
        assert!(receipt.tree_exited);
        assert_eq!(receipt.launch, second);
        assert_eq!(
            store
                .observe_account_worker_exit(&request)
                .unwrap()
                .unwrap()
                .launch_id,
            second
        );
        let wrong = crate::provider_account::WorkerExitRequest {
            agent_no: None,
            account_id: other,
            ..request
        };
        assert!(store.observe_account_worker_exit(&wrong).unwrap().is_none());
    }
}
#[test]
fn tree_observation_is_bound_to_the_current_stop_command() {
    let temp = tempfile::tempdir().unwrap();
    let open = || {
        MachinePluginStore::new(
            temp.path(),
            crate::machine_protocol::Platform::Linux,
            "x86_64".into(),
        )
        .unwrap()
    };
    let store = open();
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let launch = store.begin_account_worker("s", &account).unwrap();
    store
        .record_account_worker_exit_current("s", &account, launch)
        .unwrap();
    store.stop_account_session("s", &account).unwrap();
    let mut request = crate::provider_account::WorkerExitRequest {
        agent_no: None,
        account_id: account.clone(),
        session_id: "s".into(),
        stop_command_id: Some("stop-a".into()),
    };
    assert!(
        store
            .observe_account_worker_exit(&request)
            .unwrap()
            .is_none()
    );
    store
        .stop_account_session_scoped("s", &account, "stop-a")
        .unwrap();
    assert_eq!(
        store
            .observe_account_worker_exit(&request)
            .unwrap()
            .unwrap()
            .launch_id,
        launch
    );
    store
        .stop_account_session_scoped("s", &account, "stop-b")
        .unwrap();
    assert!(
        store
            .observe_account_worker_exit(&request)
            .unwrap()
            .is_none()
    );
    drop(store);
    let store = open();
    assert_eq!(
        store.account_stops().unwrap(),
        vec![(SessionAgentKey::new("s", 1), account.clone())]
    );
    assert!(store.begin_account_worker("s", &account).is_err());
    request.stop_command_id = Some("stop-b".into());
    assert_eq!(
        store
            .observe_account_worker_exit(&request)
            .unwrap()
            .unwrap()
            .launch_id,
        launch
    );
}

#[test]
fn r4_f9_retained_declaration_exit_check_rejects_bindingless_and_unrelated_generations() {
    let temp = tempfile::tempdir().unwrap();
    let store = MachinePluginStore::new(
        temp.path(),
        crate::machine_protocol::Platform::Linux,
        "x86_64".into(),
    )
    .unwrap();
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let launch: crate::runtime_wire::StartSession = serde_json::from_value(serde_json::json!({
        "session_id": "sess-r4-f9",
        "provider": "antigravity",
        "provider_account_id": account.as_str(),
        "provider_version": "0.2.52",
        "provider_generation_digest": "sha256:newgen",
        "provider_auth_generation": 3,
        "cwd": "/fixture",
        "generation": "worker"
    }))
    .unwrap();

    // Binding-less non-unlaunched exited receipt MUST fail closed.
    let legacy_id = store.begin_account_worker("sess-legacy", &account).unwrap();
    store
        .record_account_worker_exit_current("sess-legacy", &account, legacy_id)
        .unwrap();
    let legacy_receipt = store
        .account_worker_exit_current("sess-legacy")
        .unwrap()
        .unwrap();
    assert!(
        !store
            .account_worker_exit_matches_retained(&launch, &legacy_receipt)
            .unwrap()
    );

    // Exited receipt for a different Provider generation / auth generation MUST fail closed.
    let mut prior_launch = launch.clone();
    prior_launch.session_id = "sess-prior".into();
    prior_launch.provider_version = "0.2.50".into();
    prior_launch.provider_generation_digest = "sha256:oldgen".into();
    prior_launch.provider_auth_generation = Some(2);
    let prior_id = store.begin_bound_account_worker(&prior_launch).unwrap();
    store
        .record_account_worker_exit_current("sess-prior", &account, prior_id)
        .unwrap();
    let prior_receipt = store
        .account_worker_exit_current("sess-prior")
        .unwrap()
        .unwrap();
    assert!(
        !store
            .account_worker_exit_matches_retained(&launch, &prior_receipt)
            .unwrap()
    );

    // Exact matching exited receipt passes.
    let exact_id = store.begin_bound_account_worker(&launch).unwrap();
    store
        .record_account_worker_exit_current(&launch.session_id, &account, exact_id)
        .unwrap();
    let exact_receipt = store
        .account_worker_exit_current(&launch.session_id)
        .unwrap()
        .unwrap();
    assert!(
        store
            .account_worker_exit_matches_retained(&launch, &exact_receipt)
            .unwrap()
    );

    // Explicit never-launched receipt for the same account passes.
    store
        .fence_unlaunched_account_session("sess-unlaunched", &account)
        .unwrap();
    let unlaunched_receipt = store
        .account_worker_exit_current("sess-unlaunched")
        .unwrap()
        .unwrap();
    assert!(
        store
            .account_worker_exit_matches_retained(&launch, &unlaunched_receipt)
            .unwrap()
    );
}

#[cfg(test)]
#[test]
fn journals_are_scoped_by_session_agent() {
    let root = tempfile::tempdir().unwrap();
    let store = MachinePluginStore::new(
        root.path(),
        crate::machine_protocol::Platform::Linux,
        "x86_64".into(),
    )
    .unwrap();
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().parse().unwrap();
    let one = SessionAgentKey::new("scope", 1);
    let two = SessionAgentKey::new("scope", 2);
    store
        .fence_unlaunched_account_session("scope", &account)
        .unwrap();
    let first = store.account_worker_exit(&one).unwrap().unwrap();
    let mut second = first.clone();
    second.agent_no = 2;
    second.launch = uuid::Uuid::new_v4();
    store.persist_worker_exit(&two, &second).unwrap();
    assert_eq!(store.account_worker_exit(&one).unwrap(), Some(first));
    assert_eq!(store.account_worker_exit(&two).unwrap(), Some(second));
    let scan = store
        .account_worker_exits_scan(&account, "fixture")
        .unwrap();
    assert!(scan.errors.is_empty());
    let keys: std::collections::HashSet<_> = scan.exits.iter().map(WorkerExit::key).collect();
    assert_eq!(keys, std::collections::HashSet::from([one, two]));
}

#[cfg(test)]
#[test]
fn agent_one_keeps_the_legacy_slot_formats() {
    let root = tempfile::tempdir().unwrap();
    let store = MachinePluginStore::new(
        root.path(),
        crate::machine_protocol::Platform::Linux,
        "x86_64".into(),
    )
    .unwrap();
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().parse().unwrap();
    store
        .fence_unlaunched_account_session("scope", &account)
        .unwrap();
    let key = SessionAgentKey::new("scope", 1);
    let raw = fs::read(store.worker_exit_root().join(marker_name("scope"))).unwrap();
    let legacy: WorkerExit = serde_json::from_slice(&raw).unwrap();
    assert_eq!(legacy, store.account_worker_exit(&key).unwrap().unwrap());
    let value: serde_json::Value = serde_json::from_slice(&raw).unwrap();
    assert!(value.get("agent_no").is_none() && value.get("record").is_none());
    let stop = fs::read(store.account_stop_root().join(marker_name("scope"))).unwrap();
    assert_eq!(stop, serde_json::to_vec(&(1u32, "scope", account)).unwrap());
    assert!(!store.session_agents_root().exists());
}

#[test]
fn backend_sidecar_recovery_matrix() {
    backend::exercise();
}
#[test]
fn claude_worker_recovery_requires_native_scope() {
    backend::exercise();
}
