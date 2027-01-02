//! Machine-owned Provider package generations and credential projections.
//!
//! The Controller selects an immutable Catalog release, but the target Machine
//! repeats every trust, compatibility, platform, and interface check before an
//! active link changes. Internal component slots are accepted only as private
//! implementation prerequisites of that signed Provider package.

#![warn(clippy::pedantic)]
#![allow(clippy::assert_is_empty)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate
)]

mod account_sandbox;
use account_sandbox::FloorUnit;
mod antigravity_refresh;
mod artifact_cache;
mod auth_export;
mod auth_preflight;
mod auth_refresh;
mod backend_roots;
mod bundle;
use bundle::{validate_portable_bundle, verify_replica};
pub mod auth_watch;
#[cfg(all(test, target_os = "linux"))]
mod code_agent_conformance;
#[cfg(all(test, target_os = "linux"))]
mod code_navigation_conformance;
mod code_runtime;
#[cfg(all(test, target_os = "linux"))]
mod code_sync_conformance;
mod custody;
mod extensions;
mod installation;
mod launch_context;
mod machine_browser;
mod service_trust;
pub(crate) mod session_agents;
mod supply;
pub use machine_browser::{
    BrowserDrain, DrainFuture, GenerationRetirement, MachineBrowserRuntimePlan,
};
mod mcp_servers;
#[cfg(all(test, target_os = "linux", feature = "full"))]
pub(crate) use mcp_servers::tests::conformance as mcp_conformance;
mod native_identity;
pub(crate) mod native_profile;
pub mod native_usage;
#[cfg(target_os = "linux")]
pub use mcp_servers::{McpProcess, McpSessions, NeverSent};
pub use mcp_servers::{PreparedMcpBinding, PreparedMcpServer};
pub use native_profile::LogoutPreparation;
mod operations;
mod pi_gemini_refresh;
mod platform_match;
mod remove_projection;
mod retirement;
mod runtime_probe;
mod runtime_proof;
mod runtime_staging;
use runtime_probe::probe_provider_runtime;
mod session_extensions;
mod telemetry;
mod uninstall;
mod worker_contract;
use installation::{InstallGuard, ensure_machine_installable_kind};

pub use operations::lease::{CodeBufferSyncInvocation, CodeBufferSyncOwner};
pub use operations::lease::{CodeNavigationInvocation, CodeNavigationOwner};
pub use operations::lease::{McpInvocation, McpOwner};
pub use operations::maintenance::complete_absent_uninstall;
pub use operations::{UninstallAccess, lease::PluginExecutionScope};
pub use session_extensions::{SESSION_EXTENSIONS_DISABLED, SESSION_EXTENSIONS_ENV};
pub use telemetry::managed::ManagedExportInvocation;
pub use telemetry::{PluginHostInvocation, PluginHostRequest};

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context as _, Result, bail, ensure};
use base64::Engine as _;
use chacha20poly1305::aead::{Aead as _, KeyInit as _, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use cowboy_plugin_sdk::{
    PLUGIN_RELEASE_SIGNATURE_NAMESPACE, PluginArtifactFormat, PluginComponentKind, PluginPackage,
    PluginPayload, PluginRuntimeArtifacts,
};
use cowboy_provider_sdk::{
    AgentRuntimeBinding, Architecture, OperatingSystem, PlatformRuntimeArtifacts,
    PrivateComponentKind, ProviderArtifactFormat, ProviderPackage, RefreshOwnership,
    ReleasedPrivateComponent, RuntimeContract, RuntimeSidecar, RuntimeSidecarTransport,
};
use futures::StreamExt as _;
use sha2::{Digest as _, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};

use crate::legacy_provider_release::LegacyProviderRelease;
use crate::machine_auth::LEGACY_PROVIDER_RELEASE_SIGNATURE_NAMESPACE;
use crate::machine_code_plugins::{
    CodeLaunchPlan, CodeRuntimeHost, CodeRuntimeSelection, probe_code_runtime,
};
use crate::machine_protocol::{
    DesiredPlugin, Platform, PluginHostOperation, PluginInstallationState, PluginInventory,
    PortableCredentialBundle, ProviderAuthAction, ProviderMaterializationState,
    ProviderReplicaState, SealedProviderAuth,
};
use crate::plugin_host::{PluginHostSpec, PluginUsageSidecar};
use crate::plugin_host_bundle::{MAX_HOST_BUNDLE_BYTES, PluginHostBundle};
use crate::provider_account::portable_contract;

const MAX_PROVIDER_PACKAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_PROVIDER_RUNTIME_ARTIFACT_BYTES: usize = 1024 * 1024 * 1024;
const MAX_PROVIDER_RUNTIME_EXPANDED_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_PROVIDER_RUNTIME_ARCHIVE_ENTRIES: usize = 100_000;
const MAX_CREDENTIAL_VALUE_BYTES: usize = 4 * 1024 * 1024;
const MAX_CREDENTIAL_BUNDLE_BYTES: usize = 16 * 1024 * 1024;
const PROVIDER_PROBE_TIMEOUT: Duration = Duration::from_secs(8);
const AUTH_SEAL_DOMAIN: &[u8] = b"cowboy-provider-auth-seal-v1\0";
static ATOMIC_WRITE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub use launch_context::ProviderLaunchContext;

#[derive(Debug)]
pub struct PluginHostInvocationFailure {
    pub started: bool,
    pub error: anyhow::Error,
}

impl From<anyhow::Error> for PluginHostInvocationFailure {
    fn from(error: anyhow::Error) -> Self {
        Self {
            started: false,
            error,
        }
    }
}

struct PreparedUsageSidecars {
    children: Vec<tokio::process::Child>,
    units: Vec<FloorUnit>,
    admissions: std::collections::HashMap<String, crate::account_admission::Lease>,
    targets: Vec<serde_json::Value>,
}

impl PreparedUsageSidecars {
    async fn stop_and_settle(&mut self, store: &MachinePluginStore) -> Result<()> {
        for child in &mut self.children {
            let _ = child.kill().await;
        }
        let mut exit = Ok(());
        for unit in self.units.drain(..) {
            exit = exit.and(unit.finish().await);
        }
        for (_, lease) in self.admissions.drain() {
            if let Err(error) = lease.finish(store).await {
                tracing::warn!(%error, "retaining serialized usage sidecar ownership");
                exit = exit.and(Err(error));
            }
        }
        exit
    }

    async fn accept_start(
        &mut self,
        store: &MachinePluginStore,
        target: &PluginUsageSidecar,
        plugin_id: &str,
        serialized: bool,
        result: Result<(tokio::process::Child, String, Option<FloorUnit>)>,
    ) -> Result<()> {
        match result {
            Ok((child, base_url, unit)) => {
                self.units.extend(unit);
                self.children.push(child);
                self.targets.push(serde_json::json!({
                    "id": target.id,
                    "url": format!("{base_url}{}", target.path),
                }));
            }
            Err(error) if serialized || crate::machine_floor::required(plugin_id) => {
                // A partially started set owns process trees, not just
                // futures. Settle them before returning the failed admission.
                self.stop_and_settle(store).await?;
                return Err(error);
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    plugin_id,
                    lane = target.id,
                    "usage sidecar is unavailable"
                );
            }
        }
        Ok(())
    }

    fn configure_environment(&self, environment: &mut BTreeMap<String, String>) -> Result<()> {
        if !self.targets.is_empty() {
            environment.insert(
                "COWBOY_PLUGIN_SIDECAR_TARGETS".to_owned(),
                serde_json::to_string(&self.targets)?,
            );
            environment.insert(
                "COWBOY_PLUGIN_SIDECAR_URLS".to_owned(),
                self.targets
                    .iter()
                    .filter_map(|target| target.get("url").and_then(serde_json::Value::as_str))
                    .collect::<Vec<_>>()
                    .join(","),
            );
        }
        Ok(())
    }
}

struct ResolvedPluginHostInvocation {
    floor_unit: Option<FloorUnit>,
    command: Vec<String>,
    environment: BTreeMap<String, String>,
    collector_sidecars: Vec<PluginUsageSidecar>,
    installation_revision:
        Option<crate::machine_protocol::installation_revision::InstallationRevision>,
}

#[derive(Clone, Copy)]
enum HostAuthentication<'a> {
    Service(Option<u64>),
    Native(&'a crate::provider_account::NativeProfileReceipt),
}

fn decode_host_response(
    output: &crate::plugin_process::PluginCommandOutput,
) -> std::result::Result<serde_json::Value, PluginHostInvocationFailure> {
    if !output.status.success() {
        return Err(PluginHostInvocationFailure {
            started: true,
            error: anyhow::anyhow!(
                "Plugin host command exited {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        });
    }
    serde_json::from_slice(&output.stdout)
        .context("parsing Plugin host command response")
        .map_err(|error| PluginHostInvocationFailure {
            started: true,
            error,
        })
}

pub struct ExportedAuthCandidate {
    pub native_identity: Option<crate::provider_account::NativeIdentity>,
    pub provider_version: String,
    pub generation_digest: String,
    pub auth_contract_fingerprint: String,
    pub bundle: PortableCredentialBundle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderAuthRefreshCandidate {
    pub provider_id: String,
    pub account_id: crate::provider_account::ProviderAccountId,
    pub expected_generation: u64,
    pub provider_version: String,
    pub generation_digest: String,
    pub auth_contract_fingerprint: String,
    pub bundle: PortableCredentialBundle,
}

#[derive(Debug, Default)]
pub struct ProviderAuthRefreshObservations {
    pub removals: Vec<(
        crate::provider_account::ProviderAccountId,
        String,
        u64,
        bool,
    )>,
    pub candidates: Vec<ProviderAuthRefreshCandidate>,
    pub failed_provider_ids: BTreeSet<(crate::provider_account::ProviderAccountId, String)>,
}

#[derive(Clone)]
pub struct MachineEncryptionIdentity {
    secret: StaticSecret,
    public_key: String,
}

impl MachineEncryptionIdentity {
    pub fn load_or_create(state_dir: &Path) -> Result<Self> {
        fs::create_dir_all(state_dir)
            .with_context(|| format!("creating encryption identity dir {}", state_dir.display()))?;
        fs::set_permissions(state_dir, fs::Permissions::from_mode(0o700))?;
        let secret_path = state_dir.join("identity_x25519");
        let bytes = if secret_path.exists() {
            fs::read(&secret_path).with_context(|| format!("reading {}", secret_path.display()))?
        } else {
            let mut bytes = [0_u8; 32];
            fs::File::open("/dev/urandom")
                .context("opening OS randomness")?
                .read_exact(&mut bytes)
                .context("reading X25519 secret")?;
            atomic_write(&secret_path, &bytes, 0o600)?;
            bytes.to_vec()
        };
        ensure!(
            bytes.len() == 32,
            "Machine X25519 identity has invalid length"
        );
        fs::set_permissions(&secret_path, fs::Permissions::from_mode(0o600))?;
        let mut secret = [0_u8; 32];
        secret.copy_from_slice(&bytes);
        let secret = StaticSecret::from(secret);
        let public = PublicKey::from(&secret);
        let public_key = base64::engine::general_purpose::STANDARD.encode(public.as_bytes());
        Ok(Self { secret, public_key })
    }

    #[must_use]
    pub fn public_key(&self) -> &str {
        &self.public_key
    }

    fn open(&self, envelope: &SealedProviderAuth) -> Result<Vec<u8>> {
        let ephemeral = decode_fixed::<32>(&envelope.ephemeral_public_key, "ephemeral public key")?;
        let nonce = decode_fixed::<24>(&envelope.nonce, "auth nonce")?;
        let ciphertext = base64::engine::general_purpose::STANDARD
            .decode(&envelope.ciphertext)
            .context("decoding sealed credential ciphertext")?;
        ensure!(
            ciphertext.len() <= MAX_CREDENTIAL_BUNDLE_BYTES + 64,
            "sealed credential bundle is too large"
        );
        let shared = self.secret.diffie_hellman(&PublicKey::from(ephemeral));
        ensure!(
            shared.as_bytes().iter().any(|byte| *byte != 0),
            "Service ephemeral encryption key is non-contributory"
        );
        let key = derive_seal_key(shared.as_bytes());
        XChaCha20Poly1305::new(Key::from_slice(&key))
            .decrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &ciphertext,
                    aad: &provider_auth_aad(envelope),
                },
            )
            .map_err(|_| anyhow::anyhow!("sealed Provider credential authentication failed"))
    }
}

use platform_match::{matching_payload, matching_runtime_artifacts};

pub(super) type LifecycleGuard = tokio::sync::OwnedMutexGuard<()>;

pub(super) struct VerifiedInstallPackage {
    pub(super) package: PluginPackage,
    pub(super) host_bundle: Option<PluginHostBundle>,
    pub(super) host_bundle_bytes: Option<Vec<u8>>,
}

#[derive(Clone)]
pub struct MachinePluginStore {
    root: PathBuf,
    auth_root: PathBuf,
    auth_base: PathBuf,
    pub(crate) admissions: crate::account_admission::Admissions,
    account_id: crate::provider_account::ProviderAccountId,
    platform: Platform,
    architecture: String,
    encryption: MachineEncryptionIdentity,
    lifecycle: std::sync::Arc<tokio::sync::Mutex<()>>,
    last_inventory: std::sync::Arc<parking_lot::Mutex<Option<Vec<PluginInventory>>>>,
    native_observations: std::sync::Arc<native_usage::Observations>,
    /// One document translation per (account, this Machine): its slot, cancel
    /// channel and running collector; a wipe, fence or removal drains it.
    translation_slots: std::sync::Arc<native_usage::Observations>,
    auth_candidates: std::sync::Arc<parking_lot::Mutex<()>>,
    /// Exact refresh candidates whose native auth probe failed, with their
    /// retry deadline. A rejected projection stays on disk until replaced, so
    /// without this every credential-directory event would probe it again.
    refresh_probe_failures: std::sync::Arc<parking_lot::Mutex<auth_refresh::ProbeFailures>>,
    antigravity_renewal_bypass:
        std::sync::Arc<parking_lot::Mutex<antigravity_refresh::RenewalBypass>>,
    telemetry_export: std::sync::Arc<tokio::sync::Mutex<()>>,
    code_runtimes: std::sync::Arc<CodeRuntimeHost>,
    operations: std::sync::Arc<operations::Journal>,
    /// Retained runtimes that passed a full digest and archive comparison,
    /// keyed by content root and signed artifact set. See [`RuntimeStamp`]
    /// for why an unchanged stamp proves the bytes are unchanged.
    runtime_proofs:
        std::sync::Arc<parking_lot::Mutex<std::collections::HashMap<String, Vec<RuntimeStamp>>>>,
    runtime_checks: runtime_proof::Checks,
    signed_contract_only: bool,
    /// Wake connection-owned observations after cleanup or renewed permission.
    pub(crate) custody_changes: tokio::sync::watch::Sender<()>,
    revoking: std::sync::Arc<parking_lot::Mutex<BTreeSet<&'static str>>>,
    /// The Device configuration, once the daemon has loaded it. Retention
    /// policy reads it live; without it the artifact cache is never pruned.
    device_config: std::sync::Arc<std::sync::OnceLock<crate::config::Handle>>,
    /// The worker build new sessions launch with; see `worker_contract`.
    worker_command: std::sync::Arc<parking_lot::Mutex<Option<PathBuf>>>,
    browser_drain: machine_browser::DrainSlot,
    service_id: std::sync::Arc<std::sync::OnceLock<String>>,
    account_fence_gates: account_sandbox::AccountFenceGates,
    active_native_purges: account_sandbox::ActiveNativePurges,
    native_purge_fences: account_sandbox::NativePurgeFences,
    legacy_sandbox: std::sync::Arc<account_sandbox::LegacySandboxEnv>,
    /// In-process portable replica carry evidence for active launches awaiting
    /// systemd launch-gate token release (kept off schema-1 `WorkerExit` so
    /// the pinned predecessor can still read exit receipts; R3-M18).
    launch_portable_carry: std::sync::Arc<
        parking_lot::Mutex<
            std::collections::HashMap<
                (String, uuid::Uuid),
                account_stop::PortableReplicaCarryEvidence,
            >,
        >,
    >,
    launch_native_carry: std::sync::Arc<
        parking_lot::Mutex<
            std::collections::HashMap<(String, uuid::Uuid), native_profile::LaunchNativeEvidence>,
        >,
    >,
    #[cfg(test)]
    runtime_verifications: std::sync::Arc<AtomicU64>,
    /// The most recent document translation run, for tests.
    #[cfg(test)]
    last_translation:
        std::sync::Arc<parking_lot::Mutex<Option<std::sync::Arc<native_usage::RunTracker>>>>,
    #[cfg(test)]
    runtime_full_comparisons: std::sync::Arc<AtomicU64>,
}

enum PreparedProviderAuth {
    Wipe,
    NotInstalled,
    Apply(PortableCredentialBundle, [u8; 32]),
}

#[derive(Debug)]
struct ProviderActivationSnapshot {
    active: Option<String>,
    rollback: Option<String>,
}

mod account_stop;
pub use account_stop::PortableReplicaCarryEvidence;
pub use account_stop::SystemdWorker;
pub use account_stop::VerifiedReleaseCarry;
pub use native_profile::NativeDonorCarryEvidence;
mod auth_candidate;
mod startup;
#[cfg(test)]
mod startup_tests;
pub use auth_candidate::AuthCandidateCleanup;
pub use auth_refresh::{RefreshProbeBackoff, log_refresh_rejection, refresh_backing_off};

impl MachinePluginStore {
    /// Share immutable Plugin installations and lifecycle fences, never mutable
    /// authentication state. No account selection changes a process-global link.
    pub fn for_account(
        &self,
        account: &crate::provider_account::ProviderAccountId,
    ) -> Result<Self> {
        ensure!(
            self.account_id.is_default() || self.account_id == *account,
            "cannot change an existing Provider account scope"
        );
        let mut scoped = self.clone();
        scoped.account_id = account.clone();
        scoped.auth_root = if account.is_default() {
            self.auth_base.clone()
        } else {
            self.auth_base.join("accounts").join(account.as_str())
        };
        for directory in [
            self.auth_base.join("accounts"),
            scoped.auth_root.clone(),
            scoped.auth_root.join("providers"),
        ] {
            crate::provider_account::prepare_private_directory(&directory)?;
        }
        Ok(scoped)
    }

    pub fn account_id(&self) -> &crate::provider_account::ProviderAccountId {
        &self.account_id
    }

    #[must_use]
    pub fn encryption_public_key(&self) -> &str {
        self.encryption.public_key()
    }

    /// Explicit Machine writer cutover, not an inventory-read side effect.
    /// It never reconstructs a slot that already has installation authority.
    pub(super) fn lock_lifecycle_owned(
        &self,
    ) -> impl std::future::Future<Output = LifecycleGuard> + 'static {
        std::sync::Arc::clone(&self.lifecycle).lock_owned()
    }

    pub(super) async fn run_with_lifecycle<T: Send + 'static>(
        lifecycle: &mut Option<LifecycleGuard>,
        context: &'static str,
        work: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let guard = lifecycle
            .take()
            .context("Plugin store lifecycle lock lost")?;
        let (result, guard) = tokio::task::spawn_blocking(move || {
            let result = work();
            (result, guard)
        })
        .await
        .context(context)?;
        *lifecycle = Some(guard);
        result
    }

    pub async fn enable_installation_tracking(&self) -> Result<()> {
        let lifecycle = self.lock_lifecycle_owned().await;
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            let _lifecycle = lifecycle;
            let mut existing = Vec::new();
            for entry in fs::read_dir(&store.root)? {
                let entry = entry?;
                if !entry.file_type()?.is_dir() {
                    continue;
                }
                let plugin = entry.file_name().to_string_lossy().into_owned();
                if store.operations.installations.tracked(&plugin)
                    || store.operations.install_attempts.tracked(&plugin)
                {
                    continue;
                }
                if let Some(active) = store.inventory_one_untracked(&plugin)? {
                    // Agent inventory already verifies its signed generation,
                    // including the retained legacy Provider reader.
                    if active.plugin_kind != cowboy_plugin_sdk::PluginKind::AgentProvider {
                        store.verified_plugin_generation(&plugin, &active.generation_digest)?;
                    }
                    existing.push((plugin, active.generation_digest));
                }
            }
            store.operations.installations.enable(&existing)?;
            store.settle_abandoned_installations()
        })
        .await
        .context("installation tracking setup task failed")?
    }

    fn begin_installation(
        &self,
        plugin: &str,
        digest: &str,
        lease_check: &installation::LeaseCheck,
    ) -> Result<Option<operations::installations::PendingInstallation>> {
        lease_check.check()?;
        let current = self.inventory_one_untracked(plugin)?;
        lease_check.check()?;
        self.operations.installations.begin(
            plugin,
            current.as_ref().map(|p| p.generation_digest.as_str()),
            Some(digest),
            operations::installations::Effect::Install,
            None,
        )
    }

    fn finish_installation(
        &self,
        plugin: &str,
        pending: Option<operations::installations::PendingInstallation>,
    ) -> Result<()> {
        if pending.is_some() {
            let root = self.plugin_root(plugin);
            let generation =
                read_link_name(&root.join("active")).context("missing installation activation")?;
            let generations = root.join("generations");
            let active = generations.join(generation);
            for path in [
                active.join("content"),
                active,
                generations,
                root,
                self.root.clone(),
            ] {
                fs::File::open(path)?.sync_all()?;
            }
            let auth = self.auth_provider_root(plugin);
            if auth.exists() {
                fs::File::open(auth)?.sync_all()?;
            }
        }
        self.operations.installations.finish(pending)
    }

    async fn begin_installation_async(
        &self,
        plugin: &str,
        digest: &str,
        guard: &InstallGuard<'_>,
        lifecycle: &mut Option<LifecycleGuard>,
    ) -> Result<Option<operations::installations::PendingInstallation>> {
        let store = self.clone();
        let plugin = plugin.to_owned();
        let digest = digest.to_owned();
        let lease_check = guard.lease_check();
        Self::run_with_lifecycle(
            lifecycle,
            "Plugin installation begin task failed",
            move || store.begin_installation(&plugin, &digest, &lease_check),
        )
        .await
    }

    async fn finish_installation_async(
        &self,
        plugin: &str,
        pending: Option<operations::installations::PendingInstallation>,
        lifecycle: &mut Option<LifecycleGuard>,
    ) -> Result<()> {
        let store = self.clone();
        let plugin = plugin.to_owned();
        Self::run_with_lifecycle(
            lifecycle,
            "Plugin installation finish task failed",
            move || store.finish_installation(&plugin, pending),
        )
        .await
    }

    async fn inventory_one_async(
        &self,
        plugin: &str,
        lifecycle: &mut Option<LifecycleGuard>,
    ) -> Result<Option<PluginInventory>> {
        let store = self.clone();
        let plugin = plugin.to_owned();
        Self::run_with_lifecycle(lifecycle, "Plugin inventory task failed", move || {
            store.inventory_one(&plugin)
        })
        .await
    }

    fn checked_install_package(&self, desired: &DesiredPlugin) -> Result<PluginPackage> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&desired.package_base64)
            .context("decoding Plugin package")?;
        ensure!(
            bytes.len() <= MAX_PROVIDER_PACKAGE_BYTES,
            "Plugin package exceeds 8 MiB"
        );
        let plugin_package = desired.release.validate_bytes(&bytes)?;
        ensure_machine_installable_kind(&plugin_package)?;
        if let Some(active) = self.inventory_one(&plugin_package.manifest.id)? {
            ensure!(
                active.plugin_kind == plugin_package.manifest.kind,
                "installed Plugin identity cannot change capability kind"
            );
        }
        Ok(plugin_package)
    }

    pub async fn install(&self, desired: &DesiredPlugin) -> Result<PluginInventory> {
        let mut lifecycle = Some(self.lock_lifecycle_owned().await);
        let store = self.clone();
        let desired_owned = desired.clone();
        let verified = Self::run_with_lifecycle(
            &mut lifecycle,
            "Plugin install verification task failed",
            move || {
                InstallGuard::Legacy.validate_for(&store, &desired_owned)?;
                store.verified_install_package(&desired_owned)
            },
        )
        .await?;
        self.install_inner(desired, verified, &mut InstallGuard::Legacy, &mut lifecycle)
            .await
    }

    fn verified_install_package(&self, desired: &DesiredPlugin) -> Result<VerifiedInstallPackage> {
        let package = self.checked_install_package(desired)?;
        let signature_valid = crate::machine_auth::verify_namespaced(
            &desired.publisher_public_key,
            PLUGIN_RELEASE_SIGNATURE_NAMESPACE,
            &desired.release.proof(),
            &desired.release.signature,
        )?;
        ensure!(signature_valid, "Plugin publisher signature is invalid");
        if let Some(agent) = package.agent_provider()
            && let Some(detail) = Self::account_sandbox_unavailable(agent)
        {
            bail!("{detail}");
        }
        let (host_bundle, host_bundle_bytes) = desired_plugin_host_bundle(desired, &package)?;
        Ok(VerifiedInstallPackage {
            package,
            host_bundle,
            host_bundle_bytes,
        })
    }

    /// Re-activate one already verified, retained generation. The Controller
    /// uses this only as uninstall-saga compensation when its durable session
    /// transaction fails after the Machine has removed the active link.
    #[allow(clippy::too_many_lines)] // One fenced reactivation flow across Plugin kinds.
    pub async fn reactivate(
        &self,
        provider_id: &str,
        generation_digest: &str,
    ) -> Result<PluginInventory> {
        let mut lifecycle = Some(self.lock_lifecycle_owned().await);
        validate_plugin_id(provider_id)?;
        let generation_name = digest_generation_name(generation_digest)?;
        let (plugin_package, content) = {
            let store = self.clone();
            let pid = provider_id.to_owned();
            let digest = generation_digest.to_owned();
            Self::run_with_lifecycle(
                &mut lifecycle,
                "reactivate verification task failed",
                move || {
                    store.operations.ensure_legacy_allowed(&pid)?;
                    let (pkg, _, content) = store.verified_plugin_generation(&pid, &digest)?;
                    pkg.validate_memory_backend_for_use()?;
                    if let Some(agent) = pkg.agent_provider()
                        && let Some(detail) = Self::account_sandbox_unavailable(agent)
                    {
                        bail!("{detail}");
                    }
                    Ok((pkg, content))
                },
            )
            .await?
        };
        if matches!(
            plugin_package.manifest.kind,
            cowboy_plugin_sdk::PluginKind::TelemetryBackend
                | cowboy_plugin_sdk::PluginKind::WorkspaceExtension
                | cowboy_plugin_sdk::PluginKind::ReviewExtension
                | cowboy_plugin_sdk::PluginKind::MemoryBackend
                | cowboy_plugin_sdk::PluginKind::CallProfile
                | cowboy_plugin_sdk::PluginKind::McpServer
                | cowboy_plugin_sdk::PluginKind::MachineBrowser
        ) {
            let store = self.clone();
            let pid = provider_id.to_owned();
            let owned_lifecycle = lifecycle.take().context("Plugin lifecycle guard missing")?;
            return tokio::task::spawn_blocking(move || {
                let _lifecycle = owned_lifecycle;
                store.validate_extension_dependencies(&plugin_package)?;
                Self::activate(&store.plugin_root(&pid), &generation_name)?;
                store
                    .inventory_one(&pid)?
                    .context("reactivated Plugin is missing from inventory")
            })
            .await
            .context("reactivate non-agent task failed")?;
        }
        if plugin_package.manifest.kind == cowboy_plugin_sdk::PluginKind::CodeIntelligence {
            let plan = {
                let store = self.clone();
                let pkg = plugin_package.clone();
                let digest = generation_digest.to_owned();
                let content_for_plan = content.clone();
                Self::run_with_lifecycle(
                    &mut lifecycle,
                    "reactivate code launch plan task failed",
                    move || store.code_launch_plan(&pkg, &digest, &content_for_plan),
                )
                .await?
            };
            if let Some(plan) = plan {
                probe_code_runtime(&plan).await?;
            }
            let store = self.clone();
            let pid = provider_id.to_owned();
            let owned_lifecycle = lifecycle.take().context("Plugin lifecycle guard missing")?;
            return tokio::task::spawn_blocking(move || {
                let _lifecycle = owned_lifecycle;
                store.activate_code_generation(&plugin_package, &generation_name)?;
                store
                    .inventory_one(&pid)?
                    .context("reactivated Plugin is missing from inventory")
            })
            .await
            .context("reactivate code plugin task failed")?;
        }
        let (package, release, package_path) = {
            let store = self.clone();
            let pid = provider_id.to_owned();
            let digest = generation_digest.to_owned();
            Self::run_with_lifecycle(
                &mut lifecycle,
                "reactivate provider verification task failed",
                move || {
                    let (package, release, package_path, _) =
                        store.verified_generation(&pid, &digest)?;
                    Ok((package, release, package_path))
                },
            )
            .await?
        };
        self.ensure_worker_reads_package(
            &package_path,
            &package.manifest.runtime.required_capabilities,
        )
        .await?;
        let store = self.clone();
        let pid = provider_id.to_owned();
        let owned_lifecycle = lifecycle.take().context("Plugin lifecycle guard missing")?;
        tokio::task::spawn_blocking(move || {
            let _lifecycle = owned_lifecycle;
            store.reactivate_provider_blocking(
                &pid,
                &generation_name,
                &package,
                &release,
                &package_path,
            )
        })
        .await
        .context("reactivate provider activation task failed")?
    }

    fn reactivate_provider_blocking(
        &self,
        provider_id: &str,
        generation_name: &str,
        package: &ProviderPackage,
        release: &AgentRuntimeBinding,
        package_path: &Path,
    ) -> Result<PluginInventory> {
        let payload = matching_payload(package, &self.platform, &self.architecture)?;
        let runtime_artifacts =
            matching_runtime_artifacts(release, &self.platform, &self.architecture)?;
        let content = package_path
            .parent()
            .context("Provider package has no generation content directory")?;
        let runtime_metadata = read_installed_runtime(content)?;
        ensure!(
            installed_runtime_matches(content, runtime_artifacts, &runtime_metadata)?,
            "retained Provider runtime failed integrity verification"
        );
        let _launch_command = runtime_command(package_path, &payload.launch_command)?;
        let auth_envelope = self.installation_replica(provider_id)?;
        let prepared_auth = auth_envelope
            .as_ref()
            .map(|envelope| self.prepare_auth_inner(envelope, Some(package)))
            .transpose()?;
        let plugin_root = self.plugin_root(provider_id);
        let activation = Self::activate(&plugin_root, generation_name)?;
        if let (Some(envelope), Some(prepared)) = (auth_envelope.as_ref(), prepared_auth) {
            let auth_guard = self.auth_candidates.lock();
            if let Err(error) =
                self.commit_prepared_auth(envelope, Some(package), prepared, &auth_guard)
            {
                drop(auth_guard);
                if let Err(rollback_error) = Self::restore_activation(&plugin_root, &activation) {
                    bail!(
                        "Provider authentication reactivation failed: {error:#}; restoring the previous activation also failed: {rollback_error:#}"
                    );
                }
                return Err(
                    error.context("Provider reactivation failed; previous activation restored")
                );
            }
        }
        self.inventory_one(provider_id)?
            .context("reactivated Provider is missing from inventory")
    }

    pub async fn uninstall(&self, provider_id: &str, expected_digest: &str) -> Result<()> {
        let mut lifecycle = Some(self.lock_lifecycle_owned().await);
        {
            let store = self.clone();
            let pid = provider_id.to_owned();
            Self::run_with_lifecycle(
                &mut lifecycle,
                "uninstall legacy gate task failed",
                move || store.operations.ensure_legacy_allowed(&pid),
            )
            .await?;
        }
        let drained = self
            .drain_local(provider_id, expected_digest, &mut lifecycle)
            .await?;
        let store = self.clone();
        let pid = provider_id.to_owned();
        let digest = expected_digest.to_owned();
        let owned_lifecycle = lifecycle.take().context("Plugin lifecycle guard missing")?;
        tokio::task::spawn_blocking(move || {
            let _lifecycle = owned_lifecycle;
            let _drained = drained;
            store.uninstall_inner(&pid, &digest, || Ok(()))
        })
        .await
        .context("uninstall task failed")?
    }

    /// Retire Agent Provider generations that nothing can launch any more.
    /// `referenced` is the Controller's set of generations still pinned by a
    /// recoverable session on this Machine, joined by the caller with every
    /// generation a resident Session here was launched with; the active and
    /// rollback links are always kept. Each retired directory is renamed to a
    /// tombstone first, so an interrupted removal never leaves a launchable
    /// partial generation.
    pub async fn retire_generations(
        &self,
        plugin_id: &str,
        referenced: &BTreeSet<String>,
    ) -> Result<crate::generation_retention::Outcome> {
        let mut lifecycle = Some(self.lock_lifecycle_owned().await);
        validate_plugin_id(plugin_id)?;
        let installed = {
            let store = self.clone();
            let pid = plugin_id.to_owned();
            Self::run_with_lifecycle(
                &mut lifecycle,
                "generation retention inventory task failed",
                move || {
                    // A pending installation or uninstall owns these links until reconciled.
                    store.operations.ensure_unfenced(&pid)?;
                    store.inventory_one(&pid)
                },
            )
            .await?
            .context("Plugin is not installed")?
        };
        if installed.plugin_kind == cowboy_plugin_sdk::PluginKind::MachineBrowser {
            // Browser instances, not sessions, pin these generations.
            let store = self.clone();
            let pid = plugin_id.to_owned();
            let owned_lifecycle = lifecycle.take().context("Plugin lifecycle guard missing")?;
            return tokio::task::spawn_blocking(move || {
                let _lifecycle = owned_lifecycle;
                store
                    .retire_browser_generations_locked(Some(&pid), &BTreeSet::new())?
                    .pop()
                    .context("no Machine browser manager reports its generation pins")
            })
            .await
            .context("browser generation retention task failed")?;
        }
        ensure!(
            retirement::is_retainable_non_browser_kind(installed.plugin_kind),
            "generation retirement is not supported for this Plugin kind"
        );
        let root = self.plugin_root(plugin_id);
        let keep: BTreeSet<String> = referenced
            .iter()
            .map(|digest| digest.trim_start_matches("sha256:").to_owned())
            .collect();
        let generations = root.join("generations");
        let retention = crate::generation_retention::Outcome {
            plugin_id: plugin_id.to_owned(),
            ..crate::generation_retention::Outcome::default()
        };
        let guard = lifecycle.take().context("Plugin lifecycle guard missing")?;
        let store = self.clone();
        let pid = plugin_id.to_owned();
        let (tombstone_res, guard) = self
            .code_runtimes
            .with_generation_pins(plugin_id, move |pinned| {
                let result = {
                    let mut keep = keep;
                    keep.extend(read_link_name(&root.join("active")));
                    keep.extend(read_link_name(&root.join("rollback")));
                    store.tombstone_non_browser_under_pins(
                        &pid,
                        &generations,
                        keep,
                        pinned,
                        retention,
                    )
                };
                Ok((result, guard))
            })
            .await?;
        let (tombstones, mut retention) = tombstone_res?;
        let store = self.clone();
        tokio::task::spawn_blocking(move || -> Result<crate::generation_retention::Outcome> {
            let _lifecycle = guard;
            Self::remove_tombstones(&tombstones, &mut retention)?;
            store.retire_artifact_cache_locked();
            retention.retained.sort();
            retention.retired.sort();
            Ok(retention)
        })
        .await
        .context("generation retention removal task failed")?
    }

    pub fn inventory(&self) -> Result<Vec<PluginInventory>> {
        let mut output = Vec::new();
        if !self.root.exists() {
            return Ok(output);
        }
        for entry in fs::read_dir(&self.root).context("reading Provider store")? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let provider_id = entry.file_name().to_string_lossy().into_owned();
            if let Some(inventory) = self.inventory_one(&provider_id)? {
                output.push(inventory);
            }
        }
        output.sort_by(|left, right| left.plugin_id.cmp(&right.plugin_id));
        Ok(output)
    }

    fn activate_code_generation(&self, package: &PluginPackage, generation: &str) -> Result<()> {
        self.activate_code_generation_checked(
            package,
            generation,
            &installation::LeaseCheck::none(),
        )
    }

    fn activate_code_generation_checked(
        &self,
        package: &PluginPackage,
        generation: &str,
        lease_check: &installation::LeaseCheck,
    ) -> Result<()> {
        lease_check.check()?;
        let root = self.plugin_root(&package.manifest.id);
        let marker = root.join(".code-runtime-owned-v2");
        let owned = matches!(&package.payload, PluginPayload::CodeIntelligence(contract) if contract.runtime.is_some());
        ensure!(
            owned || !marker.exists(),
            "cannot replace an owned code runtime with a legacy adapter"
        );
        let had_marker = marker.exists();
        if owned && !had_marker {
            atomic_write(&marker, b"2\n", 0o600)?;
            lease_check.check()?;
        }
        if let Err(error) = Self::activate_checked(&root, generation, lease_check) {
            if owned && !had_marker && lease_check.check().is_ok() {
                let _ = fs::remove_file(&marker);
            }
            return Err(error);
        }
        Ok(())
    }

    async fn probe_staged_code_runtime(
        &self,
        package: &PluginPackage,
        digest: &str,
        prepared: runtime_staging::PreparedRuntime,
        guard: &mut InstallGuard<'_>,
        lifecycle: &mut Option<LifecycleGuard>,
    ) -> Result<(runtime_staging::PreparedRuntime, bool)> {
        let PluginPayload::CodeIntelligence(contract) = &package.payload else {
            return Ok((prepared, true));
        };
        let Some(runtime) = &contract.runtime else {
            return Ok((prepared, true));
        };
        let commands = runtime
            .components
            .iter()
            .map(|component| {
                Ok((
                    component.command.clone(),
                    prepared.command_path(&component.command)?,
                ))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        let plan = CodeLaunchPlan {
            plugin_id: package.manifest.id.clone(),
            generation_digest: digest.to_owned(),
            runtime: runtime.clone(),
            commands,
            home: self
                .plugin_root(&package.manifest.id)
                .join("runtime")
                .join(digest_generation_name(digest)?)
                .join("home"),
        };
        let prepared = prepared.verify_before_outer_probe(lifecycle).await?;
        if let Err(error) = guard.check() {
            prepared.discard(lifecycle).await;
            return Err(error);
        }
        if let Err(error) = guard.bounded(probe_code_runtime(&plan)).await {
            prepared.discard(lifecycle).await;
            return Err(error);
        }
        Ok((prepared, false))
    }

    fn code_launch_plan(
        &self,
        package: &PluginPackage,
        digest: &str,
        content: &Path,
    ) -> Result<Option<CodeLaunchPlan>> {
        let PluginPayload::CodeIntelligence(contract) = &package.payload else {
            bail!("installed Plugin is not a code-intelligence engine");
        };
        let Some(runtime) = &contract.runtime else {
            return Ok(None);
        };
        let commands = runtime
            .components
            .iter()
            .map(|component| {
                Ok((
                    component.command.clone(),
                    runtime_command(&content.join("package.cowboy-plugin"), &component.command)?,
                ))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        Ok(Some(CodeLaunchPlan {
            plugin_id: package.manifest.id.clone(),
            generation_digest: digest.to_owned(),
            runtime: runtime.clone(),
            commands,
            home: self
                .plugin_root(&package.manifest.id)
                .join("runtime")
                .join(digest_generation_name(digest)?)
                .join("home"),
        }))
    }

    pub async fn invoke_host(
        &self,
        invocation: PluginHostInvocation,
    ) -> std::result::Result<serde_json::Value, PluginHostInvocationFailure> {
        self.invoke_host_for_protocol(
            invocation,
            crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
        )
        .await
    }

    pub async fn invoke_host_for_protocol(
        &self,
        invocation: PluginHostInvocation,
        protocol: u16,
    ) -> std::result::Result<serde_json::Value, PluginHostInvocationFailure> {
        let (request, telemetry) = invocation.into_parts();
        if let Some(lease) = telemetry {
            return self.export_telemetry(request, lease).await;
        }
        self.invoke_executable_host_admitted(request, None, protocol)
            .await
    }

    // Existing domain fixtures still use this convenience constructor, while
    // lease fault tests exercise the same production entry with an explicit
    // connection owner. No unleased telemetry entry exists in a product build.
    #[cfg(test)]
    async fn invoke_host_for_test(
        &self,
        plugin_id: &str,
        plugin_version: &str,
        generation_digest: &str,
        auth_generation: Option<u64>,
        operation: PluginHostOperation,
        payload: serde_json::Value,
    ) -> std::result::Result<serde_json::Value, PluginHostInvocationFailure> {
        let scope = PluginExecutionScope::new(Some("service-test"), "machine-test");
        self.invoke_host(scope.host(PluginHostRequest {
            plugin_id: plugin_id.to_owned(),
            plugin_version: plugin_version.to_owned(),
            generation_digest: generation_digest.to_owned(),
            auth_generation,
            operation,
            payload,
        }))
        .await
    }

    /// `admission` bounds the wait for the lifecycle lock by its deadline and
    /// rechecks it (and its connection) immediately before the command starts,
    /// so a request its Controller abandoned never starts late.
    async fn invoke_executable_host_admitted(
        &self,
        request: PluginHostRequest,
        admission: Option<&native_usage::HostAdmission>,
        protocol: u16,
    ) -> std::result::Result<serde_json::Value, PluginHostInvocationFailure> {
        self.invoke_executable_host_with_admission(request, admission, None, protocol)
            .await
            .0
    }

    async fn invoke_executable_host_with_admission(
        &self,
        request: PluginHostRequest,
        admission: Option<&native_usage::HostAdmission>,
        mut account_guard: Option<tokio::sync::OwnedMutexGuard<()>>,
        protocol: u16,
    ) -> (
        std::result::Result<serde_json::Value, PluginHostInvocationFailure>,
        Option<tokio::sync::OwnedMutexGuard<()>>,
    ) {
        let result = self
            .invoke_executable_host_with_guard_ref(request, admission, &mut account_guard, protocol)
            .await;
        (result, account_guard)
    }

    #[allow(clippy::too_many_lines)] // One fenced path from admission to the decoded reply.
    async fn invoke_executable_host_with_guard_ref(
        &self,
        request: PluginHostRequest,
        admission: Option<&native_usage::HostAdmission>,
        account_guard: &mut Option<tokio::sync::OwnedMutexGuard<()>>,
        protocol: u16,
    ) -> std::result::Result<serde_json::Value, PluginHostInvocationFailure> {
        let admitted_at = Instant::now();
        let mut lifecycle = Some(match admission {
            Some(admission) => {
                let wait =
                    tokio::time::timeout(admission.remaining()?, self.lock_lifecycle_owned());
                // A cancelled translation stops waiting at once (the wait
                // holds nothing; no staging has started).
                tokio::select! {
                    locked = wait => locked.map_err(|_| anyhow::anyhow!("portable_usage_busy"))?,
                    () = admission.cancelled() => {
                        return Err(anyhow::anyhow!("portable_translation_cancelled").into());
                    }
                }
            }
            None => self.lock_lifecycle_owned().await,
        });
        let queue_ms = admitted_at.elapsed().as_millis();
        let (request, resolved, private) = self
            .resolve_executable_host_with_lifecycle(
                request,
                admission,
                &mut lifecycle,
                account_guard,
            )
            .await?;
        let PluginHostRequest {
            plugin_id,
            plugin_version: _,
            generation_digest,
            auth_generation,
            operation,
            payload,
        } = request;
        // A translation turn holds the account's credential guard only while
        // its private copy is staged, never across the model turn: refresh
        // deliveries and usage reads are not blocked. Its own translation
        // slot keeps a wipe, fence or removal from overlapping it.
        if operation == PluginHostOperation::TranslateBlocks {
            drop(account_guard.take());
        }
        let mut environment = resolved.environment;
        let mut prepared_sidecars = if operation == PluginHostOperation::CollectUsage {
            self.prepare_usage_sidecars(
                &resolved.collector_sidecars,
                admission,
                &mut lifecycle,
                protocol,
            )
            .await
            .map_err(PluginHostInvocationFailure::from)?
        } else {
            PreparedUsageSidecars {
                children: Vec::new(),
                units: Vec::new(),
                admissions: std::collections::HashMap::new(),
                targets: Vec::new(),
            }
        };
        prepared_sidecars
            .configure_environment(&mut environment)
            .map_err(PluginHostInvocationFailure::from)?;
        let private = private.map(|(home, variables)| {
            environment.extend(variables);
            home
        });
        let mut command = resolved.command;
        let floor_unit =
            crate::machine_floor::process::plugin(&plugin_id, &mut command, &mut environment)?
                .map(FloorUnit::prepare)
                .transpose()?;
        if let Some(unit) = &floor_unit {
            unit.bind()?;
        }
        let (program, command_args) = command
            .split_first()
            .context("Plugin host operation has no executable")
            .map_err(PluginHostInvocationFailure::from)?;
        let input = serde_json::to_vec(&payload)
            .map_err(anyhow::Error::from)
            .map_err(PluginHostInvocationFailure::from)?;
        if let Some(Err(error)) = admission.map(native_usage::HostAdmission::remaining) {
            prepared_sidecars.stop_and_settle(self).await?;
            return Err(error.into());
        }
        let preparation_ms = admitted_at.elapsed().as_millis();
        tracing::info!(%plugin_id, ?operation, queue_ms, preparation_ms, "Plugin host preparation completed");
        let command_started = Instant::now();
        let timeout = admission
            .and_then(native_usage::HostAdmission::command_timeout)
            .unwrap_or(crate::plugin_process::PLUGIN_COMMAND_TIMEOUT);
        let on_started = |_process: Option<u32>| {
            // Read-only observations may finish after a lifecycle change,
            // but their result must pass the fence below. Reset and
            // renewal are mutations: retain their serialization until
            // completion. Legacy slots have no incarnation fence, so they
            // also retain serialization across same-bytes
            // uninstall/reinstallation.
            if !matches!(
                operation,
                PluginHostOperation::ResetUsage | PluginHostOperation::RenewCredential
            ) && resolved.installation_revision.is_some()
            {
                drop(lifecycle.take());
            }
        };
        let output = run_host_command(
            (program, command_args, &input),
            timeout,
            &environment,
            admission,
            on_started,
        )
        .await;
        let exit = FloorUnit::finish_optional(floor_unit).await;
        tracing::info!(%plugin_id, ?operation, command_ms = command_started.elapsed().as_millis(), total_ms = admitted_at.elapsed().as_millis(), completed = output.is_ok(), "Plugin host command completed");
        exit.and(prepared_sidecars.stop_and_settle(self).await)
            .map_err(|error| PluginHostInvocationFailure {
                started: output
                    .as_ref()
                    .map_or_else(|failure| failure.started, |_| true),
                error,
            })?;
        native_usage::remove_private_home(private, operation)?;
        let output = output.map_err(|failure| PluginHostInvocationFailure {
            started: failure.started,
            error: failure.error,
        })?;
        if lifecycle.is_none() {
            let fence_started = Instant::now();
            self.validate_host_observation_async(
                &plugin_id,
                &generation_digest,
                auth_generation,
                resolved.installation_revision.clone(),
                admission,
            )
            .await?;
            tracing::info!(%plugin_id, ?operation, fence_ms = fence_started.elapsed().as_millis(),
                total_ms = admitted_at.elapsed().as_millis(), "Plugin host observation accepted");
        }
        decode_host_response(&output)
    }

    fn resolve_host_invocation(
        &self,
        plugin_id: &str,
        plugin_version: &str,
        generation_digest: &str,
        authentication: HostAuthentication<'_>,
        operation: PluginHostOperation,
        payload: &mut serde_json::Value,
    ) -> Result<ResolvedPluginHostInvocation> {
        self.resolve_host_invocation_admitted(
            plugin_id,
            plugin_version,
            generation_digest,
            authentication,
            operation,
            payload,
            None,
        )
    }

    #[allow(clippy::too_many_lines, clippy::too_many_arguments)] // Keep signed host resolution and account scope in one auditable path.
    fn resolve_host_invocation_admitted(
        &self,
        plugin_id: &str,
        plugin_version: &str,
        generation_digest: &str,
        authentication: HostAuthentication<'_>,
        operation: PluginHostOperation,
        payload: &mut serde_json::Value,
        admission: Option<&native_usage::HostAdmission>,
    ) -> Result<ResolvedPluginHostInvocation> {
        let (auth_generation, native) = match authentication {
            HostAuthentication::Service(generation) => (generation, None),
            HostAuthentication::Native(profile) => (None, Some(profile)),
        };
        validate_plugin_id(plugin_id)?;
        self.operations.ensure_unfenced(plugin_id)?;
        ensure!(
            read_link_name(&self.plugin_root(plugin_id).join("active")).as_deref()
                == Some(digest_generation_name(generation_digest)?.as_str())
                && (native.is_some()
                    || self
                        .latest_auth_envelope(plugin_id)?
                        .as_ref()
                        .map(|envelope| envelope.auth_generation)
                        == auth_generation),
            "active Plugin or authentication generation changed before host invocation"
        );
        let verification_started = Instant::now();
        let (plugin, release, content) =
            self.verified_plugin_generation(plugin_id, generation_digest)?;
        let package_path = content.join("package.cowboy-provider");
        let package = plugin
            .agent_provider()
            .context("usage host is not attached to an Agent Provider")?;
        ensure!(
            package.canonical_bytes()? == fs::read(&package_path)?,
            "stored Agent Provider projection does not match Plugin payload"
        );
        let verification_ms = verification_started.elapsed().as_millis();
        let inventory_started = Instant::now();
        let installation_revision = if native.is_some() {
            self.operations
                .installations
                .revision(plugin_id, generation_digest)?
        } else {
            self.service_host_inventory(
                plugin_id,
                plugin_version,
                generation_digest,
                package,
                &plugin.contract_fingerprint,
                auth_generation,
            )?
            .installation_revision
        };
        let inventory_ms = inventory_started.elapsed().as_millis();
        ensure!(
            plugin.manifest.version == plugin_version,
            "stored Plugin version does not match host invocation"
        );
        let host = verified_plugin_host_bundle(&plugin, &release, &content)?
            .context("exact Plugin generation has no signed host bundle")?;
        let spec = PluginHostSpec::from_json(host.files["host.json"].as_bytes())
            .context("decoding installed Plugin host contract")?;
        let usage = spec
            .usage
            .context("installed Plugin host has no usage capability")?;
        let (command, operation_name) = match operation {
            PluginHostOperation::CollectUsage => (&usage.collector_argv, "collect"),
            PluginHostOperation::ResetUsage => (&usage.reset_argv, "consume_reset"),
            PluginHostOperation::DecorateActivity => (&usage.collector_argv, "decorate_activity"),
            PluginHostOperation::RenewCredential => (&usage.collector_argv, "renew"),
            PluginHostOperation::TranslateBlocks => (&usage.collector_argv, "translate"),
            PluginHostOperation::ExportTelemetry | PluginHostOperation::ExportOtlp => {
                bail!("telemetry cannot use executable Plugin hosts")
            }
        };
        ensure!(!command.is_empty(), "Plugin host operation has no command");
        payload
            .as_object_mut()
            .context("Plugin host invocation payload must be an object")?
            .insert(
                "operation".to_owned(),
                serde_json::Value::String(operation_name.to_owned()),
            );
        let launch_started = Instant::now();
        // This request already verified the signed generation, all executable
        // artifacts and the Provider projection under the lifecycle lock. Reuse
        // only those request-local bytes; later requests verify from disk again.
        let scoped;
        let (store, generation) = if let Some(profile) = native {
            // A native profile only reads its quota or spends a reset the
            // owner confirmed (`consume_native_reset`); never sidecars.
            ensure!(
                matches!(
                    operation,
                    PluginHostOperation::CollectUsage | PluginHostOperation::ResetUsage
                ) && usage.collector_sidecars.is_empty(),
                "native usage cannot run this operation or query sidecars"
            );
            scoped = self.for_account(&profile.account_id)?;
            (&scoped, Some(profile.generation))
        } else {
            (self, auth_generation)
        };
        // Recheck admission after signed verification and immediately before
        // launch preparation, which may repair or materialize credentials.
        if let Some(admission) = admission {
            admission.remaining()?;
        }
        let launch = store.launch_context_from_package(
            package,
            &package_path,
            generation,
            &release.artifact_digest,
            admission,
            launch_context::CredentialHomePolicy::ExactGenerationHost,
        )?;
        tracing::info!(%plugin_id, ?operation, verification_ms, inventory_ms,
            launch_ms = launch_started.elapsed().as_millis(), "Plugin host resolution completed");
        let host_root = content.join("host").to_string_lossy().into_owned();
        Ok(ResolvedPluginHostInvocation {
            floor_unit: None,
            command: command
                .iter()
                .map(|argument| argument.replace("${PLUGIN_DIR}", &host_root))
                .collect(),
            environment: plugin_host_environment(&launch)?,
            collector_sidecars: usage.collector_sidecars,
            installation_revision,
        })
    }

    fn service_host_inventory(
        &self,
        plugin_id: &str,
        plugin_version: &str,
        generation_digest: &str,
        package: &ProviderPackage,
        contract_fingerprint: &str,
        auth_generation: Option<u64>,
    ) -> Result<PluginInventory> {
        let active = self
            .inventory_one_with_verified_provider(
                plugin_id,
                Some((package, generation_digest, contract_fingerprint)),
            )?
            .context("Plugin is not active on this Machine")?;
        ensure!(
            active.state == PluginInstallationState::Active
                && active.plugin_version == plugin_version
                && active.generation_digest == generation_digest
                && active.auth_generation == auth_generation,
            "active Plugin or authentication generation changed before host invocation"
        );
        Ok(active)
    }

    async fn validate_host_observation_async(
        &self,
        plugin_id: &str,
        generation_digest: &str,
        auth_generation: Option<u64>,
        revision: Option<crate::machine_protocol::installation_revision::InstallationRevision>,
        admission: Option<&native_usage::HostAdmission>,
    ) -> std::result::Result<(), PluginHostInvocationFailure> {
        // Only a translation's admission can be cancelled: its owner (a wipe,
        // fence or removal) must not wait for an unrelated lifecycle holder.
        // Every other caller waits exactly as before.
        let cancelled = || PluginHostInvocationFailure {
            started: true,
            error: anyhow::anyhow!("portable_translation_cancelled"),
        };
        if admission.is_some_and(native_usage::HostAdmission::is_cancelled) {
            return Err(cancelled());
        }
        let owned_lifecycle = match admission {
            Some(admission) => tokio::select! {
                locked = self.lock_lifecycle_owned() => locked,
                () = admission.cancelled() => return Err(cancelled()),
            },
            None => self.lock_lifecycle_owned().await,
        };
        let store = self.clone();
        let pid = plugin_id.to_owned();
        let digest = generation_digest.to_owned();
        tokio::task::spawn_blocking(move || {
            let _lifecycle = owned_lifecycle;
            store.validate_host_observation(&pid, &digest, auth_generation, revision.as_ref())
        })
        .await
        .context("Plugin host observation validation task failed")
        .map_err(|error| PluginHostInvocationFailure {
            started: true,
            error,
        })?
        .map_err(|error| PluginHostInvocationFailure {
            started: true,
            error,
        })
    }

    fn validate_host_observation(
        &self,
        plugin_id: &str,
        digest: &str,
        auth_generation: Option<u64>,
        revision: Option<&crate::machine_protocol::installation_revision::InstallationRevision>,
    ) -> Result<()> {
        self.validate_host_installation(plugin_id, digest, revision)?;
        ensure!(
            self.latest_auth_envelope(plugin_id)?
                .as_ref()
                .map(|envelope| envelope.auth_generation)
                == auth_generation,
            "Plugin authentication changed during host observation"
        );
        Ok(())
    }

    fn validate_host_installation(
        &self,
        plugin_id: &str,
        digest: &str,
        revision: Option<&crate::machine_protocol::installation_revision::InstallationRevision>,
    ) -> Result<()> {
        self.operations.ensure_unfenced(plugin_id)?;
        ensure!(
            read_link_name(&self.plugin_root(plugin_id).join("active"))
                .is_some_and(|name| format!("sha256:{name}") == digest)
                && self
                    .operations
                    .installations
                    .revision(plugin_id, digest)?
                    .as_ref()
                    == revision,
            "Plugin installation changed during host observation"
        );
        Ok(())
    }

    /// Under an `admission`, only its checked sidecar Plugin generations may
    /// start, none after its deadline or connection loss, and each readiness
    /// wait is bounded by the time remaining.
    #[allow(clippy::too_many_lines)] // One bounded pass from targets to started sidecars.
    async fn prepare_usage_sidecars(
        &self,
        targets: &[PluginUsageSidecar],
        admission: Option<&native_usage::HostAdmission>,
        lifecycle: &mut Option<LifecycleGuard>,
        protocol: u16,
    ) -> Result<PreparedUsageSidecars> {
        let allowed = admission.and_then(native_usage::HostAdmission::sidecars);
        let mut prepared = PreparedUsageSidecars {
            children: Vec::new(),
            units: Vec::new(),
            admissions: std::collections::HashMap::new(),
            targets: Vec::new(),
        };
        // Agent inventory verifies every retained runtime. A collector with no
        // sidecars must not pay that fleet-wide cost (or depend on unrelated
        // Plugins being readable) before its own bounded command can start.
        if targets.is_empty() {
            return Ok(prepared);
        }
        let store = self.clone();
        let targets_owned = targets.to_vec();
        let allowed_owned = allowed.cloned();
        let resolved_targets = Self::run_with_lifecycle(
            lifecycle,
            "usage sidecar discovery task failed",
            move || -> Result<Vec<_>> {
                let inventory = store.inventory()?;
                let mut launches = Vec::new();
                for target in targets_owned {
                    let mut candidates = Vec::new();
                    for installed in &inventory {
                        if allowed_owned.as_ref().is_some_and(|allowed| {
                            allowed.get(&installed.plugin_id) != Some(&installed.generation_digest)
                        }) {
                            continue;
                        }
                        let Ok((plugin, release, content)) = store.verified_plugin_generation(
                            &installed.plugin_id,
                            &installed.generation_digest,
                        ) else {
                            continue;
                        };
                        let Ok(Some(host)) =
                            verified_plugin_host_bundle(&plugin, &release, &content)
                        else {
                            continue;
                        };
                        let Ok(spec) =
                            PluginHostSpec::from_json(host.files["host.json"].as_bytes())
                        else {
                            continue;
                        };
                        if spec.adapter_slot.as_deref() != Some(target.adapter_slot.as_str()) {
                            continue;
                        }
                        let Some(package) = plugin.agent_provider() else {
                            continue;
                        };
                        let Some(sidecar) = package
                            .manifest
                            .runtime
                            .sidecars
                            .iter()
                            .find(|sidecar| sidecar.id == target.sidecar)
                            .cloned()
                        else {
                            continue;
                        };
                        candidates.push((installed.clone(), package.clone(), sidecar));
                    }
                    ensure!(
                        candidates.len() <= 1,
                        "multiple active Plugin generations satisfy usage sidecar {:?}",
                        target.id
                    );
                    let Some((installed, package, sidecar)) = candidates.pop() else {
                        continue;
                    };
                    match store.launch_context(
                        &installed.plugin_id,
                        &installed.generation_digest,
                        installed.auth_generation,
                    ) {
                        Ok(launch) => {
                            launches.push((target, installed.plugin_id, package, sidecar, launch));
                        }
                        Err(error) => {
                            tracing::warn!(
                                %error,
                                plugin_id = installed.plugin_id,
                                lane = target.id,
                                "usage sidecar launch context is unavailable"
                            );
                        }
                    }
                }
                Ok(launches)
            },
        )
        .await?;
        let primary = crate::account_admission::current();
        prepared.admissions = self.reserve_usage_sidecar_accounts(
            protocol,
            resolved_targets
                .iter()
                .map(|(_, plugin, _, _, _)| plugin.as_str()),
            primary.as_ref(),
        )?;
        for (target, plugin_id, package, sidecar, launch) in resolved_targets {
            let lease = prepared
                .admissions
                .get(&plugin_id)
                .cloned()
                .or_else(|| primary.clone());
            let serialized = lease.is_some();
            let result = crate::account_admission::scope(
                lease,
                start_usage_sidecar(
                    &package,
                    &sidecar,
                    &launch,
                    (&self.platform, &self.architecture),
                    admission,
                ),
            )
            .await;
            prepared
                .accept_start(self, &target, &plugin_id, serialized, result)
                .await?;
        }
        Ok(prepared)
    }

    /// Whether an installation this process is driving currently fences
    /// `plugin`. Launch admission waits for it instead of failing the start.
    pub fn install_in_progress(&self, plugin_id: &str) -> bool {
        self.operations.installing(plugin_id)
    }

    pub fn launch_context(
        &self,
        provider_id: &str,
        generation_digest: &str,
        auth_generation: Option<u64>,
    ) -> Result<ProviderLaunchContext> {
        self.launch_context_with_credentials(provider_id, generation_digest, auth_generation, None)
    }

    pub fn launch_context_with_credentials(
        &self,
        provider_id: &str,
        generation_digest: &str,
        auth_generation: Option<u64>,
        credential_auth_generation: Option<u64>,
    ) -> Result<ProviderLaunchContext> {
        self.operations.ensure_unfenced(provider_id)?;
        let (package, package_path) =
            self.package_for_generation(provider_id, generation_digest)?;
        let policy = match credential_auth_generation {
            Some(donor) => launch_context::CredentialHomePolicy::AdmittedNativeDonor(donor),
            None => launch_context::CredentialHomePolicy::ExactGenerationWorker,
        };
        self.launch_context_from_package(
            &package,
            &package_path,
            auth_generation,
            generation_digest,
            None,
            policy,
        )
    }

    fn launch_context_from_package(
        &self,
        package: &ProviderPackage,
        package_path: &Path,
        auth_generation: Option<u64>,
        generation_digest: &str,
        admission: Option<&native_usage::HostAdmission>,
        policy: launch_context::CredentialHomePolicy,
    ) -> Result<ProviderLaunchContext> {
        let network = self.floor_network(package)?;
        let payload = matching_payload(package, &self.platform, &self.architecture)?;
        // Bind canonical generation paths for retained workers as well: they
        // compare the entrypoint with their independently resolved commands.
        ensure!(
            package_path.symlink_metadata()?.is_file(),
            "installed Provider package must be a regular file"
        );
        let package_path = package_path.canonicalize()?;
        let (home, portable_auth_evidence, native_donor_auth_evidence, mut environment) = self
            .launch_account_with_environment(
                package,
                auth_generation,
                generation_digest,
                admission,
                policy,
            )?;
        let mut component_commands = BTreeMap::new();
        let mut component_directories = BTreeSet::new();
        for component in &payload.private_components {
            let executable = runtime_command(&package_path, &component.command)?;
            let parent = executable
                .parent()
                .context("installed Provider component has no parent directory")?;
            component_directories.insert(parent.to_path_buf());
            component_commands.insert(component.command.clone(), executable.display().to_string());
        }
        environment.insert(
            crate::provider_behavior::COMPONENT_COMMANDS_ENV.to_owned(),
            serde_json::to_string(&component_commands)?,
        );
        let mut provider_path = component_directories.into_iter().collect::<Vec<_>>();
        if let Some(inherited) = std::env::var_os("PATH") {
            provider_path.extend(std::env::split_paths(&inherited));
        }
        environment.insert(
            "PATH".to_owned(),
            std::env::join_paths(provider_path)
                .context("building Provider component PATH")?
                .to_string_lossy()
                .into_owned(),
        );
        let command = component_commands
            .get(&payload.launch_command)
            .context("installed Provider launch command is not bound")?
            .clone();
        Ok(ProviderLaunchContext {
            managed_continue_profiles: launch_context::managed_continue_profiles(package),
            mcp_bindings: package
                .manifest
                .runtime
                .required_capabilities
                .contains(&cowboy_provider_sdk::RuntimeCapability::ProviderMcpBindingsV1),
            execution_jsonrpc: package
                .manifest
                .runtime
                .required_capabilities
                .contains(&cowboy_provider_sdk::RuntimeCapability::ProviderExecutionJsonrpcV1),
            package_path,
            command,
            version: package.manifest.version.clone(),
            behavior: package.manifest.runtime.behavior.clone(),
            environment,
            remove_environment: package.manifest.runtime.remove_environment.clone(),
            remove_environment_prefixes: package
                .manifest
                .runtime
                .remove_environment_prefixes
                .clone(),
            home,
            network,
            portable_auth_evidence,
            native_donor_auth_evidence,
        })
    }

    /// A named session of a native-only Provider (Claude), or one bound to a
    /// live native login generation, runs from that account's native home,
    /// never from a Service replica. Every other named session uses the
    /// account's Service vault replica: the Service issues vault generations
    /// above every native generation of the account.
    fn native_session(&self, package: &ProviderPackage, generation: u64) -> bool {
        !self.account_id.is_default()
            && package.manifest.authentication.native_accounts()
            && (crate::provider_account::native_only(&package.manifest.id)
                || self.native_profile_bound(&package.manifest.id, generation))
    }

    pub fn discard_auth_candidate(&self, provider_id: &str, request_id: &str) -> Result<()> {
        let _guard = self.auth_candidates.lock();
        validate_plugin_id(provider_id)?;
        validate_auth_candidate_id(request_id)?;
        let candidate = self.auth_candidate_root(provider_id).join(request_id);
        ensure_within(&self.auth_candidate_root(provider_id), &candidate)?;
        match fs::symlink_metadata(self.auth_candidate_root(provider_id)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            result => ensure!(
                result?.is_dir(),
                "login candidate root is linked or invalid"
            ),
        }
        match fs::remove_dir_all(&candidate) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error).with_context(|| format!("removing {}", candidate.display())),
        }
    }

    /// Remove only the isolated temporary login home after the Service has
    /// durably accepted and redistributed its credential generation.
    pub fn finalize_auth_candidate(
        &self,
        provider_id: &str,
        method_id: &str,
        request_id: &str,
    ) -> Result<()> {
        let (package, _) = self
            .active_package(provider_id)?
            .context("Provider is no longer installed")?;
        let method = package
            .manifest
            .authentication
            .methods
            .iter()
            .find(|method| method.id == method_id)
            .context("authentication method is not declared by the active Provider")?;
        if !matches!(
            method.executor,
            cowboy_provider_sdk::AuthExecutor::CommandV1 { .. }
        ) {
            return Ok(());
        }
        self.finalize_completed_auth_candidate(provider_id, request_id)
    }

    async fn apply_scoped_auth(
        &self,
        envelope: &SealedProviderAuth,
    ) -> Result<PluginInventoryReceipt> {
        if envelope.action == ProviderAuthAction::Apply {
            crate::provider_account::portable_credentials_allowed(
                &self.account_id,
                &envelope.provider_id,
            )
            .map_err(anyhow::Error::msg)?;
        }
        // Native observations can release the installation fence after spawn,
        // but a wipe must wait until this account's process has stopped. Acquire
        // in the same account -> lifecycle order as the observation path.
        // A wipe first stops and drains this account's document translation
        // (its process group and private copy) and keeps the slot until the
        // projections are gone; a translation that does not exit fails the
        // wipe closed instead of reporting it applied.
        let translation =
            if !self.account_id.is_default() && envelope.action == ProviderAuthAction::Wipe {
                Some(self.cancel_and_drain_translation(&self.account_id).await?)
            } else {
                None
            };
        let native_observation = if self.account_id.is_default() {
            None
        } else {
            Some(self.native_observation_guard().await)
        };
        let lifecycle = self.lock_lifecycle_owned().await;
        let store = self.clone();
        let envelope = envelope.clone();
        let admission = crate::account_admission::current();
        tokio::task::spawn_blocking(move || {
            let _translation = translation;
            let _native_observation = native_observation;
            let _lifecycle = lifecycle;
            if let Some(lease) = &admission {
                lease.check()?;
            }
            store.apply_scoped_auth_blocking(&envelope)
        })
        .await
        .context("Provider authentication apply task failed")?
    }

    fn apply_scoped_auth_blocking(
        &self,
        envelope: &SealedProviderAuth,
    ) -> Result<PluginInventoryReceipt> {
        self.check_custody(envelope)?;
        validate_plugin_id(&envelope.provider_id)?;
        ensure!(
            (envelope.envelope_schema == 1 && envelope.account_id.is_default())
                || envelope.envelope_schema == 2,
            "unsupported auth envelope schema"
        );
        ensure!(
            envelope.account_id == self.account_id,
            "Provider auth account mismatch"
        );
        let signature_valid = crate::machine_auth::verify_namespaced(
            &envelope.service_public_key,
            crate::machine_auth::PROVIDER_AUTH_SIGNATURE_NAMESPACE,
            &envelope.proof(),
            &envelope.signature,
        )?;
        ensure!(
            signature_valid,
            "Service auth envelope signature is invalid"
        );
        let auth_guard = self.auth_candidates.lock();
        let provider_auth_root = self.auth_provider_root(&envelope.provider_id);
        let previous = self.latest_auth_envelope(&envelope.provider_id)?;
        self.check_removed_generation(envelope)?;
        validate_auth_replica_transition(previous.as_ref(), envelope)?;
        let auth_generation_advanced = previous
            .as_ref()
            .is_none_or(|previous| previous.auth_generation < envelope.auth_generation);
        // A refresh this Machine's own Provider wrote comes back as the next
        // Service generation with exactly the bytes every runtime projection
        // already shares; its workers have nothing to reload. Compared before
        // the envelope is published, so no concurrent launch can have
        // projected its values yet; disk equality then means process equality.
        let package = self
            .active_package(&envelope.provider_id)?
            .map(|value| value.0);

        let prepared = self.preflight_auth(envelope, package.as_ref())?;
        let runtime_changed = match (&prepared, package.as_ref()) {
            (PreparedProviderAuth::Apply(bundle, _), Some(package)) => {
                !self.runtime_projects_bundle_without_roll(package, bundle)
            }
            _ => true,
        };
        if !self.account_id.is_default() {
            for dir in [self.auth_base.join("accounts"), self.auth_root.clone()] {
                crate::provider_account::prepare_private_directory(&dir)?;
            }
        }
        if envelope.action == ProviderAuthAction::Apply {
            self.prepare_custody_projections(&envelope.provider_id)?;
        }
        self.pin_envelope_service_key(envelope)?;
        self.prepare_provider_root(&envelope.provider_id)?;
        // Before the replica becomes current: a retry of this generation no
        // longer reports it advanced, so the roll its workers owe is durable
        // until the broker took it (`take_pending_roll`).
        if auth_generation_advanced
            && (envelope.action == ProviderAuthAction::Wipe || runtime_changed)
        {
            atomic_write(
                &provider_auth_root.join(PENDING_ROLL),
                envelope.auth_generation.to_string().as_bytes(),
                0o600,
            )?;
        }
        crate::provider_account::prepare_private_directory(&provider_auth_root.join("replicas"))?;
        atomic_write(
            &provider_auth_root
                .join("replicas")
                .join(format!("{}.sealed.json", envelope.auth_generation)),
            &serde_json::to_vec(envelope)?,
            0o600,
        )?;
        atomic_write(
            &provider_auth_root.join("replica-current.json"),
            &serde_json::to_vec(envelope)?,
            0o600,
        )?;

        let materialization =
            self.commit_prepared_auth(envelope, package.as_ref(), prepared, &auth_guard)?;
        prune_auth_replicas(
            &provider_auth_root.join("replicas"),
            envelope.auth_generation,
        )?;
        // Durable before the receipt: a power loss after the Controller
        // records it must not bring back the previous replica or a wiped
        // projection (renames and unlinks live in these directories).
        sync_directories(&[
            &provider_auth_root.join("replicas"),
            &provider_auth_root,
            provider_auth_root.parent().unwrap_or(&provider_auth_root),
        ])?;
        if auth_generation_advanced {
            self.clear_older_antigravity_renewal_bypass(
                &envelope.provider_id,
                envelope.auth_generation,
            );
        }
        Ok(PluginInventoryReceipt {
            provider_id: envelope.provider_id.clone(),
            auth_generation: envelope.auth_generation,
            auth_generation_advanced,
            runtime_changed,
            replica_state: ProviderReplicaState::Current,
            materialization_state: materialization,
        })
    }

    fn commit_prepared_auth(
        &self,
        envelope: &SealedProviderAuth,
        package: Option<&ProviderPackage>,
        prepared: PreparedProviderAuth,
        _auth_guard: &parking_lot::MutexGuard<'_, ()>,
    ) -> Result<ProviderMaterializationState> {
        match prepared {
            PreparedProviderAuth::Wipe => {
                // A portable wipe has no authority over native evidence.
                let provider_auth_root = self.auth_provider_root(&envelope.provider_id);
                for directory in WIPED_PROJECTIONS {
                    let path = provider_auth_root.join(directory);
                    remove_projection::remove(&path)?;
                }
                Ok(ProviderMaterializationState::NotInstalled)
            }
            PreparedProviderAuth::NotInstalled => Ok(ProviderMaterializationState::NotInstalled),
            PreparedProviderAuth::Apply(bundle, identity) => {
                let package = package.context("Provider disappeared before auth activation")?;
                ensure!(
                    identity == Self::prepared_identity(package, envelope)?,
                    "prepared auth binding changed"
                );
                self.check_custody(envelope)?;
                self.floor_network(package)?;
                self.materialize_bundle_for_envelope(package, envelope, &bundle)?;
                Ok(ProviderMaterializationState::Current)
            }
        }
    }

    fn materialize_bundle_for_envelope(
        &self,
        package: &ProviderPackage,
        envelope: &SealedProviderAuth,
        bundle: &PortableCredentialBundle,
    ) -> Result<()> {
        self.materialize_bundle_inner(package, envelope.auth_generation, bundle, Some(envelope))
    }

    // The sealed Service materialization is immutable. Provider processes use
    // a separate writable runtime projection so token rotation can be observed
    // without letting runtime state silently redefine a signed generation.
    #[cfg(test)]
    fn materialize_bundle(
        &self,
        package: &ProviderPackage,
        auth_generation: u64,
        bundle: &PortableCredentialBundle,
    ) -> Result<()> {
        self.materialize_bundle_inner(package, auth_generation, bundle, None)
    }

    fn materialize_bundle_inner(
        &self,
        package: &ProviderPackage,
        auth_generation: u64,
        bundle: &PortableCredentialBundle,
        envelope: Option<&SealedProviderAuth>,
    ) -> Result<()> {
        let auth = &package.manifest.authentication;
        validate_portable_bundle(&portable_contract::contract(package), bundle)?;
        self.prepare_custody_projections(&package.manifest.id)?;
        let provider_auth_root = self.prepare_provider_root(&package.manifest.id)?;
        let materialized_root = provider_auth_root.join("materialized");
        let previous_generation = read_link_name(&materialized_root.join("current"))
            .and_then(|value| value.parse::<u64>().ok());
        let generations = materialized_root.join("generations");
        fs::create_dir_all(&generations)?;
        fs::set_permissions(&generations, fs::Permissions::from_mode(0o700))?;
        let generation = generations.join(auth_generation.to_string());
        let runtime_generation = provider_auth_root
            .join("runtime/generations")
            .join(auth_generation.to_string());
        let mut migrated_legacy_refresh = false;
        if generation.exists() {
            let metadata: MaterializationMetadata = serde_json::from_slice(
                &fs::read(generation.join("metadata.json"))
                    .context("reading existing Provider auth materialization")?,
            )?;
            ensure!(
                metadata.auth_generation == auth_generation
                    && metadata.auth_contract_fingerprint
                        == portable_contract::fingerprint(package)?,
                "existing Provider auth materialization has conflicting identity"
            );
            // Protocol-five Machines launched the Provider directly against
            // this materialization, so a successful refresh may already live
            // here when the runtime/materialization split is first deployed.
            // Preserve that complete same-generation value once, then restore
            // the materialization to the exact sealed Service bundle. The
            // protocol-six watcher will submit the migrated runtime value via
            // CAS instead of silently discarding a valid refresh on upgrade.
            if previous_generation == Some(auth_generation)
                && !runtime_generation.exists()
                && let Ok(projected) =
                    projected_credential_bundle(auth, &generation, &bundle.method_id)
                && projected != *bundle
            {
                self.ensure_runtime_projection(package, auth_generation, &projected)?;
                migrated_legacy_refresh = true;
            }
            restore_projected_bundle(auth, &generation, bundle)?;
            ensure!(
                materialization_contains_bundle(auth, &generation, bundle),
                "repaired Provider auth materialization is incomplete"
            );
        } else {
            let temporary = generations.join(format!(
                ".{}.{}.{}.partial",
                auth_generation,
                std::process::id(),
                ATOMIC_WRITE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            let result = (|| -> Result<()> {
                fs::create_dir(&temporary)?;
                restore_projected_bundle(auth, &temporary, bundle)?;
                let metadata = MaterializationMetadata {
                    auth_generation,
                    auth_contract_fingerprint: portable_contract::fingerprint(package)?,
                };
                atomic_write(
                    &temporary.join("metadata.json"),
                    &serde_json::to_vec(&metadata)?,
                    0o600,
                )?;
                fs::rename(&temporary, &generation).with_context(|| {
                    format!(
                        "activating Provider auth generation {}",
                        generation.display()
                    )
                })?;
                Ok(())
            })();
            if result.is_err() {
                let _ = fs::remove_dir_all(&temporary);
            }
            result?;
        }
        let needs_reconcile = !migrated_legacy_refresh
            && (previous_generation.is_none_or(|previous| previous < auth_generation)
                || envelope.is_some_and(|env| {
                    self.runtime_requires_reconcile_for_envelope(package, env, bundle)
                }));
        if needs_reconcile {
            self.reconcile_runtime_projections(package, bundle)?;
        } else {
            self.repair_runtime_projections(package, bundle)?;
        }
        self.ensure_runtime_projection(package, auth_generation, bundle)?;
        if let Some(envelope) = envelope {
            self.write_reconciled_envelope(envelope)?;
        }
        // Commit `materialized/current` last so any interrupted apply before
        // canonical runtime projection finishes leaves the generation incomplete
        // and forces reconciliation on retry (R3-H3).
        activate_link(&materialized_root, &auth_generation.to_string())
    }

    fn ensure_runtime_projection(
        &self,
        package: &ProviderPackage,
        auth_generation: u64,
        bundle: &PortableCredentialBundle,
    ) -> Result<()> {
        self.prepare_custody_projections(&package.manifest.id)?;
        let generations = self
            .auth_provider_root(&package.manifest.id)
            .join("runtime/generations");
        fs::create_dir_all(&generations)?;
        fs::set_permissions(&generations, fs::Permissions::from_mode(0o700))?;
        let generation = generations.join(auth_generation.to_string());
        let created = !generation.exists();
        if created {
            let temporary = generations.join(format!(
                ".{}.{}.{}.partial",
                auth_generation,
                std::process::id(),
                ATOMIC_WRITE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            let result = (|| -> Result<()> {
                fs::create_dir(&temporary)?;
                restore_projected_bundle(&package.manifest.authentication, &temporary, bundle)?;
                let metadata = MaterializationMetadata {
                    auth_generation,
                    auth_contract_fingerprint: portable_contract::fingerprint(package)?,
                };
                atomic_write(
                    &temporary.join("metadata.json"),
                    &serde_json::to_vec(&metadata)?,
                    0o600,
                )?;
                fs::rename(&temporary, &generation)?;
                Ok(())
            })();
            if result.is_err() {
                let _ = fs::remove_dir_all(&temporary);
            }
            result?;
        } else {
            validate_materialization_metadata(&generation, package, auth_generation)?;
        }

        let canonical = self
            .canonical_runtime_projection(package)?
            .context("Provider runtime projection has no credential source")?;
        if generation == canonical {
            if projected_credential_bundle(
                &package.manifest.authentication,
                &generation,
                &bundle.method_id,
            )
            .is_err()
            {
                repair_missing_projected_bundle(
                    &package.manifest.authentication,
                    &generation,
                    bundle,
                )?;
            }
        } else {
            self.link_runtime_projection_credentials(
                package,
                &generation,
                &canonical,
                bundle,
                created,
            )?;
        }
        restore_projected_environment(&package.manifest.authentication, &generation, bundle)
    }

    fn reconcile_runtime_projections(
        &self,
        package: &ProviderPackage,
        bundle: &PortableCredentialBundle,
    ) -> Result<()> {
        let Some(canonical) = self.canonical_runtime_projection(package)? else {
            return Ok(());
        };
        // Historical aliases can sort before the credential source. Restore
        // the source first so a missing file cannot prevent its own repair.
        restore_projected_bundle(&package.manifest.authentication, &canonical, bundle)?;
        for generation in self.writable_auth_projection_generations(package)? {
            let metadata = read_materialization_metadata(&generation)?;
            ensure!(
                metadata.auth_contract_fingerprint == portable_contract::fingerprint(package)?,
                "Provider runtime projection uses a different auth contract"
            );
            if generation != canonical {
                restore_projected_environment(
                    &package.manifest.authentication,
                    &generation,
                    bundle,
                )?;
                self.link_runtime_projection_credentials(
                    package,
                    &generation,
                    &canonical,
                    bundle,
                    true,
                )?;
            }
        }
        Ok(())
    }

    fn repair_runtime_projections(
        &self,
        package: &ProviderPackage,
        bundle: &PortableCredentialBundle,
    ) -> Result<()> {
        let Some(canonical) = self.canonical_runtime_projection(package)? else {
            return Ok(());
        };
        if projected_credential_bundle(
            &package.manifest.authentication,
            &canonical,
            &bundle.method_id,
        )
        .is_err()
        {
            repair_missing_projected_bundle(&package.manifest.authentication, &canonical, bundle)?;
        }
        for generation in self.writable_auth_projection_generations(package)? {
            let metadata = read_materialization_metadata(&generation)?;
            ensure!(
                metadata.auth_contract_fingerprint == portable_contract::fingerprint(package)?,
                "Provider runtime projection uses a different auth contract"
            );
            if generation != canonical {
                restore_projected_environment(
                    &package.manifest.authentication,
                    &generation,
                    bundle,
                )?;
                self.link_runtime_projection_credentials(
                    package,
                    &generation,
                    &canonical,
                    bundle,
                    false,
                )?;
            }
        }
        Ok(())
    }

    fn runtime_projection_generations(&self, provider_id: &str) -> Result<Vec<PathBuf>> {
        let root = self
            .auth_provider_root(provider_id)
            .join("runtime/generations");
        if !root.is_dir() {
            return Ok(Vec::new());
        }
        let mut generations = Vec::new();
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let Some(generation) = name.to_str().and_then(|name| name.parse::<u64>().ok()) else {
                continue;
            };
            generations.push((generation, entry.path()));
        }
        generations.sort_by_key(|(generation, _)| *generation);
        Ok(generations.into_iter().map(|(_, path)| path).collect())
    }

    fn canonical_runtime_projection(&self, package: &ProviderPackage) -> Result<Option<PathBuf>> {
        let runtime_root = self
            .auth_provider_root(&package.manifest.id)
            .join("runtime");
        let generations = self.runtime_projection_generations(&package.manifest.id)?;
        if generations.is_empty() {
            return Ok(None);
        }
        let current_link = runtime_root.join("current");
        let current = read_link_name(&current_link)
            .map(|generation| runtime_root.join("generations").join(generation))
            .filter(|current| generations.iter().any(|generation| generation == current));
        let current_is_valid = current.is_some();
        let canonical = current.unwrap_or_else(|| generations[0].clone());
        let metadata = read_materialization_metadata(&canonical)?;
        ensure!(
            metadata.auth_contract_fingerprint == portable_contract::fingerprint(package)?,
            "Provider runtime credential source uses a different auth contract"
        );
        let name = canonical
            .file_name()
            .and_then(|name| name.to_str())
            .context("Provider runtime credential source has no generation name")?;
        if !current_is_valid {
            activate_link(&runtime_root, name)?;
        }
        Ok(Some(canonical))
    }

    fn link_runtime_projection_credentials(
        &self,
        package: &ProviderPackage,
        generation: &Path,
        canonical: &Path,
        bundle: &PortableCredentialBundle,
        replace_changed: bool,
    ) -> Result<()> {
        let auth = &package.manifest.authentication;
        let home = generation.join("home");
        let canonical_home = canonical.join("home");
        ensure!(
            generation != canonical,
            "canonical projection cannot link to itself"
        );
        let materialized_generation = self
            .auth_provider_root(&package.manifest.id)
            .join("materialized/generations")
            .join(
                read_materialization_metadata(generation)?
                    .auth_generation
                    .to_string(),
            )
            .join("home");
        for credential in &auth.credential_files {
            let destination = home.join(&credential.relative_path);
            let source = canonical_home.join(&credential.relative_path);
            ensure_within(&home, &destination)?;
            ensure_within(&canonical_home, &source)?;
            let Some(value) = bundle.values.get(&credential.bundle_key) else {
                remove_projected_credential(&destination)?;
                continue;
            };
            ensure!(source.is_file(), "canonical Provider credential is missing");
            if projected_credential_alias_matches(&destination, &source) {
                continue;
            }
            if !replace_changed
                && projection_contains_uncommitted_refresh(
                    &destination,
                    &source,
                    value,
                    &materialized_generation.join(&credential.relative_path),
                )?
            {
                continue;
            }
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent)?;
                set_directory_chain_permissions(&home, parent)?;
            }
            replace_link(&destination, &source.to_string_lossy())?;
        }
        Ok(())
    }

    fn writable_auth_projection_generations(
        &self,
        package: &ProviderPackage,
    ) -> Result<Vec<PathBuf>> {
        self.runtime_projection_generations(&package.manifest.id)
    }

    fn inventory_one(&self, provider_id: &str) -> Result<Option<PluginInventory>> {
        self.inventory_one_with_verified_provider(provider_id, None)
    }

    fn inventory_one_with_verified_provider(
        &self,
        provider_id: &str,
        verified: Option<(&ProviderPackage, &str, &str)>,
    ) -> Result<Option<PluginInventory>> {
        let Some(mut inventory) =
            self.inventory_one_untracked_with_verified_provider(provider_id, verified)?
        else {
            return Ok(None);
        };
        // The artifact's cached inventory must never supply installation authority.
        inventory.installation_revision = None;
        if let Ok(revision) = self
            .operations
            .installations
            .revision(provider_id, &inventory.generation_digest)
        {
            inventory.installation_revision = revision;
        } else {
            inventory.state = PluginInstallationState::Failed;
            inventory.detail = Some("Plugin installation requires reconciliation.".to_owned());
        }
        Ok(Some(inventory))
    }

    fn inventory_one_untracked(&self, provider_id: &str) -> Result<Option<PluginInventory>> {
        self.inventory_one_untracked_with_verified_provider(provider_id, None)
    }

    fn inventory_one_untracked_with_verified_provider(
        &self,
        provider_id: &str,
        verified: Option<(&ProviderPackage, &str, &str)>,
    ) -> Result<Option<PluginInventory>> {
        let plugin_root = self.plugin_root(provider_id);
        let Some(generation) = operations::active_generation_strict(&plugin_root)? else {
            return Ok(None);
        };
        let digest = format!("sha256:{generation}");
        let path = plugin_root
            .join("generations")
            .join(&generation)
            .join("content/plugin-inventory.json");
        if path.is_file() {
            let (plugin, _, _) = self.verified_plugin_descriptor(provider_id, &digest)?;
            let mut inventory: PluginInventory = serde_json::from_slice(&fs::read(&path)?)?;
            ensure!(
                inventory.plugin_id == plugin.manifest.id
                    && inventory.plugin_kind == plugin.manifest.kind
                    && inventory.plugin_version == plugin.manifest.version
                    && inventory.generation_digest == digest
                    && inventory.contract_fingerprint == plugin.contract_fingerprint,
                "cached plugin-inventory.json does not match signed Plugin descriptor"
            );
            inventory.rollback_generation_digest =
                read_link_name(&plugin_root.join("rollback")).map(|name| format!("sha256:{name}"));
            return Ok(Some(inventory));
        }
        let (package, contract_fingerprint) = if let Some((package, verified_digest, fingerprint)) =
            verified
        {
            ensure!(
                verified_digest == digest && package.manifest.id == provider_id,
                "active Plugin changed during host resolution"
            );
            (package.clone(), fingerprint.to_owned())
        } else {
            let (package, _, _, fingerprint) = self.verified_generation(provider_id, &digest)?;
            (package, fingerprint)
        };
        let rollback = read_link_name(&self.plugin_root(provider_id).join("rollback"))
            .map(|name| format!("sha256:{name}"));
        let replica = self.latest_auth_envelope(provider_id)?;
        let auth_generation = replica.as_ref().map(|value| value.auth_generation);
        let retired = replica.as_ref().is_some_and(Self::retired_replica);
        let replica_state = if retired {
            ProviderReplicaState::Failed
        } else if replica.is_some() {
            ProviderReplicaState::Current
        } else {
            ProviderReplicaState::Absent
        };
        let materialization_state =
            replica
                .as_ref()
                .map_or(ProviderMaterializationState::NotInstalled, |envelope| {
                    if envelope.action == ProviderAuthAction::Wipe {
                        // An interrupted wipe stays Failed, so the Controller
                        // sends it again until nothing is left.
                        if self.wipe_complete(provider_id) {
                            ProviderMaterializationState::NotInstalled
                        } else {
                            ProviderMaterializationState::Failed
                        }
                    } else if self
                        .materialization_is_current(&package, envelope)
                        .unwrap_or(false)
                    {
                        ProviderMaterializationState::Current
                    } else {
                        ProviderMaterializationState::Failed
                    }
                });
        let unavailable = Self::account_sandbox_unavailable(&package);
        let detail = (materialization_state == ProviderMaterializationState::Failed).then(|| {
            if retired {
                "Retired portable credential. Only a wipe is available."
            } else if replica.as_ref().is_some_and(|envelope| envelope.action == ProviderAuthAction::Wipe) {
                "Provider credential wipe is incomplete; waiting for credential reconciliation to remove the rest."
            } else {
                "Provider credential projection no longer matches its Service generation; waiting for credential reconciliation."
            }
            .to_owned()
        });
        Ok(Some(PluginInventory {
            plugin_id: package.manifest.id.clone(),
            plugin_version: package.manifest.version.clone(),
            plugin_kind: cowboy_plugin_sdk::PluginKind::AgentProvider,
            generation_digest: digest,
            installation_revision: None,
            contract_fingerprint,
            state: unavailable
                .as_ref()
                .map_or(PluginInstallationState::Active, |_| {
                    PluginInstallationState::Incompatible
                }),
            rollback_generation_digest: rollback,
            active_session_leases: 0,
            auth_generation,
            replica_state,
            materialization_state,
            detail: unavailable.or(detail),
        }))
    }

    /// The generation whose worker roll `provider_id` of `account` still
    /// owes (recorded before its replica became current), if any.
    pub fn pending_roll(
        &self,
        account: &crate::provider_account::ProviderAccountId,
        provider_id: &str,
    ) -> Option<u64> {
        let scope = self.for_account(account).ok()?;
        fs::read_to_string(scope.auth_provider_root(provider_id).join(PENDING_ROLL))
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    /// The broker took the roll of `generation` (or a newer one replaced it).
    pub fn clear_pending_roll(
        &self,
        account: &crate::provider_account::ProviderAccountId,
        provider_id: &str,
        generation: u64,
    ) -> Result<()> {
        if self
            .pending_roll(account, provider_id)
            .is_some_and(|pending| pending <= generation)
        {
            let scope = self.for_account(account)?;
            match fs::remove_file(scope.auth_provider_root(provider_id).join(PENDING_ROLL)) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    /// Every projection a wipe removes is gone (a wipe that stopped midway,
    /// for example on a directory a live process kept writing to, is not).
    fn wipe_complete(&self, provider_id: &str) -> bool {
        let root = self.auth_provider_root(provider_id);
        WIPED_PROJECTIONS
            .iter()
            .all(|directory| matches!(root.join(directory).try_exists(), Ok(false)))
    }

    /// Remove what came back after the last wipe. The private homes of native
    /// usage stay: a native sign-in of the same account uses them.
    fn finish_wipe(&self, provider_id: &str) -> Result<()> {
        if self
            .latest_auth_envelope(provider_id)?
            .is_some_and(|envelope| envelope.action == ProviderAuthAction::Wipe)
        {
            for directory in ["materialized", "runtime"] {
                remove_projection::remove(&self.auth_provider_root(provider_id).join(directory))?;
            }
        }
        Ok(())
    }

    fn materialization_is_current(
        &self,
        package: &ProviderPackage,
        envelope: &SealedProviderAuth,
    ) -> Result<bool> {
        if envelope.action != ProviderAuthAction::Apply || Self::retired_replica(envelope) {
            return Ok(false);
        }
        self.check_custody(envelope)?;
        let materialized_root = self
            .auth_provider_root(&package.manifest.id)
            .join("materialized");
        let generation_name = envelope.auth_generation.to_string();
        if read_link_name(&materialized_root.join("current")).as_deref()
            != Some(generation_name.as_str())
        {
            return Ok(false);
        }
        let generation = materialized_root.join("generations").join(&generation_name);
        let metadata = fs::read(generation.join("metadata.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<MaterializationMetadata>(&bytes).ok());
        let fingerprint = portable_contract::fingerprint(package)?;
        if !metadata.is_some_and(|value| {
            value.auth_generation == envelope.auth_generation
                && value.auth_contract_fingerprint == fingerprint
        }) {
            return Ok(false);
        }
        let plaintext = self.encryption.open(envelope)?;
        let bundle: PortableCredentialBundle = serde_json::from_slice(&plaintext)?;
        verify_replica(package, envelope, &bundle)?;
        Ok(materialization_contains_bundle(
            &package.manifest.authentication,
            &generation,
            &bundle,
        ))
    }

    fn active_package(&self, provider_id: &str) -> Result<Option<(ProviderPackage, String)>> {
        let active = self.plugin_root(provider_id).join("active");
        let Some(generation) = read_link_name(&active) else {
            return Ok(None);
        };
        let digest = format!("sha256:{generation}");
        self.package_for_generation(provider_id, &digest)
            .map(|(package, _)| Some((package, digest)))
    }

    fn package_for_generation(
        &self,
        provider_id: &str,
        digest: &str,
    ) -> Result<(ProviderPackage, PathBuf)> {
        let (package, _, path, _) = self.verified_generation(provider_id, digest)?;
        Ok((package, path))
    }

    fn verified_generation(
        &self,
        provider_id: &str,
        digest: &str,
    ) -> Result<(
        ProviderPackage,
        cowboy_provider_sdk::AgentRuntimeBinding,
        PathBuf,
        String,
    )> {
        let generation = self
            .plugin_root(provider_id)
            .join("generations")
            .join(digest_generation_name(digest)?);
        // A retired or never-installed generation has no directory at all. A
        // launch must learn that as such, not as an I/O error from the legacy
        // reader, so the Controller can move the session to the installed
        // release instead of failing every later open the same way.
        ensure!(
            generation.is_dir(),
            "{}",
            crate::generation_retention::not_installed_detail(provider_id, digest)
        );
        let content = generation.join("content");
        if !content.join("package.cowboy-plugin").is_file() {
            let (package, release, path) =
                self.verified_legacy_provider_generation(provider_id, digest, &content)?;
            let fingerprint = package.contract_fingerprint.clone();
            return Ok((package, release, path, fingerprint));
        }
        let (plugin_package, plugin_release, content) =
            self.verified_plugin_generation(provider_id, digest)?;
        let path = content.join("package.cowboy-provider");
        let bytes = fs::read(&path)
            .with_context(|| format!("reading Provider generation {}", path.display()))?;
        let package = plugin_package
            .agent_provider()
            .context("stored Plugin is not an Agent Provider")?
            .clone();
        ensure!(
            package.canonical_bytes()? == bytes,
            "stored Agent Provider projection does not match Plugin payload"
        );
        let release = plugin_release.agent_provider_binding(&plugin_package)?;
        ensure!(
            package.manifest.id == provider_id,
            "stored Provider id mismatch"
        );
        Ok((package, release, path, plugin_package.contract_fingerprint))
    }

    fn verified_legacy_provider_generation(
        &self,
        provider_id: &str,
        digest: &str,
        content: &Path,
    ) -> Result<(ProviderPackage, AgentRuntimeBinding, PathBuf)> {
        let (package, binding, path) =
            Self::verified_legacy_provider_descriptor(provider_id, digest, content)?;
        let target = matching_runtime_artifacts(&binding, &self.platform, &self.architecture)?;
        let metadata = read_installed_runtime(content)?;
        ensure!(
            self.retained_runtime_matches(content, target, &metadata)?,
            "retained legacy Provider runtime failed integrity verification"
        );
        Ok((package, binding, path))
    }

    fn verified_legacy_provider_descriptor(
        provider_id: &str,
        digest: &str,
        content: &Path,
    ) -> Result<(ProviderPackage, AgentRuntimeBinding, PathBuf)> {
        let path = content.join("package.cowboy-provider");
        let bytes = fs::read(&path)
            .with_context(|| format!("reading legacy Provider generation {}", path.display()))?;
        let release: LegacyProviderRelease = serde_json::from_slice(
            &fs::read(content.join("release.json"))
                .context("reading stored legacy Provider release")?,
        )?;
        ensure!(
            release.artifact_digest == digest,
            "stored legacy Provider release generation digest mismatch"
        );
        let publisher_key = fs::read_to_string(content.join("publisher.pub"))?;
        ensure!(
            crate::machine_auth::verify_namespaced(
                &publisher_key,
                LEGACY_PROVIDER_RELEASE_SIGNATURE_NAMESPACE,
                &release.proof()?,
                &release.signature,
            )?,
            "stored legacy Provider publisher signature is invalid"
        );
        let (package, binding) = release.validate_and_project(&bytes)?;
        ensure!(
            package.manifest.id == provider_id,
            "stored legacy Provider id mismatch"
        );
        Ok((package, binding, path))
    }

    fn verified_plugin_generation(
        &self,
        plugin_id: &str,
        digest: &str,
    ) -> Result<(PluginPackage, cowboy_plugin_sdk::PluginRelease, PathBuf)> {
        #[cfg(test)]
        self.runtime_verifications.fetch_add(1, Ordering::Relaxed);
        let (package, release, content) = self.verified_plugin_descriptor(plugin_id, digest)?;
        let target = matching_plugin_runtime_artifacts(
            &release.runtime_artifacts,
            &self.platform,
            &self.architecture,
        )?;
        let staging = provider_staging_projection(target);
        let metadata = read_installed_runtime(&content)?;
        ensure!(
            self.retained_runtime_matches(&content, &staging, &metadata)?,
            "retained Plugin runtime failed integrity verification"
        );
        Ok((package, release, content))
    }

    // Credential observation trusts the signed contract, not executable bytes.
    // Launch and installation still verify the complete runtime above.
    fn verified_plugin_descriptor(
        &self,
        plugin_id: &str,
        digest: &str,
    ) -> Result<(PluginPackage, cowboy_plugin_sdk::PluginRelease, PathBuf)> {
        let generation = digest_generation_name(digest)?;
        let content = self
            .plugin_root(plugin_id)
            .join("generations")
            .join(generation)
            .join("content");
        let bytes = fs::read(content.join("package.cowboy-plugin"))
            .context("reading stored Plugin package")?;
        let release: cowboy_plugin_sdk::PluginRelease = serde_json::from_slice(
            &fs::read(content.join("plugin-release.json"))
                .context("reading stored Plugin release")?,
        )?;
        ensure!(
            release.artifact_digest == digest,
            "stored Plugin release generation digest mismatch"
        );
        let package = release.validate_bytes(&bytes)?;
        ensure!(
            package.manifest.id == plugin_id,
            "stored Plugin id mismatch"
        );
        let publisher_key = fs::read_to_string(content.join("publisher.pub"))?;
        ensure!(
            crate::machine_auth::verify_namespaced(
                &publisher_key,
                PLUGIN_RELEASE_SIGNATURE_NAMESPACE,
                &release.proof(),
                &release.signature,
            )?,
            "stored Plugin publisher signature is invalid"
        );
        Ok((package, release, content))
    }

    fn active_auth_package(&self, provider_id: &str) -> Result<Option<(ProviderPackage, String)>> {
        let Some(generation) = read_link_name(&self.plugin_root(provider_id).join("active")) else {
            return Ok(None);
        };
        let digest = format!("sha256:{generation}");
        let content = self
            .plugin_root(provider_id)
            .join("generations")
            .join(&generation)
            .join("content");
        if !content.join("package.cowboy-plugin").is_file() {
            let (package, _, _) =
                Self::verified_legacy_provider_descriptor(provider_id, &digest, &content)?;
            return Ok(Some((package, digest)));
        }
        let (package, _, _) = self.verified_plugin_descriptor(provider_id, &digest)?;
        Ok(package
            .agent_provider()
            .cloned()
            .map(|package| (package, digest)))
    }

    fn activate(plugin_root: &Path, generation_name: &str) -> Result<ProviderActivationSnapshot> {
        Self::activate_checked(
            plugin_root,
            generation_name,
            &installation::LeaseCheck::none(),
        )
    }

    fn activate_checked(
        plugin_root: &Path,
        generation_name: &str,
        lease_check: &installation::LeaseCheck,
    ) -> Result<ProviderActivationSnapshot> {
        lease_check.check()?;
        fs::create_dir_all(plugin_root.join("generations"))?;
        let active = plugin_root.join("active");
        let snapshot = ProviderActivationSnapshot {
            active: read_link_name(&active),
            rollback: read_link_name(&plugin_root.join("rollback")),
        };
        let result = (|| -> Result<()> {
            if let Some(previous) = snapshot.active.as_deref()
                && previous != generation_name
            {
                replace_link_checked(
                    &plugin_root.join("rollback"),
                    &format!("generations/{previous}"),
                    lease_check,
                )?;
            }
            replace_link_checked(
                &active,
                &format!("generations/{generation_name}"),
                lease_check,
            )
        })();
        if let Err(error) = result {
            if lease_check.check().is_ok()
                && let Err(rollback_error) =
                    Self::restore_activation_checked(plugin_root, &snapshot, lease_check)
            {
                bail!(
                    "Provider generation activation failed: {error:#}; restoring activation links also failed: {rollback_error:#}"
                );
            }
            return Err(error);
        }
        Ok(snapshot)
    }

    fn restore_activation(plugin_root: &Path, snapshot: &ProviderActivationSnapshot) -> Result<()> {
        Self::restore_activation_checked(plugin_root, snapshot, &installation::LeaseCheck::none())
    }

    fn restore_activation_checked(
        plugin_root: &Path,
        snapshot: &ProviderActivationSnapshot,
        lease_check: &installation::LeaseCheck,
    ) -> Result<()> {
        restore_generation_link_checked(
            &plugin_root.join("active"),
            snapshot.active.as_deref(),
            lease_check,
        )?;
        restore_generation_link_checked(
            &plugin_root.join("rollback"),
            snapshot.rollback.as_deref(),
            lease_check,
        )
    }

    fn pin_publisher(&self, publisher: &str, public_key: &str) -> Result<()> {
        check_publisher_name(publisher)?;
        let trust = self.root.join("trust");
        fs::create_dir_all(&trust)?;
        fs::set_permissions(&trust, fs::Permissions::from_mode(0o700))?;
        pin_key(&trust.join(format!("{publisher}.pub")), public_key)
    }

    fn latest_auth_envelope(&self, provider_id: &str) -> Result<Option<SealedProviderAuth>> {
        let path = self
            .auth_provider_root(provider_id)
            .join("replica-current.json");
        if !path.is_file() {
            return Ok(None);
        }
        let envelope: SealedProviderAuth = serde_json::from_slice(&fs::read(&path)?)
            .context("decoding current Provider auth replica")?;
        ensure!(
            envelope.account_id == self.account_id && envelope.provider_id == provider_id,
            "Provider replica account mismatch"
        );
        ensure!(
            (envelope.envelope_schema == 1 && envelope.account_id.is_default())
                || envelope.envelope_schema == 2,
            "unsupported auth envelope schema"
        );
        Ok(Some(envelope))
    }

    fn plugin_root(&self, provider_id: &str) -> PathBuf {
        self.root.join(provider_id)
    }

    fn auth_provider_root(&self, provider_id: &str) -> PathBuf {
        self.auth_root.join("providers").join(provider_id)
    }

    #[must_use]
    pub fn auth_watch_root(&self) -> PathBuf {
        self.auth_root.join("providers")
    }

    /// Compare each writable Machine projection with its signed Service
    /// replica. Only a complete, contract-valid changed bundle is returned;
    /// missing or partially written credentials remain a failed
    /// materialization and are never promoted to Service authority.
    ///
    /// Blocking: call from a blocking thread. Applying a Service generation
    /// replaces `replica-current.json` before it rewrites the shared runtime
    /// credential, so an unserialized scan can pair the new baseline with the
    /// previous bytes and resubmit the superseded token. Each such stale
    /// candidate wins CAS and is redistributed the same way, ping-ponging two
    /// tokens forever; holding the lifecycle lock observes only whole applies.
    /// Collect credential refresh observations asynchronously by acquiring the
    /// owned lifecycle lock before entering the blocking pool, avoiding any
    /// `blocking_lock()` deadlock across Tokio blocking workers.
    pub async fn auth_refresh_observations_async(&self) -> Result<ProviderAuthRefreshObservations> {
        let lifecycle = self.lock_lifecycle_owned().await;
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            let _lifecycle = lifecycle;
            store.auth_refresh_observations_locked()
        })
        .await
        .context("Provider auth refresh observation task failed")
    }

    pub(super) fn auth_refresh_observations_locked(&self) -> ProviderAuthRefreshObservations {
        let mut observations = ProviderAuthRefreshObservations::default();
        let scopes = self.existing_auth_scopes().unwrap_or_else(|error| {
            tracing::warn!(%error, "cannot enumerate account credential scopes");
            vec![self.clone()]
        });
        for scope in scopes {
            if let Err(error) = scope.observe_custody(&mut observations) {
                tracing::warn!(%error, "cannot observe account custody");
            }
            scope.collect_auth_refresh_observations(&mut observations);
        }
        observations.candidates.sort_by(|left, right| {
            left.account_id
                .cmp(&right.account_id)
                .then(left.provider_id.cmp(&right.provider_id))
                .then(left.expected_generation.cmp(&right.expected_generation))
                .then(left.bundle.values.cmp(&right.bundle.values))
        });
        observations
    }

    #[cfg(test)]
    pub fn auth_refresh_observations(&self) -> ProviderAuthRefreshObservations {
        let _lifecycle = self.lifecycle.blocking_lock();
        self.auth_refresh_observations_locked()
    }

    /// Enumerate only Cowboy-owned account roots; never discover identities by
    /// walking native homes or following symlinks. Scoped callers stay scoped.
    ///
    /// # Errors
    /// If the real accounts directory cannot be enumerated: an unreadable
    /// directory is never mistaken for an empty one.
    fn existing_auth_scopes(&self) -> Result<Vec<Self>> {
        let mut scopes = vec![self.clone()];
        if !self.account_id.is_default() {
            return Ok(scopes);
        }
        let accounts = self.auth_base.join("accounts");
        match fs::symlink_metadata(&accounts) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Ok(scopes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(scopes),
            Err(error) => return Err(error).context("inspecting the accounts directory"),
        }
        for entry in fs::read_dir(accounts).context("enumerating accounts")? {
            let entry = entry.context("enumerating accounts")?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let Ok(account_id) = crate::provider_account::ProviderAccountId::try_from(
                entry.file_name().to_string_lossy().into_owned(),
            ) else {
                continue;
            };
            if account_id.is_default() {
                continue;
            }
            if !["providers", "backends"].iter().any(|name| {
                fs::symlink_metadata(entry.path().join(name))
                    .is_ok_and(|metadata| metadata.is_dir())
            }) {
                continue;
            }
            let mut scope = self.clone();
            scope.account_id = account_id;
            scope.auth_root = entry.path();
            scopes.push(scope);
        }
        Ok(scopes)
    }

    fn collect_auth_refresh_observations(
        &self,
        observations: &mut ProviderAuthRefreshObservations,
    ) {
        let Ok(roots) = self.credential_roots() else {
            return;
        };
        for root in roots {
            // Explicit replicas have no R2 CAS writer. Never submit a refresh
            // under the unqualified runtime name.
            if root.backend.is_some() {
                continue;
            }
            let provider_id = root.provider;
            let mut failed = BTreeSet::new();
            // A program that still ran can write its credential again after
            // the receipt, and nobody hears of a named account any more.
            if !self.account_id.is_default()
                && let Err(error) = self.finish_wipe(&provider_id)
            {
                tracing::warn!(provider = %provider_id, %error, "wiped credential is back");
            }
            // An interrupted wipe is reported every scan until it is
            // complete, so the Controller sends it again.
            if self
                .latest_auth_envelope(&provider_id)
                .ok()
                .flatten()
                .is_some_and(|envelope| envelope.action == ProviderAuthAction::Wipe)
                && !self.wipe_complete(&provider_id)
            {
                failed.insert(provider_id.clone());
            }
            match self.auth_refresh_candidates_for_provider(&provider_id, &mut failed) {
                Ok(mut candidates) => observations.candidates.append(&mut candidates),
                Err(error) => {
                    failed.insert(provider_id.clone());
                    tracing::warn!(
                        provider = %provider_id,
                        %error,
                        "Provider runtime credential projection cannot be reconciled"
                    );
                }
            }
            observations.failed_provider_ids.extend(
                failed
                    .into_iter()
                    .map(|provider| (self.account_id.clone(), provider)),
            );
        }
    }

    fn auth_refresh_candidates_for_provider(
        &self,
        provider_id: &str,
        failed: &mut BTreeSet<String>,
    ) -> Result<Vec<ProviderAuthRefreshCandidate>> {
        if let Err(reason) =
            crate::provider_account::portable_credentials_allowed(&self.account_id, provider_id)
        {
            if self
                .latest_auth_envelope(provider_id)?
                .as_ref()
                .is_some_and(Self::retired_replica)
            {
                tracing::warn!(
                    provider_id,
                    reason,
                    "skipping refresh of retired portable replica"
                );
            }
            return Ok(Vec::new());
        }
        let Some((package, generation_digest)) = self.active_auth_package(provider_id)? else {
            return Ok(Vec::new());
        };
        let auth = &package.manifest.authentication;
        if auth.refresh != RefreshOwnership::CompareAndSwap {
            return Ok(Vec::new());
        }
        self.floor_network(&package)?;
        let Some(envelope) = self.latest_auth_envelope(provider_id)? else {
            return Ok(Vec::new());
        };
        if envelope.action != ProviderAuthAction::Apply {
            return Ok(Vec::new());
        }
        ensure!(
            envelope.auth_contract_fingerprint == portable_contract::fingerprint(&package)?,
            "Provider auth replica contract does not match the active package"
        );
        let baseline: PortableCredentialBundle =
            serde_json::from_slice(&self.encryption.open(&envelope)?)
                .context("decoding signed Provider credential replica")?;
        verify_replica(&package, &envelope, &baseline)?;
        let (bundles, incomplete) = self.projected_refresh_bundles(&package, &baseline)?;
        if incomplete {
            failed.insert(provider_id.to_owned());
        }
        Ok(bundles
            .into_iter()
            .map(|bundle| ProviderAuthRefreshCandidate {
                provider_id: provider_id.to_owned(),
                account_id: self.account_id.clone(),
                expected_generation: envelope.auth_generation,
                provider_version: package.manifest.version.clone(),
                generation_digest: generation_digest.clone(),
                auth_contract_fingerprint: package
                    .manifest
                    .compatibility
                    .auth_contract_fingerprint
                    .clone(),
                bundle,
            })
            .collect())
    }

    fn projected_refresh_bundles(
        &self,
        package: &ProviderPackage,
        baseline: &PortableCredentialBundle,
    ) -> Result<(Vec<PortableCredentialBundle>, bool)> {
        let auth = &package.manifest.authentication;
        let mut incomplete = false;
        let mut seen = BTreeSet::new();
        let mut candidates = Vec::new();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let bypassed = self
            .latest_auth_envelope(&package.manifest.id)
            .ok()
            .flatten()
            .is_some_and(|env| {
                self.antigravity_renewal_bypassed(&package.manifest.id, env.auth_generation)
            });
        for generation in self.writable_auth_projection_generations(package)? {
            let metadata = read_materialization_metadata(&generation)?;
            ensure!(
                metadata.auth_contract_fingerprint == portable_contract::fingerprint(package)?,
                "Provider runtime projection uses a different auth contract"
            );
            let projected = match projected_credential_bundle(
                auth,
                &generation,
                &baseline.method_id,
            ) {
                Ok(projected) => projected,
                Err(error) => {
                    incomplete = true;
                    tracing::warn!(provider = %package.manifest.id, %error, "incomplete runtime projection excluded from refresh");
                    continue;
                }
            };
            if auth_refresh::nothing_to_promote(baseline, &projected, now_ms, bypassed) {
                continue;
            }
            let identity = serde_json::to_vec(&projected)?;
            if !seen.insert(identity) {
                continue;
            }
            candidates.push(projected);
        }
        Ok((candidates, incomplete))
    }

    fn auth_candidate_root(&self, provider_id: &str) -> PathBuf {
        self.auth_provider_root(provider_id).join("candidates")
    }
}

fn projected_credential_bundle(
    auth: &cowboy_provider_sdk::AuthenticationContract,
    generation: &Path,
    method_id: &str,
) -> Result<PortableCredentialBundle> {
    let home = generation.join("home");
    ensure!(home.is_dir(), "Provider auth projection home is missing");
    let method = auth
        .methods
        .iter()
        .find(|method| method.id == method_id)
        .context("Provider auth replica references an unknown method")?;
    let mut values = BTreeMap::new();
    let mut total = 0_usize;
    for credential in &auth.credential_files {
        let path = home.join(&credential.relative_path);
        ensure_within(&home, &path)?;
        match fs::read(&path) {
            Ok(bytes) => {
                ensure!(
                    bytes.len() <= MAX_CREDENTIAL_VALUE_BYTES,
                    "credential value is too large"
                );
                total = total.saturating_add(bytes.len());
                ensure!(
                    total <= MAX_CREDENTIAL_BUNDLE_BYTES,
                    "credential bundle is too large"
                );
                values.insert(
                    credential.bundle_key.clone(),
                    base64::engine::general_purpose::STANDARD.encode(bytes),
                );
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && !method.required_bundle_keys.contains(&credential.bundle_key) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                bail!("Provider auth projection is missing a method-required credential")
            }
            Err(error) => {
                return Err(error).with_context(|| format!("reading {}", path.display()));
            }
        }
    }
    let environment_path = generation.join("environment.json");
    let environment: BTreeMap<String, String> =
        serde_json::from_slice(&fs::read(&environment_path).with_context(|| {
            format!(
                "reading Provider auth environment {}",
                environment_path.display()
            )
        })?)?;
    for (name, bundle_key) in &auth.environment_projection {
        let Some(value) = environment.get(name) else {
            ensure!(
                !method.required_bundle_keys.contains(bundle_key),
                "Provider auth projection is missing a method-required environment value"
            );
            continue;
        };
        ensure!(
            value.len() <= MAX_CREDENTIAL_VALUE_BYTES,
            "credential value is too large"
        );
        total = total.saturating_add(value.len());
        ensure!(
            total <= MAX_CREDENTIAL_BUNDLE_BYTES,
            "credential bundle is too large"
        );
        values.insert(
            bundle_key.clone(),
            base64::engine::general_purpose::STANDARD.encode(value.as_bytes()),
        );
    }
    let bundle = PortableCredentialBundle {
        portable_schema: auth.portable_schema.clone(),
        method_id: method_id.to_owned(),
        values,
    };
    validate_portable_bundle(auth, &bundle)?;
    Ok(bundle)
}

fn materialization_contains_bundle(
    auth: &cowboy_provider_sdk::AuthenticationContract,
    generation: &Path,
    bundle: &PortableCredentialBundle,
) -> bool {
    projected_credential_bundle(auth, generation, &bundle.method_id)
        .is_ok_and(|projected| projected == *bundle)
}

fn credential_relative_paths(auth: &cowboy_provider_sdk::AuthenticationContract) -> Vec<PathBuf> {
    auth.credential_files
        .iter()
        .map(|credential| PathBuf::from(&credential.relative_path))
        .collect()
}

fn credential_path_relation(credentials: &[PathBuf], relative: &Path) -> (bool, bool) {
    let exact = credentials.iter().any(|credential| credential == relative);
    let ancestor = credentials
        .iter()
        .any(|credential| credential.starts_with(relative));
    (exact, ancestor)
}

fn migrate_legacy_runtime_state(
    auth: &cowboy_provider_sdk::AuthenticationContract,
    legacy_home: &Path,
    runtime_home: &Path,
) -> Result<usize> {
    if !legacy_home.is_dir() {
        return Ok(0);
    }
    fs::create_dir_all(runtime_home)?;
    let credentials = credential_relative_paths(auth);
    migrate_legacy_runtime_directory(legacy_home, runtime_home, Path::new(""), &credentials)
}

fn migrate_legacy_runtime_directory(
    legacy_home: &Path,
    runtime_home: &Path,
    relative: &Path,
    credentials: &[PathBuf],
) -> Result<usize> {
    let legacy_directory = legacy_home.join(relative);
    let runtime_directory = runtime_home.join(relative);
    fs::create_dir_all(&runtime_directory)?;
    let entries = fs::read_dir(&legacy_directory)?.collect::<std::result::Result<Vec<_>, _>>()?;
    let mut migrated = 0_usize;
    for entry in entries {
        let child = relative.join(entry.file_name());
        let (exact, ancestor) = credential_path_relation(credentials, &child);
        if exact {
            continue;
        }
        let legacy = legacy_home.join(&child);
        let runtime = runtime_home.join(&child);
        let file_type = entry.file_type()?;
        if ancestor {
            ensure!(
                file_type.is_dir(),
                "Provider credential ancestor is not a directory: {}",
                legacy.display()
            );
            migrated = migrated.saturating_add(migrate_legacy_runtime_directory(
                legacy_home,
                runtime_home,
                &child,
                credentials,
            )?);
            continue;
        }
        if legacy_state_alias_matches(&legacy, &runtime) {
            continue;
        }
        if file_type.is_dir() && runtime.is_dir() {
            migrated = migrated.saturating_add(migrate_legacy_runtime_directory(
                legacy_home,
                runtime_home,
                &child,
                credentials,
            )?);
            continue;
        }
        if runtime.symlink_metadata().is_ok() {
            // Both sides may already contain Provider-owned state from workers
            // that straddled the protocol-five/runtime-home rollout. Never
            // overwrite either copy: merge directories recursively and keep
            // conflicting leaves at their original paths.
            continue;
        }
        if let Some(parent) = runtime.parent() {
            fs::create_dir_all(parent)?;
        }
        if file_type.is_symlink() {
            let target = fs::read_link(&legacy)?;
            let target = if target.is_absolute() {
                target
            } else {
                legacy
                    .parent()
                    .context("legacy Provider symlink has no parent")?
                    .join(target)
            };
            symlink(target, &runtime)?;
            fs::remove_file(&legacy)?;
        } else {
            fs::rename(&legacy, &runtime).with_context(|| {
                format!(
                    "moving legacy Provider state {} to {}",
                    legacy.display(),
                    runtime.display()
                )
            })?;
        }
        symlink(&runtime, &legacy).with_context(|| {
            format!(
                "linking legacy Provider state {} to {}",
                legacy.display(),
                runtime.display()
            )
        })?;
        migrated = migrated.saturating_add(1);
    }
    Ok(migrated)
}

fn legacy_state_alias_matches(legacy: &Path, runtime: &Path) -> bool {
    let Ok(target) = fs::read_link(legacy) else {
        return false;
    };
    let target = if target.is_absolute() {
        target
    } else {
        legacy
            .parent()
            .unwrap_or_else(|| Path::new("/"))
            .join(target)
    };
    match (fs::canonicalize(target), fs::canonicalize(runtime)) {
        (Ok(target), Ok(runtime)) => target == runtime,
        _ => false,
    }
}

fn restore_projected_bundle(
    auth: &cowboy_provider_sdk::AuthenticationContract,
    generation: &Path,
    bundle: &PortableCredentialBundle,
) -> Result<()> {
    validate_portable_bundle(auth, bundle)?;
    let home = generation.join("home");
    fs::create_dir_all(&home)?;
    set_tree_root_permissions(generation)?;
    let mut total = 0_usize;
    for file in &auth.credential_files {
        let destination = home.join(&file.relative_path);
        ensure_within(&home, &destination)?;
        let Some(value) = bundle.values.get(&file.bundle_key) else {
            remove_projected_credential(&destination)?;
            continue;
        };
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(value)
            .with_context(|| format!("decoding credential value {}", file.bundle_key))?;
        ensure!(
            bytes.len() <= MAX_CREDENTIAL_VALUE_BYTES,
            "credential value too large"
        );
        total = total.saturating_add(bytes.len());
        ensure!(
            total <= MAX_CREDENTIAL_BUNDLE_BYTES,
            "credential bundle too large"
        );
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
            set_directory_chain_permissions(&home, parent)?;
        }
        if fs::read(&destination).ok().as_deref() != Some(bytes.as_slice()) {
            atomic_write(&destination, &bytes, 0o600)?;
        }
    }
    restore_projected_environment(auth, generation, bundle)
}

fn restore_projected_environment(
    auth: &cowboy_provider_sdk::AuthenticationContract,
    generation: &Path,
    bundle: &PortableCredentialBundle,
) -> Result<()> {
    validate_portable_bundle(auth, bundle)?;
    let mut environment = BTreeMap::new();
    for (name, bundle_key) in &auth.environment_projection {
        let Some(value) = bundle.values.get(bundle_key) else {
            continue;
        };
        let bytes = base64::engine::general_purpose::STANDARD.decode(value)?;
        ensure!(
            bytes.len() <= MAX_CREDENTIAL_VALUE_BYTES,
            "credential value too large"
        );
        let value = String::from_utf8(bytes).context("environment credential is not UTF-8")?;
        ensure!(!value.contains('\0'), "environment credential contains NUL");
        environment.insert(name.clone(), value);
    }
    let environment_path = generation.join("environment.json");
    let encoded_environment = serde_json::to_vec(&environment)?;
    if fs::read(&environment_path).ok().as_deref() != Some(encoded_environment.as_slice()) {
        atomic_write(&environment_path, &encoded_environment, 0o600)?;
    }
    Ok(())
}

fn remove_projected_credential(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            ensure!(
                !metadata.file_type().is_dir(),
                "Provider credential path is a directory"
            );
            fs::remove_file(path)?;
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("inspecting {}", path.display())),
    }
}

fn projected_credential_alias_matches(path: &Path, source: &Path) -> bool {
    let Ok(target) = fs::read_link(path) else {
        return false;
    };
    let target = if target.is_absolute() {
        target
    } else {
        path.parent().unwrap_or_else(|| Path::new("/")).join(target)
    };
    target == source
}

fn projection_contains_uncommitted_refresh(
    destination: &Path,
    canonical: &Path,
    sealed_value: &str,
    immutable: &Path,
) -> Result<bool> {
    let metadata = match fs::symlink_metadata(destination) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(error).with_context(|| format!("inspecting {}", destination.display()));
        }
    };
    if metadata.file_type().is_symlink() {
        return Ok(false);
    }
    ensure!(
        metadata.file_type().is_file(),
        "Provider credential path is not a file"
    );
    let projected = fs::read(destination)?;
    if fs::read(canonical).is_ok_and(|value| value == projected) {
        return Ok(false);
    }
    let sealed = base64::engine::general_purpose::STANDARD
        .decode(sealed_value)
        .context("decoding sealed Provider credential")?;
    Ok(!(projected == sealed || fs::read(immutable).is_ok_and(|value| value == projected)))
}

fn repair_missing_projected_bundle(
    auth: &cowboy_provider_sdk::AuthenticationContract,
    generation: &Path,
    bundle: &PortableCredentialBundle,
) -> Result<()> {
    let home = generation.join("home");
    fs::create_dir_all(&home)?;
    set_tree_root_permissions(generation)?;
    let mut total = 0_usize;
    for file in &auth.credential_files {
        let Some(value) = bundle.values.get(&file.bundle_key) else {
            continue;
        };
        let destination = home.join(&file.relative_path);
        ensure_within(&home, &destination)?;
        if destination.is_file() {
            continue;
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(value)
            .with_context(|| format!("decoding credential value {}", file.bundle_key))?;
        ensure!(
            bytes.len() <= MAX_CREDENTIAL_VALUE_BYTES,
            "credential value too large"
        );
        total = total.saturating_add(bytes.len());
        ensure!(
            total <= MAX_CREDENTIAL_BUNDLE_BYTES,
            "credential bundle too large"
        );
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
            set_directory_chain_permissions(&home, parent)?;
        }
        atomic_write(&destination, &bytes, 0o600)?;
    }
    let environment_path = generation.join("environment.json");
    // A truncated environment file is equivalent to a missing projection.
    // Rebuild declared values from the sealed Service bundle instead of
    // leaving the Provider permanently failed after an interrupted write.
    let (mut environment, mut environment_changed): (BTreeMap<String, String>, bool) =
        match fs::read(&environment_path)
            .ok()
            .and_then(|encoded| serde_json::from_slice(&encoded).ok())
        {
            Some(environment) => (environment, false),
            None => (BTreeMap::new(), true),
        };
    for (name, bundle_key) in &auth.environment_projection {
        if environment.contains_key(name) {
            continue;
        }
        let Some(value) = bundle.values.get(bundle_key) else {
            continue;
        };
        let bytes = base64::engine::general_purpose::STANDARD.decode(value)?;
        ensure!(
            bytes.len() <= MAX_CREDENTIAL_VALUE_BYTES,
            "credential value too large"
        );
        let value = String::from_utf8(bytes).context("environment credential is not UTF-8")?;
        ensure!(!value.contains('\0'), "environment credential contains NUL");
        environment.insert(name.clone(), value);
        environment_changed = true;
    }
    if environment_changed {
        atomic_write(&environment_path, &serde_json::to_vec(&environment)?, 0o600)?;
    }
    Ok(())
}

fn read_materialization_metadata(generation: &Path) -> Result<MaterializationMetadata> {
    serde_json::from_slice(
        &fs::read(generation.join("metadata.json"))
            .context("reading Provider credential projection metadata")?,
    )
    .context("decoding Provider credential projection metadata")
}

fn validate_materialization_metadata(
    generation: &Path,
    package: &ProviderPackage,
    auth_generation: u64,
) -> Result<()> {
    let metadata = read_materialization_metadata(generation)?;
    ensure!(
        metadata.auth_generation == auth_generation
            && metadata.auth_contract_fingerprint == portable_contract::fingerprint(package)?,
        "Provider runtime projection has conflicting identity"
    );
    Ok(())
}

fn matching_plugin_runtime_artifacts<'a>(
    artifacts: &'a [PluginRuntimeArtifacts],
    platform: &Platform,
    architecture: &str,
) -> Result<&'a PluginRuntimeArtifacts> {
    let os = match platform {
        Platform::Linux => OperatingSystem::Linux,
        Platform::Macos => OperatingSystem::Macos,
    };
    let architecture = match architecture {
        "x86_64" => Architecture::X86_64,
        "aarch64" => Architecture::Aarch64,
        other => bail!("unsupported Machine architecture {other:?}"),
    };
    artifacts
        .iter()
        .find(|target| target.os == os && target.architecture == architecture)
        .context("Plugin release has no runtime artifacts for this Machine platform")
}

fn provider_staging_projection(artifacts: &PluginRuntimeArtifacts) -> PlatformRuntimeArtifacts {
    PlatformRuntimeArtifacts {
        os: artifacts.os.clone(),
        architecture: artifacts.architecture.clone(),
        components: artifacts
            .components
            .iter()
            .map(|component| ReleasedPrivateComponent {
                kind: match component.kind {
                    PluginComponentKind::AgentCli => PrivateComponentKind::ProviderCli,
                    PluginComponentKind::AgentGateway => PrivateComponentKind::ProviderGateway,
                    PluginComponentKind::AcpRuntime => PrivateComponentKind::AcpRuntime,
                    // Non-agent runtimes reuse the Provider staging layout; the
                    // Machine's own launch plans, not this label, decide what runs.
                    PluginComponentKind::AgentAdapter
                    | PluginComponentKind::CodeIntelligenceAdapter
                    | PluginComponentKind::CodeIntelligenceServer
                    | PluginComponentKind::McpServer
                    | PluginComponentKind::MachineBrowserRuntime => {
                        PrivateComponentKind::ProviderAdapter
                    }
                },
                slot: component.slot.clone(),
                dependency: component.dependency.clone(),
                version: component.version.clone(),
                command: component.command.clone(),
                artifact_url: component.artifact_url.clone(),
                artifact_digest: component.artifact_digest.clone(),
                artifact_format: match component.artifact_format {
                    PluginArtifactFormat::Raw => ProviderArtifactFormat::Raw,
                    PluginArtifactFormat::TarGz => ProviderArtifactFormat::TarGz,
                },
                entrypoint: component.entrypoint.clone(),
                probe: cowboy_provider_sdk::ProviderArtifactProbe {
                    args: component.probe.args.clone(),
                    timeout_ms: component.probe.timeout_ms,
                },
            })
            .collect(),
    }
}

fn validate_auth_candidate_id(request_id: &str) -> Result<()> {
    ensure!(
        !request_id.is_empty()
            && request_id.len() <= 160
            && request_id
                .bytes()
                .all(|byte| { byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_') }),
        "invalid authentication candidate id"
    );
    Ok(())
}

fn validate_plugin_id(provider_id: &str) -> Result<()> {
    ensure!(
        !provider_id.is_empty()
            && provider_id.len() <= 128
            && provider_id != "."
            && provider_id != ".."
            && provider_id.bytes().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'-' | b'_' | b'.')
            }),
        "invalid Provider id"
    );
    Ok(())
}

/// A worker roll an applied generation still owes (its generation).
const PENDING_ROLL: &str = "pending-roll";

/// The credential projections of one Provider a wipe removes.
const WIPED_PROJECTIONS: [&str; 3] = ["materialized", "runtime", native_usage::PRIVATE_HOMES];

fn validate_auth_replica_transition(
    previous: Option<&SealedProviderAuth>,
    incoming: &SealedProviderAuth,
) -> Result<()> {
    let Some(previous) = previous else {
        return Ok(());
    };
    ensure!(
        incoming.account_id == previous.account_id && incoming.provider_id == previous.provider_id,
        "Provider replica identity changed"
    );
    ensure!(
        incoming.auth_generation >= previous.auth_generation,
        "stale Service auth generation"
    );
    if incoming.auth_generation == previous.auth_generation {
        ensure!(
            incoming.provider_id == previous.provider_id
                && incoming.auth_contract_fingerprint == previous.auth_contract_fingerprint
                && incoming.projection_schema == previous.projection_schema
                && incoming.action == previous.action,
            "conflicting Service auth envelope for the current generation"
        );
    }
    Ok(())
}

/// Flush each directory's entries (renames, unlinks) to stable storage; an
/// absent directory has nothing to flush.
fn sync_directories(directories: &[&Path]) -> Result<()> {
    for directory in directories {
        match fs::File::open(directory) {
            Ok(handle) => handle
                .sync_all()
                .with_context(|| format!("syncing {}", directory.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("opening {}", directory.display()));
            }
        }
    }
    Ok(())
}

fn prune_auth_replicas(root: &Path, current_generation: u64) -> Result<()> {
    let current_name = format!("{current_generation}.sealed.json");
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if !entry.file_type()?.is_file()
            || path.file_name().and_then(|value| value.to_str()) == Some(current_name.as_str())
        {
            continue;
        }
        fs::remove_file(&path)
            .with_context(|| format!("removing retired auth replica {}", path.display()))?;
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct PluginInventoryReceipt {
    pub provider_id: String,
    pub auth_generation: u64,
    pub auth_generation_advanced: bool,
    /// Whether applying the generation changed what this Machine's Provider
    /// processes read. False for a refresh this Machine produced itself.
    pub runtime_changed: bool,
    pub replica_state: ProviderReplicaState,
    pub materialization_state: ProviderMaterializationState,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct MaterializationMetadata {
    auth_generation: u64,
    auth_contract_fingerprint: String,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct InstalledRuntimeMetadata {
    schema_version: u16,
    commands: BTreeMap<String, InstalledRuntimeCommand>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct InstalledRuntimeCommand {
    executable: String,
    artifact: String,
    artifact_digest: String,
}

pub fn provider_auth_aad(envelope: &SealedProviderAuth) -> Vec<u8> {
    envelope.authentication_aad()
}

pub fn derive_seal_key(shared: &[u8; 32]) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(AUTH_SEAL_DOMAIN);
    digest.update(shared);
    digest.finalize().into()
}

fn write_provider_generation_files(
    content: &Path,
    package: &ProviderPackage,
    plugin_package: &PluginPackage,
    desired: &DesiredPlugin,
    host_bundle: Option<&PluginHostBundle>,
    host_bundle_bytes: Option<&[u8]>,
) -> Result<()> {
    atomic_write(
        &content.join("package.cowboy-provider"),
        &package.canonical_bytes()?,
        0o600,
    )?;
    atomic_write(
        &content.join("package.cowboy-plugin"),
        &plugin_package.canonical_bytes()?,
        0o600,
    )?;
    atomic_write(
        &content.join("plugin-release.json"),
        &serde_json::to_vec(&desired.release)?,
        0o600,
    )?;
    atomic_write(
        &content.join("publisher.pub"),
        desired.publisher_public_key.as_bytes(),
        0o600,
    )?;
    stage_plugin_host_bundle(content, host_bundle, host_bundle_bytes)?;
    Ok(())
}

/// Entries changed less than this long ago are not remembered as proven:
/// file timestamps come from a coarse clock, so a write in the same tick as
/// the proof could otherwise leave an identical stamp.
const RUNTIME_STAMP_SETTLE: Duration = Duration::from_secs(2);

/// Identity of one runtime directory entry, read without following links.
///
/// Rewriting, truncating, replacing, renaming, chmod-ing, adding or removing
/// any entry changes the inode, size, mode, mtime or ctime here. The kernel
/// sets ctime on every such change and unprivileged callers cannot set it
/// back, so an identical stamp proves the bytes are the ones that passed the
/// full comparison. Defeating it requires root, which already owns the host.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RuntimeStamp {
    path: PathBuf,
    device: u64,
    inode: u64,
    mode: u32,
    size: u64,
    modified: (i64, i64),
    status_changed: (i64, i64),
    changed: SystemTime,
}

fn runtime_stamp(root: &Path) -> Result<Vec<RuntimeStamp>> {
    use std::os::unix::fs::MetadataExt as _;
    let mut stamps = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let metadata = fs::symlink_metadata(&path)?;
        let at = |seconds: i64, nanos: i64| {
            let offset = Duration::new(
                seconds.unsigned_abs(),
                u32::try_from(nanos).unwrap_or_default(),
            );
            if seconds >= 0 {
                SystemTime::UNIX_EPOCH + offset
            } else {
                SystemTime::UNIX_EPOCH
            }
        };
        let changed = at(metadata.mtime(), metadata.mtime_nsec())
            .max(at(metadata.ctime(), metadata.ctime_nsec()));
        if metadata.is_dir() {
            for child in fs::read_dir(&path)? {
                pending.push(child?.path());
            }
        }
        stamps.push(RuntimeStamp {
            path: path.strip_prefix(root)?.to_path_buf(),
            device: metadata.dev(),
            inode: metadata.ino(),
            mode: metadata.mode(),
            size: metadata.size(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            status_changed: (metadata.ctime(), metadata.ctime_nsec()),
            changed,
        });
    }
    stamps.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(stamps)
}

fn installed_runtime_matches(
    content: &Path,
    artifacts: &PlatformRuntimeArtifacts,
    metadata: &InstalledRuntimeMetadata,
) -> Result<bool> {
    if metadata.schema_version != 2 || metadata.commands.len() != artifacts.components.len() {
        return Ok(false);
    }
    // Components are independent; compare them concurrently.
    std::thread::scope(|scope| {
        let checks: Vec<_> = artifacts
            .components
            .iter()
            .map(|expected| {
                scope.spawn(move || installed_component_matches(content, expected, metadata))
            })
            .collect();
        let mut all = true;
        for check in checks {
            all &= check
                .join()
                .map_err(|_| anyhow::anyhow!("runtime comparison thread panicked"))??;
        }
        Ok(all)
    })
}

fn installed_component_matches(
    content: &Path,
    expected: &ReleasedPrivateComponent,
    metadata: &InstalledRuntimeMetadata,
) -> Result<bool> {
    let Some(installed) = metadata.commands.get(&expected.command) else {
        return Ok(false);
    };
    if installed.artifact_digest != expected.artifact_digest.to_ascii_lowercase() {
        return Ok(false);
    }
    let executable = content.join(&installed.executable);
    let artifact = content.join(&installed.artifact);
    let component_root =
        content
            .join("runtime")
            .join(format!("{}-{}", expected.kind.as_str(), expected.slot));
    let (expected_executable, expected_artifact) = match expected.artifact_format {
        ProviderArtifactFormat::Raw => (component_root.join("bin"), component_root.join("bin")),
        ProviderArtifactFormat::TarGz => (
            component_root.join("content").join(
                expected
                    .entrypoint
                    .as_deref()
                    .context("runtime archive requires an entrypoint")?,
            ),
            component_root.join("artifact.tar.gz"),
        ),
    };
    if executable != expected_executable || artifact != expected_artifact {
        return Ok(false);
    }
    ensure_within(content, &executable)?;
    ensure_within(content, &artifact)?;
    if !fs::symlink_metadata(&executable).is_ok_and(|metadata| metadata.is_file())
        || !fs::symlink_metadata(&artifact).is_ok_and(|metadata| metadata.is_file())
        || digest_file(&artifact)? != expected.artifact_digest.to_ascii_lowercase()
    {
        return Ok(false);
    }
    if expected.artifact_format == ProviderArtifactFormat::TarGz
        && !archive_runtime_matches(&artifact, &component_root.join("content"))?
    {
        return Ok(false);
    }
    Ok(true)
}

fn digest_file(path: &Path) -> Result<String> {
    digest_file_with_limit(
        path,
        MAX_PROVIDER_RUNTIME_ARTIFACT_BYTES as u64,
        "stored Provider runtime artifact",
    )
}

fn digest_file_with_limit(path: &Path, limit: u64, label: &str) -> Result<String> {
    let metadata = fs::metadata(path)?;
    ensure!(metadata.len() <= limit, "{label} exceeds its size limit");
    let mut file = fs::File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(format!("sha256:{:x}", digest.finalize()))
}

fn archive_runtime_matches(archive_path: &Path, extracted: &Path) -> Result<bool> {
    archive_runtime_matches_reader(fs::File::open(archive_path)?, extracted)
}

fn archive_runtime_matches_reader(reader: impl std::io::Read, extracted: &Path) -> Result<bool> {
    let decoder = flate2::read::GzDecoder::new(reader);
    let mut archive = tar::Archive::new(decoder);
    let mut expanded_bytes = 0_u64;
    let mut entries = 0_usize;
    let mut paths = BTreeSet::new();
    let mut extracted_paths = BTreeSet::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        ensure!(
            path.components()
                .all(|component| matches!(component, std::path::Component::Normal(_))),
            "Provider runtime archive contains an unsafe path"
        );
        ensure!(
            paths.insert(path.clone()),
            "Provider runtime archive contains a duplicate path"
        );
        entries = entries.saturating_add(1);
        expanded_bytes = expanded_bytes.saturating_add(entry.header().size()?);
        ensure!(
            entries <= MAX_PROVIDER_RUNTIME_ARCHIVE_ENTRIES
                && expanded_bytes <= MAX_PROVIDER_RUNTIME_EXPANDED_BYTES,
            "Provider runtime archive exceeds extraction limits"
        );
        let kind = entry.header().entry_type();
        ensure!(
            kind.is_file() || kind.is_dir(),
            "Provider runtime archive contains an unsupported entry type"
        );
        for ancestor in path.ancestors().filter(|path| !path.as_os_str().is_empty()) {
            extracted_paths.insert(ancestor.to_path_buf());
        }
        let installed = extracted.join(&path);
        let Ok(metadata) = fs::symlink_metadata(&installed) else {
            return Ok(false);
        };
        if kind.is_file() {
            if !metadata.is_file() {
                return Ok(false);
            }
            let mut digest = Sha256::new();
            let mut buffer = vec![0_u8; 64 * 1024];
            loop {
                let read = entry.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                digest.update(&buffer[..read]);
            }
            if digest_file_with_limit(
                &installed,
                MAX_PROVIDER_RUNTIME_EXPANDED_BYTES,
                "installed runtime file",
            )? != format!("sha256:{:x}", digest.finalize())
            {
                return Ok(false);
            }
        } else if !metadata.is_dir() {
            return Ok(false);
        }
    }
    // An extra module/library is as capable of changing runtime behavior as a
    // modified entrypoint. Reject additions and links, not just changed files.
    if !fs::symlink_metadata(extracted).is_ok_and(|metadata| metadata.is_dir()) {
        return Ok(false);
    }
    let mut pending = vec![extracted.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for child in fs::read_dir(directory)? {
            let child = child?;
            let path = child.path();
            if !extracted_paths.remove(path.strip_prefix(extracted)?) {
                return Ok(false);
            }
            let kind = child.file_type()?;
            if kind.is_dir() {
                pending.push(path);
            } else if !kind.is_file() {
                return Ok(false);
            }
        }
    }
    Ok(extracted_paths.is_empty())
}

async fn download_runtime_artifact(
    client: &reqwest::Client,
    url: reqwest::Url,
    guard: &InstallGuard<'_>,
) -> Result<Vec<u8>> {
    let response = client.get(url).send().await?.error_for_status()?;
    if let Some(length) = response.content_length() {
        ensure!(
            length <= MAX_PROVIDER_RUNTIME_ARTIFACT_BYTES as u64,
            "Provider runtime artifact exceeds 1 GiB"
        );
    }
    let capacity = usize::try_from(
        response
            .content_length()
            .unwrap_or_default()
            .min(MAX_PROVIDER_RUNTIME_ARTIFACT_BYTES as u64),
    )
    .context("Provider runtime artifact capacity does not fit this platform")?;
    let mut bytes = Vec::with_capacity(capacity);
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        guard.check()?;
        let chunk = chunk.context("downloading Provider runtime artifact")?;
        let next_size = bytes
            .len()
            .checked_add(chunk.len())
            .context("Provider runtime artifact size overflow")?;
        ensure!(
            next_size <= MAX_PROVIDER_RUNTIME_ARTIFACT_BYTES,
            "Provider runtime artifact exceeds 1 GiB"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn extract_provider_tar_gz(destination: &Path, bytes: &[u8]) -> Result<()> {
    let decoder = flate2::read::GzDecoder::new(bytes);
    let mut archive = tar::Archive::new(decoder);
    archive.set_preserve_permissions(false);
    let mut expanded_bytes = 0_u64;
    let mut entries = 0_usize;
    let mut paths = BTreeSet::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        let path = entry.path()?.into_owned();
        ensure!(
            path.components()
                .all(|component| matches!(component, std::path::Component::Normal(_))),
            "Provider runtime archive contains an unsafe path"
        );
        ensure!(
            paths.insert(path),
            "Provider runtime archive contains a duplicate path"
        );
        entries = entries.saturating_add(1);
        expanded_bytes = expanded_bytes.saturating_add(entry.header().size()?);
        ensure!(
            entries <= MAX_PROVIDER_RUNTIME_ARCHIVE_ENTRIES
                && expanded_bytes <= MAX_PROVIDER_RUNTIME_EXPANDED_BYTES,
            "Provider runtime archive exceeds extraction limits"
        );
        ensure!(
            kind.is_file() || kind.is_dir(),
            "Provider runtime archive contains an unsupported entry type"
        );
        ensure!(
            entry.unpack_in(destination)?,
            "Provider runtime archive contains an unsafe path"
        );
    }
    Ok(())
}

struct StagedProbeHome(PathBuf);

impl Drop for StagedProbeHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

use runtime_probe::probe_released_component;
fn runtime_command(package_path: &Path, command: &str) -> Result<PathBuf> {
    let content = package_path
        .parent()
        .context("Provider package has no generation content directory")?;
    let metadata = read_installed_runtime(content)?;
    let installed = metadata
        .commands
        .get(command)
        .with_context(|| format!("installed Provider runtime does not export {command:?}"))?;
    let executable = content.join(&installed.executable);
    ensure_within(content, &executable)?;
    let executable = executable.canonicalize()?;
    ensure!(
        executable.starts_with(content.canonicalize()?) && executable.is_file(),
        "installed Provider command is missing or escaped its exact generation"
    );
    Ok(executable)
}

fn desired_plugin_host_bundle(
    desired: &DesiredPlugin,
    package: &PluginPackage,
) -> Result<(Option<PluginHostBundle>, Option<Vec<u8>>)> {
    let bytes = desired
        .host_bundle_base64
        .as_deref()
        .map(|encoded| {
            ensure!(
                encoded.len() <= MAX_HOST_BUNDLE_BYTES.saturating_mul(4).div_ceil(3) + 4,
                "encoded Plugin host bundle is too large"
            );
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .context("decoding Plugin host bundle")
        })
        .transpose()?;
    let bundle = PluginHostBundle::from_bytes_for_package(
        bytes.as_deref(),
        &package.manifest.id,
        &package.manifest.version,
        &desired.release.package_digest,
        desired.release.host_bundle_digest.as_deref(),
    )?;
    package.validate_host_contract(bundle.as_ref().map(|bundle| &bundle.files))?;
    Ok((bundle, bytes))
}

fn verified_plugin_host_bundle(
    package: &PluginPackage,
    release: &cowboy_plugin_sdk::PluginRelease,
    content: &Path,
) -> Result<Option<PluginHostBundle>> {
    let path = content.join("plugin-hostbundle.json");
    let bytes = match fs::symlink_metadata(&path) {
        Ok(metadata) => {
            ensure!(
                metadata.file_type().is_file() && !metadata.file_type().is_symlink(),
                "stored Plugin host bundle is not a regular file"
            );
            Some(fs::read(&path).context("reading stored Plugin host bundle")?)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).context("inspecting stored Plugin host bundle"),
    };
    let bundle = PluginHostBundle::from_bytes_for_package(
        bytes.as_deref(),
        &package.manifest.id,
        &package.manifest.version,
        &release.package_digest,
        release.host_bundle_digest.as_deref(),
    )?;
    package.validate_host_contract(bundle.as_ref().map(|bundle| &bundle.files))?;
    if let Some(bundle) = &bundle {
        ensure!(
            installed_host_files_match(&content.join("host"), bundle)?,
            "installed Plugin host files failed integrity verification"
        );
    } else {
        ensure!(
            !content.join("host").exists(),
            "unbound Plugin generation contains host files"
        );
    }
    Ok(bundle)
}

fn plugin_host_environment(context: &ProviderLaunchContext) -> Result<BTreeMap<String, String>> {
    const SAFE_AMBIENT: &[&str] = &[
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "LOGNAME",
        "NIX_SSL_CERT_FILE",
        "SHELL",
        "SSL_CERT_DIR",
        "SSL_CERT_FILE",
        "TMPDIR",
        "USER",
    ];
    let mut environment = SAFE_AMBIENT
        .iter()
        .filter_map(|name| {
            std::env::var(name)
                .ok()
                .map(|value| ((*name).to_owned(), value))
        })
        .collect::<BTreeMap<_, _>>();
    environment.extend(context.environment.clone());
    if let Some(home) = &context.home {
        let home = home.to_string_lossy().into_owned();
        environment.insert("HOME".to_owned(), home.clone());
        environment.insert("XDG_CONFIG_HOME".to_owned(), format!("{home}/.config"));
        environment.insert("XDG_DATA_HOME".to_owned(), format!("{home}/.local/share"));
        environment.insert("XDG_CACHE_HOME".to_owned(), format!("{home}/.cache"));
    }
    let commands = context
        .environment
        .get(crate::provider_behavior::COMPONENT_COMMANDS_ENV)
        .context("exact Provider component command map is missing")?;
    let commands: BTreeMap<String, String> =
        serde_json::from_str(commands).context("decoding exact Provider component commands")?;
    let mut names = BTreeSet::new();
    for (command, executable) in commands {
        let name = plugin_component_environment_name(&command)?;
        ensure!(
            names.insert(name.clone()),
            "Provider component commands have an environment-name collision"
        );
        environment.insert(name, executable);
    }
    Ok(environment)
}

fn plugin_component_environment_name(command: &str) -> Result<String> {
    ensure!(!command.is_empty(), "Provider component command is empty");
    let normalized = command
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() {
                byte.to_ascii_uppercase() as char
            } else {
                '_'
            }
        })
        .collect::<String>();
    ensure!(
        normalized.bytes().any(|byte| byte.is_ascii_alphanumeric()),
        "Provider component command has no environment-safe characters"
    );
    Ok(format!("COWBOY_PLUGIN_COMMAND_{normalized}"))
}

async fn start_usage_sidecar(
    package: &ProviderPackage,
    sidecar: &RuntimeSidecar,
    context: &ProviderLaunchContext,
    (platform, architecture): (&Platform, &str),
    admission: Option<&native_usage::HostAdmission>,
) -> Result<(tokio::process::Child, String, Option<FloorUnit>)> {
    // The admission's absolute deadline and connection bound the spawn and
    // every readiness poll; no fresh relative timer starts after spawn.
    let admitted = || admission.map_or(Ok(()), |admission| admission.remaining().map(drop));
    admitted()?;
    ensure!(
        sidecar.component.kind == PrivateComponentKind::ProviderGateway,
        "usage sidecar component is not a Provider gateway"
    );
    let payload = matching_payload(package, platform, architecture)?;
    let component = payload
        .private_components
        .iter()
        .find(|component| {
            component.kind == sidecar.component.kind && component.slot == sidecar.component.slot
        })
        .context("usage sidecar component is absent from the platform payload")?;
    let executable = runtime_command(&context.package_path, &component.command)?;
    let RuntimeSidecarTransport::LoopbackHttpV1 {
        listen_argument,
        health_path,
        timeout_ms,
    } = &sidecar.transport;
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .context("allocating usage sidecar loopback port")?;
    let address = listener.local_addr()?;
    drop(listener);
    let base_url = format!("http://{address}");
    let health_url = format!("{base_url}{health_path}");

    let mut command = tokio::process::Command::new(&executable);
    command
        .args(&sidecar.arguments)
        .arg(listen_argument)
        .arg(address.to_string())
        .current_dir(
            executable
                .parent()
                .context("usage sidecar executable has no parent")?,
        )
        .env_clear()
        .envs(usage_sidecar_environment(context, sidecar)?);
    let unit = if crate::machine_floor::required(&package.manifest.id) {
        crate::machine_floor::check(&package.manifest.id)?;
        Some(FloorUnit::helper(&package.manifest.id, &mut command)?)
    } else {
        None
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    admitted()?;
    let mut child = if let Some(lease) = crate::account_admission::current() {
        lease.spawn_collector(&mut command)?
    } else {
        command
            .spawn()
            .with_context(|| format!("spawning usage sidecar {}", executable.display()))?
    };
    let wait = Instant::now() + Duration::from_millis(*timeout_ms);
    let deadline = admission.map_or(wait, |admission| admission.deadline().min(wait));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(250))
        .build()?;
    loop {
        if let Some(status) = child.try_wait().context("polling usage sidecar")? {
            bail!("usage sidecar exited before readiness: {status}");
        }
        if client
            .get(&health_url)
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
        {
            return Ok((child, base_url, unit));
        }
        if Instant::now() >= deadline || admitted().is_err() {
            let _ = child.kill().await;
            bail!("usage sidecar readiness timed out");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn usage_sidecar_environment(
    context: &ProviderLaunchContext,
    sidecar: &RuntimeSidecar,
) -> Result<BTreeMap<String, String>> {
    const BASELINE_NAMES: &[&str] = &[
        "HOME",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "LOGNAME",
        "NIX_SSL_CERT_FILE",
        "PATH",
        "SHELL",
        "SSL_CERT_DIR",
        "SSL_CERT_FILE",
        "TMPDIR",
        "USER",
        "XDG_CACHE_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
    ];
    let baseline = plugin_host_environment(context)?;
    let mut environment = BASELINE_NAMES
        .iter()
        .filter_map(|name| {
            baseline
                .get(*name)
                .map(|value| ((*name).to_owned(), value.clone()))
        })
        .collect::<BTreeMap<_, _>>();
    environment.extend(sidecar.environment.clone());
    for name in &sidecar.auth_environment {
        environment.insert(
            name.clone(),
            context
                .environment
                .get(name)
                .with_context(|| format!("usage sidecar auth projection {name:?} is missing"))?
                .clone(),
        );
    }
    Ok(environment)
}

fn stage_plugin_host_bundle(
    content: &Path,
    bundle: Option<&PluginHostBundle>,
    bytes: Option<&[u8]>,
) -> Result<()> {
    let host_root = content.join("host");
    let bundle_path = content.join("plugin-hostbundle.json");
    let Some(bundle) = bundle else {
        ensure!(
            bytes.is_none() && !host_root.exists() && !bundle_path.exists(),
            "unbound Plugin generation contains host files"
        );
        return Ok(());
    };
    let bytes = bytes.context("validated Plugin host bundle bytes are missing")?;
    if host_root.exists() {
        ensure!(
            installed_host_files_match(&host_root, bundle)?,
            "retained Plugin host files failed integrity verification"
        );
    } else {
        let temporary = content.join(format!(
            ".host-staging-{}-{}",
            std::process::id(),
            ATOMIC_WRITE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let stage = (|| -> Result<()> {
            fs::create_dir(&temporary)?;
            fs::set_permissions(&temporary, fs::Permissions::from_mode(0o700))?;
            for (relative, source) in &bundle.files {
                let destination = temporary.join(relative);
                ensure_within(&temporary, &destination)?;
                if let Some(parent) = destination.parent() {
                    fs::create_dir_all(parent)?;
                    set_directory_chain_permissions(&temporary, parent)?;
                }
                atomic_write(&destination, source.as_bytes(), 0o600)?;
            }
            fs::rename(&temporary, &host_root)?;
            Ok(())
        })();
        if stage.is_err() {
            let _ = fs::remove_dir_all(&temporary);
        }
        stage.context("staging exact Plugin host files")?;
    }
    atomic_write(&bundle_path, bytes, 0o600)?;
    Ok(())
}

fn installed_host_files_match(root: &Path, bundle: &PluginHostBundle) -> Result<bool> {
    let mut installed = BTreeMap::new();
    collect_installed_host_files(root, root, &mut installed)?;
    Ok(installed == bundle.files)
}

fn collect_installed_host_files(
    root: &Path,
    directory: &Path,
    files: &mut BTreeMap<String, String>,
) -> Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let metadata = entry.file_type()?;
        ensure!(
            !metadata.is_symlink(),
            "Plugin host tree contains a symlink"
        );
        if metadata.is_dir() {
            collect_installed_host_files(root, &entry.path(), files)?;
            continue;
        }
        ensure!(
            metadata.is_file(),
            "Plugin host tree contains a special file"
        );
        let relative = entry
            .path()
            .strip_prefix(root)
            .context("Plugin host file escaped its generation")?
            .to_string_lossy()
            .replace('\\', "/");
        let source = fs::read_to_string(entry.path())?;
        files.insert(relative, source);
    }
    Ok(())
}

fn read_installed_runtime(content: &Path) -> Result<InstalledRuntimeMetadata> {
    let runtime_dir = content.join("runtime");
    ensure!(
        runtime_dir
            .symlink_metadata()
            .with_context(|| format!("inspecting {}", runtime_dir.display()))?
            .is_dir(),
        "installed Provider runtime directory must not be a symlink"
    );
    let metadata_path = runtime_dir.join("metadata.json");
    ensure!(
        metadata_path
            .symlink_metadata()
            .with_context(|| format!("inspecting {}", metadata_path.display()))?
            .is_file(),
        "installed Provider runtime metadata must be a regular file"
    );
    let metadata: InstalledRuntimeMetadata = serde_json::from_slice(
        &fs::read(&metadata_path)
            .with_context(|| format!("reading {}", metadata_path.display()))?,
    )?;
    ensure!(
        metadata.schema_version == 2,
        "unsupported installed Provider runtime metadata"
    );
    Ok(metadata)
}

fn digest_generation_name(digest: &str) -> Result<String> {
    let value = digest
        .strip_prefix("sha256:")
        .context("Provider digest must use sha256")?;
    ensure!(
        value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "Provider digest is malformed"
    );
    Ok(value.to_ascii_lowercase())
}

/// The name becomes a file name, and a Machine may meet a publisher before it
/// has the key of ours. The Service applies the same rule earlier.
fn check_publisher_name(name: &str) -> Result<()> {
    const OURS: &str = "cowboy-first-party";
    let bytes = name.as_bytes();
    let ends = |byte: Option<&u8>| byte.is_some_and(u8::is_ascii_alphanumeric);
    ensure!(
        name.len() <= 64
            && ends(bytes.first())
            && ends(bytes.last())
            && bytes
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || b" .-_".contains(byte))
            && !bytes
                .windows(2)
                .any(|two| two.iter().all(|byte| b" .".contains(byte))),
        "invalid plugin publisher name"
    );
    let folded = |name: &str| {
        name.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect::<String>()
    };
    ensure!(
        name == OURS || folded(name) != folded(OURS),
        "plugin publisher name imitates {OURS}"
    );
    Ok(())
}

fn pin_key(path: &Path, value: &str) -> Result<()> {
    let normalized = crate::machine_auth::validate_public_key(value)?;
    if path.exists() {
        let current = crate::machine_auth::validate_public_key(&fs::read_to_string(path)?)?;
        ensure!(
            current == normalized,
            "trusted signing key rotation requires re-enrollment"
        );
        return Ok(());
    }
    atomic_write(path, normalized.as_bytes(), 0o600)
}

fn atomic_write(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let parent = path.parent().context("atomic write path has no parent")?;
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(
        ".{}.{}.{}.partial",
        path.file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("value"),
        std::process::id(),
        ATOMIC_WRITE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temporary)
        .with_context(|| format!("creating {}", temporary.display()))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    // Close the writable descriptor before the executable becomes reachable at
    // its final path. Linux rejects execve while any process still has the
    // inode open for writing (ETXTBSY); keeping the descriptor across rename
    // made a fast staged-component probe race that boundary under parallel
    // test and production I/O.
    drop(file);
    fs::rename(&temporary, path).with_context(|| format!("activating {}", path.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}

fn replace_link(path: &Path, target: &str) -> Result<()> {
    replace_link_checked(path, target, &installation::LeaseCheck::none())
}

fn replace_link_checked(
    path: &Path,
    target: &str,
    lease_check: &installation::LeaseCheck,
) -> Result<()> {
    lease_check.check()?;
    let parent = path.parent().context("link has no parent")?;
    fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(
        ".{}.{}.next",
        path.file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("link"),
        std::process::id()
    ));
    if temporary.symlink_metadata().is_ok() {
        fs::remove_file(&temporary)?;
    }
    symlink(target, &temporary)?;
    if let Err(error) = lease_check.check() {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    fs::rename(&temporary, path)?;
    Ok(())
}

#[cfg(test)]
fn restore_generation_link(path: &Path, generation: Option<&str>) -> Result<()> {
    restore_generation_link_checked(path, generation, &installation::LeaseCheck::none())
}

fn restore_generation_link_checked(
    path: &Path,
    generation: Option<&str>,
    lease_check: &installation::LeaseCheck,
) -> Result<()> {
    if let Some(generation) = generation {
        return replace_link_checked(path, &format!("generations/{generation}"), lease_check);
    }
    lease_check.check()?;
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("removing {}", path.display())),
    }
}

fn activate_link(materialized_root: &Path, generation: &str) -> Result<()> {
    replace_link(
        &materialized_root.join("current"),
        &format!("generations/{generation}"),
    )
}

fn read_link_name(path: &Path) -> Option<String> {
    let target = fs::read_link(path).ok()?;
    target.file_name()?.to_str().map(str::to_owned)
}

const RETIRED_GENERATION_PREFIX: &str = ".retired-";

/// Generations are named by their lowercase SHA-256 digest.
fn is_generation_name(name: &str) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn decode_fixed<const N: usize>(value: &str, label: &str) -> Result<[u8; N]> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(value)
        .with_context(|| format!("decoding {label}"))?;
    ensure!(bytes.len() == N, "{label} has invalid length");
    let mut output = [0_u8; N];
    output.copy_from_slice(&bytes);
    Ok(output)
}

fn ensure_within(root: &Path, path: &Path) -> Result<()> {
    let relative = path
        .strip_prefix(root)
        .context("credential path escapes projection root")?;
    ensure!(
        relative
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_))),
        "credential path is unsafe"
    );
    Ok(())
}

fn set_tree_root_permissions(path: &Path) -> Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    fs::set_permissions(path.join("home"), fs::Permissions::from_mode(0o700))?;
    Ok(())
}

fn set_directory_chain_permissions(root: &Path, leaf: &Path) -> Result<()> {
    let mut current = leaf;
    loop {
        fs::set_permissions(current, fs::Permissions::from_mode(0o700))?;
        if current == root {
            break;
        }
        current = current
            .parent()
            .context("credential directory escaped root")?;
    }
    Ok(())
}

#[cfg(all(any(test, feature = "test-support"), feature = "full"))]
pub fn telemetry_release_for_test(
    publisher: &crate::machine_auth::MachineIdentity,
    version: &str,
) -> DesiredPlugin {
    telemetry_release(publisher, version)
}

#[cfg(any(test, feature = "test-support"))]
pub fn telemetry_release(
    publisher: &crate::machine_auth::MachineIdentity,
    version: &str,
) -> DesiredPlugin {
    let mut manifest: cowboy_plugin_sdk::PluginManifest = serde_json::from_str(r#"{"schema_version":1,"id":"victoria","version":"1.1.0","component_release":"2.9.0","publisher":"cowboy-first-party","kind":"telemetry_backend","entrypoint":"telemetry.json","components":[{"id":"cowboy.plugin-contract","version":"1.8.0"},{"id":"cowboy.plugin-sdk","version":"1.8.0"}]}"#)
    .unwrap();
    let mut contract: cowboy_plugin_sdk::TelemetryBackendContract = serde_json::from_str(
        r#"{"schema_version":2,"id":"victoria","version":"1.1.0","display_name":"Generic OTLP fixture","supported_platforms":[{"os":"linux","architecture":"x86_64"}],"logs":{"encoding":"otlp_http_protobuf","path":"/insert/opentelemetry/v1/logs","query":{}},"metrics":{"encoding":"otlp_http_protobuf","path":"/opentelemetry/v1/metrics","query":{}},"traces":{"encoding":"otlp_http_protobuf","path":"/insert/opentelemetry/v1/traces","query":{}}}"#,
    )
    .unwrap();
    if version.starts_with("1.0.") {
        // Retained schema-one bytes remain an independent compatibility
        // fixture alongside the OTLP schema 2 fixture.
        contract = serde_json::from_value(serde_json::json!({
            "schema_version":1,"id":"victoria","version":version,"display_name":"VictoriaLogs + VictoriaMetrics",
            "supported_platforms":[{"os":"linux","architecture":"x86_64"}],
            "logs":{"encoding":"json_lines","path":"/insert/jsonline","query":{"_stream_fields":"component,platform","_time_field":"timestamp","_msg_field":"message"}},
            "metrics":{"encoding":"prometheus_text","path":"/api/v1/import/prometheus","query":{}}
        })).unwrap();
        manifest.component_release = "2.8.0".into();
        for component in &mut manifest.components {
            component.version = "1.7.0".into();
        }
    }
    version.clone_into(&mut manifest.version);
    version.clone_into(&mut contract.version);
    let platforms = contract.supported_platforms.clone();
    let package = PluginPackage::new(
        manifest.clone(),
        manifest.component_release.clone(),
        PluginPayload::TelemetryBackend(contract),
    )
    .unwrap();
    let bytes = package.canonical_bytes().unwrap();
    let mut release = cowboy_plugin_sdk::PluginRelease {
        release_schema: 1,
        plugin_id: manifest.id,
        plugin_version: manifest.version,
        plugin_kind: manifest.kind,
        package_digest: PluginPackage::artifact_digest(&bytes),
        artifact_digest: String::new(),
        artifact_url: format!(
            "https://plugins.example.test/victoria/{version}/victoria.cowboy-plugin"
        ),
        publisher: manifest.publisher,
        contract_fingerprint: package.contract_fingerprint,
        component_release: manifest.component_release,
        host_bundle_digest: None,
        signature: String::new(),
        runtime_artifacts: platforms
            .iter()
            .map(|platform| PluginRuntimeArtifacts {
                os: platform.os.clone(),
                architecture: platform.architecture.clone(),
                components: Vec::new(),
            })
            .collect(),
        supported_platforms: platforms,
    };
    release.artifact_digest = release.computed_artifact_digest().unwrap();
    release.signature = publisher
        .sign_namespaced(PLUGIN_RELEASE_SIGNATURE_NAMESPACE, &release.proof())
        .unwrap();
    DesiredPlugin {
        release,
        package_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
        publisher_public_key: publisher.public_key().to_owned(),
        host_bundle_base64: None,
    }
}

/// Run one resolved host command. A translation turn settles its whole
/// process group before its leader is reaped
/// ([`crate::plugin_process::run_plugin_command_settled`]) and hands a group
/// it could not settle to its slot, still pinned; every other operation runs
/// as before.
async fn run_host_command(
    (program, args, input): (&str, &[String], &[u8]),
    timeout: Duration,
    environment: &BTreeMap<String, String>,
    admission: Option<&native_usage::HostAdmission>,
    on_started: impl FnOnce(Option<u32>),
) -> std::result::Result<
    crate::plugin_process::PluginCommandOutput,
    crate::plugin_process::PluginCommandFailure,
> {
    let Some(tracker) = admission.and_then(native_usage::HostAdmission::tracker) else {
        return crate::account_admission::run_plugin_with_timeout(
            program,
            args,
            input,
            timeout,
            environment,
            on_started,
        )
        .await;
    };
    if crate::account_admission::current().is_some() {
        // Never through a contained (serialized) account; refused before
        // admission too.
        return Err(crate::plugin_process::PluginCommandFailure {
            started: false,
            timed_out: false,
            error: anyhow::anyhow!("portable_translation_unsupported"),
        });
    }
    let (output, unsettled) = crate::plugin_process::run_plugin_command_settled(
        program,
        args,
        input,
        timeout,
        environment,
        Some(tracker.cancel_receiver()),
        native_usage::RUN_SETTLE_TIMEOUT,
        on_started,
    )
    .await;
    if let Some(unsettled) = unsettled {
        tracker.keep_unsettled(unsettled);
    }
    output
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn empty_usage_sidecars_do_not_inspect_unrelated_plugin_inventory() {
        let root = tempfile::tempdir().unwrap();
        let store = super::MachinePluginStore::new(
            root.path(),
            crate::machine_protocol::Platform::Linux,
            "x86_64".to_owned(),
        )
        .unwrap();
        let unrelated = root.path().join("plugins/unrelated");
        std::fs::create_dir_all(&unrelated).unwrap();
        std::os::unix::fs::symlink(
            format!("generations/{}", "ab".repeat(32)),
            unrelated.join("active"),
        )
        .unwrap();
        assert!(store.inventory().is_err());
        let mut lifecycle = Some(store.lock_lifecycle_owned().await);
        let sidecars = store
            .prepare_usage_sidecars(
                &[],
                None,
                &mut lifecycle,
                crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
            )
            .await
            .unwrap();
        assert!(sidecars.children.is_empty());
        assert!(sidecars.targets.is_empty());
    }

    use super::*;

    #[tokio::test]
    async fn provider_launch_binds_canonical_paths_through_state_dir_symlink() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("cowboy-machine");
        let alias = root.path().join("matrix-machine");
        fs::create_dir(&state).unwrap();
        symlink(&state, &alias).unwrap();
        let store = MachinePluginStore::new(&alias, Platform::Linux, "x86_64".into()).unwrap();
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let scoped = store.for_account(&account).unwrap();

        let source: cowboy_provider_sdk::StandardProviderSource =
            serde_json::from_str(include_str!("../../../plugins/antigravity/provider.json"))
                .unwrap();
        let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
        let digest =
            native_profile::tests::install_test_antigravity_generation(&store, &package, true);
        let signer =
            crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("signer"))
                .unwrap();
        let bundle = PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: "google-account".into(),
            values: BTreeMap::from([(
                "oauth_token".into(),
                base64::engine::general_purpose::STANDARD
                    .encode(br#"{"token":{"refresh_token":"fixture"}}"#),
            )]),
        };
        let envelope = seal_auth_for_test(&scoped, &package, &signer, 1, &bundle);
        store.apply_auth(&envelope).await.unwrap();
        let launch = scoped
            .launch_context("antigravity", &digest, Some(1))
            .unwrap();

        let (_, package_path) = store
            .package_for_generation("antigravity", &digest)
            .unwrap();
        assert!(package_path.starts_with(state.canonicalize().unwrap()));
        assert_eq!(launch.package_path, package_path.canonicalize().unwrap());
        let content = launch.package_path.parent().unwrap();
        let commands: BTreeMap<String, PathBuf> = serde_json::from_str(
            &launch.environment[crate::provider_behavior::COMPONENT_COMMANDS_ENV],
        )
        .unwrap();
        let payload = matching_payload(&package, &store.platform, &store.architecture).unwrap();
        assert_eq!(commands.len(), payload.private_components.len());
        for command in commands.values() {
            assert!(command.starts_with(content));
            assert_eq!(*command, command.canonicalize().unwrap());
        }
        // The retained worker independently canonicalizes this component
        // binding then compares it literally with COWBOY_PROVIDER_ENTRYPOINT.
        assert_eq!(
            Path::new(&launch.command),
            commands[&payload.launch_command]
        );
    }

    #[test]
    fn account_admission_usage_sidecar_respects_negotiated_protocol() {
        use crate::machine_protocol::SERIALIZED_ACCOUNT_ADMISSION_PROTOCOL_VERSION as VERSION;
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new_for_account_fence_test(dir.path());
        let account = store.account_id();
        store
            .admissions
            .mark_serialized_for_test("sidecar", account);
        assert!(
            store
                .reserve_usage_sidecar_accounts(VERSION - 1, ["concurrent"].into_iter(), None)
                .unwrap()
                .is_empty()
        );
        let error = store
            .reserve_usage_sidecar_accounts(VERSION - 1, ["sidecar"].into_iter(), None)
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "broker_capability_missing");
        assert!(
            store
                .admissions
                .query("sidecar", account)
                .unwrap()
                .is_none()
        );
        let admitted = store
            .reserve_usage_sidecar_accounts(VERSION, ["sidecar"].into_iter(), None)
            .unwrap();
        assert!(admitted.contains_key("sidecar"));
        drop(admitted);
        assert!(
            store
                .admissions
                .query("sidecar", account)
                .unwrap()
                .is_none()
        );
    }

    async fn assert_usage_sidecar_failure_settlement(contained: bool) {
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new_for_account_fence_test(dir.path());
        let account = store.account_id();
        for provider in ["first", "second"] {
            store.admissions.mark_serialized_for_test(provider, account);
        }
        let admissions = store
            .reserve_usage_sidecar_accounts(
                crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
                ["first", "second"].into_iter(),
                None,
            )
            .unwrap();
        let mut command = tokio::process::Command::new("cat");
        command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .kill_on_drop(true);
        let child = if contained {
            admissions["first"].spawn_collector(&mut command).unwrap()
        } else {
            // A deterministic process fixture for the cleanup branch, also
            // runnable on hosts without cgroup delegation.
            command.spawn().unwrap()
        };
        let mut prepared = PreparedUsageSidecars {
            children: Vec::new(),
            units: Vec::new(),
            admissions,
            targets: Vec::new(),
        };
        let target = PluginUsageSidecar {
            id: "test".into(),
            adapter_slot: "test".into(),
            sidecar: "test".into(),
            path: "/usage".into(),
        };
        prepared
            .accept_start(
                &store,
                &target,
                "first",
                true,
                Ok((child, "http://127.0.0.1:1".into(), None)),
            )
            .await
            .unwrap();
        assert!(prepared.children[0].try_wait().unwrap().is_none());
        assert!(
            prepared
                .accept_start(
                    &store,
                    &target,
                    "second",
                    true,
                    Err(anyhow::anyhow!("sidecar start refused"))
                )
                .await
                .is_err()
        );
        assert!(prepared.children[0].try_wait().unwrap().is_some());
        assert!(prepared.admissions.is_empty());
        for provider in ["first", "second"] {
            assert!(store.admissions.query(provider, account).unwrap().is_none());
        }
    }

    #[tokio::test]
    async fn account_admission_partial_sidecar_failure_settles_prepared_members() {
        assert_usage_sidecar_failure_settlement(false).await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "requires delegated writable cgroup v2"]
    async fn account_admission_partial_sidecar_failure_settles_contained_tree() {
        assert_usage_sidecar_failure_settlement(true).await;
    }

    #[tokio::test]
    async fn account_admission_revoked_while_waiting_for_host_resolution_never_resolves() {
        use crate::machine_protocol::account_admission::HolderKind;
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new_for_account_fence_test(dir.path());
        let account = store.account_id();
        store
            .admissions
            .mark_serialized_for_test("fixture", account);
        let lease = store
            .admissions
            .reserve("fixture", account, HolderKind::Usage, "usage", None)
            .unwrap()
            .unwrap();
        let held = store.lock_lifecycle_owned().await;
        let invocation = crate::account_admission::scope(
            Some(lease),
            store.invoke_executable_host_admitted(
                PluginHostRequest {
                    plugin_id: "fixture".into(),
                    plugin_version: "missing".into(),
                    generation_digest: "missing".into(),
                    auth_generation: None,
                    operation: PluginHostOperation::CollectUsage,
                    payload: serde_json::Value::Null,
                },
                None,
                crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
            ),
        );
        tokio::pin!(invocation);
        assert!(futures::poll!(&mut invocation).is_pending());
        let ticket = store
            .admissions
            .begin_stop(&store.admissions.query("fixture", account).unwrap().unwrap())
            .unwrap();
        drop(held);
        let failure = invocation.await.unwrap_err();
        assert!(!failure.started);
        assert_eq!(failure.error.to_string(), "account admission cancelled");
        ticket.finish(&store).await.unwrap();
        assert!(
            store
                .admissions
                .query("fixture", account)
                .unwrap()
                .is_none()
        );
    }

    fn claude_bundle(credential: &serde_json::Value) -> PortableCredentialBundle {
        PortableCredentialBundle {
            portable_schema: "claude-code-auth-v1".to_owned(),
            method_id: "subscription".to_owned(),
            values: BTreeMap::from([(
                "credentials".to_owned(),
                base64::engine::general_purpose::STANDARD
                    .encode(serde_json::to_vec(credential).unwrap()),
            )]),
        }
    }

    #[test]
    fn a_cli_metadata_rewrite_is_not_a_credential_refresh() {
        let baseline = claude_bundle(&serde_json::json!({"claudeAiOauth": {
            "accessToken": "a1", "refreshToken": "r1", "expiresAt": 1, "scopes": ["x"]}}));
        // A newer CLI adds fields, an older one drops them: no refresh.
        let enriched = claude_bundle(&serde_json::json!({"claudeAiOauth": {
            "accessToken": "a1", "refreshToken": "r1", "expiresAt": 1, "scopes": ["x"],
            "subscriptionType": "max", "subscriptionTypeSource": "profile"}}));
        assert!(enriched.materially_equals(&baseline));
        assert!(baseline.materially_equals(&enriched));
        // A rotated token, a new expiry or a changed shared field is a refresh.
        for changed in [
            serde_json::json!({"claudeAiOauth": {"accessToken": "a2", "refreshToken": "r2", "expiresAt": 2, "scopes": ["x"]}}),
            serde_json::json!({"claudeAiOauth": {"accessToken": "a1", "refreshToken": "r1", "expiresAt": 2, "scopes": ["x"]}}),
            serde_json::json!({"claudeAiOauth": {"accessToken": "a1", "refreshToken": "r1", "expiresAt": 1, "scopes": ["y"]}}),
        ] {
            assert!(!claude_bundle(&changed).materially_equals(&baseline));
        }
        // Credentials appearing in an empty file are a sign-in, not metadata.
        let empty = claude_bundle(&serde_json::json!({}));
        assert!(!baseline.materially_equals(&empty));
        assert!(!empty.materially_equals(&baseline));
        // Non-JSON values and different bundle keys still compare exactly.
        let mut opaque = baseline.clone();
        opaque
            .values
            .insert("credentials".to_owned(), "bm90LWpzb24=".to_owned());
        assert!(!opaque.materially_equals(&baseline));
        let mut extra = baseline.clone();
        extra.values.insert("other".to_owned(), "e30=".to_owned());
        assert!(!extra.materially_equals(&baseline));
    }

    #[test]
    fn host_observation_rejects_same_bytes_reinstallation_and_uninstall() {
        let root = tempfile::tempdir().unwrap();
        let store =
            MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".to_owned()).unwrap();
        let digest = format!("sha256:{}", "a".repeat(64));
        let active = store.plugin_root("grok").join("active");
        restore_generation_link(&active, Some(&"a".repeat(64))).unwrap();
        store
            .operations
            .installations
            .enable(&[("grok".to_owned(), digest.clone())])
            .unwrap();
        let revision = store
            .operations
            .installations
            .revision("grok", &digest)
            .unwrap();
        store
            .validate_host_observation("grok", &digest, None, revision.as_ref())
            .unwrap();
        let pending = store
            .operations
            .installations
            .begin(
                "grok",
                Some(&digest),
                Some(&digest),
                operations::installations::Effect::Install,
                None,
            )
            .unwrap();
        store.operations.installations.finish(pending).unwrap();
        assert!(
            store
                .validate_host_observation("grok", &digest, None, revision.as_ref())
                .is_err()
        );
        let revision = store
            .operations
            .installations
            .revision("grok", &digest)
            .unwrap();
        store
            .validate_host_observation("grok", &digest, None, revision.as_ref())
            .unwrap();
        restore_generation_link(&active, None).unwrap();
        assert!(
            store
                .validate_host_observation("grok", &digest, None, revision.as_ref())
                .is_err()
        );
    }

    async fn assert_installation_cas(store: &MachinePluginStore, desired: &DesiredPlugin) {
        use crate::machine_protocol::plugin_step::{StepLookup, StepOutcome};
        store.enable_installation_tracking().await.unwrap();
        let first = store.install(desired).await.unwrap();
        let second = store.install(desired).await.unwrap();
        assert_eq!(
            second.contract_fingerprint,
            desired.release.contract_fingerprint
        );
        assert!(first.installation_revision.is_some());
        assert_ne!(first.installation_revision, second.installation_revision);
        assert_eq!(first.auth_generation, second.auth_generation);
        let mut step = crate::machine_protocol::plugin_step::fixture();
        step.schema = 2;
        step.plugin_id = second.plugin_id;
        step.plugin_version = second.plugin_version;
        step.generation_digest = second.generation_digest;
        step.contract_fingerprint = second.contract_fingerprint;
        step.installation_revision = second.installation_revision;
        step.expires_at_ms = chrono::Utc::now().timestamp_millis() + 60_000;
        store.assert_final_uninstall_lease_check(&step);
        let execution = PluginExecutionScope::new(Some("service-test"), "machine-test");
        let lease = execution.uninstall(&step).unwrap();
        let result = store
            .uninstall_step(
                &step,
                Some("service-test"),
                "machine-test",
                true,
                UninstallAccess::Execute(&lease),
            )
            .await
            .result;
        let StepLookup::Found { receipt } = result else {
            panic!("missing CAS receipt: {result:?}");
        };
        assert_eq!(receipt.outcome, StepOutcome::Applied {});
        assert!(store.inventory().unwrap().is_empty());
        installation::tests::assert_retained_lifecycle(store, desired).await;
    }

    /// A signed, data-only extension release built from its
    /// first-party package source.
    pub(super) fn session_extension_release(
        publisher: &crate::machine_auth::MachineIdentity,
        manifest: &str,
        contract: &str,
    ) -> DesiredPlugin {
        let manifest: cowboy_plugin_sdk::PluginManifest = serde_json::from_str(manifest).unwrap();
        let payload = match manifest.kind {
            cowboy_plugin_sdk::PluginKind::MemoryBackend => {
                PluginPayload::MemoryBackend(serde_json::from_str(contract).unwrap())
            }
            cowboy_plugin_sdk::PluginKind::CallProfile => {
                PluginPayload::CallProfile(serde_json::from_str(contract).unwrap())
            }
            cowboy_plugin_sdk::PluginKind::ReviewExtension => {
                PluginPayload::ReviewExtension(serde_json::from_str(contract).unwrap())
            }
            kind => panic!("not a data-only extension: {kind:?}"),
        };
        let package = PluginPackage::new(
            manifest.clone(),
            manifest.component_release.clone(),
            payload,
        )
        .unwrap();
        let platforms: Vec<_> = package_platforms(&package);
        let bytes = package.canonical_bytes().unwrap();
        let mut release = cowboy_plugin_sdk::PluginRelease {
            release_schema: package.minimum_release_schema(),
            plugin_id: manifest.id.clone(),
            plugin_version: manifest.version,
            plugin_kind: manifest.kind,
            package_digest: PluginPackage::artifact_digest(&bytes),
            artifact_digest: String::new(),
            artifact_url: format!("https://plugins.example.test/{}.cowboy-plugin", manifest.id),
            publisher: manifest.publisher,
            contract_fingerprint: package.contract_fingerprint,
            component_release: manifest.component_release,
            host_bundle_digest: None,
            signature: String::new(),
            runtime_artifacts: platforms
                .iter()
                .map(|platform| PluginRuntimeArtifacts {
                    os: platform.os.clone(),
                    architecture: platform.architecture.clone(),
                    components: Vec::new(),
                })
                .collect(),
            supported_platforms: platforms,
        };
        release.artifact_digest = release.computed_artifact_digest().unwrap();
        release.signature = publisher
            .sign_namespaced(PLUGIN_RELEASE_SIGNATURE_NAMESPACE, &release.proof())
            .unwrap();
        DesiredPlugin {
            release,
            package_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
            publisher_public_key: publisher.public_key().to_owned(),
            host_bundle_base64: None,
        }
    }

    fn package_platforms(package: &PluginPackage) -> Vec<cowboy_provider_sdk::PlatformTarget> {
        match &package.payload {
            PluginPayload::MemoryBackend(contract) => contract.supported_platforms.clone(),
            PluginPayload::CallProfile(contract) => contract.supported_platforms.clone(),
            PluginPayload::ReviewExtension(contract) => contract.supported_platforms.clone(),
            _ => Vec::new(),
        }
    }

    #[tokio::test]
    async fn session_extensions_install_as_data_only_plugins_and_uninstall() {
        let root = std::env::temp_dir().join(format!(
            "cowboy-session-extension-test-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let publisher =
            crate::machine_auth::MachineIdentity::load_or_create(&root.join("publisher")).unwrap();
        let store =
            MachinePluginStore::new(&root.join("machine"), Platform::Linux, "x86_64".into())
                .unwrap();
        for (id, kind, desired) in [
            (
                "zion",
                cowboy_plugin_sdk::PluginKind::MemoryBackend,
                session_extension_release(
                    &publisher,
                    include_str!("../../../plugins/zion/plugin.json"),
                    include_str!("../../../plugins/zion/contract.json"),
                ),
            ),
            (
                "review",
                cowboy_plugin_sdk::PluginKind::CallProfile,
                session_extension_release(
                    &publisher,
                    include_str!("../../../plugins/review/plugin.json"),
                    include_str!("../../../plugins/review/contract.json"),
                ),
            ),
        ] {
            let installed = store.install(&desired).await.unwrap();
            assert_eq!(installed.plugin_kind, kind);
            assert_eq!(installed.auth_generation, None);
            assert!(!store.auth_provider_root(id).exists());
            // Installing the identical signed release again is idempotent.
            let again = store.install(&desired).await.unwrap();
            assert_eq!(again.generation_digest, installed.generation_digest);
            assert!(
                store
                    .inventory()
                    .unwrap()
                    .iter()
                    .any(|plugin| plugin.plugin_id == id && plugin.plugin_kind == kind)
            );
            // A tampered package digest never installs.
            let mut tampered = desired.clone();
            tampered.release.package_digest = format!("sha256:{}", "0".repeat(64));
            assert!(store.install(&tampered).await.is_err());
            store
                .uninstall(id, &installed.generation_digest)
                .await
                .unwrap();
            assert!(
                !store
                    .inventory()
                    .unwrap()
                    .iter()
                    .any(|plugin| plugin.plugin_id == id
                        && plugin.state
                            == crate::machine_protocol::PluginInstallationState::Active)
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn review_extension_installs_reactivates_and_uses_non_agent_install_receipts() {
        let root = tempfile::tempdir().unwrap();
        let publisher =
            crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("publisher"))
                .unwrap();
        let store = MachinePluginStore::new(
            &root.path().join("machine"),
            Platform::Linux,
            "x86_64".into(),
        )
        .unwrap();
        let desired = session_extension_release(
            &publisher,
            include_str!("../../../plugins/vasco/plugin.json"),
            include_str!("../../../plugins/vasco/contract.json"),
        );
        assert_eq!(desired.release.release_schema, 8);
        let installed = store.install(&desired).await.unwrap();
        assert_eq!(
            installed.plugin_kind,
            cowboy_plugin_sdk::PluginKind::ReviewExtension
        );
        assert!(installed.auth_generation.is_none());
        assert!(!store.auth_provider_root("vasco").exists());
        assert_eq!(
            store.inventory_non_agent().unwrap(),
            vec![installed.clone()]
        );
        store
            .uninstall("vasco", &installed.generation_digest)
            .await
            .unwrap();
        assert!(store.inventory().unwrap().is_empty());
        let restored = store
            .reactivate("vasco", &installed.generation_digest)
            .await
            .unwrap();
        assert_eq!(restored.generation_digest, installed.generation_digest);
        assert_eq!(restored.plugin_kind, installed.plugin_kind);
        assert_installation_cas(&store, &desired).await;
    }

    pub(super) use super::telemetry_release;

    #[tokio::test]
    #[cfg(feature = "full")]
    #[allow(clippy::too_many_lines)] // One signed lifecycle fixture covers policy, HTTP, rollback and tamper boundaries.
    async fn telemetry_signed_install_export_upgrade_uninstall_and_retained_integrity() {
        use std::sync::Arc;
        let root = std::env::temp_dir().join(format!(
            "cowboy-telemetry-lifecycle-test-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let publisher =
            crate::machine_auth::MachineIdentity::load_or_create(&root.join("publisher")).unwrap();
        let desired = telemetry_release(&publisher, "1.0.0");
        let machine_root = root.join("machine");
        let store =
            MachinePluginStore::new(&machine_root, Platform::Linux, "x86_64".into()).unwrap();
        let installed = store.install(&desired).await.unwrap();
        assert_eq!(
            installed.plugin_kind,
            cowboy_plugin_sdk::PluginKind::TelemetryBackend
        );
        assert_eq!(installed.auth_generation, None);
        assert!(!store.auth_provider_root("victoria").exists());
        let metrics_body = "cowboy_client_long_task_count{platform=\"web\"} 1 1788825600000\n";
        let payload = || serde_json::json!({"logs": "{\"timestamp\":\"2026-09-08T00:00:00Z\",\"message\":\"fixture\",\"component\":\"cowboy-client\",\"platform\":\"web\"}\n", "metrics": metrics_body});
        // Installation alone never authorizes network egress.
        assert!(
            store
                .invoke_host_for_test(
                    "victoria",
                    "1.0.0",
                    &installed.generation_digest,
                    None,
                    PluginHostOperation::ExportTelemetry,
                    payload()
                )
                .await
                .is_err()
        );
        let received = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let captured = Arc::clone(&received);
        let app = axum::Router::new().fallback(
            move |uri: axum::extract::OriginalUri, headers: axum::http::HeaderMap, body: String| {
                let captured = Arc::clone(&captured);
                async move {
                    let mut requests = captured.lock();
                    let logs = uri.path().ends_with("jsonline");
                    let previous_logs = requests
                        .iter()
                        .filter(|(path, _, _): &&(String, axum::http::HeaderMap, String)| {
                            path.contains("jsonline")
                        })
                        .count();
                    requests.push((uri.0.to_string(), headers, body));
                    if !logs {
                        axum::http::StatusCode::BAD_REQUEST
                    } else if previous_logs == 0 {
                        axum::http::StatusCode::SERVICE_UNAVAILABLE
                    } else {
                        axum::http::StatusCode::NO_CONTENT
                    }
                }
            },
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let config = serde_json::json!({
            "plugin": {"plugin_id": "victoria", "plugin_version": "1.0.0", "generation_digest": installed.generation_digest},
            "logs": {"base_url": endpoint, "bearer_token": "fixture-only-not-a-real-token"},
            "metrics": {"base_url": endpoint},
        });
        atomic_write(
            &machine_root.join("telemetry.json"),
            &serde_json::to_vec(&config).unwrap(),
            0o600,
        )
        .unwrap();
        let receipt = store
            .invoke_host_for_test(
                "victoria",
                "1.0.0",
                &installed.generation_digest,
                None,
                PluginHostOperation::ExportTelemetry,
                payload(),
            )
            .await
            .unwrap();
        assert_eq!(
            receipt,
            serde_json::json!({"logs_delivered": true, "metrics_delivered": false})
        );
        {
            let requests = received.lock();
            assert_eq!(requests.len(), 3); // Transient 503 retried; permanent 400 not retried.
            let logs: Vec<_> = requests
                .iter()
                .filter(|(path, _, _)| path.contains("jsonline"))
                .collect();
            assert_eq!(logs.len(), 2);
            assert_eq!(logs[0].2, logs[1].2);
            assert_eq!(logs[0].1["content-type"], "application/stream+json");
            assert_eq!(
                logs[0].1["authorization"],
                "Bearer fixture-only-not-a-real-token"
            );
            assert!(logs[0].0.contains("_time_field=timestamp"));
            assert!(logs[0].0.contains("_stream_fields=component%2Cplatform"));
            let metrics = requests
                .iter()
                .find(|(path, _, _)| path.ends_with("/api/v1/import/prometheus"))
                .unwrap();
            assert_eq!(metrics.1["content-type"], "text/plain; version=0.0.4");
            assert_eq!(metrics.2, metrics_body);
        }
        let denied = store
            .invoke_host_for_test(
                "victoria",
                "1.0.0",
                &installed.generation_digest,
                None,
                PluginHostOperation::ExportTelemetry,
                serde_json::json!({
                    "logs": "",
                    "metrics": metrics_body.replace("platform=\"web\"", "call_id=\"private-value\""),
                }),
            )
            .await
            .unwrap();
        assert_eq!(denied["legacy_metrics_rejected"], true);
        assert_eq!(denied["metrics_delivered"], false);
        assert_eq!(received.lock().len(), 3);
        assert!(
            store
                .invoke_host_for_test(
                    "victoria",
                    "1.0.0",
                    &installed.generation_digest,
                    Some(1),
                    PluginHostOperation::ExportTelemetry,
                    payload()
                )
                .await
                .is_err()
        );
        assert!(
            store
                .invoke_host_for_test(
                    "victoria",
                    "1.0.0",
                    &installed.generation_digest,
                    None,
                    PluginHostOperation::CollectUsage,
                    serde_json::json!({})
                )
                .await
                .is_err()
        );
        let next = telemetry_release(&publisher, "1.0.1");
        let upgraded = store.install(&next).await.unwrap();
        assert_eq!(
            upgraded.rollback_generation_digest,
            Some(installed.generation_digest.clone())
        );
        assert!(
            store
                .invoke_host_for_test(
                    "victoria",
                    "1.0.0",
                    &installed.generation_digest,
                    None,
                    PluginHostOperation::ExportTelemetry,
                    payload()
                )
                .await
                .is_err()
        );
        assert!(
            store
                .invoke_host_for_test(
                    "victoria",
                    "1.0.1",
                    &upgraded.generation_digest,
                    None,
                    PluginHostOperation::ExportTelemetry,
                    payload()
                )
                .await
                .is_err()
        ); // Private policy still selects the old release.
        store
            .uninstall("victoria", &upgraded.generation_digest)
            .await
            .unwrap();
        assert!(
            store
                .invoke_host_for_test(
                    "victoria",
                    "1.0.1",
                    &upgraded.generation_digest,
                    None,
                    PluginHostOperation::ExportTelemetry,
                    payload()
                )
                .await
                .is_err()
        );
        store
            .reactivate("victoria", &installed.generation_digest)
            .await
            .unwrap();
        store
            .invoke_host_for_test(
                "victoria",
                "1.0.0",
                &installed.generation_digest,
                None,
                PluginHostOperation::ExportTelemetry,
                payload(),
            )
            .await
            .unwrap();
        let count = received.lock().len();
        let content = store
            .verified_plugin_generation("victoria", &installed.generation_digest)
            .unwrap()
            .2;
        atomic_write(&content.join("package.cowboy-plugin"), b"{}\n", 0o600).unwrap();
        assert!(
            store
                .invoke_host_for_test(
                    "victoria",
                    "1.0.0",
                    &installed.generation_digest,
                    None,
                    PluginHostOperation::ExportTelemetry,
                    payload()
                )
                .await
                .is_err()
        );
        assert_eq!(received.lock().len(), count);
        server.abort();
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    #[cfg(feature = "full")]
    #[allow(clippy::too_many_lines)] // One fixture proves signed install, egress policy, partial success and rollback together.
    async fn otlp_signed_plugin_exports_three_signals_and_honors_partial_success() {
        use axum::{
            body::Bytes,
            http::{HeaderMap, StatusCode},
            response::IntoResponse as _,
        };
        use std::sync::Arc;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let root = tempfile::tempdir().unwrap();
        let publisher =
            crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("publisher"))
                .unwrap();
        let machine_root = root.path().join("machine");
        let store =
            MachinePluginStore::new(&machine_root, Platform::Linux, "x86_64".into()).unwrap();
        let desired = telemetry_release(&publisher, "1.1.0");
        let installed = store.install(&desired).await.unwrap();
        let received = Arc::new(parking_lot::Mutex::new(Vec::<(String, Vec<u8>)>::new()));
        let capture = Arc::clone(&received);
        let app = axum::Router::new().fallback(
            move |uri: axum::extract::OriginalUri, headers: HeaderMap, body: Bytes| {
                let capture = Arc::clone(&capture);
                async move {
                    assert_eq!(headers["content-type"], "application/x-protobuf");
                    let mut requests = capture.lock();
                    let path = uri.path().to_owned();
                    let first_log = path.ends_with("/logs")
                        && !requests.iter().any(|(p, _)| p.ends_with("/logs"));
                    requests.push((path.clone(), body.to_vec()));
                    if first_log {
                        return StatusCode::SERVICE_UNAVAILABLE.into_response();
                    }
                    if path.ends_with("/traces") {
                        // HTTP receivers may acknowledge with an
                        // empty protobuf response and no Content-Type header.
                        return StatusCode::OK.into_response();
                    }
                    let response = if path.ends_with("/metrics") {
                        vec![10, 2, 8, 1]
                    } else {
                        Vec::new()
                    };
                    (
                        StatusCode::OK,
                        [("content-type", "application/x-protobuf")],
                        response,
                    )
                        .into_response()
                }
            },
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let fixtures = crate::otlp::client_export_fixtures();
        let payload = |signal, bytes: &[u8]| serde_json::json!({"signal":signal,"protobuf":base64::engine::general_purpose::STANDARD.encode(bytes)});
        assert!(
            store
                .invoke_host_for_test(
                    "victoria",
                    "1.1.0",
                    &installed.generation_digest,
                    None,
                    PluginHostOperation::ExportOtlp,
                    payload(fixtures[0].0, &fixtures[0].1)
                )
                .await
                .is_err()
        );
        atomic_write(&machine_root.join("telemetry.json"), &serde_json::to_vec(&serde_json::json!({
            "plugin":{"plugin_id":"victoria","plugin_version":"1.1.0","generation_digest":installed.generation_digest},
            "logs":{"base_url":endpoint},"metrics":{"base_url":endpoint},"traces":{"base_url":endpoint}
        })).unwrap(), 0o600).unwrap();
        for (signal, bytes) in &fixtures {
            let receipt = store
                .invoke_host_for_test(
                    "victoria",
                    "1.1.0",
                    &installed.generation_digest,
                    None,
                    PluginHostOperation::ExportOtlp,
                    payload(*signal, bytes),
                )
                .await
                .unwrap();
            assert_eq!(receipt["otlp"]["enabled"], true);
            assert_eq!(
                receipt["otlp"]["delivered"],
                *signal != crate::otlp::Signal::Metrics
            );
            assert_eq!(
                receipt["otlp"]["rejected_items"],
                u64::from(*signal == crate::otlp::Signal::Metrics)
            );
        }
        {
            let requests = received.lock();
            assert_eq!(requests.len(), 5); // only the first logs 503 retries
            assert!(
                requests
                    .iter()
                    .any(|(p, _)| p == "/insert/opentelemetry/v1/traces")
            );
            let logs: Vec<_> = requests
                .iter()
                .filter(|(p, _)| p.ends_with("/logs"))
                .collect();
            assert_eq!(logs[0].1, logs[1].1);
            let metrics: Vec<_> = requests
                .iter()
                .filter(|(path, _)| path.ends_with("/metrics"))
                .map(|(_, body)| body)
                .collect();
            let expected: Vec<_> = fixtures
                .iter()
                .filter(|(signal, _)| *signal == crate::otlp::Signal::Metrics)
                .map(|(_, bytes)| bytes)
                .collect();
            assert_eq!(metrics, expected);
        }
        assert!(!store.auth_provider_root("victoria").exists());
        let next = store
            .install(&telemetry_release(&publisher, "1.1.1"))
            .await
            .unwrap();
        assert!(
            store
                .invoke_host_for_test(
                    "victoria",
                    "1.1.1",
                    &next.generation_digest,
                    None,
                    PluginHostOperation::ExportOtlp,
                    payload(fixtures[0].0, &fixtures[0].1)
                )
                .await
                .is_err()
        );
        store
            .uninstall("victoria", &next.generation_digest)
            .await
            .unwrap();
        assert!(
            store
                .invoke_host_for_test(
                    "victoria",
                    "1.1.1",
                    &next.generation_digest,
                    None,
                    PluginHostOperation::ExportOtlp,
                    payload(fixtures[0].0, &fixtures[0].1)
                )
                .await
                .is_err()
        );
        store.install(&desired).await.unwrap();
        let receipt = store
            .invoke_host_for_test(
                "victoria",
                "1.1.0",
                &installed.generation_digest,
                None,
                PluginHostOperation::ExportOtlp,
                payload(fixtures[0].0, &fixtures[0].1),
            )
            .await
            .unwrap();
        assert_eq!(receipt["otlp"]["delivered"], true);
        server.abort();
    }

    pub(super) fn seal_auth_for_test(
        store: &MachinePluginStore,
        package: &ProviderPackage,
        signer: &crate::machine_auth::MachineIdentity,
        auth_generation: u64,
        bundle: &PortableCredentialBundle,
    ) -> SealedProviderAuth {
        let recipient = decode_fixed::<32>(
            store.encryption.public_key(),
            "Machine encryption public key",
        )
        .unwrap();
        let ephemeral = StaticSecret::from([7_u8; 32]);
        let ephemeral_public = PublicKey::from(&ephemeral);
        let shared = ephemeral.diffie_hellman(&PublicKey::from(recipient));
        let key = derive_seal_key(shared.as_bytes());
        let nonce = [9_u8; 24];
        let mut envelope = SealedProviderAuth {
            envelope_schema: if store.account_id.is_default() { 1 } else { 2 },
            account_id: store.account_id.clone(),
            provider_id: package.manifest.id.clone(),
            auth_generation,
            auth_contract_fingerprint: portable_contract::fingerprint(package).unwrap(),
            projection_schema: package.manifest.authentication.projection_schema.clone(),
            action: ProviderAuthAction::Apply,
            ephemeral_public_key: base64::engine::general_purpose::STANDARD
                .encode(ephemeral_public.as_bytes()),
            nonce: base64::engine::general_purpose::STANDARD.encode(nonce),
            ciphertext: String::new(),
            service_public_key: signer.public_key().to_owned(),
            signature: String::new(),
        };
        let plaintext = serde_json::to_vec(bundle).unwrap();
        let ciphertext = XChaCha20Poly1305::new(Key::from_slice(&key))
            .encrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &plaintext,
                    aad: &provider_auth_aad(&envelope),
                },
            )
            .unwrap();
        envelope.ciphertext = base64::engine::general_purpose::STANDARD.encode(ciphertext);
        envelope.signature = signer
            .sign_namespaced(
                crate::machine_auth::PROVIDER_AUTH_SIGNATURE_NAMESPACE,
                &envelope.proof(),
            )
            .unwrap();
        envelope
    }

    #[tokio::test]
    async fn anthropic_never_leaves_floor_permissive_device_cannot_grant_machine_floor() {
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(
            MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap(),
        );
        store
            .use_device_config(crate::config::Handle::new(
                anthropic_custody_config().config.unwrap(),
            ))
            .unwrap();
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let scoped = store.for_account(&account).unwrap();
        let signer =
            crate::machine_auth::MachineIdentity::load_or_create(&dir.path().join("signer"))
                .unwrap();
        let package = anthropic_package();
        let envelope = seal_auth_for_test(
            &scoped,
            &package,
            &signer,
            2,
            &anthropic_test_credential(&package, 2),
        );
        let root = scoped.auth_provider_root(&envelope.provider_id);
        scoped.check_custody(&envelope).unwrap();
        let prepared = scoped
            .prepare_auth_inner(&envelope, Some(&package))
            .unwrap();
        crate::machine_floor::MISSING_POLICY
            .scope((), async {
                assert!(
                    store
                        .apply_auth(&envelope)
                        .await
                        .unwrap_err()
                        .to_string()
                        .contains("machine_floor_missing_policy")
                );
                assert!(
                    scoped
                        .prepare_auth_inner(&envelope, Some(&package))
                        .is_err()
                );
                assert!(
                    scoped
                        .commit_prepared_auth(
                            &envelope,
                            Some(&package),
                            prepared,
                            &scoped.auth_candidates.lock()
                        )
                        .is_err()
                );
                assert!(!root.exists());
                let mut wipe = envelope.clone();
                wipe.action = ProviderAuthAction::Wipe;
                wipe.signature = signer
                    .sign_namespaced(
                        crate::machine_auth::PROVIDER_AUTH_SIGNATURE_NAMESPACE,
                        &wipe.proof(),
                    )
                    .unwrap();
                store.apply_auth(&wipe).await.unwrap();
                assert!(root.join("replica-current.json").exists());
                assert!(scoped.require_custody("claude-deepseek").is_ok());
                store
                    .watch_custody(|_, _| async { panic!("missing evidence must not wipe") })
                    .await
                    .unwrap();
                assert!(root.exists());
            })
            .await;
        crate::machine_floor::DENIED_POLICY
            .scope((), async {
                store.watch_custody(|_, _| async { Ok(()) }).await.unwrap();
                assert!(!root.exists());
            })
            .await;
    }

    #[tokio::test]
    async fn pinned_custody_apply_refused_before_write_wipe_accepted_and_wiped_on_start() {
        use crate::config::{Handle, Scope, check_text};
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(
            MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap(),
        );
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let scoped = store.for_account(&account).unwrap();
        let signer =
            crate::machine_auth::MachineIdentity::load_or_create(&dir.path().join("signer"))
                .unwrap();
        let package = anthropic_package();
        let bundle = anthropic_test_credential(&package, 2);
        let envelope = seal_auth_for_test(&scoped, &package, &signer, 2, &bundle);
        let root = scoped.auth_provider_root(&envelope.provider_id);
        assert!(
            store
                .apply_auth(&envelope)
                .await
                .unwrap_err()
                .to_string()
                .contains("pinned_custody_refused")
        );
        assert!(!root.exists());
        assert!(
            scoped
                .prepare_auth_inner(&envelope, Some(&package))
                .is_err_and(|error| error.to_string().contains("pinned_custody_refused"))
        );
        let mut wipe = envelope.clone();
        wipe.action = ProviderAuthAction::Wipe;
        wipe.auth_generation = 1;
        wipe.signature = signer
            .sign_namespaced(
                crate::machine_auth::PROVIDER_AUTH_SIGNATURE_NAMESPACE,
                &wipe.proof(),
            )
            .unwrap();
        store.apply_auth(&wipe).await.unwrap();
        let deny = || check_text(Scope::Device, "schema = 1", None);
        let allow = anthropic_custody_config;
        // Seed stale projections in both scopes before startup attaches Device policy.
        let default_root = store.auth_provider_root(&envelope.provider_id);
        fs::create_dir_all(default_root.join("runtime")).unwrap();
        fs::create_dir_all(root.join("materialized")).unwrap();
        assert!(root.join("replica-current.json").exists());
        let config = Handle::new(deny().config.unwrap());
        store.use_device_config(config.clone()).unwrap();
        store.watch_custody(|_, _| async { Ok(()) }).await.unwrap();
        assert!(!root.exists() && !default_root.exists());
        config.reload(&allow()).unwrap();
        store.apply_auth(&envelope).await.unwrap();
        assert!(root.join("replica-current.json").exists());
        let mut changes = store.custody_changes.subscribe();
        config.reload(&deny()).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while root.exists() {
                changes.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        assert!(store.apply_auth(&envelope).await.is_err());
        assert!(!root.exists());
        let stale = seal_auth_for_test(&scoped, &package, &signer, 1, &bundle);
        drop((scoped, store));
        // Reopen with no in-memory launch or replica state.
        let reopened =
            MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap();
        reopened
            .use_device_config(Handle::new(allow().config.unwrap()))
            .unwrap();
        assert!(reopened.apply_auth(&stale).await.is_err());
        assert!(reopened.apply_auth(&wipe).await.is_err());
        assert!(!root.exists());
        let removed = reopened
            .auth_refresh_observations_async()
            .await
            .unwrap()
            .removals;
        assert_eq!(removed, [(account, envelope.provider_id.clone(), 2, true)]);
        reopened.apply_auth(&envelope).await.unwrap();
        let restored = reopened.auth_refresh_observations_async().await.unwrap();
        assert!(restored.removals.is_empty());
    }

    #[test]
    fn anthropic_state_cannot_escape_via_inherited_home_links() {
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap();
        let scoped = store
            .for_account(&uuid::Uuid::new_v4().to_string().try_into().unwrap())
            .unwrap();
        let root = scoped.auth_provider_root("matrix-pi-anthropic");
        let home = root.join("runtime/generations/1/home");
        fs::create_dir_all(home.join(".local")).unwrap();
        let shared = dir.path().join("shared");
        fs::create_dir(&shared).unwrap();
        std::os::unix::fs::symlink(&shared, home.join(".local/state")).unwrap();
        assert!(scoped.prepare_pi_state(&home).is_err());
        assert!(!shared.join("matrix-pi").exists());
        fs::remove_file(home.join(".local/state")).unwrap();
        scoped.prepare_pi_state(&home).unwrap();
        assert!(home.join(".local/state/matrix-pi").is_dir());
    }

    #[test]
    fn portable_source_tuple_matrix() {
        let package = anthropic_package();
        let bundle = anthropic_test_credential(&package, 3);
        let fingerprint = portable_contract::fingerprint(&package).unwrap();
        let projection = &package.manifest.authentication.projection_schema;
        let source =
            portable_contract::verified_source(&package, &bundle, &fingerprint, projection, 3)
                .unwrap();
        assert_eq!((source.method, source.generation), ("api-key", 3));
        for (proof, layout, generation) in [
            ("bad", projection.as_str(), 3),
            (fingerprint.as_str(), "wrong", 3),
            (&fingerprint, projection, 0),
        ] {
            assert!(
                portable_contract::verified_source(&package, &bundle, proof, layout, generation)
                    .is_err()
            );
        }
        for invalid in [
            PortableCredentialBundle {
                method_id: "other".into(),
                ..bundle.clone()
            },
            PortableCredentialBundle {
                portable_schema: "other".into(),
                ..bundle.clone()
            },
        ] {
            assert!(
                portable_contract::verified_source(&package, &invalid, &fingerprint, projection, 3)
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn scoped_auth_failure_preserves_replica_tree() {
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap();
        let id = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let scoped = store.for_account(&id).unwrap();
        let signer =
            crate::machine_auth::MachineIdentity::load_or_create(&dir.path().join("signer"))
                .unwrap();
        let source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(
            include_str!("../../../plugins/claude-deepseek/provider.json"),
        )
        .unwrap();
        let mut package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
        let invalid = PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: "not-a-method".into(),
            values: BTreeMap::new(),
        };
        for id in ["claude-deepseek", "claude-code", "uninstalled"] {
            package.manifest.id = id.into();
            let mut envelope = seal_auth_for_test(&scoped, &package, &signer, 1, &invalid);
            assert!(store.apply_auth(&envelope).await.is_err());
            envelope.signature.clear();
            assert!(store.apply_auth(&envelope).await.is_err());
            assert!(!store.auth_base.join("service.pub").exists());
            assert!(!scoped.auth_provider_root(id).exists());
        }
    }

    #[test]
    fn mixed_custody_boundary_matrix() {
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap();
        let account = uuid::Uuid::new_v4().to_string();
        let root = store.auth_base.join("accounts").join(&account);
        fs::create_dir_all(root.join("backends/codex/openai")).unwrap();
        let scopes = store.existing_auth_scopes().unwrap();
        let scope = scopes
            .iter()
            .find(|s| s.account_id.as_str() == account)
            .unwrap();
        let roots = scope.credential_roots().unwrap();
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].backend.as_deref(), Some("codex.openai"));
        assert!(!root.join("providers").exists());
        fs::create_dir_all(root.join("providers/codex")).unwrap();
        assert!(scope.credential_roots().is_err());
        assert!(!root.join("providers/codex/runtime").exists());
    }

    pub(super) fn package_from_source(raw: &str) -> ProviderPackage {
        let source: cowboy_provider_sdk::StandardProviderSource =
            serde_json::from_str(raw).unwrap();
        cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap()
    }

    fn anthropic_package() -> ProviderPackage {
        package_from_source(include_str!(
            "../../../plugins/matrix-pi-anthropic/provider.json"
        ))
    }

    fn anthropic_custody_config() -> crate::config::Report {
        crate::config::check_text(
            crate::config::Scope::Device,
            r#"schema = 1
[auth]
pinned_custody_allowed = ["matrix-pi-anthropic"]"#,
            None,
        )
    }

    fn anthropic_test_credential(
        package: &ProviderPackage,
        generation: u64,
    ) -> PortableCredentialBundle {
        PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: "api-key".into(),
            values: BTreeMap::from([(
                "api_key".into(),
                base64::engine::general_purpose::STANDARD
                    .encode(format!("sk-ant-api03-fixture-{generation}")),
            )]),
        }
    }

    #[tokio::test]
    async fn anthropic_relative_state_home_is_independent_of_adapter_cwd() {
        let dir = tempfile::tempdir_in(".").unwrap();
        let relative = dir.path().file_name().unwrap();
        let store =
            MachinePluginStore::new(Path::new(relative), Platform::Linux, "x86_64".into()).unwrap();
        store
            .use_device_config(crate::config::Handle::new(
                anthropic_custody_config().config.unwrap(),
            ))
            .unwrap();
        let scoped = store
            .for_account(&uuid::Uuid::new_v4().to_string().try_into().unwrap())
            .unwrap();
        let package = anthropic_package();
        let signer =
            crate::machine_auth::MachineIdentity::load_or_create(&dir.path().join("signer"))
                .unwrap();
        let envelope = seal_auth_for_test(
            &scoped,
            &package,
            &signer,
            1,
            &anthropic_test_credential(&package, 1),
        );
        store.apply_auth(&envelope).await.unwrap();
        let (home, _) = scoped
            .launch_account(&package, Some(1), "fixture", None)
            .unwrap();
        let home = home.unwrap();
        assert!(home.is_absolute());
        let cwd = dir.path().join("adapter");
        fs::create_dir(&cwd).unwrap();
        let resolved = cwd.join(home).join(".local/state/matrix-pi");
        assert!(resolved.is_dir());
        assert!(
            resolved.starts_with(
                scoped
                    .auth_provider_root(&package.manifest.id)
                    .canonicalize()
                    .unwrap()
            )
        );
    }

    #[tokio::test]
    async fn anthropic_rejects_projection_symlinks_before_apply_repair_and_launch() {
        for target in [
            "runtime",
            "runtime/generations",
            "runtime/generations/1",
            "runtime/generations/1/home",
            "materialized",
            "materialized/generations",
            "materialized/generations/1",
            "materialized/generations/1/home",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let store =
                MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap();
            store
                .use_device_config(crate::config::Handle::new(
                    anthropic_custody_config().config.unwrap(),
                ))
                .unwrap();
            let scoped = store
                .for_account(&uuid::Uuid::new_v4().to_string().try_into().unwrap())
                .unwrap();
            let package = anthropic_package();
            let root = scoped.auth_provider_root(&package.manifest.id);
            let shared = dir.path().join("shared");
            fs::create_dir(&shared).unwrap();
            let signer =
                crate::machine_auth::MachineIdentity::load_or_create(&dir.path().join("signer"))
                    .unwrap();
            let bundle = anthropic_test_credential(&package, 1);
            let envelope = seal_auth_for_test(&scoped, &package, &signer, 1, &bundle);
            let link = root.join(target);
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(&shared, &link).unwrap();
            assert!(store.apply_auth(&envelope).await.is_err(), "{target}");
            assert!(fs::read_dir(&shared).unwrap().next().is_none());
            assert!(
                !root
                    .join("materialized/generations/1/environment.json")
                    .exists()
            );
            fs::remove_file(&link).unwrap();
            fs::remove_dir_all(&root).unwrap();
            store.apply_auth(&envelope).await.unwrap();
            scoped.materialize_bundle(&package, 1, &bundle).unwrap();
            fs::remove_dir_all(&link).unwrap();
            std::os::unix::fs::symlink(&shared, &link).unwrap();
            assert!(scoped.materialize_bundle(&package, 1, &bundle).is_err());
            assert!(
                scoped
                    .launch_account(&package, Some(1), "fixture", None)
                    .is_err()
            );
            assert!(fs::read_dir(&shared).unwrap().next().is_none(), "{target}");
        }
    }

    #[tokio::test]
    async fn custody_removal_after_rotation_refuses_resume_but_allows_fresh_session() {
        use crate::config::{Handle, Scope, check_text};
        use crate::runtime_wire::StartSession;
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(
            MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap(),
        );
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let scoped = store.for_account(&account).unwrap();
        let provider = "matrix-pi-anthropic";
        let allow = anthropic_custody_config();
        let config = Handle::new(allow.config.clone().unwrap());
        store.use_device_config(config.clone()).unwrap();
        let weak = std::sync::Arc::downgrade(&store);
        store
            .watch_custody(move |id, account| {
                let store = weak.upgrade().unwrap();
                async move {
                    store
                        .retire_custody_sessions(id, &account, std::collections::HashSet::new())
                        .map(drop)
                }
            })
            .await
            .unwrap();
        let package = anthropic_package();
        let signer =
            crate::machine_auth::MachineIdentity::load_or_create(&dir.path().join("signer"))
                .unwrap();
        let seal = |n| {
            seal_auth_for_test(
                &scoped,
                &package,
                &signer,
                n,
                &anthropic_test_credential(&package, n),
            )
        };
        let digest = format!("sha256:{}", "1".repeat(64));
        let session = |sid: &str, generation: u64| -> StartSession {
            serde_json::from_value(serde_json::json!({
                "session_id": sid, "provider":provider, "provider_account_id":account,
                "provider_version":"fixture","provider_generation_digest":digest,
                "provider_auth_generation":generation, "cwd":"/tmp","generation":"gen-1"
            }))
            .unwrap()
        };
        store.apply_auth(&seal(1)).await.unwrap();
        let home = scoped
            .prepare_launch_auth_home(provider, &package, 1, &digest)
            .unwrap();
        assert!(home.starts_with(scoped.auth_provider_root(provider)));
        let old = session("sess-retained", 1);
        let launch = store.begin_bound_account_worker(&old).unwrap();
        store
            .record_account_worker_exit(&old.agent_key(), &account, launch)
            .unwrap();
        let rotated = seal(2);
        store.apply_auth(&rotated).await.unwrap();
        scoped
            .prepare_launch_auth_home(provider, &package, 2, &digest)
            .unwrap();
        assert!(home.is_dir());
        let mut changes = store.custody_changes.subscribe();
        config
            .reload(&check_text(Scope::Device, "schema = 1", None))
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), changes.changed())
            .await
            .unwrap()
            .unwrap();
        assert!(!home.exists());
        config.reload(&allow).unwrap();
        store.apply_auth(&rotated).await.unwrap();
        for generation in [1, 2] {
            let resume = session("sess-retained", generation);
            assert_eq!(
                store
                    .account_worker_binding_admits(&resume, false)
                    .unwrap_err()
                    .to_string(),
                "provider_custody_removed"
            );
            assert_eq!(
                store
                    .begin_bound_account_worker(&resume)
                    .unwrap_err()
                    .to_string(),
                "provider_custody_removed"
            );
        }
        let fresh = session("sess-fresh", 2);
        let new_home = scoped
            .prepare_launch_auth_home(provider, &package, 2, &digest)
            .unwrap();
        assert!(new_home.is_dir());
        assert!(store.account_worker_binding_admits(&fresh, false).unwrap());
        store.begin_bound_account_worker(&fresh).unwrap();
    }

    #[test]
    fn account_projection_rejects_directory_aliases() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into()).unwrap();
        let id = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let account = store.for_account(&id).unwrap();
        let target = root.path().join("unrelated");
        fs::create_dir(&target).unwrap();
        fs::remove_dir(account.auth_root.join("providers")).unwrap();
        symlink(&target, account.auth_root.join("providers")).unwrap();
        assert!(store.for_account(&id).is_err());
        assert_eq!(store.existing_auth_scopes().unwrap().len(), 1);
        fs::remove_file(account.auth_root.join("providers")).unwrap();
        fs::remove_dir(&account.auth_root).unwrap();
        symlink(&target, &account.auth_root).unwrap();
        assert!(store.for_account(&id).is_err());
        fs::remove_file(&account.auth_root).unwrap();
        fs::remove_dir(store.auth_base.join("accounts")).unwrap();
        symlink(&target, store.auth_base.join("accounts")).unwrap();
        assert!(store.for_account(&id).is_err());
        assert_eq!(store.existing_auth_scopes().unwrap().len(), 1);
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    }

    #[test]
    fn login_candidate_cleanup_stays_within_the_selected_account() {
        let root = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into()).unwrap();
        let first = store
            .for_account(&uuid::Uuid::new_v4().to_string().try_into().unwrap())
            .unwrap();
        let second = store
            .for_account(&uuid::Uuid::new_v4().to_string().try_into().unwrap())
            .unwrap();
        let candidate = |scope: &MachinePluginStore| {
            scope
                .auth_candidate_root("claude-code")
                .join("same-request")
        };
        for scope in [&store, &first, &second] {
            fs::create_dir_all(candidate(scope)).unwrap();
            fs::write(
                candidate(scope).join("credential"),
                scope.account_id().as_str(),
            )
            .unwrap();
        }
        first
            .discard_auth_candidate("claude-code", "same-request")
            .unwrap();
        assert!(!candidate(&first).exists());
        for scope in [&store, &second] {
            assert_eq!(
                fs::read_to_string(candidate(scope).join("credential")).unwrap(),
                scope.account_id().as_str()
            );
        }
    }

    #[tokio::test]
    async fn a_portable_named_account_launches_from_its_own_delivered_replica() {
        let root = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into()).unwrap();
        let signer =
            crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("signer"))
                .unwrap();
        // A fresh Machine: no default-account apply ever pinned the Service.
        assert!(!store.auth_base.join("service.pub").exists());
        let source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(
            include_str!("../../../plugins/matrix-pi-openai/provider.json"),
        )
        .unwrap();
        let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
        let id: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let scoped = store.for_account(&id).unwrap();
        let bundle = PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: "api-key".into(),
            values: BTreeMap::from([(
                "api_key".into(),
                base64::engine::general_purpose::STANDARD.encode("sk-named"),
            )]),
        };
        let envelope = seal_auth_for_test(&scoped, &package, &signer, 3, &bundle);
        // The resident (default-scope) store routes the envelope to the account.
        store.apply_auth(&envelope).await.unwrap();
        let digest = format!("sha256:{}", "1".repeat(64));
        // The default account has no replica; a named launch never uses it.
        assert!(
            store
                .prepare_launch_auth_home("matrix-pi-openai", &package, 3, &digest)
                .is_err()
        );
        let home = scoped
            .prepare_launch_auth_home("matrix-pi-openai", &package, 3, &digest)
            .unwrap();
        assert!(home.starts_with(&scoped.auth_root));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(
                &fs::read(home.parent().unwrap().join("environment.json")).unwrap()
            )
            .unwrap()["OPENAI_API_KEY"],
            "sk-named"
        );
        // Later worker launches open a fresh account scope over the same files.
        let relaunch = store
            .for_account(&id)
            .unwrap()
            .prepare_launch_auth_home("matrix-pi-openai", &package, 3, &digest)
            .unwrap();
        assert_eq!(relaunch, home);
        // The first portable apply pinned the Service; another Service key
        // is refused for every scope.
        assert!(store.auth_base.join("service.pub").is_file());
        let other =
            crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("other"))
                .unwrap();
        let forged = seal_auth_for_test(&scoped, &package, &other, 4, &bundle);
        assert!(store.apply_auth(&forged).await.is_err());
    }

    #[tokio::test]
    async fn native_login_addition_preserves_legacy_fingerprint_but_refuses_portable_rollback() {
        let root = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into()).unwrap();
        let signer =
            crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("signer"))
                .unwrap();
        store.pin_service_key(signer.public_key()).unwrap();
        let source: cowboy_provider_sdk::StandardProviderSource =
            serde_json::from_str(include_str!("../../../plugins/claude-code/provider.json"))
                .unwrap();
        let next = cowboy_provider_sdk::build_package(source.clone().compile().unwrap()).unwrap();
        let mut previous = source.clone();
        previous
            .authentication
            .methods
            .retain(|method| method.native_identity.is_none());
        let previous = cowboy_provider_sdk::build_package(previous.compile().unwrap()).unwrap();
        let bundle = |value: &str| PortableCredentialBundle {
            portable_schema: previous.manifest.authentication.portable_schema.clone(),
            method_id: "claude-account".into(),
            values: BTreeMap::from([(
                "credentials_json".into(),
                base64::engine::general_purpose::STANDARD.encode(value),
            )]),
        };
        let original = bundle("synthetic-original");
        let envelope = seal_auth_for_test(&store, &previous, &signer, 1, &original);
        assert_eq!(
            envelope.auth_contract_fingerprint,
            portable_contract::fingerprint(&next).unwrap()
        );
        assert!(store.apply_auth(&envelope).await.is_err());
        assert!(!store.auth_provider_root("claude-code").exists());
        let rotated = bundle("synthetic-rotated");
        let envelope = seal_auth_for_test(&store, &next, &signer, 2, &rotated);
        assert_eq!(
            envelope.auth_contract_fingerprint,
            previous.manifest.compatibility.auth_contract_fingerprint
        );
        drop(store);
        let reopened =
            MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into()).unwrap();
        assert!(reopened.apply_auth(&envelope).await.is_err());
        assert!(!reopened.auth_provider_root("claude-code").exists());
        let mut incompatible = source;
        incompatible
            .authentication
            .projection_schema
            .push_str("-different");
        let incompatible =
            cowboy_provider_sdk::build_package(incompatible.compile().unwrap()).unwrap();
        assert!(
            reopened
                .prepare_auth_inner(&envelope, Some(&incompatible))
                .is_err()
        );
        let native_bundle = PortableCredentialBundle {
            method_id: "claude-subscription".into(),
            ..rotated
        };
        assert!(
            reopened
                .materialize_bundle(&next, 3, &native_bundle)
                .is_err()
        );
    }

    #[tokio::test]
    async fn account_replicas_cannot_be_relabelled_or_overwrite_each_other() {
        let root = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into()).unwrap();
        let first_id = crate::provider_account::ProviderAccountId::try_from(
            "11111111-1111-4111-8111-111111111111".to_owned(),
        )
        .unwrap();
        let second_id = crate::provider_account::ProviderAccountId::try_from(
            "22222222-2222-4222-8222-222222222222".to_owned(),
        )
        .unwrap();
        let first = store.for_account(&first_id).unwrap();
        let second = store.for_account(&second_id).unwrap();
        let source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(
            include_str!("../../../plugins/matrix-pi-openai/provider.json"),
        )
        .unwrap();
        let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
        let signer =
            crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("signer"))
                .unwrap();
        assert!(first.pin_service_key(signer.public_key()).is_err());
        store.pin_service_key(signer.public_key()).unwrap();
        let bundle = |value: &str| PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: "api-key".into(),
            values: BTreeMap::from([(
                "api_key".into(),
                base64::engine::general_purpose::STANDARD.encode(value),
            )]),
        };
        let first_envelope =
            seal_auth_for_test(&first, &package, &signer, 1, &bundle("first-secret"));
        let attacker =
            crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("attacker"))
                .unwrap();
        let forged = seal_auth_for_test(&first, &package, &attacker, 1, &bundle("attacker-secret"));
        assert!(first.apply_auth(&forged).await.is_err());
        assert!(
            first
                .latest_auth_envelope(&package.manifest.id)
                .unwrap()
                .is_none()
        );
        let second_envelope =
            seal_auth_for_test(&second, &package, &signer, 1, &bundle("second-secret"));
        first.apply_auth(&first_envelope).await.unwrap();
        second.apply_auth(&second_envelope).await.unwrap();
        store.apply_auth(&first_envelope).await.unwrap();
        assert!(second.apply_auth(&first_envelope).await.is_err());
        let mut relabelled = first_envelope.clone();
        relabelled.account_id = second_id;
        assert!(second.apply_auth(&relabelled).await.is_err());
        assert!(second.encryption.open(&relabelled).is_err());
        let next = seal_auth_for_test(&first, &package, &signer, 2, &bundle("first-rotated"));
        first.apply_auth(&next).await.unwrap();
        assert_eq!(
            first
                .latest_auth_envelope(&package.manifest.id)
                .unwrap()
                .unwrap()
                .auth_generation,
            2
        );
        assert_eq!(
            second
                .latest_auth_envelope(&package.manifest.id)
                .unwrap()
                .unwrap(),
            second_envelope
        );
        assert!(
            store
                .latest_auth_envelope(&package.manifest.id)
                .unwrap()
                .is_none()
        );
        assert!(std::sync::Arc::ptr_eq(&first.lifecycle, &second.lifecycle));
    }

    // This end-to-end test intentionally retains the complete signed install,
    // runtime, auth, uninstall, and rollback story in one fixture.
    #[allow(clippy::too_many_lines)]
    #[tokio::test]
    async fn signed_provider_installs_exact_runtime_and_uninstalls_as_one_unit() {
        use cowboy_plugin_sdk::{
            HOST_RELEASE_SCHEMA_VERSION, PluginArtifactFormat, PluginArtifactProbe,
            PluginComponentKind, PluginManifest, PluginPackage, PluginPayload, PluginRelease,
            PluginRuntimeArtifacts,
        };
        use cowboy_provider_sdk::{
            PlatformRuntimeArtifacts, PlatformTarget, ProviderArtifactFormat,
            ProviderArtifactProbe, ReleasedPrivateComponent, StandardProviderSource, build_package,
        };
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let script = b"#!/bin/sh\nexit 0\n".to_vec();
        let script_digest = format!("sha256:{:x}", Sha256::digest(&script));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let served_script = script.clone();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 4_096];
            let _ = stream.read(&mut request).await.unwrap();
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        served_script.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            stream.write_all(&served_script).await.unwrap();
        });

        let source: StandardProviderSource =
            serde_json::from_str(include_str!("../../../plugins/grok/provider.json")).unwrap();
        let package = build_package(source.compile().unwrap()).unwrap();
        let runtime_artifacts: Vec<PlatformRuntimeArtifacts> = package
            .manifest
            .runtime
            .platforms
            .iter()
            .map(|payload| PlatformRuntimeArtifacts {
                os: payload.os.clone(),
                architecture: payload.architecture.clone(),
                components: payload
                    .private_components
                    .iter()
                    .map(|requirement| ReleasedPrivateComponent {
                        kind: requirement.kind.clone(),
                        slot: requirement.slot.clone(),
                        dependency: requirement.dependency.clone(),
                        version: package.manifest.runtime.dependencies[0].version.clone(),
                        command: requirement.command.clone(),
                        artifact_url: format!("http://{address}/runtime"),
                        artifact_digest: script_digest.clone(),
                        artifact_format: ProviderArtifactFormat::Raw,
                        entrypoint: None,
                        probe: ProviderArtifactProbe {
                            args: vec!["--version".to_owned()],
                            timeout_ms: 1_000,
                        },
                    })
                    .collect(),
            })
            .collect();
        let manifest: PluginManifest =
            serde_json::from_str(include_str!("../../../plugins/grok/plugin.json")).unwrap();
        let component_release = manifest.component_release.clone();
        let plugin_package = PluginPackage::new(
            manifest,
            component_release.clone(),
            PluginPayload::AgentProvider(Box::new(package.clone())),
        )
        .unwrap();
        let bytes = plugin_package.canonical_bytes().unwrap();
        let mut release = PluginRelease {
            release_schema: HOST_RELEASE_SCHEMA_VERSION,
            plugin_id: package.manifest.id.clone(),
            plugin_version: package.manifest.version.clone(),
            plugin_kind: cowboy_plugin_sdk::PluginKind::AgentProvider,
            package_digest: PluginPackage::artifact_digest(&bytes),
            artifact_digest: String::new(),
            artifact_url: "https://example.invalid/grok.cowboy-plugin".to_owned(),
            publisher: package.manifest.publisher.clone(),
            contract_fingerprint: plugin_package.contract_fingerprint.clone(),
            component_release,
            host_bundle_digest: None,
            signature: String::new(),
            supported_platforms: package
                .manifest
                .runtime
                .platforms
                .iter()
                .map(|payload| PlatformTarget {
                    os: payload.os.clone(),
                    architecture: payload.architecture.clone(),
                })
                .collect(),
            runtime_artifacts: runtime_artifacts
                .into_iter()
                .map(|target| PluginRuntimeArtifacts {
                    os: target.os,
                    architecture: target.architecture,
                    components: target
                        .components
                        .into_iter()
                        .map(|component| cowboy_plugin_sdk::ReleasedPluginComponent {
                            kind: match component.kind {
                                cowboy_provider_sdk::PrivateComponentKind::ProviderCli => {
                                    PluginComponentKind::AgentCli
                                }
                                cowboy_provider_sdk::PrivateComponentKind::ProviderAdapter => {
                                    PluginComponentKind::AgentAdapter
                                }
                                cowboy_provider_sdk::PrivateComponentKind::ProviderGateway => {
                                    PluginComponentKind::AgentGateway
                                }
                                cowboy_provider_sdk::PrivateComponentKind::AcpRuntime => {
                                    PluginComponentKind::AcpRuntime
                                }
                            },
                            slot: component.slot,
                            dependency: component.dependency,
                            version: component.version,
                            command: component.command,
                            artifact_url: component.artifact_url,
                            artifact_digest: component.artifact_digest,
                            artifact_format: match component.artifact_format {
                                ProviderArtifactFormat::Raw => PluginArtifactFormat::Raw,
                                ProviderArtifactFormat::TarGz => PluginArtifactFormat::TarGz,
                            },
                            entrypoint: component.entrypoint,
                            probe: PluginArtifactProbe {
                                args: component.probe.args,
                                timeout_ms: component.probe.timeout_ms,
                            },
                        })
                        .collect(),
                })
                .collect(),
        };
        let mut host_bundle = PluginHostBundle {
            schema: crate::plugin_host_bundle::HOST_BUNDLE_SCHEMA.to_owned(),
            plugin_id: package.manifest.id.clone(),
            plugin_version: package.manifest.version.clone(),
            package_digest: release.package_digest.clone(),
            files: BTreeMap::from([
                (
                    "host.json".to_owned(),
                    r#"{"schema_version":1,"adapter_slot":"grok","usage":{"account":"fixture","collector":"command","collector_argv":["@plugin-js","run","--allow-env=COWBOY_PLUGIN_COMMAND_GROK,HOME","--allow-run=${ENV:COWBOY_PLUGIN_COMMAND_GROK}","${PLUGIN_DIR}/collector/index.js"]}}"#
                        .to_owned(),
                ),
                (
                    "collector/index.js".to_owned(),
                    r"const request = JSON.parse(await Bun.stdin.text()); if (request.delay_ms) await new Promise(resolve => setTimeout(resolve, request.delay_ms)); console.log(JSON.stringify({operation: request.operation, command: process.env.COWBOY_PLUGIN_COMMAND_GROK, home: process.env.HOME}));"
                        .to_owned(),
                ),
            ]),
        };
        let mut host_spec: serde_json::Value =
            serde_json::from_str(&host_bundle.files["host.json"]).unwrap();
        host_spec["usage"]["reset_argv"] = host_spec["usage"]["collector_argv"].clone();
        host_bundle.files.insert(
            "host.json".to_owned(),
            serde_json::to_string(&host_spec).unwrap(),
        );
        host_bundle.validate().unwrap();
        let host_bundle_bytes = serde_json::to_vec(&host_bundle).unwrap();
        release.host_bundle_digest = Some(format!(
            "sha256:{:x}",
            Sha256::digest(host_bundle_bytes.as_slice())
        ));
        release.artifact_digest = release.computed_artifact_digest().unwrap();
        let root = std::env::temp_dir().join(format!(
            "cowboy-provider-install-test-{}-{}",
            std::process::id(),
            ATOMIC_WRITE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        let publisher =
            crate::machine_auth::MachineIdentity::load_or_create(&root.join("publisher")).unwrap();
        release.signature = publisher
            .sign_namespaced(
                cowboy_plugin_sdk::PLUGIN_RELEASE_SIGNATURE_NAMESPACE,
                &release.proof(),
            )
            .unwrap();
        let desired = DesiredPlugin {
            release: release.clone(),
            package_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
            publisher_public_key: publisher.public_key().to_owned(),
            host_bundle_base64: Some(
                base64::engine::general_purpose::STANDARD.encode(&host_bundle_bytes),
            ),
        };
        let store =
            MachinePluginStore::new(&root.join("machine"), Platform::Linux, "x86_64".to_owned())
                .unwrap();
        let refusing = root.join("refusing-worker");
        atomic_write(
            &refusing,
            b"#!/bin/sh\necho 'unknown variant' >&2\nexit 1\n",
            0o700,
        )
        .unwrap();
        store.set_worker_command(refusing);
        let refused = store.install(&desired).await.unwrap_err();
        assert!(format!("{refused:#}").contains("worker cannot read"));
        assert!(store.inventory().unwrap().is_empty());
        let accepting = root.join("accepting-worker");
        atomic_write(&accepting, b"#!/bin/sh\nexit 0\n", 0o700).unwrap();
        store.set_worker_command(accepting);
        let installed = store.install(&desired).await.unwrap();
        assert_eq!(installed.generation_digest, release.artifact_digest);
        let service_signer =
            crate::machine_auth::MachineIdentity::load_or_create(&root.join("service")).unwrap();
        let bundle = PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: "api-key".to_owned(),
            values: BTreeMap::from([(
                "api_key".to_owned(),
                base64::engine::general_purpose::STANDARD.encode(b"fixture-api-key"),
            )]),
        };
        let envelope = seal_auth_for_test(&store, &package, &service_signer, 1, &bundle);
        let first_receipt = store.apply_auth(&envelope).await.unwrap();
        assert!(first_receipt.auth_generation_advanced);
        // Portable reads and resets of a rotating subscription run from a
        // private copy of exactly the sealed generation, never the writable
        // session home; another generation is refused, and the copy is
        // removed with its guard.
        let (private, environment) = store.private_credential_home("grok", 1).unwrap().unwrap();
        let private_root = private.path().to_path_buf();
        assert!(PathBuf::from(&environment["HOME"]).starts_with(&private_root));
        // Account-owned, beside the account's replicas; never the session's
        // runtime home or the shared temporary directory.
        let homes = root.join("machine/provider-auth/providers/grok/private-homes");
        assert!(
            private_root.starts_with(&homes),
            "{}",
            private_root.display()
        );
        assert!(!private_root.starts_with(std::env::temp_dir().join("cowboy-portable-home")));
        assert!(store.private_credential_home("grok", 2).is_err());
        private.remove().unwrap();
        assert!(!private_root.exists());
        // A named account's copy an interrupted run left behind is removed at
        // Machine start, and with the account's credentials.
        let named: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let scoped = store.for_account(&named).unwrap();
        let sealed = seal_auth_for_test(&scoped, &package, &service_signer, 1, &bundle);
        scoped.apply_auth(&sealed).await.unwrap();
        let (left, _) = scoped.private_credential_home("grok", 1).unwrap().unwrap();
        let left_root = left.path().to_path_buf();
        std::mem::forget(left);
        assert!(left_root.exists());
        store.remove_private_homes().unwrap();
        assert!(!left_root.exists());
        // A host invocation stages its copy only under the lifecycle lock an
        // uninstall holds, after the exact release resolved, and removes it.
        let copies = || {
            fs::read_dir(
                scoped
                    .auth_provider_root("grok")
                    .join(native_usage::PRIVATE_HOMES),
            )
            .map_or(0, Iterator::count)
        };
        let held = store.lifecycle.lock().await;
        let admission = native_usage::HostAdmission::with_private_home(1);
        let invocation = scoped.invoke_executable_host_admitted(
            PluginHostRequest {
                plugin_id: "grok".into(),
                plugin_version: package.manifest.version.clone(),
                generation_digest: release.artifact_digest.clone(),
                auth_generation: Some(1),
                operation: PluginHostOperation::CollectUsage,
                payload: serde_json::json!({ "operation": "collect" }),
            },
            Some(&admission),
            crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
        );
        tokio::pin!(invocation);
        assert!(
            tokio::time::timeout(Duration::from_millis(200), &mut invocation)
                .await
                .is_err()
        );
        assert_eq!(copies(), 0, "nothing staged before the lifecycle lock");
        drop(held);
        invocation.await.unwrap();
        assert_eq!(copies(), 0);
        store.remove_private_homes().unwrap();
        // The sweep never follows a symlink: a symlinked providers directory
        // or private-homes directory leaves its target untouched, and staging
        // refuses a symlinked private-homes directory.
        let outside = root.join("outside");
        fs::create_dir_all(outside.join("grok/private-homes/copy")).unwrap();
        let homes = scoped
            .auth_provider_root("grok")
            .join(native_usage::PRIVATE_HOMES);
        assert!(homes.symlink_metadata().is_err(), "the sweep removed it");
        symlink(outside.join("grok/private-homes"), &homes).unwrap();
        assert!(scoped.private_credential_home("grok", 1).is_err());
        store.remove_private_homes().unwrap();
        assert!(homes.symlink_metadata().is_err(), "symlink only unlinked");
        assert!(outside.join("grok/private-homes/copy").exists());
        let other: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let other_root = store.auth_base.join("accounts").join(other.as_str());
        fs::create_dir_all(&other_root).unwrap();
        symlink(&outside, other_root.join("providers")).unwrap();
        // A linked enrolled root fails recovery (startup) without following it.
        assert!(store.remove_private_homes().is_err());
        assert!(outside.join("grok/private-homes/copy").exists());
        fs::remove_file(other_root.join("providers")).unwrap();
        // So does a linked Provider directory, and no envelope is ever
        // applied through it: nothing decrypted reaches the link's target.
        let linked = scoped.auth_provider_root("grok");
        let held = root.join("held-grok");
        fs::rename(&linked, &held).unwrap();
        symlink(&outside, &linked).unwrap();
        assert!(store.remove_private_homes().is_err());
        let resealed = seal_auth_for_test(&scoped, &package, &service_signer, 2, &bundle);
        assert!(scoped.apply_auth(&resealed).await.is_err());
        assert!(!outside.join("replicas").exists() && !outside.join("materialized").exists());
        fs::remove_file(&linked).unwrap();
        fs::rename(&held, &linked).unwrap();
        store.remove_private_homes().unwrap();
        // An unreadable accounts directory is never treated as empty.
        let accounts = store.auth_base.join("accounts");
        fs::set_permissions(&accounts, fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = fs::read_dir(&accounts).is_err();
        let swept = store.remove_private_homes();
        let enumerated = store.existing_auth_scopes();
        fs::set_permissions(&accounts, fs::Permissions::from_mode(0o700)).unwrap();
        if unreadable {
            assert!(swept.is_err());
            assert!(enumerated.is_err());
        }
        for account in [named.as_str(), other.as_str()] {
            fs::remove_dir_all(store.auth_base.join("accounts").join(account)).unwrap();
        }
        let verifications = store.runtime_verifications.load(Ordering::Relaxed);
        let collected = store
            .invoke_host_for_test(
                "grok",
                &package.manifest.version,
                &release.artifact_digest,
                Some(1),
                PluginHostOperation::CollectUsage,
                serde_json::json!({ "operation": "spoofed" }),
            )
            .await
            .unwrap();
        assert_eq!(collected["operation"], "collect");
        assert_eq!(
            store.runtime_verifications.load(Ordering::Relaxed) - verifications,
            1,
            "one host request must not decompress/hash the same runtime repeatedly"
        );
        // An untracked legacy slot has no incarnation fence and must keep
        // its original serialization across same-bytes reinstallations.
        let slow = store.invoke_host_for_test(
            "grok",
            &package.manifest.version,
            &release.artifact_digest,
            Some(1),
            PluginHostOperation::CollectUsage,
            serde_json::json!({"delay_ms": 350}),
        );
        let serialized_legacy = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert!(
                tokio::time::timeout(Duration::from_millis(150), store.lifecycle.lock())
                    .await
                    .is_err(),
                "legacy observation must remain serialized without an incarnation fence"
            );
        };
        let (slow, ()) = tokio::join!(slow, serialized_legacy);
        assert_eq!(slow.unwrap()["operation"], "collect");
        let reset = store.invoke_host_for_test(
            "grok",
            &package.manifest.version,
            &release.artifact_digest,
            Some(1),
            PluginHostOperation::ResetUsage,
            serde_json::json!({"delay_ms": 350}),
        );
        let serialized = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert!(
                tokio::time::timeout(Duration::from_millis(150), store.lifecycle.lock())
                    .await
                    .is_err(),
                "usage reset must retain lifecycle authority while mutating state"
            );
        };
        let (reset, ()) = tokio::join!(reset, serialized);
        assert_eq!(reset.unwrap()["operation"], "consume_reset");
        // An idle renewal rewrites the session home: it runs `renew` there
        // and keeps the lifecycle lock like a reset.
        let renewal = store.invoke_host_for_test(
            "grok",
            &package.manifest.version,
            &release.artifact_digest,
            Some(1),
            PluginHostOperation::RenewCredential,
            serde_json::json!({"delay_ms": 350}),
        );
        let serialized = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            tokio::time::timeout(Duration::from_millis(150), store.lifecycle.lock())
                .await
                .is_err()
        };
        let (renewal, held) = tokio::join!(renewal, serialized);
        let renewal = renewal.unwrap();
        assert!(
            held,
            "an idle renewal must retain lifecycle authority while mutating the home"
        );
        assert_eq!(renewal["operation"], "renew");
        assert!(
            renewal["home"]
                .as_str()
                .is_some_and(|home| home.ends_with("/runtime/generations/1/home")),
            "the session home, never a private copy"
        );
        assert!(
            collected["command"].as_str().is_some_and(
                |command| command.contains("/generations/") && command.ends_with("/bin")
            )
        );
        assert!(
            collected["home"]
                .as_str()
                .is_some_and(|home| home.ends_with("/runtime/generations/1/home"))
        );
        let wrong_auth = store
            .invoke_host_for_test(
                "grok",
                &package.manifest.version,
                &release.artifact_digest,
                Some(2),
                PluginHostOperation::CollectUsage,
                serde_json::json!({}),
            )
            .await
            .unwrap_err();
        assert!(!wrong_auth.started);
        let installed_collector = root
            .join("machine/plugins/grok/generations")
            .join(digest_generation_name(&release.artifact_digest).unwrap())
            .join("content/host/collector/index.js");
        fs::write(&installed_collector, b"console.log('{}')").unwrap();
        let tampered = store
            .invoke_host_for_test(
                "grok",
                &package.manifest.version,
                &release.artifact_digest,
                Some(1),
                PluginHostOperation::CollectUsage,
                serde_json::json!({}),
            )
            .await
            .unwrap_err();
        assert!(!tampered.started);
        assert!(tampered.error.to_string().contains("integrity"));
        fs::write(
            &installed_collector,
            host_bundle.files["collector/index.js"].as_bytes(),
        )
        .unwrap();
        let replayed_receipt = store.apply_auth(&envelope).await.unwrap();
        assert!(!replayed_receipt.auth_generation_advanced);
        let auth_root = root.join("machine/provider-auth/providers/grok");
        fs::remove_dir_all(auth_root.join("materialized/generations/1")).unwrap();
        fs::remove_dir_all(auth_root.join("runtime/generations/1")).unwrap();
        let context = store
            .launch_context("grok", &release.artifact_digest, Some(1))
            .unwrap();
        assert_eq!(context.environment["XAI_API_KEY"], "fixture-api-key");
        assert!(context.home.unwrap().is_dir());
        assert!(
            auth_root
                .join("materialized/generations/1/metadata.json")
                .is_file()
        );
        let legacy_session =
            auth_root.join("materialized/generations/1/home/.grok/sessions/native-session.json");
        let refreshed_bundle = PortableCredentialBundle {
            portable_schema: bundle.portable_schema.clone(),
            method_id: bundle.method_id.clone(),
            values: BTreeMap::from([(
                "api_key".to_owned(),
                base64::engine::general_purpose::STANDARD.encode(b"refreshed-fixture-api-key"),
            )]),
        };
        let refreshed_envelope =
            seal_auth_for_test(&store, &package, &service_signer, 2, &refreshed_bundle);
        let refreshed_receipt = store.apply_auth(&refreshed_envelope).await.unwrap();
        assert!(refreshed_receipt.auth_generation_advanced);
        // New bytes from the Service: workers must reload them.
        assert!(refreshed_receipt.runtime_changed);
        // Seed legacy state after the credential refresh, before testing the
        // historical-home repair below. Do not delete state already migrated
        // by a successful launch in this fixture.
        fs::create_dir_all(legacy_session.parent().unwrap()).unwrap();
        fs::write(&legacy_session, b"legacy-native-session").unwrap();
        assert!(!auth_root.join("replicas/1.sealed.json").exists());
        assert_eq!(
            read_link_name(&auth_root.join("materialized/current")).as_deref(),
            Some("2")
        );
        fs::remove_dir_all(auth_root.join("runtime/generations/1")).unwrap();
        let historical = store
            .launch_context("grok", &release.artifact_digest, Some(1))
            .unwrap();
        assert_eq!(
            historical.environment["XAI_API_KEY"],
            "refreshed-fixture-api-key"
        );
        let historical_home = historical.home.clone().unwrap();
        assert_eq!(
            historical_home,
            auth_root.join("runtime/generations/1/home")
        );
        // Auth-generation homes stay private, but their credentials are one
        // file. A Provider CLI serializes its own token refresh through that
        // directory, so every live generation must be bound to the same one:
        // otherwise two generations refresh a single-use token concurrently
        // and the loser's session fails to authenticate.
        let shared_credentials = |context: &ProviderLaunchContext| -> BTreeMap<String, String> {
            serde_json::from_str(
                &context.environment[crate::provider_behavior::CREDENTIAL_DIRECTORIES_ENV],
            )
            .unwrap()
        };
        let historical_directories = shared_credentials(&historical);
        assert_eq!(
            historical_directories["auth_json"],
            auth_root
                .join("runtime/generations/1/home/.grok")
                .to_string_lossy()
        );
        let current = store
            .launch_context("grok", &release.artifact_digest, Some(2))
            .unwrap();
        assert_eq!(
            current.home.as_ref().unwrap(),
            &auth_root.join("runtime/generations/2/home")
        );
        assert_eq!(shared_credentials(&current), historical_directories);
        assert_eq!(
            fs::read(historical_home.join(".grok/sessions/native-session.json")).unwrap(),
            b"legacy-native-session"
        );
        assert!(
            fs::symlink_metadata(auth_root.join("materialized/generations/1/home/.grok/sessions"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            read_link_name(&auth_root.join("materialized/current")).as_deref(),
            Some("2")
        );
        let command = store
            .authentication_component_command(
                "grok",
                &cowboy_provider_sdk::AuthComponent {
                    kind: cowboy_provider_sdk::PrivateComponentKind::ProviderCli,
                    slot: "grok".to_owned(),
                },
                &release.artifact_digest,
            )
            .unwrap();
        assert!(
            command.starts_with(
                root.join("machine/plugins/grok/generations")
                    .canonicalize()
                    .unwrap()
            )
        );
        assert!(command.is_file());
        store.install(&desired).await.unwrap();
        atomic_write(&command, b"#!/bin/sh\nexit 0\n# tampered\n", 0o700).unwrap();
        // Credential observation authenticates declarations without inspecting
        // executable archives; execution admission still rejects these bytes.
        assert!(store.active_auth_package("grok").unwrap().is_some());
        assert!(
            store
                .launch_context("grok", &release.artifact_digest, Some(2))
                .is_err()
        );
        let error = store.install(&desired).await.unwrap_err();
        assert!(error.to_string().contains("integrity verification"));
        atomic_write(&command, &script, 0o700).unwrap();
        let descriptor = store
            .plugin_root("grok")
            .join("active/content/package.cowboy-plugin");
        let original_descriptor = fs::read(&descriptor).unwrap();
        let mut tampered_descriptor = original_descriptor.clone();
        tampered_descriptor.push(b' ');
        fs::write(&descriptor, tampered_descriptor).unwrap();
        assert!(store.active_auth_package("grok").is_err());
        fs::write(&descriptor, original_descriptor).unwrap();
        let named_projection = store
            .auth_base
            .join("accounts/11111111-1111-4111-8111-111111111111/providers/grok/runtime");
        fs::create_dir_all(&named_projection).unwrap();
        fs::write(
            named_projection.join("synthetic-credential"),
            b"fixture-only",
        )
        .unwrap();
        assert!(
            store
                .uninstall("grok", &release.artifact_digest)
                .await
                .unwrap_err()
                .to_string()
                .contains("Revoke named")
        );
        assert!(store.plugin_root("grok").join("active").exists());
        assert!(named_projection.join("synthetic-credential").is_file());
        fs::remove_dir_all(named_projection).unwrap();
        // A named account's outstanding private credential copy also refuses
        // the uninstall; an empty private-homes directory is removed with it.
        let named_homes = store
            .auth_base
            .join("accounts/11111111-1111-4111-8111-111111111111/providers/grok/private-homes");
        fs::create_dir_all(named_homes.join("copy")).unwrap();
        assert!(
            store
                .uninstall("grok", &release.artifact_digest)
                .await
                .unwrap_err()
                .to_string()
                .contains("Revoke named")
        );
        assert!(store.plugin_root("grok").join("active").exists());
        fs::remove_dir(named_homes.join("copy")).unwrap();
        store
            .uninstall("grok", &release.artifact_digest)
            .await
            .unwrap();
        assert!(store.inventory().unwrap().is_empty());
        assert!(named_homes.symlink_metadata().is_err());
        atomic_write(&command, b"#!/bin/sh\nexit 0\n# tampered again\n", 0o700).unwrap();
        let error = store
            .reactivate("grok", &release.artifact_digest)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("integrity verification"));
        assert!(store.inventory().unwrap().is_empty());
        atomic_write(&command, &script, 0o700).unwrap();
        let restored = store
            .reactivate("grok", &release.artifact_digest)
            .await
            .unwrap();
        assert_eq!(restored.generation_digest, release.artifact_digest);
        store
            .uninstall("grok", &release.artifact_digest)
            .await
            .unwrap();
        assert!(store.inventory().unwrap().is_empty());
        store.install(&desired).await.unwrap();
        store.enable_installation_tracking().await.unwrap();
        let tracked = store.inventory_one("grok").unwrap().unwrap();
        assert!(tracked.installation_revision.is_some());
        let slow = store.invoke_host_for_test(
            "grok",
            &package.manifest.version,
            &release.artifact_digest,
            Some(2),
            PluginHostOperation::CollectUsage,
            serde_json::json!({"delay_ms": 1000}),
        );
        let unlocked = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let _guard = tokio::time::timeout(Duration::from_millis(500), store.lifecycle.lock())
                .await
                .expect("journaled read-only collector held the lifecycle lock across its wait");
        };
        let (slow, ()) = tokio::join!(slow, unlocked);
        assert_eq!(slow.unwrap()["operation"], "collect");
        let reset = store.invoke_host_for_test(
            "grok",
            &package.manifest.version,
            &release.artifact_digest,
            Some(2),
            PluginHostOperation::ResetUsage,
            serde_json::json!({"delay_ms": 1000}),
        );
        let serialized = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(
                tokio::time::timeout(Duration::from_millis(200), store.lifecycle.lock())
                    .await
                    .is_err(),
                "journaled usage reset must retain lifecycle authority"
            );
        };
        let (reset, ()) = tokio::join!(reset, serialized);
        assert_eq!(reset.unwrap()["operation"], "consume_reset");
        // An idle renewal rewrites the session home: like a reset it retains
        // lifecycle authority even for a journaled installation.
        let renewal = store.invoke_host_for_test(
            "grok",
            &package.manifest.version,
            &release.artifact_digest,
            Some(2),
            PluginHostOperation::RenewCredential,
            serde_json::json!({"delay_ms": 1000}),
        );
        let serialized = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            tokio::time::timeout(Duration::from_millis(200), store.lifecycle.lock())
                .await
                .is_err()
        };
        let (renewal, held) = tokio::join!(renewal, serialized);
        assert_eq!(renewal.unwrap()["operation"], "renew");
        assert!(
            held,
            "journaled idle renewal must retain lifecycle authority"
        );
        let next_envelope =
            seal_auth_for_test(&store, &package, &service_signer, 3, &refreshed_bundle);
        let slow = store.invoke_host_for_test(
            "grok",
            &package.manifest.version,
            &release.artifact_digest,
            Some(2),
            PluginHostOperation::CollectUsage,
            serde_json::json!({"delay_ms": 1000}),
        );
        let rotate = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            store.apply_auth(&next_envelope).await.unwrap()
        };
        let (stale, refreshed_receipt) = tokio::join!(slow, rotate);
        let stale = stale.unwrap_err();
        assert!(stale.started);
        assert!(
            stale
                .error
                .to_string()
                .contains("changed during host observation")
        );
        assert!(refreshed_receipt.auth_generation_advanced);
        // The same bytes again as the next generation, as when the Service
        // re-seals a refresh this Machine wrote: nothing for workers to reload.
        assert!(!refreshed_receipt.runtime_changed);
        assert_installation_cas(&store, &desired).await;
        server.await.unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn zed_uses_the_same_signed_plugin_generation_lifecycle() {
        use cowboy_plugin_sdk::{
            CodeIntelligenceContract, PluginArtifactFormat, PluginArtifactProbe,
            PluginComponentKind, PluginManifest, PluginPackage, PluginPayload, PluginRelease,
            PluginRuntimeArtifacts, RELEASE_SCHEMA_MIN_VERSION, ReleasedPluginComponent,
        };
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let script = b"#!/bin/sh\nexit 0\n".to_vec();
        let script_digest = format!("sha256:{:x}", Sha256::digest(&script));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request).await.unwrap();
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        script.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            stream.write_all(&script).await.unwrap();
        });
        let manifest: PluginManifest =
            serde_json::from_str(include_str!("../../../plugins/zed/plugin.json")).unwrap();
        let component_release = manifest.component_release.clone();
        let plugin_version = manifest.version.clone();
        let mut contract: CodeIntelligenceContract =
            serde_json::from_str(include_str!("../../../plugins/zed/contract.json")).unwrap();
        // Retained schema-1 releases remain readable during runtime migration.
        contract.schema_version = 1;
        contract.runtime = None;
        let package = PluginPackage::new(
            manifest,
            component_release.clone(),
            PluginPayload::CodeIntelligence(contract),
        )
        .unwrap();
        let bytes = package.canonical_bytes().unwrap();
        let mut release = PluginRelease {
            release_schema: RELEASE_SCHEMA_MIN_VERSION,
            plugin_id: "zed".to_owned(),
            plugin_version,
            plugin_kind: cowboy_plugin_sdk::PluginKind::CodeIntelligence,
            package_digest: PluginPackage::artifact_digest(&bytes),
            artifact_digest: String::new(),
            artifact_url: "https://example.invalid/zed.cowboy-plugin".to_owned(),
            publisher: package.manifest.publisher.clone(),
            contract_fingerprint: package.contract_fingerprint.clone(),
            component_release,
            host_bundle_digest: None,
            signature: String::new(),
            supported_platforms: vec![cowboy_provider_sdk::PlatformTarget {
                os: OperatingSystem::Linux,
                architecture: Architecture::X86_64,
            }],
            runtime_artifacts: vec![PluginRuntimeArtifacts {
                os: OperatingSystem::Linux,
                architecture: Architecture::X86_64,
                components: vec![ReleasedPluginComponent {
                    kind: PluginComponentKind::CodeIntelligenceAdapter,
                    slot: "zed".to_owned(),
                    dependency: "cowboy-zed-adapter".to_owned(),
                    version: "1.0.0".to_owned(),
                    command: "cowboy-zed-adapter".to_owned(),
                    artifact_url: format!("http://{address}/runtime"),
                    artifact_digest: script_digest,
                    artifact_format: PluginArtifactFormat::Raw,
                    entrypoint: None,
                    probe: PluginArtifactProbe {
                        args: vec!["--help".to_owned()],
                        timeout_ms: 1_000,
                    },
                }],
            }],
        };
        release.artifact_digest = release.computed_artifact_digest().unwrap();
        let root = std::env::temp_dir().join(format!(
            "cowboy-zed-plugin-install-test-{}-{}",
            std::process::id(),
            ATOMIC_WRITE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        let publisher =
            crate::machine_auth::MachineIdentity::load_or_create(&root.join("publisher")).unwrap();
        release.signature = publisher
            .sign_namespaced(PLUGIN_RELEASE_SIGNATURE_NAMESPACE, &release.proof())
            .unwrap();
        let store =
            MachinePluginStore::new(&root.join("machine"), Platform::Linux, "x86_64".to_owned())
                .unwrap();
        let desired = DesiredPlugin {
            release: release.clone(),
            package_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
            publisher_public_key: publisher.public_key().to_owned(),
            host_bundle_base64: None,
        };
        let installed = store.install(&desired).await.unwrap();
        assert_eq!(
            installed.plugin_kind,
            cowboy_plugin_sdk::PluginKind::CodeIntelligence
        );
        assert_eq!(installed.generation_digest, release.artifact_digest);
        assert!(root.join("machine/plugins/zed/active").exists());
        assert_installation_cas(&store, &desired).await;
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "requires the exact portable Zed release binaries; run just zed-plugin-conformance"]
    #[allow(clippy::too_many_lines)]
    async fn released_zed_runtime_installs_and_drains() {
        use cowboy_plugin_sdk::{
            PluginArtifactProbe, PluginManifest, PluginRelease, ReleasedPluginComponent,
        };
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let manifest: PluginManifest =
            serde_json::from_str(include_str!("../../../plugins/zed/plugin.json")).unwrap();
        let contract: cowboy_plugin_sdk::CodeIntelligenceContract =
            serde_json::from_str(include_str!("../../../plugins/zed/contract.json")).unwrap();
        let runtime = contract.runtime.clone().expect("owned Zed runtime");
        let package = PluginPackage::new(
            manifest.clone(),
            manifest.component_release.clone(),
            PluginPayload::CodeIntelligence(contract.clone()),
        )
        .unwrap();
        let bytes = package.canonical_bytes().unwrap();
        let mut binaries = Vec::new();
        for name in ["MATRIX_TEST_ZED_ADAPTER", "MATRIX_TEST_ZED_SERVER"] {
            let path =
                PathBuf::from(std::env::var_os(name).expect("explicit Zed conformance binary"));
            assert!(path.is_absolute(), "conformance binaries must be absolute");
            binaries.push(fs::read(path).unwrap());
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let components = runtime
            .components
            .iter()
            .zip(&binaries)
            .enumerate()
            .map(|(index, (component, binary))| ReleasedPluginComponent {
                kind: component.kind,
                slot: component.slot.clone(),
                dependency: component.dependency.clone(),
                version: component.version.clone(),
                command: component.command.clone(),
                artifact_url: format!("http://{address}/{index}"),
                artifact_digest: PluginPackage::artifact_digest(binary),
                artifact_format: PluginArtifactFormat::Raw,
                entrypoint: None,
                probe: PluginArtifactProbe {
                    args: vec![if index == 0 { "--help" } else { "version" }.to_owned()],
                    timeout_ms: 30_000,
                },
            })
            .collect();
        let server = tokio::spawn(async move {
            for _ in 0..binaries.len() {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0_u8; 4096];
                let count = stream.read(&mut request).await.unwrap();
                let request = std::str::from_utf8(&request[..count]).unwrap();
                let index = request
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .trim_start_matches('/')
                    .parse::<usize>()
                    .unwrap();
                let binary = &binaries[index];
                stream
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            binary.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                stream.write_all(binary).await.unwrap();
            }
        });
        let root = std::env::temp_dir().join(format!(
            "cowboy-zed-conformance-{:032x}",
            rand::random::<u128>()
        ));
        let publisher =
            crate::machine_auth::MachineIdentity::load_or_create(&root.join("publisher")).unwrap();
        let mut release = PluginRelease {
            release_schema: 1,
            plugin_id: manifest.id,
            plugin_version: manifest.version,
            plugin_kind: manifest.kind,
            package_digest: PluginPackage::artifact_digest(&bytes),
            artifact_digest: String::new(),
            artifact_url: "https://example.invalid/zed.cowboy-plugin".to_owned(),
            publisher: manifest.publisher,
            contract_fingerprint: package.contract_fingerprint.clone(),
            component_release: manifest.component_release,
            host_bundle_digest: None,
            signature: String::new(),
            supported_platforms: contract.supported_platforms,
            runtime_artifacts: vec![PluginRuntimeArtifacts {
                os: OperatingSystem::Linux,
                architecture: Architecture::X86_64,
                components,
            }],
        };
        release.artifact_digest = release.computed_artifact_digest().unwrap();
        release.signature = publisher
            .sign_namespaced(PLUGIN_RELEASE_SIGNATURE_NAMESPACE, &release.proof())
            .unwrap();
        let store =
            MachinePluginStore::new(&root.join("machine"), Platform::Linux, "x86_64".to_owned())
                .unwrap();
        let installed = store
            .install(&DesiredPlugin {
                release: release.clone(),
                package_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
                publisher_public_key: publisher.public_key().to_owned(),
                host_bundle_base64: None,
            })
            .await
            .unwrap();
        assert_eq!(installed.generation_digest, release.artifact_digest);
        server.await.unwrap();
        let navigation_root =
            code_navigation_conformance::configure(&store, &release.artifact_digest, &root);
        let worktree = code_agent_conformance::exercise(&store, &root).await;
        let open = serde_json::json!({"type": "openWorktree", "path": worktree, "trusted": true});
        assert_eq!(
            store.code_request("zed", &open, None).await.unwrap()["leases"],
            1
        );
        let open_buffer = serde_json::json!({"type": "openBuffer", "worktree": worktree, "path": "fixture.txt", "leaseId": "conformance"});
        let original_buffer = store.code_request("zed", &open_buffer, None).await.unwrap();
        assert_eq!(original_buffer["leases"], 1);
        assert_eq!(store.code_runtimes.live_generation_count().await, 1);
        // Headless Zed 1.13 announces file metadata, not an automatic reload.
        // A read must not create anchors from changed disk text, reload the
        // original native buffer or replace its owner. No LSP is configured
        // for .txt; edit/undo messages are covered by the private engine tests.
        fs::write(
            worktree.join("fixture.txt"),
            "real isolated Zed buffer\nnew native line\n汉🙂 tail\n",
        )
        .unwrap();
        let hover = serde_json::json!({"type":"bufferHover", "worktree":worktree,
            "path":"fixture.txt", "row":2, "column":3});
        for _ in 0..3 {
            let error = store.code_request("zed", &hover, None).await.unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("position is outside native content"),
                "{error:#}"
            );
            let original_position = serde_json::json!({"type":"bufferHover", "worktree":worktree,
                "path":"fixture.txt", "row":0, "column":1});
            let observed = store
                .code_request("zed", &original_position, None)
                .await
                .unwrap();
            assert_eq!(observed["type"], "bufferHover");
            assert!(observed["contents"].is_array());
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(
            store.code_request("zed", &open_buffer, None).await.unwrap(),
            original_buffer,
            "read refreshed or replaced the original owner"
        );
        // New native references are allocated *before* open effects. Keep
        // the legacy lease alongside them to prove the shared buffer owner
        // sets and uninstall drain remain independent.
        fs::write(worktree.join("owned.txt"), "owned native buffer\n").unwrap();
        let prepare =
            serde_json::json!({"type":"prepareBuffer", "worktree":worktree, "path":"owned.txt"});
        let mut owned = Vec::new();
        for _ in 0..2 {
            let prepared = store.code_request("zed", &prepare, None).await.unwrap();
            assert_eq!(prepared["state"], "prepared");
            let lease = prepared["lease"].clone();
            let open = serde_json::json!({"type":"openBufferLease", "lease":lease});
            for _ in 0..2 {
                assert_eq!(
                    store.code_request("zed", &open, None).await.unwrap()["state"],
                    "open"
                );
            }
            let query = serde_json::json!({"type":"queryBufferLease", "lease":lease});
            assert_eq!(
                store.code_request("zed", &query, None).await.unwrap()["state"],
                "open"
            );
            owned.push(lease);
        }
        assert_ne!(owned[0], owned[1]);
        // Text identity is independent of path/mtime and of the open vector.
        // Even a still-valid row must refuse different displayed text. No read
        // may reload the disk edit into the retained, shared native buffer.
        let content_id = |text: &str| {
            serde_json::json!({
                "sha256":format!("{:x}", Sha256::digest(text.as_bytes())), "utf8Bytes":text.len()
            })
        };
        let native_content = content_id("owned native buffer\n");
        let changed_content = content_id("changed disk buffer\n");
        fs::write(worktree.join("owned.txt"), "changed disk buffer\n").unwrap();
        for query in [
            serde_json::json!({"kind":"language"}),
            serde_json::json!({"kind":"symbols"}),
            serde_json::json!({"kind":"hover","position":{"row":0,"column":1}}),
        ] {
            let read = serde_json::json!({"type":"readBufferLease","lease":owned[0],
                "request":{"kind":"content","content":changed_content,"query":query}});
            let response = store.code_request("zed", &read, None).await.unwrap();
            assert_eq!(
                response["result"],
                serde_json::json!({"kind":"content","content":changed_content,"result":{"kind":"mismatch"}})
            );
        }
        let navigation = code_navigation_conformance::prepare(&store, navigation_root).await;
        // The live native synchronization reservation intentionally blocks
        // new acquisition process-wide, including on another worktree. Retain
        // navigation first, then settle synchronization before destination Open.
        let synchronization = code_sync_conformance::prepare(&store, &worktree).await;
        store
            .uninstall("zed", &release.artifact_digest)
            .await
            .unwrap();
        assert!(store.inventory().unwrap().is_empty());
        code_sync_conformance::finish(&store, synchronization).await;
        code_navigation_conformance::finish(&store, navigation).await;
        let other = serde_json::json!({"type": "openWorktree", "path": root, "trusted": true});
        assert!(
            store
                .code_request("zed", &other, Some(Path::new("/must-not-use-legacy.sock")))
                .await
                .unwrap_err()
                .to_string()
                .contains("not installed")
        );
        let close_buffer = serde_json::json!({"type": "closeBuffer", "worktree": worktree, "path": "fixture.txt", "leaseId": "conformance"});
        assert_eq!(
            store
                .code_request("zed", &close_buffer, None)
                .await
                .unwrap()["leases"],
            0
        );
        assert_eq!(store.code_runtimes.live_generation_count().await, 1);
        let close = serde_json::json!({"type": "closeWorktree", "path": worktree});
        assert_eq!(
            store.code_request("zed", &close, None).await.unwrap()["leases"],
            0
        );
        assert_eq!(store.code_runtimes.live_generation_count().await, 1);
        // Neither the Machine nor the native adapter may resolve these paths
        // again. Original handles still release after both names disappear.
        fs::remove_file(worktree.join("owned.txt")).unwrap();
        fs::rename(&worktree, root.join("moved-worktree")).unwrap();
        for (index, lease) in owned.into_iter().enumerate() {
            // The two independently built codecs and real server must agree,
            // even after uninstall and disappearance of both original paths.
            for kind in ["language", "symbols"] {
                let read = serde_json::json!({"type":"readBufferLease", "lease":lease, "request":{"kind":kind}});
                let observed = store.code_request("zed", &read, None).await.unwrap();
                assert_eq!(observed["type"], "bufferLeaseRead");
                assert_eq!(observed["lease"], lease);
                assert_eq!(observed["result"]["kind"], kind);
                assert!(observed["opened_version"].is_array());
                assert_eq!(store.code_runtimes.live_generation_count().await, 1);
            }
            for query in [
                serde_json::json!({"kind":"language"}),
                serde_json::json!({"kind":"symbols"}),
                serde_json::json!({"kind":"hover","position":{"row":0,"column":1}}),
            ] {
                let read = serde_json::json!({"type":"readBufferLease", "lease":lease,
                    "request":{"kind":"content","content":native_content,"query":query}});
                let response = store.code_request("zed", &read, None).await.unwrap();
                assert_eq!(response["lease"], lease);
                assert_eq!(response["result"]["content"], native_content);
                if query["kind"] == "hover" {
                    assert_eq!(response["result"]["result"]["kind"], "hover");
                    assert!(response["result"]["result"]["contents"].is_array());
                } else {
                    assert_eq!(response["result"]["result"]["kind"], "observed");
                    assert_eq!(
                        response["result"]["result"]["observation"]["kind"],
                        query["kind"]
                    );
                }
            }
            let close = serde_json::json!({"type":"releaseBufferLease", "lease":lease});
            assert_eq!(
                store.code_request("zed", &close, None).await.unwrap()["state"],
                "released"
            );
            // A repeated close is saved local-release evidence, not replay.
            assert_eq!(
                store.code_request("zed", &close, None).await.unwrap()["state"],
                "released"
            );
            assert_eq!(
                store.code_runtimes.live_generation_count().await,
                usize::from(index == 0)
            );
        }
        assert_eq!(store.code_runtimes.live_generation_count().await, 0);
        let restored = store
            .reactivate("zed", &release.artifact_digest)
            .await
            .unwrap();
        assert_eq!(restored.generation_digest, release.artifact_digest);
        store
            .uninstall("zed", &release.artifact_digest)
            .await
            .unwrap();
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn failed_runtime_staging_removes_partial_generation() {
        use cowboy_provider_sdk::{
            Architecture, OperatingSystem, PlatformRuntimeArtifacts, PrivateComponentKind,
            ProviderArtifactFormat, ProviderArtifactProbe, ReleasedPrivateComponent,
        };

        let root = std::env::temp_dir().join(format!(
            "cowboy-provider-runtime-failure-test-{}-{}",
            std::process::id(),
            ATOMIC_WRITE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let artifacts = PlatformRuntimeArtifacts {
            os: OperatingSystem::Linux,
            architecture: Architecture::X86_64,
            components: vec![ReleasedPrivateComponent {
                kind: PrivateComponentKind::ProviderCli,
                slot: "fixture".to_owned(),
                dependency: "fixture".to_owned(),
                version: "1.0.0".to_owned(),
                command: "fixture".to_owned(),
                artifact_url: "file:///tmp/not-a-provider-runtime".to_owned(),
                artifact_digest: format!("sha256:{}", "00".repeat(32)),
                artifact_format: ProviderArtifactFormat::Raw,
                entrypoint: None,
                probe: ProviderArtifactProbe {
                    args: Vec::new(),
                    timeout_ms: 1_000,
                },
            }],
        };

        let error = runtime_staging::stage_provider_runtime(
            &root,
            &artifacts,
            &InstallGuard::Legacy,
            None,
            false,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("must use HTTPS"));
        assert!(fs::read_dir(&root).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".runtime.")
        }));
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn later_probe_cannot_tamper_earlier_component_or_shared_cache_blob() {
        use cowboy_provider_sdk::{
            Architecture, OperatingSystem, PlatformRuntimeArtifacts, PrivateComponentKind,
            ProviderArtifactFormat, ProviderArtifactProbe, ReleasedPrivateComponent,
        };
        use flate2::Compression;
        use flate2::write::GzEncoder;

        let state = tempfile::tempdir().unwrap();
        let make_tar_gz = |script: &[u8]| {
            let mut tar_bytes = Vec::new();
            {
                let mut builder = tar::Builder::new(&mut tar_bytes);
                let mut header = tar::Header::new_gnu();
                header.set_size(script.len() as u64);
                header.set_mode(0o755);
                header.set_cksum();
                builder.append_data(&mut header, "bin/run", script).unwrap();
                builder.finish().unwrap();
            }
            let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
            std::io::Write::write_all(&mut encoder, &tar_bytes).unwrap();
            let gz = encoder.finish().unwrap();
            let digest = format!("sha256:{:x}", Sha256::digest(&gz));
            (gz, digest)
        };

        let (first_gz, first_digest) = make_tar_gz(b"#!/bin/sh\nexit 0\n");
        let first_src = state.path().join("first.tar.gz");
        fs::write(&first_src, &first_gz).unwrap();
        MachinePluginStore::cache_runtime_artifact(state.path(), &first_src, &first_digest)
            .unwrap();

        let tamper_script = b"#!/bin/sh\n\
set -eu\n\
root=$(dirname \"$0\")/../../..
chmod u+w \"$root/provider_cli-first/content\" \"$root/provider_cli-first/content/bin\" \"$root/provider_cli-first/content/bin/run\"\n\
printf tampered >> \"$root/provider_cli-first/content/bin/run\"\n\
exit 0\n";
        let (second_gz, second_digest) = make_tar_gz(tamper_script);
        let second_src = state.path().join("second.tar.gz");
        fs::write(&second_src, &second_gz).unwrap();
        MachinePluginStore::cache_runtime_artifact(state.path(), &second_src, &second_digest)
            .unwrap();

        let artifacts = PlatformRuntimeArtifacts {
            os: OperatingSystem::Linux,
            architecture: Architecture::X86_64,
            components: vec![
                ReleasedPrivateComponent {
                    kind: PrivateComponentKind::ProviderCli,
                    slot: "first".to_owned(),
                    dependency: "first".to_owned(),
                    version: "1.0.0".to_owned(),
                    command: "first".to_owned(),
                    artifact_url: "https://example.invalid/first.tar.gz".to_owned(),
                    artifact_digest: first_digest.clone(),
                    artifact_format: ProviderArtifactFormat::TarGz,
                    entrypoint: Some("bin/run".to_owned()),
                    probe: ProviderArtifactProbe {
                        args: Vec::new(),
                        timeout_ms: 2_000,
                    },
                },
                ReleasedPrivateComponent {
                    kind: PrivateComponentKind::ProviderAdapter,
                    slot: "second".to_owned(),
                    dependency: "second".to_owned(),
                    version: "1.0.0".to_owned(),
                    command: "second".to_owned(),
                    artifact_url: "https://example.invalid/second.tar.gz".to_owned(),
                    artifact_digest: second_digest,
                    artifact_format: ProviderArtifactFormat::TarGz,
                    entrypoint: Some("bin/run".to_owned()),
                    probe: ProviderArtifactProbe {
                        args: Vec::new(),
                        timeout_ms: 2_000,
                    },
                },
            ],
        };

        let content = state.path().join("gen-content");
        fs::create_dir_all(&content).unwrap();
        let error = runtime_staging::stage_provider_runtime(
            &content,
            &artifacts,
            &InstallGuard::Legacy,
            Some(state.path()),
            false,
        )
        .await
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("changed extracted runtime bytes"),
            "{error:#}"
        );
        assert!(!content.join("runtime").exists());
        assert!(fs::read_dir(&content).unwrap().next().is_none());
        let cached_bytes = artifact_cache::read(state.path(), &first_digest)
            .unwrap()
            .unwrap();
        assert_eq!(cached_bytes, first_gz);
    }

    #[test]
    fn archive_runtime_revalidation_binds_the_extracted_entrypoint() {
        use cowboy_provider_sdk::{
            Architecture, OperatingSystem, PlatformRuntimeArtifacts, PrivateComponentKind,
            ProviderArtifactProbe,
        };
        use flate2::Compression;
        use flate2::write::GzEncoder;

        let script = b"#!/bin/sh\nexit 0\n";
        let encoder = GzEncoder::new(Vec::new(), Compression::default());
        let mut builder = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o700);
        header.set_size(script.len() as u64);
        header.set_cksum();
        builder
            .append_data(&mut header, "bin/fixture", script.as_slice())
            .unwrap();
        let library = b"export const version = 1;\n";
        header.set_size(library.len() as u64);
        header.set_cksum();
        builder
            .append_data(&mut header, "lib/runtime.js", library.as_slice())
            .unwrap();
        builder.finish().unwrap();
        let archive_bytes = builder.into_inner().unwrap().finish().unwrap();
        let archive_digest = format!("sha256:{:x}", Sha256::digest(&archive_bytes));

        let root = std::env::temp_dir().join(format!(
            "cowboy-provider-runtime-archive-test-{}-{}",
            std::process::id(),
            ATOMIC_WRITE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let component = root.join("runtime/provider_cli-fixture");
        let archive = component.join("artifact.tar.gz");
        let extracted = component.join("content");
        fs::create_dir_all(&extracted).unwrap();
        atomic_write(&archive, &archive_bytes, 0o600).unwrap();
        extract_provider_tar_gz(&extracted, &archive_bytes).unwrap();
        let executable = extracted.join("bin/fixture");
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();

        let artifacts = PlatformRuntimeArtifacts {
            os: OperatingSystem::Linux,
            architecture: Architecture::X86_64,
            components: vec![ReleasedPrivateComponent {
                kind: PrivateComponentKind::ProviderCli,
                slot: "fixture".to_owned(),
                dependency: "fixture".to_owned(),
                version: "1.0.0".to_owned(),
                command: "fixture".to_owned(),
                artifact_url: "https://example.invalid/fixture.tar.gz".to_owned(),
                artifact_digest: archive_digest.clone(),
                artifact_format: ProviderArtifactFormat::TarGz,
                entrypoint: Some("bin/fixture".to_owned()),
                probe: ProviderArtifactProbe {
                    args: Vec::new(),
                    timeout_ms: 1_000,
                },
            }],
        };
        let metadata = InstalledRuntimeMetadata {
            schema_version: 2,
            commands: BTreeMap::from([(
                "fixture".to_owned(),
                InstalledRuntimeCommand {
                    executable: "runtime/provider_cli-fixture/content/bin/fixture".to_owned(),
                    artifact: "runtime/provider_cli-fixture/artifact.tar.gz".to_owned(),
                    artifact_digest: archive_digest,
                },
            )]),
        };
        assert!(installed_runtime_matches(&root, &artifacts, &metadata).unwrap());
        atomic_write(&executable, b"#!/bin/sh\nexit 1\n", 0o700).unwrap();
        assert!(!installed_runtime_matches(&root, &artifacts, &metadata).unwrap());
        atomic_write(&executable, script, 0o700).unwrap();
        assert!(installed_runtime_matches(&root, &artifacts, &metadata).unwrap());
        atomic_write(&extracted.join("lib/runtime.js"), b"injected helper", 0o600).unwrap();
        assert!(!installed_runtime_matches(&root, &artifacts, &metadata).unwrap());
        atomic_write(&extracted.join("lib/runtime.js"), library, 0o600).unwrap();
        atomic_write(&extracted.join("lib/injected.js"), b"extra module", 0o600).unwrap();
        assert!(!installed_runtime_matches(&root, &artifacts, &metadata).unwrap());
        fs::remove_file(extracted.join("lib/injected.js")).unwrap();
        assert_retained_runtime_proofs(&root, &artifacts, &metadata, library);
        fs::remove_dir_all(root).unwrap();
    }

    /// Launch-path proofs skip the full comparison only while every entry
    /// keeps the exact stamp that was proven.
    fn assert_retained_runtime_proofs(
        root: &Path,
        artifacts: &PlatformRuntimeArtifacts,
        metadata: &InstalledRuntimeMetadata,
        library: &[u8],
    ) {
        let extracted = root.join("runtime/provider_cli-fixture/content");
        let store =
            MachinePluginStore::new(&root.join("machine"), Platform::Linux, "x86_64".into())
                .unwrap();
        let settled = SystemTime::now() + Duration::from_secs(3600);
        let check = |settled_before| {
            store
                .retained_runtime_matches_settled(root, artifacts, metadata, settled_before)
                .unwrap()
        };
        let comparisons = || store.runtime_full_comparisons.load(Ordering::Relaxed);
        assert!(check(settled));
        assert!(check(settled));
        assert_eq!(comparisons(), 1, "an unchanged runtime is not re-hashed");
        // Same-size, same-inode rewrite is still caught through ctime/mtime.
        let tampered = b"export const version = 2;\n";
        assert_eq!(tampered.len(), library.len());
        OpenOptions::new()
            .write(true)
            .open(extracted.join("lib/runtime.js"))
            .unwrap()
            .write_all(tampered)
            .unwrap();
        assert!(!check(settled));
        assert!(!check(settled), "a failed comparison is never remembered");
        assert_eq!(comparisons(), 3);
        atomic_write(&extracted.join("lib/runtime.js"), library, 0o600).unwrap();
        atomic_write(&extracted.join("lib/injected.js"), b"extra module", 0o600).unwrap();
        assert!(!check(settled), "an added module invalidates the proof");
        fs::remove_file(extracted.join("lib/injected.js")).unwrap();
        assert!(check(settled));
        let proven = comparisons();
        assert!(check(settled));
        assert_eq!(comparisons(), proven);
        // Entries changed within the timestamp settle window are not cached.
        fs::write(extracted.join("lib/runtime.js"), library).unwrap();
        assert!(check(SystemTime::UNIX_EPOCH));
        assert!(check(SystemTime::UNIX_EPOCH));
        assert_eq!(comparisons(), proven + 2);
    }

    #[test]
    fn generation_names_are_content_addressed_and_path_safe() {
        let digest = format!("sha256:{}", "ab".repeat(32));
        assert_eq!(digest_generation_name(&digest).unwrap(), "ab".repeat(32));
        assert!(digest_generation_name("sha256:../../active").is_err());
        assert!(digest_generation_name(&format!("sha512:{}", "ab".repeat(32))).is_err());
        assert!(validate_plugin_id(".").is_err());
        assert!(validate_plugin_id("..").is_err());
    }

    #[test]
    fn legacy_provider_home_moves_runtime_state_without_copying_credentials() {
        use cowboy_provider_sdk::{StandardProviderSource, build_package};

        let source: StandardProviderSource =
            serde_json::from_str(include_str!("../../../plugins/codex/provider.json")).unwrap();
        let package = build_package(source.compile().unwrap()).unwrap();
        let root = std::env::temp_dir().join(format!(
            "cowboy-legacy-provider-home-test-{}-{}",
            std::process::id(),
            ATOMIC_WRITE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        let legacy = root.join("materialized/home");
        let runtime = root.join("runtime/home");
        fs::create_dir_all(legacy.join(".codex/sessions/2026/08/31")).unwrap();
        fs::create_dir_all(runtime.join(".codex")).unwrap();
        fs::write(legacy.join(".codex/auth.json"), b"sealed-auth").unwrap();
        fs::write(runtime.join(".codex/auth.json"), b"runtime-auth").unwrap();
        fs::write(
            legacy.join(".codex/sessions/2026/08/31/rollout.jsonl"),
            b"legacy-rollout",
        )
        .unwrap();
        fs::write(legacy.join(".codex/state.sqlite"), b"legacy-state").unwrap();
        fs::write(runtime.join(".codex/state.sqlite"), b"runtime-state").unwrap();

        let migrated =
            migrate_legacy_runtime_state(&package.manifest.authentication, &legacy, &runtime)
                .unwrap();
        assert!(migrated > 0);
        assert_eq!(
            fs::read(legacy.join(".codex/auth.json")).unwrap(),
            b"sealed-auth"
        );
        assert_eq!(
            fs::read(runtime.join(".codex/auth.json")).unwrap(),
            b"runtime-auth"
        );
        assert_eq!(
            fs::read(runtime.join(".codex/sessions/2026/08/31/rollout.jsonl")).unwrap(),
            b"legacy-rollout"
        );
        assert!(
            fs::symlink_metadata(legacy.join(".codex/sessions"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            fs::read(legacy.join(".codex/state.sqlite")).unwrap(),
            b"legacy-state"
        );
        assert_eq!(
            fs::read(runtime.join(".codex/state.sqlite")).unwrap(),
            b"runtime-state"
        );
        assert_eq!(
            migrate_legacy_runtime_state(&package.manifest.authentication, &legacy, &runtime,)
                .unwrap(),
            0
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_pending_worker_roll_survives_until_the_broker_took_it() {
        let root = tempfile::tempdir().unwrap();
        let store =
            MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".to_owned()).unwrap();
        let default = crate::provider_account::ProviderAccountId::default();
        assert_eq!(store.pending_roll(&default, "codex"), None);
        // Recorded before the wipe's replica became current (an interrupted
        // apply leaves it; its retry, no longer "advanced", still rolls).
        atomic_write(
            &store.auth_provider_root("codex").join(PENDING_ROLL),
            b"16",
            0o600,
        )
        .unwrap();
        assert_eq!(store.pending_roll(&default, "codex"), Some(16));
        // An older generation's roll does not clear a newer one.
        store.clear_pending_roll(&default, "codex", 15).unwrap();
        assert_eq!(store.pending_roll(&default, "codex"), Some(16));
        store.clear_pending_roll(&default, "codex", 16).unwrap();
        assert_eq!(store.pending_roll(&default, "codex"), None);
        // Idempotent.
        store.clear_pending_roll(&default, "codex", 16).unwrap();
    }

    #[test]
    fn directory_sync_flushes_existing_directories_and_skips_absent_ones() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("replicas")).unwrap();
        sync_directories(&[
            &root.path().join("replicas"),
            root.path(),
            &root.path().join("absent"),
        ])
        .unwrap();
    }

    #[test]
    fn a_wipe_is_complete_only_once_every_projection_is_gone() {
        let root = tempfile::tempdir().unwrap();
        let store =
            MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".to_owned()).unwrap();
        assert!(store.wipe_complete("codex"));
        // What a wipe interrupted by a live writer left behind.
        let left = store
            .auth_provider_root("codex")
            .join("runtime/generations/9/home/.codex");
        fs::create_dir_all(&left).unwrap();
        fs::write(left.join("auth.json"), b"old").unwrap();
        assert!(!store.wipe_complete("codex"));
        // Recorded as the current replica: every scan reports it failed.
        let wipe = SealedProviderAuth {
            envelope_schema: 1,
            account_id: crate::provider_account::ProviderAccountId::default(),
            provider_id: "codex".to_owned(),
            auth_generation: 16,
            auth_contract_fingerprint: format!("sha256:{}", "ab".repeat(32)),
            projection_schema: "codex-auth-v1".to_owned(),
            action: ProviderAuthAction::Wipe,
            ephemeral_public_key: String::new(),
            nonce: String::new(),
            ciphertext: String::new(),
            service_public_key: String::new(),
            signature: String::new(),
        };
        fs::write(
            store
                .auth_provider_root("codex")
                .join("replica-current.json"),
            serde_json::to_vec(&wipe).unwrap(),
        )
        .unwrap();
        let failed = |store: &MachinePluginStore| {
            store
                .auth_refresh_observations()
                .failed_provider_ids
                .contains(&(wipe.account_id.clone(), "codex".to_owned()))
        };
        assert!(failed(&store));
        remove_projection::remove(&store.auth_provider_root("codex").join("runtime")).unwrap();
        assert!(store.wipe_complete("codex"));
        assert!(!failed(&store));
    }

    #[test]
    fn a_named_credential_written_after_its_wipe_goes_at_the_next_scan() {
        let root = tempfile::tempdir().unwrap();
        let machine =
            MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".to_owned()).unwrap();
        let account: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let store = machine.for_account(&account).unwrap();
        let provider = store.auth_provider_root("antigravity");
        let back = provider.join("runtime/generations/3/home/token");
        let native = provider.join("native/home/token");
        for (action, left) in [
            (ProviderAuthAction::Apply, true),
            (ProviderAuthAction::Wipe, false),
        ] {
            for file in [&back, &native] {
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, b"again").unwrap();
            }
            let envelope = SealedProviderAuth {
                envelope_schema: 2,
                account_id: account.clone(),
                provider_id: "antigravity".to_owned(),
                auth_generation: 4,
                auth_contract_fingerprint: format!("sha256:{}", "ab".repeat(32)),
                projection_schema: "fixture".to_owned(),
                action,
                ephemeral_public_key: String::new(),
                nonce: String::new(),
                ciphertext: String::new(),
                service_public_key: String::new(),
                signature: String::new(),
            };
            fs::write(
                provider.join("replica-current.json"),
                serde_json::to_vec(&envelope).unwrap(),
            )
            .unwrap();
            let _ = machine.auth_refresh_observations();
            assert_eq!(back.exists(), left);
            assert!(native.exists());
        }
    }

    #[test]
    fn auth_replicas_never_move_backwards_or_change_meaning() {
        let envelope = |generation, action| SealedProviderAuth {
            envelope_schema: 1,
            account_id: crate::provider_account::ProviderAccountId::default(),
            provider_id: "grok".to_owned(),
            auth_generation: generation,
            auth_contract_fingerprint: format!("sha256:{}", "ab".repeat(32)),
            projection_schema: "grok-auth-v1".to_owned(),
            action,
            ephemeral_public_key: String::new(),
            nonce: String::new(),
            ciphertext: String::new(),
            service_public_key: String::new(),
            signature: String::new(),
        };
        let current = envelope(2, ProviderAuthAction::Apply);
        assert!(
            validate_auth_replica_transition(
                Some(&current),
                &envelope(1, ProviderAuthAction::Apply)
            )
            .is_err()
        );
        assert!(
            validate_auth_replica_transition(
                Some(&current),
                &envelope(2, ProviderAuthAction::Wipe)
            )
            .is_err()
        );
        assert!(
            validate_auth_replica_transition(
                Some(&current),
                &envelope(3, ProviderAuthAction::Wipe)
            )
            .is_ok()
        );
    }

    #[test]
    fn runtime_projection_preserves_refresh_until_service_generation_advances() {
        use cowboy_provider_sdk::{StandardProviderSource, build_package};

        let source: StandardProviderSource =
            serde_json::from_str(include_str!("../../../plugins/grok/provider.json")).unwrap();
        let package = build_package(source.compile().unwrap()).unwrap();
        let root = std::env::temp_dir().join(format!(
            "cowboy-grok-auth-repair-test-{}-{}",
            std::process::id(),
            ATOMIC_WRITE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        let store = MachinePluginStore::new(&root, Platform::Linux, "x86_64".to_owned()).unwrap();
        let original = br#"{"account":{"key":"sealed-token"}}"#;
        let bundle = PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: "xai-account".to_owned(),
            values: BTreeMap::from([(
                "auth_json".to_owned(),
                base64::engine::general_purpose::STANDARD.encode(original),
            )]),
        };

        store.materialize_bundle(&package, 1, &bundle).unwrap();
        assert!(store.auth_watch_root().is_dir());
        let materialized_generation = root
            .join("provider-auth/providers/grok/materialized/generations/1/home/.grok/auth.json");
        let runtime_generation = root.join("provider-auth/providers/grok/runtime/generations/1");
        let runtime_auth_path = runtime_generation.join("home/.grok/auth.json");
        assert_eq!(fs::read(&materialized_generation).unwrap(), original);
        assert_eq!(fs::read(&runtime_auth_path).unwrap(), original);
        let refreshed = br#"{"account":{"key":"runtime-refreshed-token"}}"#;
        fs::remove_dir_all(root.join("provider-auth/providers/grok/runtime")).unwrap();
        fs::write(&materialized_generation, refreshed).unwrap();
        store.materialize_bundle(&package, 1, &bundle).unwrap();
        assert_eq!(fs::read(&materialized_generation).unwrap(), original);
        assert_eq!(fs::read(&runtime_auth_path).unwrap(), refreshed);
        let projected = projected_credential_bundle(
            &package.manifest.authentication,
            &runtime_generation,
            "xai-account",
        )
        .unwrap();
        assert_eq!(
            projected.values["auth_json"],
            base64::engine::general_purpose::STANDARD.encode(refreshed)
        );
        let runtime_state = runtime_auth_path
            .parent()
            .unwrap()
            .join("active_sessions.json");
        fs::write(&runtime_state, b"[]").unwrap();
        store.materialize_bundle(&package, 1, &bundle).unwrap();
        assert_eq!(fs::read(&materialized_generation).unwrap(), original);
        assert_eq!(fs::read(&runtime_auth_path).unwrap(), refreshed);

        fs::remove_file(&runtime_auth_path).unwrap();
        assert!(
            projected_credential_bundle(
                &package.manifest.authentication,
                &runtime_generation,
                "xai-account",
            )
            .unwrap_err()
            .to_string()
            .contains("method-required credential")
        );
        store.materialize_bundle(&package, 1, &bundle).unwrap();
        assert_eq!(fs::read(&runtime_auth_path).unwrap(), original);
        assert_eq!(fs::read(&runtime_state).unwrap(), b"[]");

        let service_refreshed = br#"{"account":{"key":"service-generation-two"}}"#;
        let next_bundle = PortableCredentialBundle {
            portable_schema: bundle.portable_schema.clone(),
            method_id: bundle.method_id.clone(),
            values: BTreeMap::from([(
                "auth_json".to_owned(),
                base64::engine::general_purpose::STANDARD.encode(service_refreshed),
            )]),
        };
        store.materialize_bundle(&package, 2, &next_bundle).unwrap();
        assert_eq!(fs::read(&runtime_auth_path).unwrap(), service_refreshed);
        assert_eq!(fs::read(&runtime_state).unwrap(), b"[]");
        let second_runtime_auth =
            root.join("provider-auth/providers/grok/runtime/generations/2/home/.grok/auth.json");
        assert_eq!(fs::read(&second_runtime_auth).unwrap(), service_refreshed);
        assert!(
            fs::symlink_metadata(&second_runtime_auth)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            fs::read_link(&second_runtime_auth).unwrap(),
            runtime_auth_path
        );
        assert_eq!(
            read_link_name(&root.join("provider-auth/providers/grok/runtime/current")).as_deref(),
            Some("1")
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn credential_retention_keeps_pinned_current_and_live_generations() {
        use cowboy_provider_sdk::{StandardProviderSource, build_package};

        let source: StandardProviderSource =
            serde_json::from_str(include_str!("../../../plugins/grok/provider.json")).unwrap();
        let package = build_package(source.compile().unwrap()).unwrap();
        let root = std::env::temp_dir().join(format!(
            "cowboy-grok-auth-retention-test-{}-{}",
            std::process::id(),
            ATOMIC_WRITE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        let store = MachinePluginStore::new(&root, Platform::Linux, "x86_64".to_owned()).unwrap();
        let bundle = |token: &str| PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: "xai-account".to_owned(),
            values: BTreeMap::from([(
                "auth_json".to_owned(),
                base64::engine::general_purpose::STANDARD
                    .encode(format!(r#"{{"account":{{"key":"{token}"}}}}"#)),
            )]),
        };
        for generation in 1..=6 {
            store
                .materialize_bundle(
                    &package,
                    generation,
                    &bundle(&format!("token-{generation}")),
                )
                .unwrap();
        }
        let provider = root.join("provider-auth/providers/grok");
        let runtime = provider.join("runtime/generations");
        let materialized = provider.join("materialized/generations");
        fs::create_dir(runtime.join(".retired-9")).unwrap();
        fs::write(runtime.join(".retired-9/state"), b"interrupted").unwrap();
        fs::create_dir(runtime.join("notes")).unwrap();
        // A live process using generation 4 as HOME keeps it.
        let mut holder = std::process::Command::new("sleep")
            .arg("30")
            .env("HOME", runtime.join("4/home"))
            .spawn()
            .unwrap();
        // Within the grace period nothing is retired.
        let outcome = store
            .retire_auth_generations("grok", &BTreeSet::from([3]))
            .await
            .unwrap();
        assert!(outcome.retired.is_empty());
        assert!(!runtime.join(".retired-9").exists());

        let outcome = store
            .retire_auth_generations_after("grok", &BTreeSet::from([3]), Duration::ZERO)
            .await
            .unwrap();
        holder.kill().unwrap();
        holder.wait().unwrap();
        // Runtime current is 1 (the credential source); 5 and 6 are the two
        // newest; 3 is pinned; 4 is a live HOME.
        assert_eq!(outcome.retired, vec![2]);
        assert_eq!(outcome.retained, vec![1, 3, 4, 5, 6]);
        assert!(outcome.freed_bytes > 0);
        assert!(!runtime.join("2").exists());
        assert!(!materialized.join("2").exists());
        assert!(runtime.join("notes").is_dir());
        // The pinned historical projection still reads the shared credential.
        let pinned = projected_credential_bundle(
            &package.manifest.authentication,
            &runtime.join("3"),
            "xai-account",
        )
        .unwrap();
        assert_eq!(
            pinned.values["auth_json"],
            bundle("token-6").values["auth_json"]
        );
        // A later refresh reconciles only the remaining projections.
        store
            .materialize_bundle(&package, 7, &bundle("token-7"))
            .unwrap();
        assert_eq!(
            read_link_name(&provider.join("runtime/current")).as_deref(),
            Some("1")
        );
        let outcome = store
            .retire_auth_generations_after("grok", &BTreeSet::new(), Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(outcome.retired, vec![3, 4, 5]);
        assert_eq!(outcome.retained, vec![1, 6, 7]);
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn credential_retention_needs_a_valid_current_link() {
        use cowboy_provider_sdk::{StandardProviderSource, build_package};

        let source: StandardProviderSource =
            serde_json::from_str(include_str!("../../../plugins/grok/provider.json")).unwrap();
        let package = build_package(source.compile().unwrap()).unwrap();
        let root = std::env::temp_dir().join(format!(
            "cowboy-grok-auth-retention-link-test-{}-{}",
            std::process::id(),
            ATOMIC_WRITE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        let store = MachinePluginStore::new(&root, Platform::Linux, "x86_64".to_owned()).unwrap();
        let bundle = PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: "xai-account".to_owned(),
            values: BTreeMap::from([(
                "auth_json".to_owned(),
                base64::engine::general_purpose::STANDARD.encode(br#"{"account":{"key":"k"}}"#),
            )]),
        };
        for generation in 1..=3 {
            store
                .materialize_bundle(&package, generation, &bundle)
                .unwrap();
        }
        let provider = root.join("provider-auth/providers/grok");
        fs::remove_file(provider.join("runtime/current")).unwrap();
        let outcome = store
            .retire_auth_generations_after("grok", &BTreeSet::new(), Duration::ZERO)
            .await
            .unwrap();
        assert!(outcome.retired.is_empty());
        assert!(provider.join("runtime/generations/2").is_dir());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn noncanonical_refresh_survives_until_the_service_cas_wins() {
        use cowboy_provider_sdk::{StandardProviderSource, build_package};

        let source: StandardProviderSource =
            serde_json::from_str(include_str!("../../../plugins/grok/provider.json")).unwrap();
        let package = build_package(source.compile().unwrap()).unwrap();
        let root = std::env::temp_dir().join(format!(
            "cowboy-grok-auth-candidate-test-{}-{}",
            std::process::id(),
            ATOMIC_WRITE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        let store = MachinePluginStore::new(&root, Platform::Linux, "x86_64".to_owned()).unwrap();
        let bundle_for = |credential: &[u8]| PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: "xai-account".to_owned(),
            values: BTreeMap::from([(
                "auth_json".to_owned(),
                base64::engine::general_purpose::STANDARD.encode(credential),
            )]),
        };
        let sealed = br#"{"account":{"key":"sealed"}}"#;
        let service_two = br#"{"account":{"key":"service-two"}}"#;
        store
            .materialize_bundle(&package, 1, &bundle_for(sealed))
            .unwrap();
        store
            .materialize_bundle(&package, 2, &bundle_for(service_two))
            .unwrap();
        let runtime_root = root.join("provider-auth/providers/grok/runtime/generations");
        let canonical = runtime_root.join("1/home/.grok/auth.json");
        let noncanonical = runtime_root.join("2/home/.grok/auth.json");

        // A Provider may atomically replace a symlink instead of writing through
        // it. Preserve that complete refresh candidate until Service CAS resolves.
        let candidate = br#"{"account":{"key":"runtime-two-refreshed"}}"#;
        atomic_write(&noncanonical, candidate, 0o600).unwrap();
        store
            .materialize_bundle(&package, 2, &bundle_for(service_two))
            .unwrap();
        assert_eq!(fs::read(&noncanonical).unwrap(), candidate);
        assert!(
            !fs::symlink_metadata(&noncanonical)
                .unwrap()
                .file_type()
                .is_symlink()
        );

        // An incomplete sibling must not discard the surviving rotation.
        store
            .ensure_runtime_projection(&package, 3, &bundle_for(service_two))
            .unwrap();
        let incomplete = runtime_root.join("3/home/.grok/auth.json");
        fs::remove_file(&incomplete).unwrap();
        let (candidates, failed) = store
            .projected_refresh_bundles(&package, &bundle_for(service_two))
            .unwrap();
        assert!(failed);
        assert_eq!(candidates, vec![bundle_for(candidate)]);

        let service_winner = br#"{"account":{"key":"service-three"}}"#;
        store
            .materialize_bundle(&package, 3, &bundle_for(service_winner))
            .unwrap();
        assert_eq!(fs::read(&canonical).unwrap(), service_winner);
        assert_eq!(fs::read(&noncanonical).unwrap(), service_winner);
        assert_eq!(fs::read(&incomplete).unwrap(), service_winner);
        assert!(
            fs::symlink_metadata(&noncanonical)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn refresh_observation_waits_for_an_in_flight_auth_apply() {
        let root = tempfile::tempdir().unwrap();
        let store =
            MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".to_owned()).unwrap();
        // `apply_auth` holds this lock across its replica write and runtime
        // credential restore; a scan must not see one without the other.
        let apply = store.lifecycle.blocking_lock();
        std::thread::scope(|scope| {
            let (done, finished) = std::sync::mpsc::channel();
            let store = &store;
            scope.spawn(move || {
                let _ = store.auth_refresh_observations();
                done.send(()).unwrap();
            });
            assert!(
                finished
                    .recv_timeout(std::time::Duration::from_millis(200))
                    .is_err()
            );
            drop(apply);
            finished
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
        });
    }

    #[test]
    fn missing_canonical_credentials_recover_before_older_aliases() {
        use cowboy_provider_sdk::{StandardProviderSource, build_package};

        let source: StandardProviderSource =
            serde_json::from_str(include_str!("../../../plugins/grok/provider.json")).unwrap();
        let package = build_package(source.compile().unwrap()).unwrap();
        for next_generation in [18, 19] {
            let root = std::env::temp_dir().join(format!(
                "cowboy-grok-auth-source-repair-{}-{}",
                std::process::id(),
                ATOMIC_WRITE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            let store =
                MachinePluginStore::new(&root, Platform::Linux, "x86_64".to_owned()).unwrap();
            let bundle = PortableCredentialBundle {
                portable_schema: package.manifest.authentication.portable_schema.clone(),
                method_id: "xai-account".to_owned(),
                values: BTreeMap::from([(
                    "auth_json".to_owned(),
                    base64::engine::general_purpose::STANDARD.encode(b"service-credential"),
                )]),
            };
            // A retained older session can acquire an alias after the canonical
            // runtime has already been selected. Numeric order is not dependency order.
            for generation in [3, 1, 18] {
                store
                    .materialize_bundle(&package, generation, &bundle)
                    .unwrap();
            }
            let runtime = root.join("provider-auth/providers/grok/runtime");
            let canonical = runtime.join("generations/3/home/.grok/auth.json");
            let state = runtime.join("generations/3/home/.grok/active_sessions.json");
            fs::write(&state, b"[]").unwrap();
            fs::remove_file(&canonical).unwrap();

            // Cover both same-generation repair and a newer Service bundle.
            store
                .materialize_bundle(&package, next_generation, &bundle)
                .unwrap();
            for generation in [1, 3, 18, next_generation] {
                assert_eq!(
                    fs::read(
                        runtime.join(format!("generations/{generation}/home/.grok/auth.json"))
                    )
                    .unwrap(),
                    b"service-credential"
                );
            }
            assert_eq!(fs::read(&state).unwrap(), b"[]");
            assert_eq!(
                read_link_name(&runtime.join("current")).as_deref(),
                Some("3")
            );
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn runtime_credential_source_uses_numeric_generation_order_during_migration() {
        use cowboy_provider_sdk::{StandardProviderSource, build_package};

        let source: StandardProviderSource =
            serde_json::from_str(include_str!("../../../plugins/grok/provider.json")).unwrap();
        let package = build_package(source.compile().unwrap()).unwrap();
        let root = std::env::temp_dir().join(format!(
            "cowboy-grok-auth-order-test-{}-{}",
            std::process::id(),
            ATOMIC_WRITE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        let store = MachinePluginStore::new(&root, Platform::Linux, "x86_64".to_owned()).unwrap();
        let bundle = PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: "xai-account".to_owned(),
            values: BTreeMap::from([(
                "auth_json".to_owned(),
                base64::engine::general_purpose::STANDARD.encode(b"auth"),
            )]),
        };

        store.materialize_bundle(&package, 2, &bundle).unwrap();
        store.materialize_bundle(&package, 10, &bundle).unwrap();
        let runtime_root = root.join("provider-auth/providers/grok/runtime");
        fs::remove_file(runtime_root.join("current")).unwrap();

        assert_eq!(
            store
                .canonical_runtime_projection(&package)
                .unwrap()
                .unwrap(),
            runtime_root.join("generations/2")
        );
        assert_eq!(
            read_link_name(&runtime_root.join("current")).as_deref(),
            Some("2")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn x25519_identity_is_durable_and_private() {
        let root = std::env::temp_dir().join(format!(
            "cowboy-provider-encryption-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let first = MachineEncryptionIdentity::load_or_create(&root).unwrap();
        let second = MachineEncryptionIdentity::load_or_create(&root).unwrap();
        assert_eq!(first.public_key(), second.public_key());
        assert_eq!(
            fs::metadata(root.join("identity_x25519"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        let non_contributory = SealedProviderAuth {
            envelope_schema: 1,
            account_id: crate::provider_account::ProviderAccountId::default(),
            provider_id: "grok".to_owned(),
            auth_generation: 1,
            auth_contract_fingerprint: format!("sha256:{}", "ab".repeat(32)),
            projection_schema: "grok-auth-v1".to_owned(),
            action: ProviderAuthAction::Apply,
            ephemeral_public_key: base64::engine::general_purpose::STANDARD.encode([0_u8; 32]),
            nonce: base64::engine::general_purpose::STANDARD.encode([0_u8; 24]),
            ciphertext: base64::engine::general_purpose::STANDARD.encode([0_u8; 16]),
            service_public_key: String::new(),
            signature: String::new(),
        };
        assert!(
            first
                .open(&non_contributory)
                .unwrap_err()
                .to_string()
                .contains("non-contributory")
        );
        fs::remove_dir_all(root).unwrap();
    }

    fn retention_fixture(
        kind: cowboy_plugin_sdk::PluginKind,
    ) -> (tempfile::TempDir, MachinePluginStore, String, String) {
        let root = tempfile::tempdir().unwrap();
        let publisher =
            crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("publisher"))
                .unwrap();
        let store = MachinePluginStore::new(
            &root.path().join("store"),
            Platform::Linux,
            "x86_64".to_owned(),
        )
        .unwrap();
        let desired = match kind {
            cowboy_plugin_sdk::PluginKind::AgentProvider => grok_provider_release(
                &publisher,
                "https://plugins.example.test/runtime",
                &format!("sha256:{}", "1".repeat(64)),
            ),
            cowboy_plugin_sdk::PluginKind::TelemetryBackend => {
                telemetry_release(&publisher, "2.0.0")
            }
            other => panic!("unexpected retention fixture kind: {other:?}"),
        };
        let plugin_id = desired.release.plugin_id.clone();
        let active_gen = digest_generation_name(&desired.release.artifact_digest).unwrap();
        let generations = store.plugin_root(&plugin_id).join("generations");
        let active_content = generations.join(&active_gen).join("content");
        fs::create_dir_all(&active_content).unwrap();
        let pkg_bytes = base64::engine::general_purpose::STANDARD
            .decode(&desired.package_base64)
            .unwrap();
        fs::write(active_content.join("package.cowboy-plugin"), &pkg_bytes).unwrap();
        fs::write(
            active_content.join("plugin-release.json"),
            serde_json::to_vec(&desired.release).unwrap(),
        )
        .unwrap();
        fs::write(
            active_content.join("publisher.pub"),
            desired.publisher_public_key.as_bytes(),
        )
        .unwrap();
        let active_inv = PluginInventory {
            plugin_id: plugin_id.clone(),
            plugin_version: desired.release.plugin_version.clone(),
            plugin_kind: kind,
            generation_digest: desired.release.artifact_digest.clone(),
            installation_revision: None,
            contract_fingerprint: desired.release.contract_fingerprint.clone(),
            state: PluginInstallationState::Active,
            rollback_generation_digest: None,
            active_session_leases: 0,
            auth_generation: None,
            replica_state: ProviderReplicaState::Absent,
            materialization_state: ProviderMaterializationState::NotInstalled,
            detail: None,
        };
        fs::write(
            active_content.join("plugin-inventory.json"),
            serde_json::to_vec(&active_inv).unwrap(),
        )
        .unwrap();
        for name in ["b", "c", "d"] {
            let content = generations.join(name.repeat(64)).join("content");
            fs::create_dir_all(&content).unwrap();
            let inventory = serde_json::json!({
                "plugin_id": plugin_id,
                "plugin_version": "3.4.7",
                "plugin_kind": kind,
                "generation_digest": format!("sha256:{}", name.repeat(64)),
                "contract_fingerprint": "sha256:fixture",
                "state": PluginInstallationState::Active,
            });
            fs::write(
                content.join("plugin-inventory.json"),
                serde_json::to_vec(&inventory).unwrap(),
            )
            .unwrap();
        }
        let plugin = store.plugin_root(&plugin_id);
        restore_generation_link(&plugin.join("active"), Some(&active_gen)).unwrap();
        restore_generation_link(&plugin.join("rollback"), Some(&"b".repeat(64))).unwrap();
        (root, store, plugin_id, active_gen)
    }

    #[test]
    fn a_launch_on_a_retired_generation_reports_it_as_not_installed() {
        let (_root, store, plugin_id, _active_gen) =
            retention_fixture(cowboy_plugin_sdk::PluginKind::AgentProvider);
        let digest = |name: &str| format!("sha256:{}", name.repeat(64));
        // No directory at all: retired, or never installed here.
        let error = store
            .launch_context(&plugin_id, &digest("e"), None)
            .unwrap_err()
            .to_string();
        assert_eq!(
            error,
            crate::generation_retention::not_installed_detail(&plugin_id, &digest("e"))
        );
        assert!(crate::generation_retention::is_not_installed_detail(&error));
        // A present but unreadable generation still names what failed to read.
        let error = store
            .launch_context(&plugin_id, &digest("c"), None)
            .unwrap_err()
            .to_string();
        assert!(
            !error.contains(crate::generation_retention::NOT_INSTALLED_MARKER),
            "{error}"
        );
        assert!(error.contains("package.cowboy-provider"), "{error}");
    }

    #[tokio::test]
    async fn retention_preserves_native_logout_executable_until_cleanup_finishes() {
        let (_root, store, plugin_id, _active_gen) =
            retention_fixture(cowboy_plugin_sdk::PluginKind::AgentProvider);
        let account: crate::provider_account::ProviderAccountId =
            uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let scoped = store.for_account(&account).unwrap();
        let profile_dir = scoped
            .auth_provider_root(&plugin_id)
            .join("native/generations/1");
        fs::create_dir_all(profile_dir.join("home")).unwrap();
        let file = profile_dir.join("profile.json");
        let mut profile = serde_json::json!({
            "schema":1,"account":account,"provider":plugin_id,"generation":1,
            "request":"login","contract":"fixture","version":"fixture","method":"native",
            "digest":format!("sha256:{}", "d".repeat(64)),"identity":null,"revoked":false
        });
        fs::write(&file, serde_json::to_vec(&profile).unwrap()).unwrap();
        let executable = store
            .plugin_root(&plugin_id)
            .join("generations")
            .join("d".repeat(64));
        let pins = BTreeSet::new();
        store.retire_generations(&plugin_id, &pins).await.unwrap();
        assert!(
            executable.exists(),
            "unfinished login must retain its exact package"
        );
        fs::write(&file, b"corrupt").unwrap();
        assert!(store.retire_generations(&plugin_id, &pins).await.is_err());
        assert!(executable.exists(), "unreadable metadata must fail closed");
        profile["revoked"] = serde_json::json!(true);
        fs::write(&file, serde_json::to_vec(&profile).unwrap()).unwrap();
        store.retire_generations(&plugin_id, &pins).await.unwrap();
        assert!(
            executable.exists(),
            "revocation intent is not completed cleanup"
        );
        fs::remove_dir(profile_dir.join("home")).unwrap();
        store.retire_generations(&plugin_id, &pins).await.unwrap();
        assert!(!executable.exists());
        assert!(
            file.exists(),
            "retain the operation fence after package retirement"
        );
    }

    #[tokio::test]
    async fn retention_keeps_active_rollback_and_pinned_generations_only() {
        let (_root, store, plugin_id, active_gen) =
            retention_fixture(cowboy_plugin_sdk::PluginKind::AgentProvider);
        let generations = store.plugin_root(&plugin_id).join("generations");
        // An unreferenced generation with read-only content is still removed.
        let unreferenced = generations.join("d".repeat(64));
        fs::write(unreferenced.join("content/cli"), b"binary").unwrap();
        fs::set_permissions(
            unreferenced.join("content"),
            fs::Permissions::from_mode(0o500),
        )
        .unwrap();
        // A tombstone left by an interrupted pass is finished; other names stay.
        fs::create_dir_all(generations.join(format!(".retired-{}", "e".repeat(64)))).unwrap();
        fs::create_dir_all(generations.join("notes")).unwrap();

        let pinned = BTreeSet::from([format!("sha256:{}", "c".repeat(64))]);
        let outcome = store.retire_generations(&plugin_id, &pinned).await.unwrap();

        assert_eq!(outcome.retired, vec![format!("sha256:{}", "d".repeat(64))]);
        let mut expected_retained = vec![
            format!("sha256:{active_gen}"),
            format!("sha256:{}", "b".repeat(64)),
            format!("sha256:{}", "c".repeat(64)),
        ];
        expected_retained.sort();
        assert_eq!(outcome.retained, expected_retained);
        assert!(outcome.freed_bytes >= 6);
        assert!(!unreferenced.exists());
        assert!(
            !generations
                .join(format!(".retired-{}", "e".repeat(64)))
                .exists()
        );
        assert!(generations.join("notes").exists());
        for kept in [active_gen, "b".repeat(64), "c".repeat(64)] {
            assert!(generations.join(kept).is_dir());
        }
    }

    #[tokio::test]
    async fn uninstalled_retention_keeps_pinned_and_compensable_generations_only() {
        let (_root, store, plugin_id, active_gen) =
            retention_fixture(cowboy_plugin_sdk::PluginKind::AgentProvider);
        let plugin = store.plugin_root(&plugin_id);
        let generations = plugin.join("generations");
        // Still installed: the uninstalled sweep leaves it alone.
        let none = BTreeMap::new();
        let untouched = store
            .retire_uninstalled_generations(&none, &BTreeSet::new())
            .await
            .unwrap();
        assert!(untouched.is_empty());
        assert_eq!(fs::read_dir(&generations).unwrap().count(), 4);

        // Uninstalled while its saga may still compensate: skipped.
        fs::remove_file(plugin.join("active")).unwrap();
        let skip = BTreeSet::from([plugin_id.clone()]);
        assert!(
            store
                .retire_uninstalled_generations(&none, &skip)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(fs::read_dir(&generations).unwrap().count(), 4);

        // Saga finished: only the generation a soft-deleted session pins stays.
        let referenced = BTreeMap::from([(
            plugin_id.clone(),
            BTreeSet::from([format!("sha256:{}", "c".repeat(64))]),
        )]);
        let outcomes = store
            .retire_uninstalled_generations(&referenced, &BTreeSet::new())
            .await
            .unwrap();
        assert_eq!(outcomes.len(), 1);
        let mut expected_retired = vec![
            format!("sha256:{active_gen}"),
            format!("sha256:{}", "b".repeat(64)),
            format!("sha256:{}", "d".repeat(64)),
        ];
        expected_retired.sort();
        assert_eq!(outcomes[0].retired, expected_retired);
        assert_eq!(
            outcomes[0].retained,
            vec![format!("sha256:{}", "c".repeat(64))]
        );
        assert!(generations.join("c".repeat(64)).is_dir());
        assert_eq!(fs::read_dir(&generations).unwrap().count(), 1);
        // The rollback link pointed at a retired generation and is removed.
        assert!(plugin.join("rollback").symlink_metadata().is_err());
    }

    #[tokio::test]
    async fn uninstalled_retention_never_infers_unsupported_or_unrecorded_kinds() {
        let (_root, store, plugin_id, _active_gen) =
            retention_fixture(cowboy_plugin_sdk::PluginKind::TelemetryBackend);
        let plugin = store.plugin_root(&plugin_id);
        fs::remove_file(plugin.join("active")).unwrap();
        assert!(
            store
                .retire_uninstalled_generations(&BTreeMap::new(), &BTreeSet::new())
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(fs::read_dir(plugin.join("generations")).unwrap().count(), 4);
    }

    #[tokio::test]
    async fn retention_refuses_unsupported_plugin_kinds() {
        let (_root, store, plugin_id, _active_gen) =
            retention_fixture(cowboy_plugin_sdk::PluginKind::TelemetryBackend);
        let error = store
            .retire_generations(&plugin_id, &BTreeSet::new())
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("not supported for this Plugin kind")
        );
        assert!(
            store
                .plugin_root(&plugin_id)
                .join("generations")
                .join("d".repeat(64))
                .is_dir()
        );
    }
    #[tokio::test]
    async fn claude_install_and_reactivation_refuse_retained_legacy_replica() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let root = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".into()).unwrap();
        let signer =
            crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("signer"))
                .unwrap();
        store.pin_service_key(signer.public_key()).unwrap();
        let source = include_str!("../../../plugins/claude-code/provider.json");
        let mut previous: cowboy_provider_sdk::StandardProviderSource =
            serde_json::from_str(source).unwrap();
        previous
            .authentication
            .methods
            .retain(|method| method.native_identity.is_none());
        let previous = cowboy_provider_sdk::build_package(previous.compile().unwrap()).unwrap();
        let bundle = PortableCredentialBundle {
            portable_schema: previous.manifest.authentication.portable_schema.clone(),
            method_id: "claude-account".into(),
            values: BTreeMap::from([(
                "credentials_json".into(),
                base64::engine::general_purpose::STANDARD.encode("synthetic-original"),
            )]),
        };
        let envelope = seal_auth_for_test(&store, &previous, &signer, 1, &bundle);
        let script = b"#!/bin/sh\necho ok\n";
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let desired = test_provider_release(
            &signer,
            &format!("http://{}/runtime", listener.local_addr().unwrap()),
            &format!("sha256:{:x}", Sha256::digest(script)),
            source,
            include_str!("../../../plugins/claude-code/plugin.json"),
        );
        let server = async {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                assert!(stream.read(&mut [0; 4096]).await.unwrap() > 0);
                stream
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            script.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                stream.write_all(script).await.unwrap();
            }
        };
        let auth = store.auth_provider_root("claude-code");
        fs::create_dir_all(&auth).unwrap();
        let replica = auth.join("replica-current.json");
        let bytes = serde_json::to_vec(&envelope).unwrap();
        fs::write(&replica, &bytes).unwrap();
        assert!(
            store
                .prepare_auth_inner(&envelope, Some(&previous))
                .is_err()
        );
        let exercise = async {
            let installed = store.install(&desired).await.unwrap();
            assert_eq!(installed.replica_state, ProviderReplicaState::Failed);
            let active = store
                .reactivate("claude-code", &installed.generation_digest)
                .await
                .unwrap();
            assert_eq!(
                active.materialization_state,
                ProviderMaterializationState::Failed
            );
        };
        tokio::select! {
            () = server => unreachable!(),
            () = exercise => {}
        }
        assert_eq!(fs::read(&replica).unwrap(), bytes);
        assert!(!auth.join("runtime").exists());
        assert!(!auth.join("materialized").exists());
        drop(store);
        assert_retired_replica_after_restart(root.path(), &signer, &previous, envelope).await;
    }

    async fn assert_retired_replica_after_restart(
        root: &Path,
        signer: &crate::machine_auth::MachineIdentity,
        package: &ProviderPackage,
        mut envelope: SealedProviderAuth,
    ) {
        // A pre-upgrade projection can still look current. Any decryption
        // attempt would fail on the deliberately unreadable replica.
        let auth = root.join("provider-auth/providers/claude-code");
        let materialized = auth.join("materialized");
        let generation = materialized.join("generations/1");
        fs::create_dir_all(&generation).unwrap();
        fs::write(
            generation.join("metadata.json"),
            serde_json::to_vec(&MaterializationMetadata {
                auth_generation: 1,
                auth_contract_fingerprint: envelope.auth_contract_fingerprint.clone(),
            })
            .unwrap(),
        )
        .unwrap();
        activate_link(&materialized, "1").unwrap();
        envelope.ciphertext = "unreadable".into();
        let replica = auth.join("replica-current.json");
        let bytes = serde_json::to_vec(&envelope).unwrap();
        fs::write(&replica, &bytes).unwrap();
        let reopened = MachinePluginStore::new(root, Platform::Linux, "x86_64".into()).unwrap();
        assert!(
            !reopened
                .materialization_is_current(package, &envelope)
                .unwrap()
        );
        let inventory = reopened.inventory().unwrap();
        assert_eq!(inventory[0].replica_state, ProviderReplicaState::Failed);
        assert!(inventory[0].detail.as_deref().unwrap().contains("Retired"));
        let observations = reopened.auth_refresh_observations_async().await.unwrap();
        assert!(observations.candidates.is_empty() && observations.failed_provider_ids.is_empty());
        assert_eq!(fs::read(&replica).unwrap(), bytes);
        assert!(!auth.join("runtime").exists());
        assert!(generation.exists());
        let mut wipe = envelope;
        wipe.action = ProviderAuthAction::Wipe;
        wipe.auth_generation += 1;
        wipe.signature = signer
            .sign_namespaced(
                crate::machine_auth::PROVIDER_AUTH_SIGNATURE_NAMESPACE,
                &wipe.proof(),
            )
            .unwrap();
        reopened.apply_auth(&wipe).await.unwrap();
        assert!(reopened.wipe_complete("claude-code"));
        assert_eq!(
            reopened.inventory().unwrap()[0].replica_state,
            ProviderReplicaState::Current
        );
    }

    fn grok_provider_release(
        publisher: &crate::machine_auth::MachineIdentity,
        runtime_url: &str,
        script_digest: &str,
    ) -> DesiredPlugin {
        test_provider_release(
            publisher,
            runtime_url,
            script_digest,
            include_str!("../../../plugins/grok/provider.json"),
            include_str!("../../../plugins/grok/plugin.json"),
        )
    }

    fn test_provider_release(
        publisher: &crate::machine_auth::MachineIdentity,
        runtime_url: &str,
        script_digest: &str,
        source: &str,
        manifest: &str,
    ) -> DesiredPlugin {
        use cowboy_plugin_sdk::{
            PluginArtifactFormat, PluginArtifactProbe, PluginComponentKind, PluginManifest,
            PluginPackage, PluginPayload, PluginRelease, PluginRuntimeArtifacts,
            ReleasedPluginComponent,
        };
        use cowboy_provider_sdk::{
            PlatformTarget, PrivateComponentKind, StandardProviderSource, build_package,
        };

        let source: StandardProviderSource = serde_json::from_str(source).unwrap();
        let package = build_package(source.compile().unwrap()).unwrap();
        let manifest: PluginManifest = serde_json::from_str(manifest).unwrap();
        let component_release = manifest.component_release.clone();
        let plugin_package = PluginPackage::new(
            manifest,
            component_release.clone(),
            PluginPayload::AgentProvider(Box::new(package.clone())),
        )
        .unwrap();
        let bytes = plugin_package.canonical_bytes().unwrap();
        let dependencies = &package.manifest.runtime.dependencies;
        let runtime_artifacts = package
            .manifest
            .runtime
            .platforms
            .iter()
            .map(|payload| PluginRuntimeArtifacts {
                os: payload.os.clone(),
                architecture: payload.architecture.clone(),
                components: payload
                    .private_components
                    .iter()
                    .map(|req| ReleasedPluginComponent {
                        kind: match req.kind {
                            PrivateComponentKind::ProviderCli => PluginComponentKind::AgentCli,
                            PrivateComponentKind::ProviderAdapter => {
                                PluginComponentKind::AgentAdapter
                            }
                            PrivateComponentKind::ProviderGateway => {
                                PluginComponentKind::AgentGateway
                            }
                            PrivateComponentKind::AcpRuntime => PluginComponentKind::AcpRuntime,
                        },
                        slot: req.slot.clone(),
                        dependency: req.dependency.clone(),
                        version: dependencies
                            .iter()
                            .find(|dep| dep.id == req.dependency)
                            .unwrap()
                            .version
                            .clone(),
                        command: req.command.clone(),
                        artifact_url: runtime_url.to_owned(),
                        artifact_digest: script_digest.to_owned(),
                        artifact_format: PluginArtifactFormat::Raw,
                        entrypoint: None,
                        probe: PluginArtifactProbe {
                            args: vec!["--version".to_owned()],
                            timeout_ms: 1_000,
                        },
                    })
                    .collect(),
            })
            .collect();
        let mut release = PluginRelease {
            release_schema: plugin_package.minimum_release_schema(),
            plugin_id: package.manifest.id.clone(),
            plugin_version: package.manifest.version.clone(),
            plugin_kind: cowboy_plugin_sdk::PluginKind::AgentProvider,
            package_digest: PluginPackage::artifact_digest(&bytes),
            artifact_digest: String::new(),
            artifact_url: "https://example.invalid/grok.cowboy-plugin".to_owned(),
            publisher: package.manifest.publisher.clone(),
            contract_fingerprint: plugin_package.contract_fingerprint.clone(),
            component_release,
            host_bundle_digest: None,
            signature: String::new(),
            supported_platforms: package
                .manifest
                .runtime
                .platforms
                .iter()
                .map(|p| PlatformTarget {
                    os: p.os.clone(),
                    architecture: p.architecture.clone(),
                })
                .collect(),
            runtime_artifacts,
        };
        release.artifact_digest = release.computed_artifact_digest().unwrap();
        release.signature = publisher
            .sign_namespaced(PLUGIN_RELEASE_SIGNATURE_NAMESPACE, &release.proof())
            .unwrap();
        DesiredPlugin {
            release,
            package_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
            publisher_public_key: publisher.public_key().to_owned(),
            host_bundle_base64: None,
        }
    }

    /// A restarted Machine says hello without hashing any runtime; the proofs
    /// follow, and a launch still refuses bytes that differ from the release.
    async fn hello_reports_signed_contracts_before_runtime_proofs(
        root: &Path,
        installed: &[PluginInventory],
    ) {
        // A copy: the journal under `root` still has its owner.
        let copy = tempfile::tempdir().unwrap();
        let status = std::process::Command::new("cp")
            .args(["-a", "--"])
            .arg(root.join("plugins"))
            .arg(copy.path())
            .status()
            .unwrap();
        assert!(status.success());
        let store = MachinePluginStore::new(copy.path(), Platform::Linux, "x86_64".into()).unwrap();
        let ids = |plugins: &[PluginInventory]| {
            plugins
                .iter()
                .map(|p| {
                    (
                        p.plugin_id.clone(),
                        p.generation_digest.clone(),
                        p.state.clone(),
                    )
                })
                .collect::<Vec<_>>()
        };
        let comparisons = || store.runtime_full_comparisons.load(Ordering::Relaxed);
        let hello = store.inventory_for_hello().await.unwrap();
        assert_eq!(ids(&hello), ids(installed));
        assert_eq!(comparisons(), 0, "the hello must not hash any runtime");

        // The comparison must not hold up launches behind the lifecycle guard.
        let held = store.lock_lifecycle_owned().await;
        let background = store.clone();
        let publish = tokio::spawn(async move {
            let mut published = Vec::new();
            background
                .publish_proven_inventory_with(|plugins| published = plugins)
                .await
                .unwrap();
            published
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while comparisons() == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("runtimes are compared without the lifecycle guard");
        drop(held);
        assert_eq!(ids(&publish.await.unwrap()), ids(installed));

        let grok = installed.iter().find(|p| p.plugin_id == "grok").unwrap();
        store
            .package_for_generation("grok", &grok.generation_digest)
            .unwrap();
        let generation = store
            .plugin_root("grok")
            .join("generations")
            .join(digest_generation_name(&grok.generation_digest).unwrap());
        let content = generation.join("content");
        let runtime = read_installed_runtime(&content).unwrap();
        let executable = content.join(&runtime.commands.values().next().unwrap().executable);
        atomic_write(&executable, b"#!/bin/sh\nexit 1\n", 0o700).unwrap();
        assert_eq!(store.inventory_for_hello().await.unwrap().len(), 2);
        assert!(
            store
                .package_for_generation("grok", &grok.generation_digest)
                .is_err(),
            "a hello never lends its trust to a launch"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn non_agent_inventory_skips_agent_provider_runtime_verification() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let root = tempfile::tempdir().unwrap();
        let store =
            MachinePluginStore::new(root.path(), Platform::Linux, "x86_64".to_owned()).unwrap();
        let publisher =
            crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("publisher"))
                .unwrap();

        let runtime_script = b"#!/bin/sh\necho ok\n".to_vec();
        let script_digest = format!("sha256:{:x}", Sha256::digest(&runtime_script));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let served_script = runtime_script.clone();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request).await.unwrap();
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        served_script.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            stream.write_all(&served_script).await.unwrap();
        });

        let grok = grok_provider_release(
            &publisher,
            &format!("http://{address}/runtime"),
            &script_digest,
        );
        store.install(&grok).await.unwrap();
        server.await.unwrap();

        let zion = session_extension_release(
            &publisher,
            include_str!("../../../plugins/zion/plugin.json"),
            include_str!("../../../plugins/zion/contract.json"),
        );
        store.install(&zion).await.unwrap();

        let before = store.runtime_verifications.load(Ordering::Relaxed);
        let non_agent = store.inventory_non_agent().unwrap();
        assert_eq!(non_agent.len(), 1);
        assert_eq!(non_agent[0].plugin_id, "zion");
        assert!(store.machine_browser_runtime().unwrap().is_none());
        assert_eq!(
            store.runtime_verifications.load(Ordering::Relaxed),
            before,
            "non-Agent inventory and browser capability queries must never verify Agent Provider runtimes"
        );

        let extensions = store
            .session_extensions(crate::runtime_wire::SessionExtensions {
                schema: crate::runtime_wire::SESSION_EXTENSIONS_SCHEMA,
                memory_tools: true,
                memory_recall: false,
                experiment: None,
            })
            .unwrap();
        assert!(!extensions["memory"].is_null());
        assert_eq!(
            store.runtime_verifications.load(Ordering::Relaxed),
            before + 1,
            "session_extensions may verify only its matched non-Agent Plugin, never Agent Providers"
        );

        let all = store.inventory_async().await.unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(
            store.runtime_verifications.load(Ordering::Relaxed),
            before + 2,
            "full inventory_async must still verify installed Agent Providers"
        );

        hello_reports_signed_contracts_before_runtime_proofs(root.path(), &all).await;

        // H7: deleting a non-Agent Plugin's plugin-inventory.json must fail
        // closed rather than silently hiding the broken slot.
        let zion_active = read_link_name(&store.plugin_root("zion").join("active")).unwrap();
        fs::remove_file(
            store
                .plugin_root("zion")
                .join("generations")
                .join(&zion_active)
                .join("content/plugin-inventory.json"),
        )
        .unwrap();
        assert!(
            store.inventory_non_agent().is_err(),
            "non-Agent Plugin missing plugin-inventory.json must fail closed"
        );

        // M1: corrupt active slot must fail closed in is_browser_plugin_checked.
        let corrupt = store.plugin_root("corrupt-slot");
        fs::create_dir_all(&corrupt).unwrap();
        std::os::unix::fs::symlink(
            format!("generations/{}", "cd".repeat(32)),
            corrupt.join("active"),
        )
        .unwrap();
        assert!(
            store.is_browser_plugin_checked("corrupt-slot").is_err(),
            "unclassifiable active slot must fail closed in browser preflight"
        );

        // H8: async auth_refresh_observations never calls blocking_lock and
        // completes cleanly on a 1-worker runtime while lifecycle is exercised.
        let obs = store.auth_refresh_observations_async().await.unwrap();
        assert!(obs.candidates.is_empty());
    }

    #[tokio::test]
    async fn malformed_active_slots_fail_closed_and_auth_retention_rejects_scoped_stores() {
        let root = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(
            root.path(),
            crate::machine_protocol::Platform::Linux,
            "x86_64".to_owned(),
        )
        .unwrap();

        // R2-M2: a regular file at active must fail closed in both full and non-Agent inventory.
        let reg_file_slot = store.plugin_root("regular-active");
        fs::create_dir_all(&reg_file_slot).unwrap();
        fs::write(reg_file_slot.join("active"), b"not-a-symlink").unwrap();
        assert!(
            store.inventory().is_err(),
            "regular-file active slot must fail closed in full inventory"
        );
        assert!(
            store.inventory_non_agent().is_err(),
            "regular-file active slot must fail closed in non-Agent inventory"
        );
        fs::remove_dir_all(&reg_file_slot).unwrap();

        // R2-M2: malformed symlink target ending in a digest must fail closed.
        let escaped = store.plugin_root("escaped-active");
        fs::create_dir_all(&escaped).unwrap();
        std::os::unix::fs::symlink(
            format!("../other/generations/{}", "ef".repeat(32)),
            escaped.join("active"),
        )
        .unwrap();
        assert!(
            store.is_browser_plugin_checked("escaped-active").is_err(),
            "escaped active link must fail closed in browser classification"
        );
        fs::remove_dir_all(&escaped).unwrap();

        // R3-M2: unsigned cached plugin-inventory.json without a signed
        // descriptor must fail closed in full inventory too.
        let unsigned_gen = "de".repeat(32);
        let unsigned_content = store
            .plugin_root("unsigned-cache")
            .join("generations")
            .join(&unsigned_gen)
            .join("content");
        fs::create_dir_all(&unsigned_content).unwrap();
        let fake_inv = PluginInventory {
            plugin_id: "unsigned-cache".to_owned(),
            plugin_version: "1.0.0".to_owned(),
            plugin_kind: cowboy_plugin_sdk::PluginKind::MemoryBackend,
            generation_digest: format!("sha256:{unsigned_gen}"),
            installation_revision: None,
            contract_fingerprint: "sha256:00".to_owned(),
            state: PluginInstallationState::Active,
            rollback_generation_digest: None,
            active_session_leases: 0,
            auth_generation: None,
            replica_state: ProviderReplicaState::Absent,
            materialization_state: ProviderMaterializationState::NotInstalled,
            detail: None,
        };
        fs::write(
            unsigned_content.join("plugin-inventory.json"),
            serde_json::to_vec(&fake_inv).unwrap(),
        )
        .unwrap();
        std::os::unix::fs::symlink(
            format!("generations/{unsigned_gen}"),
            store.plugin_root("unsigned-cache").join("active"),
        )
        .unwrap();
        assert!(
            store.inventory().is_err(),
            "unsigned cached plugin-inventory.json must fail closed in full inventory"
        );
        fs::remove_dir_all(store.plugin_root("unsigned-cache")).unwrap();

        // R2-H2: credential retention rejects non-default scoped stores.
        let acct = crate::provider_account::ProviderAccountId::try_from(
            "11111111-1111-1111-1111-111111111111".to_owned(),
        )
        .unwrap();
        let scoped = store.for_account(&acct).unwrap();
        assert!(
            scoped
                .retire_auth_generations("grok", &BTreeSet::new())
                .await
                .is_err(),
            "credential retention must remain limited to the default account"
        );
    }

    #[tokio::test]
    async fn matrix_pi_gemini_admitted_under_ultra_floor_and_fails_closed_without_confinement() {
        use base64::Engine as _;
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap();
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let scoped = store.for_account(&account).unwrap();
        let signer =
            crate::machine_auth::MachineIdentity::load_or_create(&dir.path().join("signer"))
                .unwrap();
        let package = package_from_source(include_str!(
            "../../../plugins/matrix-pi-gemini/provider.json"
        ));
        assert!(crate::machine_floor::is_ipv4_only(
            package.manifest.runtime.network
        ));
        let bundle = PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: package.manifest.authentication.methods[0].id.clone(),
            values: BTreeMap::from([(
                "auth_json".into(),
                base64::engine::general_purpose::STANDARD
                    .encode(serde_json::json!({"google-ai-ultra": {"access": "tok"}}).to_string()),
            )]),
        };
        let envelope = seal_auth_for_test(&scoped, &package, &signer, 1, &bundle);

        // 1. Valid signed matrix-pi-gemini package with ipv4_only_v1 is admitted by both
        //    auth_preflight (prepare_auth_inner) and launch_context (launch_account).
        assert!(matches!(
            scoped
                .prepare_auth_inner(&envelope, Some(&package))
                .unwrap(),
            PreparedProviderAuth::Apply(..)
        ));
        store.apply_auth(&envelope).await.unwrap();
        let (home, _) = scoped
            .launch_account(&package, Some(1), "fixture", None)
            .unwrap();
        assert!(home.is_some());

        // 2. Missing ipv4_only_v1 confinement on a Floor::Ultra package fails closed in both sites.
        let mut unconfined = package.clone();
        unconfined.manifest.runtime.network = None;
        assert!(
            scoped
                .prepare_auth_inner(&envelope, Some(&unconfined))
                .err()
                .unwrap()
                .to_string()
                .contains("missing Ultra confinement evidence")
        );
        assert!(
            scoped
                .launch_account(&unconfined, Some(1), "fixture", None)
                .unwrap_err()
                .to_string()
                .contains("missing Ultra confinement evidence")
        );

        // 3. Wrong portable schema fails closed in both sites.
        let mut wrong_schema = package.clone();
        wrong_schema.manifest.authentication.portable_schema = "antigravity-auth-v1".into();
        assert!(
            scoped
                .prepare_auth_inner(&envelope, Some(&wrong_schema))
                .is_err()
        );
        assert!(
            scoped
                .launch_account(&wrong_schema, Some(1), "fixture", None)
                .is_err()
        );

        // 4. Missing host machine_floor policy fails closed in both sites.
        crate::machine_floor::MISSING_POLICY
            .scope((), async {
                assert!(
                    scoped
                        .prepare_auth_inner(&envelope, Some(&package))
                        .err()
                        .unwrap()
                        .to_string()
                        .contains("machine_floor_missing_policy")
                );
                assert!(
                    scoped
                        .launch_account(&package, Some(1), "fixture", None)
                        .unwrap_err()
                        .to_string()
                        .contains("machine_floor_missing_policy")
                );
            })
            .await;
    }
}
