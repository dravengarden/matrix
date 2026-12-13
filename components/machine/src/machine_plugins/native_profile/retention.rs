//! Retire superseded native projections without losing their permanent
//! operation reservations. The small schema-one reservation stub prevents
//! reuse of a generation/request even by a rolled-back Machine.
use super::*;
use crate::generation_retention::{NamedAccountAuthOutcome, NativeAuthRetention};
use crate::machine_plugins::retirement::{
    auth::{
        auth_generation_recent, current_generation, directory_exists, live_auth_entries,
        live_auth_homes, numeric_generation, numeric_tombstone, remove_auth_tombstone,
    },
    rename_to_unique_tombstone,
};

const RETIREMENT_RECORD: &str = "retirement.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Retirement {
    schema: u32,
    account: crate::provider_account::ProviderAccountId,
    provider: String,
    generation: u64,
    request: String,
    digest: String,
    /// Persistent named-only homes keep their history. Retain the exact signed
    /// credential locations, not the old executable or any credential bytes.
    shared_credentials: Vec<String>,
}

impl Retirement {
    fn matches(&self, profile: &Profile) -> bool {
        self.schema == 1
            && self.account == profile.account
            && self.provider == profile.provider
            && self.generation == profile.generation
            && self.request == profile.request
            && self.digest == profile.digest
    }

    fn validate(&self, profile: &Profile) -> Result<()> {
        ensure!(self.matches(profile), "native retirement scope mismatch");
        digest_generation_name(&profile.digest)?;
        ensure!(
            uses_persistent_account_home(&profile.provider, profile.account_sandbox)
                != self.shared_credentials.is_empty(),
            "native retirement home scope mismatch"
        );
        ensure!(
            self.shared_credentials.iter().all(|relative| {
                let path = Path::new(relative);
                path.file_name().is_some()
                    && path
                        .components()
                        .all(|part| matches!(part, std::path::Component::Normal(_)))
            }),
            "invalid retired native credential path"
        );
        Ok(())
    }

