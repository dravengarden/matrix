//! Native logout reservation and historical leader outcome. Dispatch stays gated.
#![allow(dead_code)]
use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub request: String,
    pub succeeded: Option<bool>,
    #[serde(default)]
    pub process_tree_exited: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<processes::Reservation>,
}

pub enum LogoutPreparation {
    Execute(Box<PreparedNativeLogin>),
    /// None is unknown, never permission to launch the same operation again.
    Observed(Option<bool>),
}

impl MachinePluginStore {
    /// Caller must separately establish session-stop and login-cancel authority.
    /// This never reads, copies or exports native credentials.
    fn try_resolve_non_executable_logout_locked(
        &self,
        provider: &str,
        generation: u64,
        operation: &str,
        directory: &Path,
        profile: &mut Profile,
    ) -> Result<Option<LogoutPreparation>> {
        let record_ok =
            |profile: &mut Profile, revoke: bool| -> Result<Option<LogoutPreparation>> {
                profile.logout = Some(Record {
                    request: operation.into(),
                    succeeded: Some(true),
                    process_tree_exited: true,
                    process: None,
                });
                if revoke {
                    profile.revoked = true;
                }
                persist(directory, profile)?;
                Ok(Some(LogoutPreparation::Observed(Some(true))))
            };
        if let Some(retired) = self.retired_native_reservation_locked(directory, profile)? {
            // Retirement removed this generation's private projection, not
            // the original login receipt or a remote subscription. Reconcile
            // the explicit logout as local cleanup without resolving the old
            // executable. A shared home may still belong to a newer login.
            if uses_persistent_account_home(provider, profile.account_sandbox) {
                self.ensure_native_auth_trees_exited_locked(provider)?;
                if !self.has_newer_completed_native_generation_locked(provider, generation)? {
                    retired.clear_shared_credentials(&self.native_profile_root(provider))?;
                }
            }
            return record_ok(profile, true);
        }
        if retired_failed_login(directory, profile)? {
            // A failed login retired before this logout never produced an
            // identity, and its home is already deleted: nothing remains to
            // log out. Record that outcome under this operation without
            // running a command.
            return record_ok(profile, false);
        }
        ensure_no_revocation(&self.native_profile_root(provider))?;
        ensure!(!profile.revoked, "native profile was revoked");
        if profile.account_sandbox {
            // Older legacy generations strictly before a privileged direct
            // migration were already superseded in legacy custody (R3-M5):
            // verify legacy `cga-*` units are gone and record scoped evidence
            // without running logout against the migrated direct home.
            ensure!(
                self.legacy_generation_superseded_locked(provider, generation)?,
                "legacy account_sandbox profile must be migrated before logout"
            );
            self.confirm_account_cga_units_gone(&self.account_id)?;
            return record_ok(profile, true);
        }
        if uses_persistent_account_home(provider, profile.account_sandbox) {
            // Every direct auth process sharing `native/home` across ALL
            // generations must be exited before admitting a logout (R3-H10).
            self.ensure_native_auth_trees_exited_locked(provider)?;
            // If a newer generation already took ownership of the shared
            // `native/home` credential, replay scoped supersession without
            // clearing the newer login's active token (R3-H3).
            if self.has_newer_completed_native_generation_locked(provider, generation)? {
                return record_ok(profile, true);
            }
        }
        Ok(None)
    }

