//! Retired `account_sandbox_v1` guard plus direct-execution named-account
//! fence, removal, legacy disposition fail-closed checks, and scoped legacy
//! `cga-*` / slice systemd verification.
//!
//! Named-only Providers (Antigravity) now run directly inside the Cowboy
//! worker's user unit with a persistent `.../providers/<id>/native/home` and
//! `ipv4_only_v1` network confinement; the root `cowboy-account-sandbox` daemon
//! is retired.
use super::*;
use crate::provider_account::{AccountFenceAction, ProviderAccountId};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

#[path = "account_sandbox_systemd.rs"]
mod systemd;

#[cfg(all(test, target_os = "linux"))]
#[path = "account_sandbox_tests.rs"]
mod tests;

const LEGACY_KEY_DOMAIN: &[u8] = b"cowboy-account-v1";
const LEGACY_KEY_LEN: usize = 16;
#[cfg(target_os = "linux")]
const LEGACY_USER_PREFIX: &str = "cga-";

#[cfg(all(test, target_os = "linux"))]
pub(super) type SystemctlHook =
    std::sync::Arc<dyn Fn(&[&str]) -> Result<std::process::Output> + Send + Sync>;

pub(super) type AccountFenceGates = std::sync::Arc<
    parking_lot::Mutex<BTreeMap<ProviderAccountId, std::sync::Weak<tokio::sync::Mutex<()>>>>,
>;

pub(super) type ActiveNativePurges =
    std::sync::Arc<parking_lot::Mutex<BTreeMap<ProviderAccountId, usize>>>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct NativePurgeAttemptFence {
    pub highest_attempt: u64,
    pub started: bool,
}

pub(super) type NativePurgeFences =
    std::sync::Arc<parking_lot::Mutex<std::collections::HashMap<String, NativePurgeAttemptFence>>>;

/// RAII guard marking a native conversation purge active for `account_id`.
/// While held, worker admission, adoption, reconnect, launch reservation,
/// native auth, and native usage probes refuse to start on this account.
pub struct NativePurgeGuard {
    account_id: ProviderAccountId,
    active: ActiveNativePurges,
}

impl Drop for NativePurgeGuard {
    fn drop(&mut self) {
        let mut active = self.active.lock();
        if let Some(count) = active.get_mut(&self.account_id) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                active.remove(&self.account_id);
            }
        }
    }
}

/// Host paths and test seams for verifying legacy `account-sandbox` absence
/// and importing pre-retirement dispositions.
#[derive(Clone)]
pub(super) struct LegacySandboxEnv {
    pub(super) root: PathBuf,
    #[cfg(target_os = "linux")]
    pub(super) passwd: PathBuf,
    #[cfg(all(test, target_os = "linux"))]
    pub(super) systemctl: Option<SystemctlHook>,
    #[cfg(all(test, target_os = "linux"))]
    pub(super) cgroup_root: Option<PathBuf>,
}

impl Default for LegacySandboxEnv {
    fn default() -> Self {
        Self {
            root: PathBuf::from("/var/lib/cowboy-account-sandbox"),
            #[cfg(target_os = "linux")]
            passwd: PathBuf::from("/etc/passwd"),
            #[cfg(all(test, target_os = "linux"))]
            systemctl: None,
            #[cfg(all(test, target_os = "linux"))]
            cgroup_root: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum FenceActionKind {
    Stop,
    Admit,
}

impl From<AccountFenceAction> for FenceActionKind {
    fn from(action: AccountFenceAction) -> Self {
        match action {
            AccountFenceAction::Stop => Self::Stop,
            AccountFenceAction::Admit => Self::Admit,
        }
    }
}

/// Last Controller-ordered fence disposition applied to an account. Kept
/// separate from effective `fenced` state so unordered stops can tighten
/// without consuming or poisoning Controller revisions, and unordered admits
/// cannot undo a Controller-owned fence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OrderedDisposition {
    revision: u64,
    operation_id: String,
    action: FenceActionKind,
}

/// Durable record of a started or completed account removal, tracking the
/// direct-home deletion phase separately from legacy cleanup so retries while
/// waiting for legacy image/user removal never delete a newly restored home.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RemovalTombstone {
    operation_id: String,
    #[serde(default)]
    direct_home_removed: bool,
    home_removed: bool,
    user_removed: bool,
}

/// Durable per-account control state stored outside `native/` at
/// `<auth_base>/account-controls/<account_id>/<provider_id>.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountControlRecord {
    schema: u32,
    fence_epoch: u64,
    fenced: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    disposition: Option<OrderedDisposition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    removal: Option<RemovalTombstone>,
    /// Set when a local `Stop` tightened onto direct state while root-owned
    /// legacy sandbox metadata was unreadable. Prevents any `Admit` from
    /// clearing the fence until legacy ordering/removal state is resolved.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    legacy_disposition_unresolved: bool,
    /// Authoritative privileged migration watermark: legacy `account_sandbox`
    /// generations strictly below this number were superseded in legacy image
    /// custody when direct migration ran with zero live `cga-*` units (R3-M5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    legacy_superseded_before_generation: Option<u64>,
}

/// Minimal subset of legacy `accounts/<key>/meta.json` and `fences/<key>.json`
/// needed to honor pre-retirement fences, ordered revisions, and removals.
#[derive(Debug, Deserialize)]
struct LegacyFenceDoc {
    #[serde(default)]
    fence_epoch: u64,
    #[serde(default)]
    fenced: Option<u64>,
    #[serde(default)]
    disposition: Option<OrderedDisposition>,
    #[serde(default)]
    removal: Option<LegacyRemovalDoc>,
}

#[derive(Debug, Deserialize)]
struct LegacyRemovalDoc {
    #[serde(default)]
    operation_id: Option<String>,
}

