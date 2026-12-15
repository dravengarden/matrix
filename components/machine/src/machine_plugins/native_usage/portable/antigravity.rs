//! Use Antigravity's existing direct, IPv4-only usage execution and cleanup
//! for a portable account. Reads never launch agy; explicit idle renewal
//! alone runs the native collector in the writable runtime projection.
use super::*;
use crate::machine_protocol::portable_usage::antigravity_portable_host;
use serde_json::Value;

struct Admission<'a> {
    request: &'a PortableUsageRequest,
    host: &'a HostAdmission,
    started: &'a AtomicBool,
}

impl DirectUsageAdmission for Admission<'_> {
    fn account_id(&self) -> &ProviderAccountId {
        &self.request.account_id
    }
    fn provider_id(&self) -> &str {
        &self.request.plugin_id
    }
    fn remaining(&self) -> Result<Duration> {
        self.host.remaining()
    }

    fn process_started(&self) {
        self.started.store(true, Ordering::Release);
    }
}

struct Prepared {
    command: PathBuf,
    args: Vec<String>,
    home: PathBuf,
    private: Option<PrivateHome>,
    revision: Option<crate::machine_protocol::installation_revision::InstallationRevision>,
    network: Option<cowboy_provider_sdk::RuntimeNetworkPolicy>,
}

impl MachinePluginStore {
    fn prepare_antigravity_portable(
        &self,
        request: &PortableUsageRequest,
        admission: &HostAdmission,
        renew: bool,
    ) -> Result<Prepared> {
        let provider = &request.plugin_id;
        ensure!(
            provider == "antigravity"
                && self.account_id == request.account_id
                && request.sidecars.is_empty(),
            "portable_usage_account_required"
        );
        self.ensure_account_not_fenced(provider)?;
        self.operations.ensure_unfenced(provider)?;
        let (package, digest) = self
            .active_package(provider)?
            .context("portable_usage_collector_unavailable")?;
        ensure!(
            package.manifest.version == request.plugin_version
                && digest == request.generation_digest
                && crate::machine_floor::network(&package.manifest)?
                    == Some(cowboy_provider_sdk::RuntimeNetworkPolicy::Ipv4OnlyV1)
                && self
                    .latest_auth_envelope(provider)?
                    .is_some_and(
                        |envelope| envelope.auth_generation == request.auth_generation
                            && envelope.action == ProviderAuthAction::Apply
                    ),
            "portable_usage_replica_pending"
        );
        let (plugin, release, content) = self.verified_plugin_generation(provider, &digest)?;
        let host = verified_plugin_host_bundle(&plugin, &release, &content)?
            .context("portable_usage_collector_unavailable")?;
        let spec = PluginHostSpec::from_json(host.files["host.json"].as_bytes())?;
        ensure!(
            antigravity_portable_host(provider, &spec),
            "portable_usage_refresh_unsupported"
        );
        let (_, package_path) = self.package_for_generation(provider, &digest)?;
        self.prepare_antigravity_inputs(request, admission, renew, &package, &package_path)
    }

    /// Choose the credential home and executable only after verifying the
    /// active release and its signed host declaration.
    fn prepare_antigravity_inputs(
        &self,
        request: &PortableUsageRequest,
        admission: &HostAdmission,
        renew: bool,
        package: &cowboy_provider_sdk::ProviderPackage,
        package_path: &Path,
    ) -> Result<Prepared> {
        let provider = &request.plugin_id;
        let digest = &request.generation_digest;
        let revision = self.operations.installations.revision(provider, digest)?;
        admission.remaining()?;
        let (command, args, home, private) = if renew {
            let (home, evidence) = self.prepare_launch_auth_home_admitted(
                provider,
                package,
                request.auth_generation,
                digest,
                Some(admission),
            )?;
            ensure!(evidence.is_some(), "portable_usage_replica_pending");
            let command = runtime_command(package_path, "agy-proxy")?;
            (command, vec!["--cowboy-usage".into()], home, None)
        } else {
            let (node, script) =
                crate::machine_plugins::auth_refresh::antigravity_probe_command(package_path)?;
            let version = package
                .manifest
                .runtime
                .dependencies
                .iter()
                .find(|d| d.id == "google-antigravity-cli")
                .context("portable_usage_collector_unavailable")?
                .version
                .clone();
            let (private, _) = self
                .private_credential_home_admitted(
                    provider,
                    request.auth_generation,
                    Some(admission),
                )?
                .context("portable_usage_replica_pending")?;
            let home = private.path().join("home");
            (
                node,
                vec![
                    script.to_string_lossy().into_owned(),
                    "--cowboy-portable-usage".into(),
                    version,
                ],
                home,
                Some(private),
            )
        };
        Ok(Prepared {
            command,
            args,
            home,
            private,
            revision,
            network: crate::machine_floor::network(&package.manifest)?,
        })
    }

    pub(super) async fn collect_antigravity_portable(
        &self,
        request: &PortableUsageRequest,
        admission: &HostAdmission,
        guard: &tokio::sync::OwnedMutexGuard<()>,
        renew: bool,
    ) -> std::result::Result<Value, PluginHostInvocationFailure> {
        let started = AtomicBool::new(false);
        self.collect_antigravity_portable_inner(request, admission, guard, renew, &started)
            .await
            .map_err(|error| PluginHostInvocationFailure {
                started: started.load(Ordering::Acquire),
                error,
            })
    }