    /// Invoked only on an explicitly authorized, quiesced native logout of
    /// the last shared-home generation. Preserve history and every portable
    /// replica. This is a local file cleanup, not vendor-token revocation.
    pub(super) fn clear_shared_credentials(&self, root: &Path) -> Result<()> {
        use rustix::fs::{Mode, OFlags, fsync, open, openat};
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let root = open(root, flags, Mode::empty())?;
        let pin = remove_projection::MountPin::of(&root)?;
        let home = match openat(&root, "home", flags, Mode::empty()) {
            Ok(home) => home,
            Err(rustix::io::Errno::NOENT) => {
                fsync(&root)?;
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        pin.verify(&home)?;
        for relative in &self.shared_credentials {
            remove_shared_credential(&home, pin, Path::new(relative))?;
        }
        Ok(())
    }
}

/// Only an exact signed credential path is removed, never a symlink target,
/// a hard-linked file, a mounted tree, or the persistent history directory.
fn remove_shared_credential(
    home: &rustix::fd::OwnedFd,
    pin: remove_projection::MountPin,
    path: &Path,
) -> Result<()> {
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, fsync, openat, statat, unlinkat};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut directory = openat(home, ".", flags, Mode::empty())?;
    let parent = path.parent().context("retired credential parent missing")?;
    for part in parent.components() {
        ensure!(
            matches!(part, std::path::Component::Normal(_)),
            "invalid retired credential parent"
        );
        directory = match openat(&directory, part.as_os_str(), flags, Mode::empty()) {
            Ok(next) => next,
            Err(rustix::io::Errno::NOENT) => {
                fsync(&directory)?;
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        pin.verify(&directory)?;
    }
    let name = path
        .file_name()
        .context("retired credential filename missing")?;
    match statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(metadata) => {
            ensure!(
                FileType::from_raw_mode(metadata.st_mode) == FileType::RegularFile
                    && metadata.st_nlink == 1
                    && metadata.st_uid == rustix::process::geteuid().as_raw(),
                "retired native credential is not a private regular file"
            );
            remove_projection::verify_entry_mount(&directory, name, pin)?;
            unlinkat(&directory, name, AtFlags::empty())?;
        }
        Err(rustix::io::Errno::NOENT) => {}
        Err(error) => return Err(error.into()),
    }
    fsync(&directory)?;
    Ok(())
}

impl MachinePluginStore {
    /// A retired reservation is not itself a logout receipt. An exact
    /// subsequent logout may use the local cleanup proof once the committed
    /// rename is completely removed. A plan-only sidecar is not proof.
    pub(super) fn retired_native_reservation_locked(
        &self,
        directory: &Path,
        profile: &Profile,
    ) -> Result<Option<Retirement>> {
        if !profile.revoked {
            return Ok(None);
        }
        let Some(record) = read_retirement(directory)? else {
            return Ok(None);
        };
        record.validate(profile)?;
        ensure!(
            profile.leader_exited
                && profile.process_tree_exited
                && profile.login_succeeded
                && profile.identity.is_some()
                && !profile.account_sandbox,
            "native retirement completion unconfirmed"
        );
        ensure_retired_home_absent(directory)?;
        let generations = self
            .native_profile_root(&profile.provider)
            .join("generations");
        for entry in fs::read_dir(&generations)? {
            let entry = entry?;
            if numeric_tombstone(&entry.file_name().to_string_lossy()) == Some(profile.generation) {
                self.finish_native_tombstone(
                    &profile.provider,
                    profile.generation,
                    &entry.path(),
                    &mut 0,
                )?;
            }
        }
        Ok(Some(record))
    }

    fn native_retention_inventory(&self, provider: &str) -> Result<Vec<(PathBuf, Profile)>> {
        let root = self.native_profile_root(provider);
        if !directory_exists(&root)? || !directory_exists(&root.join("generations"))? {
            return Ok(Vec::new());
        }
        ensure_no_revocation(&root)?;
        let mut profiles = Vec::new();
        for entry in fs::read_dir(root.join("generations"))? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if numeric_tombstone(&name).is_some() {
                continue;
            }
            let generation = numeric_generation(&name).context("invalid native generation")?;
            profiles.push(self.read_native_profile_for_cleanup(provider, generation)?);
        }
        profiles.sort_by_key(|(_, profile)| profile.generation);
        Ok(profiles)
    }

    /// Unknown login/logout operations fence native profile retention.
    /// Neither a missing process nor a leader exit is sufficient to infer
    /// the reservation has ended.
    pub(in crate::machine_plugins) fn native_auth_retention_busy(
        &self,
        provider: &str,
    ) -> Result<bool> {
        Ok(self
            .native_retention_inventory(provider)?
            .iter()
            .any(|(_, profile)| {
                !profile.process_tree_exited
                    || !profile.leader_exited
                    || (profile.login_succeeded && profile.identity.is_none() && !profile.revoked)
                    || profile.logout.as_ref().is_some_and(|logout| {
                        !logout.process_tree_exited || logout.succeeded != Some(true)
                    })
            }))
    }

    fn native_retention_floor(
        &self,
        provider: &str,
        authority: NativeAuthRetention,
        profiles: &[(PathBuf, Profile)],
    ) -> Result<Option<u64>> {
        match authority {
            NativeAuthRetention::KeepAll => Ok(None),
            NativeAuthRetention::ActiveNative { generation } => {
                // A committed current login is the only admissible rollback
                // after an abandoned replacement. Keep it and any newer
                // reservation, not an already superseded successful login.
                Ok(profiles
                    .iter()
                    .find(|(_, profile)| profile.generation == generation)
                    .filter(|(_, profile)| {
                        self.native_profile_receipt(provider, generation, &profile.request)
                            .is_ok()
                    })
                    .map(|_| generation))
            }
            NativeAuthRetention::Portable { generation } => {
                if crate::provider_account::native_only(provider) {
                    return Ok(None);
                }
                let Some(envelope) = self.latest_auth_envelope(provider)? else {
                    return Ok(None);
                };
                let root = self.auth_provider_root(provider);
                // A Service vault commit alone cannot supersede local native
                // state until this Machine completed its portable projection.
                if envelope.action != ProviderAuthAction::Apply
                    || envelope.auth_generation < generation
                    || !directory_exists(&root.join("runtime"))?
                    || !directory_exists(&root.join("materialized"))?
                    || current_generation(&root.join("runtime"))?.is_none()
                    || current_generation(&root.join("materialized"))?
                        != Some(envelope.auth_generation)
                    || !self.reconciled_envelope_matches(provider, &envelope)
                {
                    return Ok(None);
                }
                Ok(Some(generation))
            }
        }
    }

    pub(in crate::machine_plugins) fn retire_native_auth_generations_locked(
        &self,
        provider: &str,
        authority: NativeAuthRetention,
        referenced: &BTreeSet<u64>,
        grace: Duration,
        outcome: &mut NamedAccountAuthOutcome,
    ) -> Result<()> {
        let root = self.native_profile_root(provider);
        self.finish_native_retirements(provider, &mut outcome.freed_bytes)?;
        let profiles = self.native_retention_inventory(provider)?;
        if profiles.is_empty() {
            return Ok(());
        }
        let floor = self.native_retention_floor(provider, authority, &profiles)?;
        let live = live_auth_homes(&root.join("generations"));
        let shared_live = live_auth_entries(&root).contains("home");
        let now = SystemTime::now();
        for (directory, profile) in profiles {
            let generation = profile.generation;
            if profile.revoked
                && let Some(record) = read_retirement(&directory)?
            {
                record.validate(&profile)?;
                ensure_retired_home_absent(&directory)?;
                continue;
            }
            let keep = floor.is_none_or(|floor| generation >= floor)
                || referenced.contains(&generation)
                || live.contains(&generation)
                || (uses_persistent_account_home(provider, profile.account_sandbox) && shared_live)
                || auth_generation_recent(&directory.symlink_metadata()?, now, grace)
                || !profile.login_succeeded
                || profile.identity.is_none()
                || profile.revoked
                || profile.logout.is_some()
                // An unmigrated legacy account_sandbox profile has another
                // custody owner. Ordinary directory GC is not its revocation.
                || profile.account_sandbox;
            if keep {
                outcome.native_retained.push(generation);
                continue;
            }
            let record = self.retirement_record(&profile)?;
            let bytes = serde_json::to_vec(&record)?;
            ensure!(
                bytes.len() <= 16 * 1024,
                "native retirement record exceeds read limit"
            );
            atomic_write(&directory.join(RETIREMENT_RECORD), &bytes, 0o600)?;
            fs::File::open(&directory)?.sync_all()?;
            let generations = root.join("generations");
            let tombstone = rename_to_unique_tombstone(&generations, &generation.to_string())?;
            fs::File::open(&generations)?.sync_all()?;
            self.finish_native_tombstone(
                provider,
                generation,
                &tombstone,
                &mut outcome.freed_bytes,
            )?;
            outcome.native_retired.push(generation);
        }
        Ok(())
    }

    fn retirement_record(&self, profile: &Profile) -> Result<Retirement> {
        let shared_credentials =
            if uses_persistent_account_home(&profile.provider, profile.account_sandbox) {
                let (package, _) =
                    self.package_for_generation(&profile.provider, &profile.digest)?;
                ensure!(
                    package.manifest.version == profile.version
                        && package.manifest.compatibility.auth_contract_fingerprint
                            == profile.contract,
                    "retired native profile release mismatch"
                );
                package
                    .manifest
                    .authentication
                    .credential_files
                    .into_iter()
                    .map(|file| file.relative_path)
                    .collect()
            } else {
                Vec::new()
            };
        let record = Retirement {
            schema: 1,
            account: profile.account.clone(),
            provider: profile.provider.clone(),
            generation: profile.generation,
            request: profile.request.clone(),
            digest: profile.digest.clone(),
            shared_credentials,
        };
        record.validate(profile)?;
        Ok(record)
    }

    /// Finish a committed rename by durably restoring the small reservation
    /// before removing any of its large contents. No login/identity evidence
    /// is rewritten as a successful logout by retirement.
    fn finish_native_tombstone(
        &self,
        provider: &str,
        generation: u64,
        tombstone: &Path,
        freed_bytes: &mut u64,
    ) -> Result<()> {
        let root = self.native_profile_root(provider);
        let generations = root.join("generations");
        let target = generations.join(generation.to_string());
        if directory_exists(&target)? {
            let (_, profile) = self.read_native_profile_for_cleanup(provider, generation)?;
            ensure!(
                profile.revoked,
                "native retirement reservation is inconsistent"
            );
            read_retirement(&target)?
                .context("native retirement record missing")?
                .validate(&profile)?;
            ensure_retired_home_absent(&target)?;
        } else {
            let mut profile: Profile = serde_json::from_slice(&native_identity::read_login_file(
                tombstone,
                "profile.json",
                16 * 1024,
            )?)?;
            let record = read_retirement(tombstone)?.context("native retirement record missing")?;
            ensure!(
                profile.schema == 1
                    && profile.account == self.account_id
                    && profile.provider == provider
                    && profile.generation == generation
                    && profile.leader_exited
                    && profile.process_tree_exited
                    && profile.login_succeeded
                    && profile.identity.is_some()
                    && !profile.account_sandbox,
                "retired native profile scope mismatch"
            );
            record.validate(&profile)?;
            profile.revoked = true;
            // The reserved staging namespace is outside generations so every
            // old scanner sees only numeric reservations and retirement
            // tombstones. Retry never needs to infer a partial stub is valid.
            let staging = root.join("retirement-staging");
            prepare_private_directory(&staging)?;
            let stub = staging.join(generation.to_string());
            remove_projection::remove(&stub)?;
            prepare_private_directory(&stub)?;
            logout::persist(&stub, &profile)?;
            atomic_write(
                &stub.join(RETIREMENT_RECORD),
                &serde_json::to_vec(&record)?,
                0o600,
            )?;
            fs::File::open(&stub)?.sync_all()?;
            fs::rename(&stub, &target)?;
            sync_directories(&[&generations, &staging, &root])?;
        }
        remove_auth_tombstone(&generations, tombstone, freed_bytes)
    }

    fn finish_native_retirements(&self, provider: &str, freed_bytes: &mut u64) -> Result<()> {
        let root = self.native_profile_root(provider);
        if !directory_exists(&root)? || !directory_exists(&root.join("generations"))? {
            return Ok(());
        }
        for entry in fs::read_dir(root.join("generations"))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(generation) = numeric_tombstone(&name) {
                self.finish_native_tombstone(provider, generation, &entry.path(), freed_bytes)?;
            }
        }
        Ok(())
    }