/// Whether the signed manifest declares the retired `account_sandbox_v1` policy.
pub(super) fn sandboxed(package: &ProviderPackage) -> bool {
    package.manifest.runtime.isolation
        == Some(cowboy_provider_sdk::RuntimeIsolationPolicy::AccountSandboxV1)
}

pub(super) fn retired_error(display_name: &str) -> String {
    format!(
        "{display_name} generation requires retired account_sandbox_v1 isolation; update the session to the current Provider release"
    )
}

/// Exact legacy account key:
/// `hex(sha256("cowboy-account-v1" || 0x00 || service_id || 0x00 || account_id))[..16]`.
pub(super) fn derive_legacy_account_key(service_id: &str, account_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(LEGACY_KEY_DOMAIN);
    hasher.update([0]);
    hasher.update(service_id.as_bytes());
    hasher.update([0]);
    hasher.update(account_id.as_bytes());
    let digest = format!("{:x}", hasher.finalize());
    digest[..LEGACY_KEY_LEN].to_owned()
}

/// Entries under `native/` owned by direct account storage or migration backups
/// that can hold OAuth tokens and must be deleted on account revocation (R2-H7).
fn is_revoked_direct_home_entry(name: &str) -> bool {
    name == "home"
        || name.starts_with("home.pre-migration.")
        || name.starts_with(".home.migrating.")
}

fn sync_dir_and_ancestors(stop_at: &Path, dir: &Path) -> Result<()> {
    let mut cursor = Some(dir);
    while let Some(path) = cursor {
        fs::File::open(path)
            .with_context(|| format!("opening {} for fsync", path.display()))?
            .sync_all()
            .with_context(|| format!("syncing {}", path.display()))?;
        if path == stop_at {
            break;
        }
        cursor = path.parent();
    }
    Ok(())
}