    async fn collect_antigravity_portable_inner(
        &self,
        request: &PortableUsageRequest,
        admission: &HostAdmission,
        guard: &tokio::sync::OwnedMutexGuard<()>,
        renew: bool,
        started: &AtomicBool,
    ) -> Result<Value> {
        let invocation = Admission {
            request,
            host: admission,
            started,
        };
        let cancel_tx = self.native_observations.cancel_channel(&request.account_id);
        let cancel_rx = cancel_tx.subscribe();
        let mut lifecycle = Some(
            tokio::time::timeout(admission.remaining()?, self.lock_lifecycle_owned())
                .await
                .context("portable_usage_busy")?,
        );
        let store = self.clone();
        let input = request.clone();
        let admitted = admission.clone();
        let prepared = Self::run_with_lifecycle(
            &mut lifecycle,
            "portable_usage_collector_unavailable",
            move || store.prepare_antigravity_portable(&input, &admitted, renew),
        )
        .await?;
        // Keep the account guard and the installation lock through the
        // complete bounded operation. This also fences native logout and
        // avoids a new install or replica apply overlapping a renewal.
        let result = self
            .collect_named_native_usage(
                &invocation,
                &prepared.command,
                &prepared.args,
                &prepared.home,
                prepared.network,
                guard,
                &mut lifecycle,
                false,
                cancel_tx,
                cancel_rx,
            )
            .await;
        if let Some(private) = prepared.private {
            private
                .remove()
                .context("portable_usage_collector_failed")?;
        }
        // The dispatch deadline no longer governs a completed execution;
        // connection, installation and replica identity still must match.
        admission.check_connected()?;
        self.validate_host_observation(
            &request.plugin_id,
            &request.generation_digest,
            Some(request.auth_generation),
            prepared.revision.as_ref(),
        )?;
        result.map_err(|error| match error.to_string().as_str() {
            "native_usage_authentication_required" => {
                anyhow::anyhow!("portable_usage_authentication_required")
            }
            "native_usage_throttled" => anyhow::anyhow!("portable_usage_throttled"),
            _ => error,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    #[tokio::test]
    async fn collect_antigravity_portable_selects_private_read_and_writable_renewal() {
        let root = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new_for_account_fence_test(root.path());
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let scoped = store.for_account(&account).unwrap();
        let source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(
            include_str!("../../../../../../plugins/antigravity/provider.json"),
        )
        .unwrap();
        let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
        let digest =
            crate::machine_plugins::native_profile::tests::install_test_antigravity_generation(
                &store, &package, true,
            );
        let (_, package_path) = scoped
            .package_for_generation("antigravity", &digest)
            .unwrap();
        let signer =
            crate::machine_auth::MachineIdentity::load_or_create(&root.path().join("signer"))
                .unwrap();
        let token = br#"{"token":{"refresh_token":"fixture"}}"#;
        let bundle = PortableCredentialBundle {
            portable_schema: package.manifest.authentication.portable_schema.clone(),
            method_id: "google-account".into(),
            values: BTreeMap::from([(
                "oauth_token".into(),
                base64::engine::general_purpose::STANDARD.encode(token),
            )]),
        };
        let envelope = crate::machine_plugins::tests::seal_auth_for_test(
            &scoped, &package, &signer, 2, &bundle,
        );
        store.apply_auth(&envelope).await.unwrap();
        // The synthetic installed commands are inert. Exercise the exact
        // post-verification input preparation against the real replica; do
        // not run agy or use any live credentials / network.
        let proxy = runtime_command(&package_path, "agy-proxy").unwrap();
        let probe = proxy
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("app/auth-probe.mjs");
        fs::create_dir_all(probe.parent().unwrap()).unwrap();
        fs::write(&probe, b"// fixture").unwrap();
        let request = PortableUsageRequest {
            account_id: account,
            plugin_id: "antigravity".into(),
            plugin_version: package.manifest.version.clone(),
            generation_digest: digest,
            auth_generation: 2,
            sidecars: Vec::new(),
            payload: Value::Null,
        };
        let admission = HostAdmission::new(Arc::new(AtomicBool::new(true)));
        let read = scoped
            .prepare_antigravity_inputs(&request, &admission, false, &package, &package_path)
            .unwrap();
        assert_eq!(
            read.command,
            runtime_command(&package_path, "node").unwrap()
        );
        assert_eq!(read.args[0], probe.to_string_lossy());
        assert_eq!(read.args[1], "--cowboy-portable-usage");
        assert!(read.private.is_some());
        let credential = ".gemini/antigravity-cli/antigravity-oauth-token";
        assert_eq!(fs::read(read.home.join(credential)).unwrap(), token);

        let renew = scoped
            .prepare_antigravity_inputs(&request, &admission, true, &package, &package_path)
            .unwrap();
        assert_eq!(renew.command, proxy);
        assert_eq!(renew.args, ["--cowboy-usage"]);
        assert!(renew.private.is_none());
        assert_ne!(read.home, renew.home);
        assert!(renew.home.ends_with("runtime/generations/2/home"));
        fs::write(read.home.join(credential), b"private mutation").unwrap();
        assert_eq!(fs::read(renew.home.join(credential)).unwrap(), token);
        drop(read);

        let guard = scoped.native_observation_guard().await;
        let mut expired = admission.clone();
        expired.deadline = Instant::now();
        for renew in [false, true] {
            let refusal = scoped
                .collect_antigravity_portable(&request, &expired, &guard, renew)
                .await
                .unwrap_err();
            assert!(!refusal.started);
        }
        // Completion checks connection/admission but not the start deadline.
        assert!(expired.check_connected().is_ok());
        assert!(expired.remaining().is_err());
        expired.connected.store(false, Ordering::Release);
        assert!(expired.check_connected().is_err());
    }
}