    #[allow(clippy::too_many_lines)] // One fenced logout preparation and migrated-release check.
    pub fn prepare_native_logout(
        &self,
        provider: &str,
        generation: u64,
        login: &str,
        operation: &str,
    ) -> Result<LogoutPreparation> {
        let _guard = self.auth_candidates.lock();
        validate_plugin_id(provider)?;
        validate_auth_candidate_id(operation)?;
        let (directory, mut profile) =
            self.read_native_profile_for_cleanup(provider, generation)?;
        ensure!(
            profile.request == login && profile.process_tree_exited,
            "native login exit or scope unconfirmed"
        );
        if let Some(record) = &profile.logout {
            ensure!(
                record.request == operation,
                "native logout operation conflict"
            );
            return Ok(LogoutPreparation::Observed(record.succeeded));
        }
        if let Some(observed) = self.try_resolve_non_executable_logout_locked(
            provider,
            generation,
            operation,
            &directory,
            &mut profile,
        )? {
            return Ok(observed);
        }
        let (recorded_package, recorded_path) =
            self.package_for_generation(provider, &profile.digest)?;
        ensure!(
            recorded_package.manifest.version == profile.version
                && recorded_package
                    .manifest
                    .compatibility
                    .auth_contract_fingerprint
                    == profile.contract,
            "native logout package changed"
        );
        // A migrated profile flips `account_sandbox` to false while retaining
        // its original sandboxed login digest. Never execute a retired
        // `account_sandbox_v1` package as the Machine user: resolve the active
        // verified direct release with the exact signed authentication contract.
        let (package, path) = if account_sandbox::sandboxed(&recorded_package) {
            let (active_package, active_digest) = self
                .active_package(provider)?
                .context("active non-sandboxed Provider release required for migrated logout")?;
            ensure!(
                !account_sandbox::sandboxed(&active_package),
                "retired account_sandbox_v1 package cannot be executed directly for logout"
            );
            ensure!(
                crate::provider_account::native_release_compatible(
                    &recorded_package.manifest,
                    &active_package.manifest
                ),
                "active Provider release authentication contract does not match migrated profile"
            );
            let (verified_package, verified_path) =
                self.package_for_generation(provider, &active_digest)?;
            ensure!(
                !account_sandbox::sandboxed(&verified_package)
                    && verified_package.manifest.version == active_package.manifest.version,
                "active Provider release changed during migrated logout preparation"
            );
            (verified_package, verified_path)
        } else {
            (recorded_package, recorded_path)
        };
        ensure!(
            !account_sandbox::sandboxed(&package),
            "retired account_sandbox_v1 package cannot be executed directly for logout"
        );
        let network = self.floor_network(&package)?;
        let mut method = package
            .manifest
            .authentication
            .methods
            .iter()
            .find(|method| method.id == profile.method)
            .cloned()
            .context("native logout method missing")?;
        ensure!(method.native_identity.is_some(), "native identity required");
        let Some(cowboy_provider_sdk::NativeLogoutRecipe::CommandV1 {
            arguments: logout_arguments,
        }) = &method.native_logout
        else {
            anyhow::bail!("native logout recipe missing");
        };
        let cowboy_provider_sdk::AuthExecutor::CommandV1 {
            component,
            arguments,
            terminal,
            preflight,
            ..
        } = &mut method.executor
        else {
            anyhow::bail!("native logout executor missing")
        };
        arguments.clone_from(logout_arguments);
        *terminal = cowboy_provider_sdk::AuthTerminal::Pipes;
        // Login setup can overwrite settings; it must not run during logout.
        preflight.clear();
        let payload = matching_payload(&package, &self.platform, &self.architecture)?;
        let requirement = payload
            .private_components
            .iter()
            .find(|candidate| candidate.kind == component.kind && candidate.slot == component.slot)
            .context("native logout component missing")?;
        let command = runtime_command(&path, &requirement.command)?;
        let root = self.native_profile_root(provider);
        let home = profile_home_path(&root, &directory, provider, profile.account_sandbox);
        ensure!(
            fs::symlink_metadata(&home)?.is_dir(),
            "native logout home missing or linked"
        );
        profile.logout = Some(Record {
            request: operation.into(),
            succeeded: None,
            process_tree_exited: false,
            process: Some(processes::Reservation::new()?),
        });
        persist(&directory, &profile)?;
        Ok(LogoutPreparation::Execute(Box::new(PreparedNativeLogin {
            home,
            command,
            method,
            network,
        })))
    }

    pub fn record_native_logout_exit(
        &self,
        provider: &str,
        generation: u64,
        operation: &str,
        succeeded: bool,
    ) -> Result<()> {
        self.record_native_logout_outcome(provider, generation, operation, succeeded, false)
    }