fn read_legacy_fence_doc(path: &Path) -> Result<Option<LegacyFenceDoc>> {
    match fs::read(path) {
        Ok(bytes) => {
            ensure!(bytes.len() <= 16 * 1024, "legacy fence file too large");
            let doc: LegacyFenceDoc = serde_json::from_slice(&bytes)
                .with_context(|| format!("invalid legacy fence {}", path.display()))?;
            Ok(Some(doc))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
    }
}

fn merge_legacy_docs(
    account_doc: Option<LegacyFenceDoc>,
    tombstone_doc: Option<LegacyFenceDoc>,
) -> Option<AccountControlRecord> {
    let mut merged: Option<AccountControlRecord> = None;
    for doc in [account_doc, tombstone_doc].into_iter().flatten() {
        let entry = merged.get_or_insert(AccountControlRecord {
            schema: 1,
            fence_epoch: 0,
            fenced: false,
            disposition: None,
            removal: None,
            legacy_disposition_unresolved: false,
            legacy_superseded_before_generation: None,
        });
        entry.fence_epoch = entry.fence_epoch.max(doc.fence_epoch);
        entry.fenced |= doc.fenced.is_some();
        if let Some(disp) = doc.disposition {
            let replace = entry
                .disposition
                .as_ref()
                .is_none_or(|cur| disp.revision > cur.revision);
            if replace {
                entry.disposition = Some(disp);
            }
        }
        if let Some(rem) = doc.removal.and_then(|r| r.operation_id) {
            entry.fenced = true;
            entry.removal = Some(RemovalTombstone {
                operation_id: rem,
                direct_home_removed: false,
                home_removed: false,
                user_removed: false,
            });
        }
    }
    merged
}

fn merge_record_with_legacy(current: &mut AccountControlRecord, legacy: AccountControlRecord) {
    current.fence_epoch = current.fence_epoch.max(legacy.fence_epoch);
    current.fenced |= legacy.fenced;
    if let Some(disp) = legacy.disposition {
        let replace = current
            .disposition
            .as_ref()
            .is_none_or(|cur| disp.revision > cur.revision);
        if replace {
            current.disposition = Some(disp);
        }
    }
    if current.removal.is_none()
        && let Some(rem) = legacy.removal
    {
        current.fenced = true;
        current.removal = Some(rem);
    }
    current.legacy_disposition_unresolved = false;
}

impl MachinePluginStore {
    /// Record the enrolled Cowboy Service id used for legacy `cga-<key>`
    /// account identity checks (first call wins).
    pub fn set_service_id(&self, service_id: String) {
        if !service_id.is_empty() {
            let _ = self.service_id.set(service_id);
        }
    }

    /// Serialize `Stop`, `Admit`, `Remove`, and named-only `NativeLogout`
    /// operations for one account.
    pub async fn lock_account_fence_gate(
        &self,
        account: &ProviderAccountId,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        let gate = {
            let mut gates = self.account_fence_gates.lock();
            gates.retain(|_, weak| weak.strong_count() > 0);
            if let Some(existing) = gates.get(account).and_then(std::sync::Weak::upgrade) {
                existing
            } else {
                let gate = std::sync::Arc::new(tokio::sync::Mutex::new(()));
                gates.insert(account.clone(), std::sync::Arc::downgrade(&gate));
                gate
            }
        };
        gate.lock_owned().await
    }

    /// Record a strictly monotonic Controller claim attempt for `operation_id`
    /// synchronously upon command arrival, fencing out any earlier queued or
    /// delayed dispatch for the same operation. Returns `false` if `attempt`
    /// is 0 or already superseded.
    pub fn fence_native_purge_attempt(&self, operation_id: &str, attempt: u64) -> bool {
        if attempt == 0 {
            return false;
        }
        let mut fences = self.native_purge_fences.lock();
        let entry = fences.entry(operation_id.to_owned()).or_default();
        if entry.highest_attempt >= attempt {
            return false;
        }
        entry.highest_attempt = attempt;
        true
    }

    /// Returns `true` iff `attempt` is non-zero and has not been superseded by
    /// a newer Controller dispatch for `operation_id` on this Machine.
    pub fn is_current_native_purge_attempt(&self, operation_id: &str, attempt: u64) -> bool {
        if attempt == 0 {
            return false;
        }
        let fences = self.native_purge_fences.lock();
        fences
            .get(operation_id)
            .is_none_or(|fence| fence.highest_attempt <= attempt)
    }

    /// Returns `true` iff `attempt` is still current AND no attempt for
    /// `operation_id` has transitioned into `Started` on this Machine, so
    /// publishing `Busy` is safe.
    pub fn can_publish_native_purge_busy(&self, operation_id: &str, attempt: u64) -> bool {
        if attempt == 0 {
            return false;
        }
        let fences = self.native_purge_fences.lock();
        fences
            .get(operation_id)
            .is_none_or(|fence| !fence.started && fence.highest_attempt <= attempt)
    }

    /// Atomically transition `operation_id` from queued to started iff `attempt`
    /// has not been superseded (R4-F4). Called immediately before unlinking
    /// (after the `Started` journal is synced, or when recovering `Started`).
    pub fn try_commit_native_purge_started(&self, operation_id: &str, attempt: u64) -> bool {
        if attempt == 0 {
            return false;
        }
        let mut fences = self.native_purge_fences.lock();
        let entry = fences.entry(operation_id.to_owned()).or_default();
        if entry.highest_attempt > attempt {
            return false;
        }
        entry.highest_attempt = entry.highest_attempt.max(attempt);
        entry.started = true;
        true
    }

    /// Activate the per-account native purge guard under `auth_candidates` so
    /// any in-flight launch reservation that already passed fence checks has
    /// committed its unexited worker journal before purge revalidation begins.
    #[cfg(test)]
    pub fn acquire_native_purge_guard(&self, account: &ProviderAccountId) -> NativePurgeGuard {
        self.try_acquire_native_purge_guard(account)
            .expect("idle launch lock")
    }

    pub fn try_acquire_native_purge_guard(
        &self,
        account: &ProviderAccountId,
    ) -> Option<NativePurgeGuard> {
        let _launch_guard = self.auth_candidates.try_lock()?;
        let mut active = self.active_native_purges.lock();
        *active.entry(account.clone()).or_insert(0) += 1;
        drop(active);
        Some(NativePurgeGuard {
            account_id: account.clone(),
            active: std::sync::Arc::clone(&self.active_native_purges),
        })
    }

    /// Refuse worker admission, adoption, reconnect, or launch while a native
    /// conversation purge holds the purge guard for `account`.
    pub fn ensure_no_native_purge_active(&self, account: &ProviderAccountId) -> Result<()> {
        if account.is_default() {
            return Ok(());
        }
        let active = self.active_native_purges.lock();
        ensure!(
            active.get(account).copied().unwrap_or(0) == 0,
            "account_purge_in_progress"
        );
        Ok(())
    }

    pub(in crate::machine_plugins) fn ensure_native_purge_active(
        &self,
        account: &ProviderAccountId,
    ) -> Result<()> {
        ensure!(!account.is_default(), "named account required");
        let active = self.active_native_purges.lock();
        ensure!(
            active.get(account).copied().unwrap_or(0) > 0,
            "native conversation purge guard must be held for account {}",
            account.as_str()
        );
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn new_for_account_fence_test(root: &Path) -> Self {
        let legacy_root = root.join("legacy-sandbox");
        #[cfg(target_os = "linux")]
        let env = {
            use std::os::unix::process::ExitStatusExt as _;
            let passwd = root.join("passwd");
            let cgroup_root = root.join("cgroup");
            let _ = fs::write(&passwd, "root:x:0:0:root:/root:/bin/sh\n");
            let _ = fs::create_dir_all(&cgroup_root);
            let _ = fs::write(cgroup_root.join("cgroup.controllers"), "cpu memory pids\n");
            LegacySandboxEnv {
                root: legacy_root,
                passwd,
                systemctl: Some(std::sync::Arc::new(|args| {
                    let stdout = if args.contains(&"show") {
                        let unit = args.last().copied().unwrap_or("");
                        if unit == systemd::DIRECT_USER_UNIT_SLICE {
                            format!(
                                "Id={unit}\nLoadState=loaded\nControlGroup=/user.slice/user-1000.slice/user@1000.service/app.slice\n"
                            )
                            .into_bytes()
                        } else {
                            format!(
                                "Id={unit}\nLoadState=not-found\nActiveState=inactive\nSubState=dead\nJob=\nControlGroup=\nTasksCurrent=[not set]\nSliceOf=\n"
                            )
                            .into_bytes()
                        }
                    } else {
                        Vec::new()
                    };
                    Ok(std::process::Output {
                        status: std::process::ExitStatus::from_raw(0),
                        stdout,
                        stderr: Vec::new(),
                    })
                })),
                cgroup_root: Some(cgroup_root),
            }
        };
        #[cfg(not(target_os = "linux"))]
        let env = LegacySandboxEnv { root: legacy_root };
        let store = Self::new(root, Platform::Linux, "x86_64".into())
            .expect("test MachinePluginStore")
            .with_legacy_sandbox_env(env);
        store.set_service_id("svc-test".into());
        store
    }

    #[cfg(test)]
    pub(super) fn with_legacy_sandbox_env(&self, env: LegacySandboxEnv) -> Self {
        let mut copy = self.clone();
        copy.legacy_sandbox = std::sync::Arc::new(env);
        copy
    }

    /// Why a retired sandboxed Provider cannot run here; `None` for direct
    /// Providers.
    pub(super) fn account_sandbox_unavailable(package: &ProviderPackage) -> Option<String> {
        sandboxed(package).then(|| retired_error(&package.manifest.display.name))
    }

    pub(super) fn legacy_account_key(&self, account_id: &ProviderAccountId) -> Result<String> {
        ensure!(!account_id.is_default(), "named account required");
        let service_id = self
            .service_id
            .get()
            .context("service_id is required to derive legacy account sandbox identity")?;
        Ok(derive_legacy_account_key(service_id, account_id.as_str()))
    }

    pub(super) fn account_control_dir(&self, account_id: &ProviderAccountId) -> PathBuf {
        self.auth_base
            .join("account-controls")
            .join(account_id.as_str())
    }

    fn account_control_path(&self, account_id: &ProviderAccountId, provider_id: &str) -> PathBuf {
        self.account_control_dir(account_id)
            .join(format!("{provider_id}.json"))
    }

    /// Durability boundary includes both `provider-auth` AND its parent
    /// `state_dir` so a fresh store cannot lose the namespace after a crash.
    pub(super) fn sync_account_control_ancestors(&self, dir: &Path) -> Result<()> {
        let stop_at = self.auth_base.parent().unwrap_or(&self.auth_base);
        sync_dir_and_ancestors(stop_at, dir)
    }

    fn read_account_control(
        &self,
        account_id: &ProviderAccountId,
        provider_id: &str,
    ) -> Result<Option<AccountControlRecord>> {
        let rel = format!(
            "account-controls/{}/{provider_id}.json",
            account_id.as_str()
        );
        match native_identity::read_login_file(&self.auth_base, &rel, 16 * 1024) {
            Ok(bytes) => {
                let record: AccountControlRecord = serde_json::from_slice(&bytes)
                    .with_context(|| format!("invalid account control {rel}"))?;
                ensure!(record.schema == 1, "unsupported account control schema");
                Ok(Some(record))
            }
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Inspect legacy `account-sandbox` state so previously confirmed stops,
    /// ordered revisions, and removals cannot be dropped across cutover.
    fn read_legacy_control(
        &self,
        account_id: &ProviderAccountId,
    ) -> Result<Option<AccountControlRecord>> {
        match fs::symlink_metadata(&self.legacy_sandbox.root) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(error).with_context(|| {
                    format!(
                        "checking legacy sandbox root {}",
                        self.legacy_sandbox.root.display()
                    )
                });
            }
            Ok(meta) => {
                ensure!(
                    meta.is_dir(),
                    "legacy sandbox root {} is not a directory",
                    self.legacy_sandbox.root.display()
                );
            }
        }
        let key = self.legacy_account_key(account_id)?;
        let meta_path = self
            .legacy_sandbox
            .root
            .join("accounts")
            .join(&key)
            .join("meta.json");
        let fence_path = self
            .legacy_sandbox
            .root
            .join("fences")
            .join(format!("{key}.json"));
        let account_doc = read_legacy_fence_doc(&meta_path)?;
        let tombstone_doc = read_legacy_fence_doc(&fence_path)?;
        Ok(merge_legacy_docs(account_doc, tombstone_doc))
    }

    fn write_account_control_and_sync(
        &self,
        account_id: &ProviderAccountId,
        provider_id: &str,
        record: &AccountControlRecord,
    ) -> Result<()> {
        let controls_root = self.auth_base.join("account-controls");
        let account_dir = self.account_control_dir(account_id);
        for dir in [&controls_root, &account_dir] {
            crate::provider_account::prepare_private_directory(dir)?;
        }
        atomic_write(
            &self.account_control_path(account_id, provider_id),
            &serde_json::to_vec(record)?,
            0o600,
        )?;
        self.sync_account_control_ancestors(&account_dir)
    }

    /// Refuse launches, logins, and usage collection for a fenced named account.
    pub(super) fn ensure_account_not_fenced(&self, provider_id: &str) -> Result<()> {
        self.ensure_named_account_not_fenced(&self.account_id, provider_id)
    }

    /// Verify a named-only account is durably fenced before executing a
    /// history-preserving native logout on its persistent direct home (R2-H5).
    pub fn ensure_account_fenced_for_logout(
        &self,
        account_id: &ProviderAccountId,
        provider_id: &str,
    ) -> Result<()> {
        if account_id.is_default() || !crate::provider_account::named_only(provider_id) {
            return Ok(());
        }
        validate_plugin_id(provider_id)?;
        let _guard = self.auth_candidates.lock();
        let record = match self.read_account_control(account_id, provider_id)? {
            Some(record) => Some(record),
            None => self.read_legacy_control(account_id)?,
        };
        ensure!(
            record.is_some_and(|r| r.fenced),
            "account {} must be fenced before native logout",
            account_id.as_str()
        );
        Ok(())
    }

    /// Explicit-account variant usable while holding `auth_candidates` at the
    /// final worker launch admission and release-gate boundaries.
    pub(super) fn ensure_named_account_not_fenced(
        &self,
        account_id: &ProviderAccountId,
        provider_id: &str,
    ) -> Result<()> {
        if account_id.is_default()
            || !crate::provider_account::supports_account_controls(provider_id)
        {
            return Ok(());
        }
        validate_plugin_id(provider_id)?;
        self.ensure_no_native_purge_active(account_id)?;
        let record = match self.read_account_control(account_id, provider_id)? {
            Some(record) => Some(record),
            None if crate::provider_account::named_only(provider_id) => {
                self.read_legacy_control(account_id)?
            }
            None => None,
        };
        if let Some(record) = record {
            ensure!(
                !record.legacy_disposition_unresolved,
                "account {} has unresolved legacy sandbox disposition; import legacy state before direct admission",
                account_id.as_str()
            );
            ensure!(
                record.removal.is_none(),
                "account {} has been removed",
                account_id.as_str()
            );
            ensure!(
                !record.fenced,
                "account {} is fenced (epoch {})",
                account_id.as_str(),
                record.fence_epoch
            );
        }
        Ok(())
    }

    /// Persist a monotonic account fence (`Stop` or `Admit`) for a named-only
    /// Provider outside `native/` (`account-controls/<account>/<provider>.json`).
    /// Callers must hold `lock_account_fence_gate(&request.account_id)` across
    /// fence persistence, teardown, and confirmation.
    #[allow(clippy::too_many_lines)] // One monotonic fence admission and persistence transaction.
    pub fn account_sandbox_fence(
        &self,
        request: &crate::provider_account::AccountFenceRequest,
    ) -> Result<crate::provider_account::AccountFenceObservation> {
        use crate::provider_account::AccountFenceObservation;
        ensure!(
            !request.account_id.is_default(),
            "named account fence required"
        );
        validate_plugin_id(&request.provider_id)?;
        ensure!(
            crate::provider_account::supports_account_controls(&request.provider_id),
            "only account-controlled Providers use account fences"
        );
        let has_legacy_sandbox = crate::provider_account::named_only(&request.provider_id);
        let _guard = self.auth_candidates.lock();
        let action_kind = FenceActionKind::from(request.action);
        let desired_fenced = matches!(request.action, AccountFenceAction::Stop);
        let existing_local =
            self.read_account_control(&request.account_id, &request.provider_id)?;
        let mut merged_legacy = false;
        let mut current = match existing_local.clone() {
            Some(mut record) => {
                // If an earlier local Stop tightened while legacy metadata was
                // unreadable, resolve legacy state before admitting (R2-H4/R3-H6).
                if has_legacy_sandbox && record.legacy_disposition_unresolved {
                    match self.read_legacy_control(&request.account_id) {
                        Ok(Some(legacy)) => {
                            merge_record_with_legacy(&mut record, legacy);
                            merged_legacy = true;
                        }
                        // Disappearing legacy files must NOT silently clear an
                        // unresolved legacy high-water mark (R3-H6); require
                        // authoritative import or readable legacy reconciliation.
                        Ok(None) if !desired_fenced => {
                            bail!(
                                "conflict: legacy account-sandbox disposition is unresolved and legacy metadata is absent; import legacy state before admitting"
                            );
                        }
                        Err(error) if !desired_fenced => {
                            return Err(error.context(
                                "conflict: legacy account-sandbox disposition is unresolved; import legacy state before admitting",
                            ));
                        }
                        Ok(None) | Err(_) => {}
                    }
                }
                record
            }
            None if has_legacy_sandbox => match self.read_legacy_control(&request.account_id) {
                Ok(Some(legacy)) => legacy,
                Ok(None) => AccountControlRecord {
                    schema: 1,
                    ..AccountControlRecord::default()
                },
                // An unreadable root-owned legacy file must never allow Admit,
                // while Stop may tighten locally and mark legacy unresolved so
                // a delayed Admit can never bypass a higher legacy revision.
                Err(_) if desired_fenced => AccountControlRecord {
                    schema: 1,
                    legacy_disposition_unresolved: true,
                    ..AccountControlRecord::default()
                },
                Err(error) => return Err(error),
            },
            None => AccountControlRecord {
                schema: 1,
                ..AccountControlRecord::default()
            },
        };

        if current.removal.is_some() && !desired_fenced {
            bail!("conflict: removed account cannot be readmitted");
        }

        if let Some(rev) = request.revision {
            if let Some(disp) = &current.disposition {
                if rev < disp.revision {
                    bail!(
                        "conflict: account fence revision {rev} is superseded by {}",
                        disp.revision
                    );
                }
                if rev == disp.revision {
                    if disp.operation_id == request.operation_id
                        && disp.action == action_kind
                        && current.fenced == desired_fenced
                    {
                        if existing_local.is_some() && !merged_legacy {
                            self.sync_account_control_ancestors(
                                &self.account_control_dir(&request.account_id),
                            )?;
                        } else {
                            self.write_account_control_and_sync(
                                &request.account_id,
                                &request.provider_id,
                                &current,
                            )?;
                        }
                        return Ok(AccountFenceObservation {
                            request: request.clone(),
                            fence_epoch: Some(current.fence_epoch),
                            fenced: current.fenced,
                            stopped: Vec::new(),
                        });
                    }
                    bail!(
                        "conflict: account fence revision {rev} already applied another operation"
                    );
                }
            }
            current.disposition = Some(OrderedDisposition {
                revision: rev,
                operation_id: request.operation_id.clone(),
                action: action_kind,
            });
            current.fence_epoch = current.fence_epoch.saturating_add(1);
            current.fenced = desired_fenced;
        } else if desired_fenced {
            if !current.fenced || current.fence_epoch == 0 {
                current.fence_epoch = current.fence_epoch.saturating_add(1);
            }
            current.fenced = true;
        } else {
            if let Some(disp) = &current.disposition {
                bail!(
                    "conflict: account fence is owned by control revision {}; admit needs a revision",
                    disp.revision
                );
            }
            current.fence_epoch = current.fence_epoch.saturating_add(1);
            current.fenced = false;
        }

        current.schema = 1;
        self.write_account_control_and_sync(&request.account_id, &request.provider_id, &current)?;
        Ok(AccountFenceObservation {
            request: request.clone(),
            fence_epoch: Some(current.fence_epoch),
            fenced: current.fenced,
            stopped: Vec::new(),
        })
    }

    /// Fast-path idempotent replay of an already-completed removal tombstone
    /// without running live process/systemd probes (R2-M4). Re-syncs the
    /// control directory and its ancestors through `state_dir`.
    pub fn replay_completed_account_removal(
        &self,
        request: &crate::provider_account::AccountRemoveRequest,
    ) -> Result<Option<crate::provider_account::AccountRemoveObservation>> {
        ensure!(
            !request.account_id.is_default(),
            "named account removal required"
        );
        validate_plugin_id(&request.provider_id)?;
        ensure!(
            crate::provider_account::named_only(&request.provider_id),
            "only named-only Providers use account removal"
        );
        let _guard = self.auth_candidates.lock();
        let Some(record) = self.read_account_control(&request.account_id, &request.provider_id)?
        else {
            return Ok(None);
        };
        let Some(removal) = &record.removal else {
            return Ok(None);
        };
        ensure!(
            removal.operation_id == request.operation_id,
            "conflict: account removal already recorded for operation {}",
            removal.operation_id
        );
        if removal.direct_home_removed && removal.home_removed && removal.user_removed {
            self.sync_account_control_ancestors(&self.account_control_dir(&request.account_id))?;
            return Ok(Some(crate::provider_account::AccountRemoveObservation {
                request: request.clone(),
                home_removed: true,
                user_removed: true,
            }));
        }
        Ok(None)
    }

    /// Establish a revocation-scoped local fence (`fenced = true`) before
    /// stopping live processes and deleting the home, so unblocked accounts can
    /// be revoked cleanly without modifying Controller `disposition` (R2-H3).
    pub fn fence_for_removal(
        &self,
        request: &crate::provider_account::AccountRemoveRequest,
    ) -> Result<()> {
        ensure!(
            !request.account_id.is_default(),
            "named account removal required"
        );
        validate_plugin_id(&request.provider_id)?;
        ensure!(
            crate::provider_account::named_only(&request.provider_id),
            "only named-only Providers use account removal"
        );
        let _guard = self.auth_candidates.lock();
        let mut record =
            match self.read_account_control(&request.account_id, &request.provider_id)? {
                Some(record) => record,
                None => match self.read_legacy_control(&request.account_id) {
                    Ok(Some(legacy)) => legacy,
                    Ok(None) => AccountControlRecord {
                        schema: 1,
                        ..AccountControlRecord::default()
                    },
                    Err(_) => AccountControlRecord {
                        schema: 1,
                        legacy_disposition_unresolved: true,
                        ..AccountControlRecord::default()
                    },
                },
            };
        if let Some(removal) = &record.removal {
            ensure!(
                removal.operation_id == request.operation_id,
                "conflict: account removal already recorded for operation {}",
                removal.operation_id
            );
        } else {
            // Persist the operation-scoped revocation marker on the very first
            // fence write so a delayed Admit cannot reopen the account if
            // teardown fails or the Machine restarts before deletion (R3-H7).
            record.removal = Some(RemovalTombstone {
                operation_id: request.operation_id.clone(),
                direct_home_removed: false,
                home_removed: false,
                user_removed: false,
            });
        }
        if !record.fenced || record.fence_epoch == 0 {
            record.fence_epoch = record.fence_epoch.saturating_add(1);
        }
        record.schema = 1;
        record.fenced = true;
        self.write_account_control_and_sync(&request.account_id, &request.provider_id, &record)
    }

    /// Verify legacy `/var/lib/cowboy-account-sandbox/accounts/<key>` and
    /// system user `cga-<key>` are both absent on Linux before confirming a
    /// revocation removal receipt.
    fn verify_legacy_sandbox_absent(&self, account_id: &ProviderAccountId) -> Result<(bool, bool)> {
        #[cfg(target_os = "linux")]
        {
            let key = self.legacy_account_key(account_id)?;
            let legacy_account_dir = self.legacy_sandbox.root.join("accounts").join(&key);
            let legacy_home_absent = matches!(
                fs::symlink_metadata(&legacy_account_dir),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound
            );
            let legacy_user = format!("{LEGACY_USER_PREFIX}{key}");
            let passwd = fs::read_to_string(&self.legacy_sandbox.passwd).with_context(|| {
                format!(
                    "reading {} to verify legacy user absence",
                    self.legacy_sandbox.passwd.display()
                )
            })?;
            let legacy_user_absent = !passwd
                .lines()
                .any(|line| line.split(':').next() == Some(legacy_user.as_str()));
            Ok((legacy_home_absent, legacy_user_absent))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = account_id;
            Ok((true, true))
        }
    }

    /// Remove a revoked named-only account's persistent direct `native/home`
    /// (plus any migration backup/staging projections) while preserving a
    /// durable revocation tombstone with independent `direct_home_removed` and
    /// legacy absence phases.
    #[allow(clippy::too_many_lines)] // One fenced revocation removal transaction.
    pub fn account_sandbox_remove(
        &self,
        request: &crate::provider_account::AccountRemoveRequest,
    ) -> Result<crate::provider_account::AccountRemoveObservation> {
        ensure!(
            !request.account_id.is_default(),
            "named account removal required"
        );
        validate_plugin_id(&request.provider_id)?;
        ensure!(
            crate::provider_account::named_only(&request.provider_id),
            "only named-only Providers use account removal"
        );
        let _guard = self.auth_candidates.lock();
        let existing_local =
            self.read_account_control(&request.account_id, &request.provider_id)?;
        let mut record = match existing_local.clone() {
            Some(record) => record,
            None => {
                self.read_legacy_control(&request.account_id)?
                    .unwrap_or(AccountControlRecord {
                        schema: 1,
                        ..AccountControlRecord::default()
                    })
            }
        };

        let mut direct_already_removed = false;
        if let Some(removal) = &record.removal {
            ensure!(
                removal.operation_id == request.operation_id,
                "conflict: account removal already recorded for operation {}",
                removal.operation_id
            );
            if removal.direct_home_removed && removal.home_removed && removal.user_removed {
                if existing_local.is_some() {
                    self.sync_account_control_ancestors(
                        &self.account_control_dir(&request.account_id),
                    )?;
                } else {
                    self.write_account_control_and_sync(
                        &request.account_id,
                        &request.provider_id,
                        &record,
                    )?;
                }
                return Ok(crate::provider_account::AccountRemoveObservation {
                    request: request.clone(),
                    home_removed: true,
                    user_removed: true,
                });
            }
            direct_already_removed = removal.direct_home_removed;
        }

        ensure!(record.fenced, "account removal requires a fenced account");
        let scan =
            self.account_worker_exits_scan_locked(&request.account_id, &request.provider_id)?;
        ensure!(
            scan.errors.is_empty(),
            "account worker exit journals unreadable: {}",
            scan.errors.join("; ")
        );
        for exit in scan.exits {
            ensure!(
                exit.tree_exited,
                "account worker session {} exit is unconfirmed",
                exit.session
            );
        }
        self.for_account_readonly(&request.account_id)
            .ensure_native_auth_trees_exited_locked(&request.provider_id)?;
        self.ensure_direct_usage_unit_absent_locked(&request.account_id)?;
        self.confirm_account_cga_units_gone(&request.account_id)?;

        record.schema = 1;
        record.fenced = true;
        if record.fence_epoch == 0 {
            record.fence_epoch = 1;
        }
        if !direct_already_removed {
            // Persist tombstone BEFORE touching native/ so the revision
            // high-water mark and operation_id survive any mid-delete crash.
            record.removal = Some(RemovalTombstone {
                operation_id: request.operation_id.clone(),
                direct_home_removed: false,
                home_removed: false,
                user_removed: false,
            });
            self.write_account_control_and_sync(
                &request.account_id,
                &request.provider_id,
                &record,
            )?;

            remove_projection::remove_matching_below_named_native(
                &self.auth_base,
                request.account_id.as_str(),
                &request.provider_id,
                is_revoked_direct_home_entry,
            )?;

            // Commit completion of the direct-home phase BEFORE legacy checks
            // so retries waiting on legacy cleanup never delete a newer home.
            record.removal = Some(RemovalTombstone {
                operation_id: request.operation_id.clone(),
                direct_home_removed: true,
                home_removed: false,
                user_removed: false,
            });
            self.write_account_control_and_sync(
                &request.account_id,
                &request.provider_id,
                &record,
            )?;
        }

        let (legacy_home_absent, legacy_user_absent) =
            self.verify_legacy_sandbox_absent(&request.account_id)?;
        record.removal = Some(RemovalTombstone {
            operation_id: request.operation_id.clone(),
            direct_home_removed: true,
            home_removed: legacy_home_absent,
            user_removed: legacy_user_absent,
        });
        self.write_account_control_and_sync(&request.account_id, &request.provider_id, &record)?;
        Ok(crate::provider_account::AccountRemoveObservation {
            request: request.clone(),
            home_removed: legacy_home_absent,
            user_removed: legacy_user_absent,
        })
    }

    /// Lightweight scoped view that never creates directories on disk.
    pub(crate) fn for_account_readonly(&self, account: &ProviderAccountId) -> Self {
        let mut scoped = self.clone();
        scoped.account_id = account.clone();
        scoped.auth_root = if account.is_default() {
            self.auth_base.clone()
        } else {
            self.auth_base.join("accounts").join(account.as_str())
        };
        scoped
    }

    /// Confirm no retired `cga-<key>-*` unit, queued job, or descendant process
    /// inside `cowboy-accounts-<key>.slice` remains for `account_id` on Linux.
    /// A retired slice may still be active once its child units have exited.
    pub fn confirm_account_cga_units_gone(&self, account_id: &ProviderAccountId) -> Result<()> {
        if account_id.is_default() {
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        {
            let key = self.legacy_account_key(account_id)?;
            systemd::confirm_legacy_account_units_and_slice_gone(&self.legacy_sandbox, &key)?;
        }
        Ok(())
    }

    /// Whether an older legacy `account_sandbox` generation was authoritatively
    /// superseded in legacy image custody by privileged migration to direct
    /// execution (R3-M5). Caller holds `auth_candidates`.
    pub(in crate::machine_plugins) fn legacy_generation_superseded_locked(
        &self,
        provider_id: &str,
        generation: u64,
    ) -> Result<bool> {
        if self.account_id.is_default() || !crate::provider_account::named_only(provider_id) {
            return Ok(false);
        }
        let Some(record) = self.read_account_control(&self.account_id, provider_id)? else {
            return Ok(false);
        };
        Ok(record
            .legacy_superseded_before_generation
            .is_some_and(|migrated| generation < migrated))
    }

    /// Resolve the deterministic cgroup v2 path for a transient user unit
    /// under `app.slice` before spawn (R3-H8).
    pub async fn expected_user_systemd_unit_cgroup(&self, unit: &str) -> Result<Option<String>> {
        let env = std::sync::Arc::clone(&self.legacy_sandbox);
        let unit = unit.to_owned();
        tokio::task::spawn_blocking(move || {
            systemd::expected_user_unit_cgroup_blocking(&env, &unit)
        })
        .await
        .map_err(anyhow::Error::from)?
    }

    /// Confirm a direct transient user unit (`cowboy-auth-*.service` or
    /// `cowboy-usage-*.service`) has exited and its bound/deterministic cgroup
    /// is empty on cgroup v2 (R2-H1/H2, R3-H8).
    pub async fn confirm_user_systemd_unit_exited(
        &self,
        unit: &str,
        expected_cgroup: Option<&str>,
        stop_first: bool,
    ) -> Result<()> {
        let env = std::sync::Arc::clone(&self.legacy_sandbox);
        let unit = unit.to_owned();
        let expected_cgroup = expected_cgroup.map(str::to_owned);
        tokio::task::spawn_blocking(move || {
            systemd::confirm_user_unit_exited_blocking(
                &env,
                &unit,
                expected_cgroup.as_deref(),
                stop_first,
            )
        })
        .await
        .map_err(anyhow::Error::from)?
    }

    /// Confirm no retired `cga-*` unit remains for `session`.
    pub fn confirm_session_account_units_gone(
        &self,
        key: &crate::provider_account::SessionAgentKey,
    ) -> Result<()> {
        let Some(receipt) = self.account_worker_exit(key)? else {
            return Ok(());
        };
        let Some(binding) = &receipt.binding else {
            return Ok(());
        };
        let (provider, digest) = binding.provider_generation();
        self.confirm_session_account_units_gone_for_binding(&receipt.account, provider, digest)
    }

    /// Launch-UUID-scoped variant holding `auth_candidates` across receipt
    /// validation and legacy `cga-*` check.
    pub fn confirm_session_account_units_gone_for_launch(
        &self,
        key: &crate::provider_account::SessionAgentKey,
        expected_launch: uuid::Uuid,
    ) -> Result<()> {
        let _guard = self.auth_candidates.lock();
        let Some(receipt) = self.account_worker_exit(key)? else {
            return Ok(());
        };
        if receipt.launch != expected_launch {
            return Ok(());
        }
        let Some(binding) = &receipt.binding else {
            return Ok(());
        };
        let (provider, digest) = binding.provider_generation();
        self.confirm_session_account_units_gone_for_binding(&receipt.account, provider, digest)
    }

    fn confirm_session_account_units_gone_for_binding(
        &self,
        account: &ProviderAccountId,
        provider: &str,
        digest: &str,
    ) -> Result<()> {
        if !crate::provider_account::named_only(provider) {
            return Ok(());
        }
        match self.package_for_generation(provider, digest) {
            Ok((package, _)) if !sandboxed(&package) => Ok(()),
            Ok(_) | Err(_) => self.confirm_account_cga_units_gone(account),
        }
    }

    /// Confirm a legacy `cga-*` unit named on an older worker snapshot is gone.
    pub fn confirm_account_unit_gone(&self, unit: &str) -> Result<()> {
        systemd::confirm_cga_unit_inactive_with(&self.legacy_sandbox, unit)
    }
}

// The transient service is independent of its systemd-run client. Transfer
// ownership (including any staged home) to the reaper on cancellation or
// failed proof. Serialized accounts additionally retain the durable binding.
#[cfg(test)]
tokio::task_local!(static TEST_FLOOR_ENV: LegacySandboxEnv);
pub(super) struct FloorUnit(Option<Box<FloorService>>);
struct FloorService {
    name: String,
    cgroup: String,
    env: LegacySandboxEnv,
    home: Option<std::sync::Arc<StagedProbeHome>>,
}
impl FloorService {
    fn stop_and_confirm(&self) -> Result<()> {
        systemd::confirm_user_unit_exited_blocking(&self.env, &self.name, Some(&self.cgroup), true)
    }
}
impl FloorUnit {
    pub(super) fn prepare(name: String) -> Result<Self> {
        #[cfg(test)]
        let env = TEST_FLOOR_ENV.try_with(Clone::clone).unwrap_or_default();
        #[cfg(not(test))]
        let env = LegacySandboxEnv::default();
        Self::prepare_in(name, env)
    }
    pub(super) fn prepare_in(name: String, env: LegacySandboxEnv) -> Result<Self> {
        let cgroup = systemd::expected_user_unit_cgroup_blocking(&env, &name)?
            .context("helper cgroup unavailable")?;
        Ok(Self(Some(Box::new(FloorService {
            name,
            cgroup,
            env,
            home: None,
        }))))
    }
    pub(super) fn bind(&self) -> Result<()> {
        if let Some(lease) = crate::account_admission::current() {
            let service = self.0.as_ref().context("finished floor service")?;
            lease.bind_helper(&service.name, &service.cgroup)?;
        }
        Ok(())
    }
    pub(super) fn helper(id: &str, command: &mut tokio::process::Command) -> Result<Self> {
        let unit = Self::prepare(crate::machine_floor::process::helper(id, command)?)?;
        unit.bind()?;
        Ok(unit)
    }
    pub(super) fn retain_home(mut self, home: std::sync::Arc<StagedProbeHome>) -> Self {
        if let Some(service) = self.0.as_mut() {
            service.home = Some(home);
        }
        self
    }
    pub(super) async fn finish(mut self) -> Result<()> {
        tokio::task::spawn_blocking(move || {
            self.0
                .as_ref()
                .context("finished floor service")?
                .stop_and_confirm()?;
            self.0.take();
            Ok(())
        })
        .await?
    }
    pub(super) async fn finish_optional(unit: Option<Self>) -> Result<()> {
        if let Some(unit) = unit {
            unit.finish().await?;
        }
        Ok(())
    }
}
// None means no worker. Take the current batch out of the lock during
// systemctl calls so cancelling another probe never waits for an older one.
static PENDING_FLOOR_EXITS: parking_lot::Mutex<Option<Vec<FloorService>>> =
    parking_lot::Mutex::new(None);

fn retry_floor_exits() {
    let mut batch = Vec::new();
    loop {
        {
            let mut pending = PENDING_FLOOR_EXITS.lock();
            if let Some(queue) = pending.as_mut() {
                batch.append(queue);
            }
            if batch.is_empty() {
                *pending = None;
                return;
            }
        }
        batch.retain(|service| match service.stop_and_confirm() {
            Ok(()) => false,
            Err(error) => {
                tracing::warn!(%error,"retrying helper service cleanup");
                true
            }
        });
        if !batch.is_empty() {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
}

impl Drop for FloorUnit {
    fn drop(&mut self) {
        let Some(service) = self.0.take() else { return };
        let mut pending = PENDING_FLOOR_EXITS.lock();
        if let Some(queue) = pending.as_mut() {
            queue.push(*service);
        } else {
            *pending = Some(vec![*service]);
            std::thread::spawn(retry_floor_exits);
        }
    }
}