    /// The journal owner is already held at startup, before login admission.
    /// Repair committed renames before any other native reservation scanner
    /// can see a gap. A malformed account stays fenced, not a global failure.
    pub(in crate::machine_plugins) fn recover_native_retirements(&self) -> Result<()> {
        let accounts = self.auth_base.join("accounts");
        if !directory_exists(&accounts)? {
            return Ok(());
        }
        let _auth = self.auth_candidates.lock();
        for entry in fs::read_dir(accounts)? {
            let entry = entry?;
            let Ok(account) = entry
                .file_name()
                .to_string_lossy()
                .parse::<crate::provider_account::ProviderAccountId>()
            else {
                continue;
            };
            if account.is_default() || !entry.file_type()?.is_dir() {
                continue;
            }
            let mut scoped = self.clone();
            scoped.account_id = account;
            scoped.auth_root = entry.path();
            for root in scoped.credential_roots()? {
                // An extended candidate cannot be consumed under a legacy journal key.
                if root.backend.is_some() {
                    continue;
                }
                let name = root.provider;
                if let Err(error) = scoped.finish_native_retirements(&name, &mut 0) {
                    tracing::warn!(provider = %name, account = %scoped.account_id.as_str(), %error, "native retention recovery refused");
                }
            }
        }
        Ok(())
    }
}