    /// Whether a strictly newer direct generation has already completed a
    /// sign-in against this account's shared `native/home` (R3-H3).
    fn has_newer_completed_native_generation_locked(
        &self,
        provider: &str,
        generation: u64,
    ) -> Result<bool> {
        let generations_dir = self.native_profile_root(provider).join("generations");
        let entries = match fs::symlink_metadata(&generations_dir) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            result => {
                ensure!(result?.is_dir(), "invalid native generations directory");
                fs::read_dir(&generations_dir)?
            }
        };
        for entry in entries {
            let name = entry?.file_name().to_string_lossy().into_owned();
            let Ok(other) = name.parse::<u64>() else {
                continue;
            };
            if other <= generation {
                continue;
            }
            let (_, other_profile) = self.read_native_profile_for_cleanup(provider, other)?;
            if !other_profile.account_sandbox
                && (other_profile.identity.is_some() || other_profile.login_succeeded)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn record_native_logout_tree_exit(
        &self,
        provider: &str,
        generation: u64,
        operation: &str,
        succeeded: bool,
    ) -> Result<()> {
        self.record_native_logout_outcome(provider, generation, operation, succeeded, true)
    }

    /// Record confirmed process-tree + transient-unit exit after a logout
    /// timeout/cancellation while preserving `succeeded = None` (unknown
    /// command outcome, R3-M2).
    pub fn record_native_logout_tree_exited_unknown(
        &self,
        provider: &str,
        generation: u64,
        operation: &str,
    ) -> Result<()> {
        let _guard = self.auth_candidates.lock();
        validate_plugin_id(provider)?;
        let (directory, mut profile) =
            self.read_native_profile_for_cleanup(provider, generation)?;
        let record = profile
            .logout
            .as_mut()
            .context("native logout not reserved")?;
        ensure!(record.request == operation, "native logout scope mismatch");
        ensure!(
            record.succeeded.is_none(),
            "native logout already has a definitive outcome"
        );
        if !record.process_tree_exited {
            record.process_tree_exited = true;
            persist(&directory, &profile)?;
        }
        Ok(())
    }

    fn record_native_logout_outcome(
        &self,
        provider: &str,
        generation: u64,
        operation: &str,
        succeeded: bool,
        process_tree_exited: bool,
    ) -> Result<()> {
        let _guard = self.auth_candidates.lock();
        validate_plugin_id(provider)?;
        let (directory, mut profile) =
            self.read_native_profile_for_cleanup(provider, generation)?;
        let record = profile
            .logout
            .as_mut()
            .context("native logout not reserved")?;
        ensure!(
            !profile.revoked || record.succeeded == Some(succeeded),
            "revoked profile cannot acquire new logout evidence"
        );
        ensure!(record.request == operation, "native logout scope mismatch");
        ensure!(
            record
                .succeeded
                .is_none_or(|previous| previous == succeeded),
            "native logout outcome conflict"
        );
        ensure!(
            record.succeeded.is_none() || record.process_tree_exited == process_tree_exited,
            "native logout containment evidence conflict"
        );
        record.succeeded = Some(succeeded);
        record.process_tree_exited = process_tree_exited;
        persist(&directory, &profile)
    }

    /// Read both durable outcomes, including after private-home deletion.
    pub fn native_auth_trees_exited(
        &self,
        provider: &str,
        generation: u64,
        login: &str,
        operation: &str,
    ) -> Result<bool> {
        let _guard = self.auth_candidates.lock();
        validate_plugin_id(provider)?;
        let (_, profile) = self.read_native_profile_for_cleanup(provider, generation)?;
        ensure!(profile.request == login, "native login scope mismatch");
        let record = profile
            .logout
            .as_ref()
            .context("native logout not reserved")?;
        ensure!(record.request == operation, "native logout scope mismatch");
        Ok(profile.process_tree_exited && record.process_tree_exited)
    }

    /// Delete only the exact logged-out generation. The retained tombstone
    /// prevents reusing the original login, including after a partial deletion.
    pub fn cleanup_logged_out_native_profile(
        &self,
        provider: &str,
        generation: u64,
        login: &str,
        operation: &str,
    ) -> Result<()> {
        let _guard = self.auth_candidates.lock();
        validate_plugin_id(provider)?;
        validate_auth_candidate_id(operation)?;
        let (directory, mut profile) =
            self.read_native_profile_for_cleanup(provider, generation)?;
        ensure!(
            profile.request == login && profile.process_tree_exited,
            "native login scope or exit unconfirmed"
        );
        ensure!(
            profile
                .logout
                .as_ref()
                .is_some_and(|record| record.request == operation
                    && record.succeeded == Some(true)
                    && record.process_tree_exited),
            "native logout success unconfirmed"
        );
        profile.revoked = true;
        persist(&directory, &profile)?;
        if !uses_persistent_account_home(provider, profile.account_sandbox) {
            remove_projection::remove(&directory.join("home"))?;
        }
        fs::File::open(&directory)?.sync_all()?;
        Ok(())
    }
}

fn retired_failed_login(directory: &Path, profile: &Profile) -> Result<bool> {
    if !(profile.revoked
        && profile.identity.is_none()
        && !profile.login_succeeded
        && profile.leader_exited
        && profile.process_tree_exited)
    {
        return Ok(false);
    }
    if uses_persistent_account_home(&profile.provider, profile.account_sandbox) {
        return Ok(true);
    }
    match fs::symlink_metadata(directory.join("home")) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        result => result.map(|_| false).map_err(Into::into),
    }
}

pub(super) fn persist(directory: &Path, profile: &Profile) -> Result<()> {
    atomic_write(
        &directory.join("profile.json"),
        &serde_json::to_vec(profile)?,
        0o600,
    )?;
    fs::File::open(directory)?.sync_all()?;
    Ok(())
}