fn ensure_retired_home_absent(directory: &Path) -> Result<()> {
    match directory.join("home").symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) => bail!("retired native generation home was recreated"),
    }
}

/// Plugin uninstall still requires local credential cleanup, even when
/// retention released the superseded executable's pin. The shared native
/// home may legitimately retain history, but not these credential files.
pub(super) fn ensure_retired_shared_credentials_absent(
    root: &Path,
    directory: &Path,
    profile: &Profile,
) -> Result<()> {
    let Some(record) = read_retirement(directory)? else {
        return Ok(());
    };
    record.validate(profile)?;
    let home = root.join("home");
    if !record.shared_credentials.is_empty() && directory_exists(&home)? {
        for relative in &record.shared_credentials {
            ensure!(
                !native_identity::credential_file_safe(&home, relative)?,
                "retired shared native credential requires cleanup before uninstall"
            );
        }
    }
    Ok(())
}

fn read_retirement(directory: &Path) -> Result<Option<Retirement>> {
    match native_identity::read_login_file(directory, RETIREMENT_RECORD, 16 * 1024) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error)
            if error.chain().any(|cause| {
                cause
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
            }) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generation_retention::NamedAccountAuthRequest;
    use crate::provider_account::ProviderAccountId;

    fn seed_native(store: &MachinePluginStore, generations: u64) -> PathBuf {
        let package = super::super::tests::package();
        let home = super::super::tests::ready(store, &package);
        let root = home.parent().unwrap().parent().unwrap().to_path_buf();
        let mut profile: Profile =
            serde_json::from_slice(&fs::read(root.join("1/profile.json")).unwrap()).unwrap();
        for generation in 1..=generations {
            profile.generation = generation;
            profile.request = format!("login-{generation}");
            profile.digest = format!("sha256:{}", generation.to_string().repeat(64));
            let dir = root.join(generation.to_string());
            fs::create_dir_all(dir.join("home")).unwrap();
            fs::write(dir.join("home/state"), vec![1; 8192]).unwrap();
            logout::persist(&dir, &profile).unwrap();
        }
        root
    }

    fn request(
        account: &ProviderAccountId,
        generation: u64,
        mut referenced: BTreeSet<u64>,
    ) -> NamedAccountAuthRequest {
        referenced.insert(generation);
        NamedAccountAuthRequest {
            account_id: account.clone(),
            provider_id: "claude-code".into(),
            referenced,
            native: NativeAuthRetention::ActiveNative { generation },
        }
    }

    #[tokio::test]
    async fn native_profile_retirement_releases_old_plugin_pins_but_preserves_current_and_replay_fences()
     {
        let temp = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(temp.path(), Platform::Linux, "x86_64".into()).unwrap();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().parse().unwrap();
        let scoped = store.for_account(&account).unwrap();
        let generations = seed_native(&scoped, 6);
        let request = request(&account, 5, BTreeSet::from([2]));
        let grace = store
            .retire_named_auth_generations(request.clone())
            .await
            .unwrap();
        assert!(grace.native_retired.is_empty());
        let mut holder = std::process::Command::new("sleep")
            .arg("30")
            .env("HOME", generations.join("3/home"))
            .spawn()
            .unwrap();
        let result = store
            .retire_named_auth_generations_after(request.clone(), Duration::ZERO)
            .await;
        holder.kill().unwrap();
        holder.wait().unwrap();
        let result = result.unwrap();
        assert_eq!(result.native_retired, vec![1, 4]);
        assert_eq!(result.native_retained, vec![2, 3, 5, 6]);
        assert!(result.freed_bytes > 0);
        for retired in [1, 4] {
            let retired = retired.to_string();
            let directory = generations.join(&retired);
            assert!(!directory.join("home").exists());
            assert!(directory.join("profile.json").is_file());
            assert!(directory.join(RETIREMENT_RECORD).is_file());
            assert!(
                scoped
                    .native_profile_receipt(
                        "claude-code",
                        retired.parse().unwrap(),
                        &format!("login-{retired}")
                    )
                    .is_err()
            );
            assert!(
                validate_reservation(
                    &scoped.native_profile_root("claude-code"),
                    &format!("login-{retired}")
                )
                .is_err()
            );
        }
        assert!(
            validate_reservation(&scoped.native_profile_root("claude-code"), "new-login").is_ok()
        );
        let pins = store.retained_native_generations("claude-code").unwrap();
        assert_eq!(
            pins,
            BTreeSet::from([
                "2".repeat(64),
                "3".repeat(64),
                "5".repeat(64),
                "6".repeat(64)
            ])
        );
        let next = store
            .retire_named_auth_generations_after(request, Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(next.native_retired, vec![3]);
    }

    #[tokio::test]
    async fn native_profile_retirement_defers_pending_login_and_logout() {
        let temp = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(temp.path(), Platform::Linux, "x86_64".into()).unwrap();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().parse().unwrap();
        let scoped = store.for_account(&account).unwrap();
        let generations = seed_native(&scoped, 3);
        let path = generations.join("2/profile.json");
        let complete: Profile = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let mut pending = complete.clone();
        pending.identity = None;
        pending.leader_exited = false;
        pending.process_tree_exited = false;
        pending.login_succeeded = false;
        fs::write(&path, serde_json::to_vec(&pending).unwrap()).unwrap();
        let req = request(&account, 3, BTreeSet::new());
        let result = store
            .retire_named_auth_generations_after(req.clone(), Duration::ZERO)
            .await
            .unwrap();
        assert!(result.native_retired.is_empty());
        let mut pending = complete;
        pending.logout = Some(logout::Record {
            request: "logout-2".into(),
            succeeded: None,
            process_tree_exited: false,
            process: None,
        });
        fs::write(&path, serde_json::to_vec(&pending).unwrap()).unwrap();
        let result = store
            .retire_named_auth_generations_after(req, Duration::ZERO)
            .await
            .unwrap();
        assert!(result.native_retired.is_empty());
        assert!(generations.join("1/home").is_dir());
    }

    #[tokio::test]
    async fn native_profile_retirement_reconciles_exact_logout_without_old_release() {
        let temp = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(temp.path(), Platform::Linux, "x86_64".into()).unwrap();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().parse().unwrap();
        let scoped = store.for_account(&account).unwrap();
        let generations = seed_native(&scoped, 2);
        let result = store
            .retire_named_auth_generations_after(
                request(&account, 2, BTreeSet::new()),
                Duration::ZERO,
            )
            .await
            .unwrap();
        assert_eq!(result.native_retired, vec![1]);
        assert!(
            scoped
                .prepare_native_logout("claude-code", 1, "wrong-login", "logout-1")
                .is_err()
        );
        // A recreated home invalidates the local retirement proof.
        fs::create_dir(generations.join("1/home")).unwrap();
        assert!(
            scoped
                .prepare_native_logout("claude-code", 1, "login-1", "logout-1")
                .is_err()
        );
        fs::remove_dir(generations.join("1/home")).unwrap();
        for _ in 0..2 {
            assert!(matches!(
                scoped
                    .prepare_native_logout("claude-code", 1, "login-1", "logout-1")
                    .unwrap(),
                LogoutPreparation::Observed(Some(true))
            ));
            assert!(
                scoped
                    .native_auth_trees_exited("claude-code", 1, "login-1", "logout-1")
                    .unwrap()
            );
            scoped
                .cleanup_logged_out_native_profile("claude-code", 1, "login-1", "logout-1")
                .unwrap();
        }
        assert!(
            scoped
                .prepare_native_logout("claude-code", 1, "login-1", "different")
                .is_err()
        );
        let (_, profile) = scoped
            .read_native_profile_for_cleanup("claude-code", 1)
            .unwrap();
        assert!(profile.revoked && profile.login_succeeded);
        assert!(
            profile.logout.unwrap().process.is_none(),
            "no native command ran"
        );
        assert!(generations.join("2/home/state").is_file());
        assert!(
            validate_reservation(&scoped.native_profile_root("claude-code"), "login-1").is_err()
        );
    }

    #[tokio::test]
    async fn native_profile_retirement_preserves_unreconciled_resident_worker_journal() {
        let temp = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(temp.path(), Platform::Linux, "x86_64".into()).unwrap();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().parse().unwrap();
        let scoped = store.for_account(&account).unwrap();
        let generations = seed_native(&scoped, 3);
        let launch: crate::runtime_wire::StartSession = serde_json::from_value(serde_json::json!({
            "session_id": "retained-worker", "provider": "claude-code", "provider_account_id": account,
            "provider_version": "1", "provider_generation_digest": "fixture", "provider_auth_generation": 1,
            "cwd": "/fixture", "generation": "worker",
        })).unwrap();
        // The durable reservation stands in for a detached worker not yet
        // reported by the broker on a new Controller connection.
        let worker = store.begin_bound_account_worker(&launch).unwrap();
        let req = request(&account, 3, BTreeSet::new());
        let outcome = store
            .retire_named_auth_generations_after(req.clone(), Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(outcome.native_retired, vec![2]);
        assert!(generations.join("1/home").is_dir());
        store
            .record_account_worker_exit_current(&launch.session_id, &account, worker)
            .unwrap();
        let outcome = store
            .retire_named_auth_generations_after(req, Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(outcome.native_retired, vec![1]);
    }

    #[test]
    fn native_profile_retirement_repairs_tombstone_and_does_not_pin_it() {
        let temp = tempfile::tempdir().unwrap();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().parse().unwrap();
        let store = MachinePluginStore::new(temp.path(), Platform::Linux, "x86_64".into()).unwrap();
        let scoped = store.for_account(&account).unwrap();
        let generations = seed_native(&scoped, 2);
        let (directory, profile) = scoped
            .read_native_profile_for_cleanup("claude-code", 1)
            .unwrap();
        let record = scoped.retirement_record(&profile).unwrap();
        atomic_write(
            &directory.join(RETIREMENT_RECORD),
            &serde_json::to_vec(&record).unwrap(),
            0o600,
        )
        .unwrap();
        let tombstone = rename_to_unique_tombstone(&generations, "1").unwrap();
        assert_eq!(
            store.retained_native_generations("claude-code").unwrap(),
            BTreeSet::from(["2".repeat(64)])
        );
        drop(scoped);
        drop(store);
        let store = MachinePluginStore::new(temp.path(), Platform::Linux, "x86_64".into()).unwrap();
        let scoped = store.for_account(&account).unwrap();
        assert!(!tombstone.exists());
        assert!(!generations.join("1/home").exists());
        let (_, profile) = scoped
            .read_native_profile_for_cleanup("claude-code", 1)
            .unwrap();
        assert!(profile.revoked);
        assert!(profile.logout.is_none());
        assert!(profile.login_succeeded);
        assert!(
            validate_reservation(&scoped.native_profile_root("claude-code"), "login-1").is_err()
        );
    }

    #[tokio::test]
    async fn native_profile_retirement_logout_does_not_clear_a_newer_shared_home() {
        let temp = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new_for_account_fence_test(temp.path());
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().parse().unwrap();
        let scoped = store.for_account(&account).unwrap();
        let source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(
            include_str!("../../../../../plugins/antigravity/provider.json"),
        )
        .unwrap();
        let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
        let digest =
            super::super::tests::install_test_antigravity_generation(&store, &package, true);
        let root = scoped.native_profile_root("antigravity");
        let identity = NativeIdentity {
            authority: "google".into(),
            subject: account.as_str().into(),
            tenant: None,
        };
        let credential = root
            .join("home")
            .join(&package.manifest.authentication.credential_files[0].relative_path);
        fs::create_dir_all(credential.parent().unwrap()).unwrap();
        fs::write(&credential, b"newer-native-fixture").unwrap();
        fs::write(
            root.join("identity.json"),
            serde_json::to_vec(&identity).unwrap(),
        )
        .unwrap();
        for generation in 1..=2 {
            let directory = root.join(format!("generations/{generation}"));
            fs::create_dir_all(&directory).unwrap();
            logout::persist(
                &directory,
                &Profile {
                    schema: 1,
                    account: account.clone(),
                    provider: "antigravity".into(),
                    generation,
                    request: format!("login-{generation}"),
                    contract: package
                        .manifest
                        .compatibility
                        .auth_contract_fingerprint
                        .clone(),
                    version: package.manifest.version.clone(),
                    digest: digest.clone(),
                    method: "google-subscription".into(),
                    identity: Some(identity.clone()),
                    revoked: false,
                    leader_exited: true,
                    process_tree_exited: true,
                    login_succeeded: true,
                    logout: None,
                    process: None,
                    account_sandbox: false,
                },
            )
            .unwrap();
        }
        let retired = store
            .retire_named_auth_generations_after(
                NamedAccountAuthRequest {
                    account_id: account,
                    provider_id: "antigravity".into(),
                    referenced: BTreeSet::from([2]),
                    native: NativeAuthRetention::ActiveNative { generation: 2 },
                },
                Duration::ZERO,
            )
            .await
            .unwrap();
        assert_eq!(retired.native_retired, vec![1]);
        assert!(matches!(
            scoped
                .prepare_native_logout("antigravity", 1, "login-1", "logout-1")
                .unwrap(),
            LogoutPreparation::Observed(Some(true))
        ));
        scoped
            .cleanup_logged_out_native_profile("antigravity", 1, "login-1", "logout-1")
            .unwrap();
        assert_eq!(fs::read(&credential).unwrap(), b"newer-native-fixture");
        assert!(
            scoped
                .native_profile_receipt("antigravity", 2, "login-2")
                .is_ok()
        );
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)] // Exercise the actual Plugin retention before and after promotion.
    async fn native_profile_retirement_portable_replacement_releases_antigravity_plugin_pin() {
        let temp = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new_for_account_fence_test(temp.path());
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().parse().unwrap();
        let scoped = store.for_account(&account).unwrap();
        let mut source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(
            include_str!("../../../../../plugins/antigravity/provider.json"),
        )
        .unwrap();
        // This models a native profile migrated off the legacy sandbox
        // while its original (sandboxed) executable remains pinned.
        let mut old_manifest = source.clone().compile().unwrap();
        old_manifest.version = "0.2.43".into();
        old_manifest.runtime.isolation =
            Some(cowboy_provider_sdk::RuntimeIsolationPolicy::AccountSandboxV1);
        let old = cowboy_provider_sdk::build_package(old_manifest).unwrap();
        let digest = super::super::tests::install_test_antigravity_generation(&store, &old, true);
        // Seed a completed native reservation; never run an auth process.
        let root = scoped.native_profile_root("antigravity");
        let directory = root.join("generations/1");
        fs::create_dir_all(&directory).unwrap();
        let identity = NativeIdentity {
            authority: "google".into(),
            subject: account.as_str().into(),
            tenant: None,
        };
        fs::write(
            root.join("identity.json"),
            serde_json::to_vec(&identity).unwrap(),
        )
        .unwrap();
        let profile = Profile {
            schema: 1,
            account: account.clone(),
            provider: "antigravity".into(),
            generation: 1,
            request: "login-1".into(),
            contract: old.manifest.compatibility.auth_contract_fingerprint.clone(),
            version: old.manifest.version.clone(),
            digest: digest.clone(),
            method: "google-subscription".into(),
            identity: Some(identity),
            revoked: false,
            leader_exited: true,
            process_tree_exited: true,
            login_succeeded: true,
            logout: None,
            process: None,
            account_sandbox: false,
        };
        logout::persist(&directory, &profile).unwrap();
        let home = root.join("home");
        let credential = home.join(&old.manifest.authentication.credential_files[0].relative_path);
        fs::create_dir_all(credential.parent().unwrap()).unwrap();
        fs::write(&credential, b"fixture").unwrap();
        fs::write(home.join("history"), b"retain history").unwrap();

        source.version = "99.0.0".into();
        let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
        super::super::tests::install_test_antigravity_generation(&store, &package, true);
        let request = NamedAccountAuthRequest {
            account_id: account,
            provider_id: "antigravity".into(),
            referenced: BTreeSet::from([2]),
            native: NativeAuthRetention::Portable { generation: 2 },
        };
        let before = store
            .retire_named_auth_generations_after(request.clone(), Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(before.native_retained, vec![1]);
        let retained = store
            .retire_generations("antigravity", &BTreeSet::new())
            .await
            .unwrap();
        assert!(retained.retained.contains(&digest));

        let bundle = PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: "google-account".into(),
            values: BTreeMap::from([("oauth_token".into(), base64::engine::general_purpose::STANDARD.encode(
                br#"{"token":{"refresh_token":"fixture","access_token":"fixture"},"auth_method":"google"}"#,
            ))]),
        };
        let signer =
            crate::machine_auth::MachineIdentity::load_or_create(&temp.path().join("signer"))
                .unwrap();
        let envelope =
            super::super::super::tests::seal_auth_for_test(&scoped, &package, &signer, 2, &bundle);
        store.apply_auth(&envelope).await.unwrap();
        let outcome = store
            .retire_named_auth_generations_after(request, Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(outcome.native_retired, vec![1]);
        assert_eq!(fs::read(home.join("history")).unwrap(), b"retain history");
        assert_eq!(fs::read(&credential).unwrap(), b"fixture");
        assert!(
            store
                .retained_native_generations("antigravity")
                .unwrap()
                .is_empty()
        );
        let retained = store
            .retire_generations("antigravity", &BTreeSet::new())
            .await
            .unwrap();
        assert!(retained.retired.contains(&digest));

        // A later explicit local logout cannot use that deleted Plugin. It
        // can clean the old native credential from the persistent home
        // without opening or changing the portable replica or its history.
        let (_, retired) = scoped
            .read_native_profile_for_cleanup("antigravity", 1)
            .unwrap();
        assert!(retired.logout.is_none(), "retention was not a logout");
        assert!(ensure_revoked(&root, scoped.account_id.as_str(), "antigravity").is_err());
        let outside = temp.path().join("outside");
        fs::write(&outside, b"outside").unwrap();
        fs::remove_file(&credential).unwrap();
        symlink(&outside, &credential).unwrap();
        assert!(
            scoped
                .prepare_native_logout("antigravity", 1, "login-1", "logout-1")
                .is_err()
        );
        assert_eq!(fs::read(&outside).unwrap(), b"outside");
        fs::remove_file(&credential).unwrap();
        fs::write(&credential, b"fixture").unwrap();
        assert!(matches!(
            scoped
                .prepare_native_logout("antigravity", 1, "login-1", "logout-1")
                .unwrap(),
            LogoutPreparation::Observed(Some(true))
        ));
        scoped
            .cleanup_logged_out_native_profile("antigravity", 1, "login-1", "logout-1")
            .unwrap();
        assert!(!credential.exists());
        assert!(ensure_revoked(&root, scoped.account_id.as_str(), "antigravity").is_ok());
        assert_eq!(fs::read(home.join("history")).unwrap(), b"retain history");
        let runtime = scoped
            .auth_provider_root("antigravity")
            .join("runtime/generations/2");
        assert_eq!(
            projected_credential_bundle(
                &package.manifest.authentication,
                &runtime,
                &bundle.method_id
            )
            .unwrap(),
            bundle
        );
        // A replay cannot clear any credential written after its completion.
        fs::write(&credential, b"new-fixture").unwrap();
        assert!(matches!(
            scoped
                .prepare_native_logout("antigravity", 1, "login-1", "logout-1")
                .unwrap(),
            LogoutPreparation::Observed(Some(true))
        ));
        assert_eq!(fs::read(&credential).unwrap(), b"new-fixture");
    }
}
