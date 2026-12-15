//! Bounded observations in the native account's home; never a portable grant.
use super::*;
use crate::provider_account::{NativeProfileReceipt, ProviderAccountId};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Weak};

mod named_native;
mod portable;
#[cfg(test)]
pub(in crate::machine_plugins) use portable::RunTracker;
pub use portable::{
    HostAdmission, PortableInvocation, PortableRenewalInvocation, PortableResetInvocation,
    PortableTranslationInvocation,
};
pub(in crate::machine_plugins) use portable::{
    PRIVATE_HOMES, RUN_SETTLE_TIMEOUT, remove_private_home,
};

/// Native processes share a home only within one account. They must not hold
/// the global installation lock or serialize independent accounts.
#[derive(Default)]
pub(super) struct Observations {
    locks: parking_lot::Mutex<BTreeMap<ProviderAccountId, Weak<tokio::sync::Mutex<()>>>>,
    cancels: parking_lot::Mutex<BTreeMap<ProviderAccountId, Weak<tokio::sync::watch::Sender<u64>>>>,
}

impl Observations {
    fn account(&self, id: &ProviderAccountId) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.locks.lock();
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(id).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(id.clone(), Arc::downgrade(&lock));
        lock
    }

    fn cancel_channel(&self, id: &ProviderAccountId) -> Arc<tokio::sync::watch::Sender<u64>> {
        let mut cancels = self.cancels.lock();
        cancels.retain(|_, tx| tx.strong_count() > 0);
        if let Some(tx) = cancels.get(id).and_then(Weak::upgrade) {
            return tx;
        }
        let (tx, _) = tokio::sync::watch::channel(0_u64);
        let tx = Arc::new(tx);
        cancels.insert(id.clone(), Arc::downgrade(&tx));
        tx
    }

    fn trigger_cancel(&self, id: &ProviderAccountId) {
        let tx = self.cancels.lock().get(id).and_then(Weak::upgrade);
        if let Some(tx) = tx {
            tx.send_modify(|generation| *generation = generation.wrapping_add(1));
        }
    }
}

pub struct Invocation {
    profile: NativeProfileReceipt,
    connected: Arc<AtomicBool>,
    deadline: Instant,
}

impl Invocation {
    pub fn new(profile: NativeProfileReceipt, connected: Arc<AtomicBool>) -> Self {
        Self {
            profile,
            connected,
            deadline: Instant::now() + Duration::from_secs(30),
        }
    }

    fn remaining(&self) -> Result<Duration> {
        if let Some(lease) = crate::account_admission::current() {
            lease.check()?;
        }
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        ensure!(
            self.connected.load(Ordering::Acquire) && !remaining.is_zero(),
            "native_usage_admission_expired"
        );
        Ok(remaining)
    }
}

/// Direct collector execution uses either a native profile or an admitted
/// vault replica. No fabricated native receipt is needed for the latter.
trait DirectUsageAdmission {
    fn account_id(&self) -> &ProviderAccountId;
    fn provider_id(&self) -> &str;
    fn remaining(&self) -> Result<Duration>;
    /// Mark actual process start (not preparation or admission).
    fn process_started(&self) {}
}

impl DirectUsageAdmission for Invocation {
    fn account_id(&self) -> &ProviderAccountId {
        &self.profile.account_id
    }
    fn provider_id(&self) -> &str {
        &self.profile.provider_id
    }
    fn remaining(&self) -> Result<Duration> {
        self.remaining()
    }
}

enum PreparedNativeUsage {
    NamedNative {
        active_digest: String,
        installation_revision:
            Option<crate::machine_protocol::installation_revision::InstallationRevision>,
        command: PathBuf,
        args: Vec<String>,
        home: PathBuf,
        network: Option<cowboy_provider_sdk::RuntimeNetworkPolicy>,
    },
    Direct {
        active_digest: String,
        resolved: Box<ResolvedPluginHostInvocation>,
        payload: serde_json::Value,
    },
}

/// Strictly pre-Phase-4B Antigravity versions (< 0.2.52) whose verified signed
/// `host.json` predates `collector: "named-native"`.
fn is_pre_phase4b_antigravity_version(version: &str) -> bool {
    let mut parts = version.split('.').take(3);
    let (Some(maj), Some(min), Some(pat)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let pat_digits = pat.split(['-', '+']).next().unwrap_or("");
    match (
        maj.parse::<u64>(),
        min.parse::<u64>(),
        pat_digits.parse::<u64>(),
    ) {
        (Ok(maj), Ok(min), Ok(pat)) => (maj, min, pat) < (0, 2, 52),
        _ => false,
    }
}

impl MachinePluginStore {
    /// Resolve a signed `named-native` usage collector from the installed
    /// Plugin generation's verified `host.json`, failing closed on any
    /// signature, digest, or parse error and restricting legacy pre-4B
    /// fallback strictly to verified Antigravity releases `< 0.2.52`.
    fn installed_named_native_usage_spec(
        &self,
        provider_id: &str,
        provider_version: &str,
        generation_digest: &str,
    ) -> Result<Option<(String, Vec<String>)>> {
        let (plugin, release, content) = self
            .verified_plugin_generation(provider_id, generation_digest)
            .context("native_usage_collector_unavailable")?;
        let host = verified_plugin_host_bundle(&plugin, &release, &content)
            .context("native_usage_collector_unavailable")?;
        if let Some(host) = host
            && let Some(raw_host_json) = host.files.get("host.json")
        {
            let spec = PluginHostSpec::from_json(raw_host_json.as_bytes())
                .context("native_usage_collector_unavailable")?;
            if let Some(usage) = spec.usage
                && usage.collector.is_named_native()
            {
                let command = usage
                    .named_native_command
                    .context("native_usage_collector_unavailable")?;
                ensure!(
                    !usage.named_native_args.is_empty(),
                    "native_usage_collector_unavailable"
                );
                return Ok(Some((command, usage.named_native_args)));
            }
        }
        if provider_id == "antigravity" && is_pre_phase4b_antigravity_version(provider_version) {
            return Ok(Some((
                "agy-proxy".to_owned(),
                vec!["--cowboy-usage".to_owned()],
            )));
        }
        Ok(None)
    }

    #[allow(clippy::too_many_lines)] // One fenced read from admission to the checked report.
    fn prepare_native_usage_blocking(
        &self,
        profile: &NativeProfileReceipt,
    ) -> Result<PreparedNativeUsage> {
        self.validate_native_usage(profile)
            .context("native_usage_profile_changed")?;
        let mut payload = serde_json::json!({"operation":"collect"});
        self.operations
            .ensure_unfenced(&profile.provider_id)
            .context("native_usage_installation_changed")?;
        let (active, active_digest) = self
            .active_package(&profile.provider_id)?
            .context("native_usage_collector_unavailable")?;
        if account_sandbox::sandboxed(&active) {
            anyhow::bail!("native_usage_collector_unavailable");
        }
        let named_native_spec = self.installed_named_native_usage_spec(
            &profile.provider_id,
            &active.manifest.version,
            &active_digest,
        )?;
        if let Some((command_name, args)) = named_native_spec {
            // H13: Restrict named-native v1 collector execution to Antigravity
            // so other providers (such as Claude Code) can never bypass their
            // provider-specific live login & reported identity verification.
            ensure!(
                profile.provider_id == "antigravity" && !profile.account_id.is_default(),
                "native_usage_collector_unavailable"
            );
            // H12: Named-native collection requires Linux ipv4_only_v1 cgroup
            // containment and durable DirectUsageUnitRecord exit tracking.
            ensure!(
                cfg!(target_os = "linux")
                    && crate::machine_floor::network(&active.manifest)?
                        == Some(cowboy_provider_sdk::RuntimeNetworkPolicy::Ipv4OnlyV1),
                "native_usage_collector_unavailable"
            );
            let installation_revision = self
                .operations
                .installations
                .revision(&profile.provider_id, &active_digest)
                .context("native_usage_installation_changed")?;
            {
                let _guard = self.auth_candidates.lock();
                self.ensure_named_account_not_fenced(&profile.account_id, &profile.provider_id)
                    .context("native_usage_busy")?;
            }
            let (_, package_path) = self
                .package_for_generation(&profile.provider_id, &active_digest)
                .context("native_usage_collector_unavailable")?;
            let platform = matching_payload(&active, &self.platform, &self.architecture)
                .context("native_usage_collector_unavailable")?;
            let component = platform
                .private_components
                .iter()
                .find(|component| component.command == command_name)
                .context("native_usage_collector_unavailable")?;
            let command = runtime_command(&package_path, &component.command)
                .context("native_usage_collector_unavailable")?;
            let home = self
                .for_account(&profile.account_id)
                .context("native_usage_profile_changed")?
                .native_profile_home(&active, profile.generation)
                .context("native_usage_profile_changed")?;
            return Ok(PreparedNativeUsage::NamedNative {
                active_digest,
                installation_revision,
                command,
                args,
                home,
                network: crate::machine_floor::network(&active.manifest)?,
            });
        }
        let mut resolved = self
            .resolve_host_invocation(
                &profile.provider_id,
                &active.manifest.version,
                &active_digest,
                HostAuthentication::Native(profile),
                PluginHostOperation::CollectUsage,
                &mut payload,
            )
            .context("native_usage_collector_unavailable")?;
        verify_live_login(&active, profile, &resolved.environment)?;
        resolved.floor_unit = crate::machine_floor::process::plugin(
            &profile.provider_id,
            &mut resolved.command,
            &mut resolved.environment,
        )?
        .map(FloorUnit::prepare)
        .transpose()?;
        Ok(PreparedNativeUsage::Direct {
            active_digest,
            resolved: Box::new(resolved),
            payload,
        })
    }

    async fn finish_native_usage_validation(
        &self,
        invocation: &Invocation,
        active_digest: &str,
        revision: Option<crate::machine_protocol::installation_revision::InstallationRevision>,
        observation: &mut Option<tokio::sync::OwnedMutexGuard<()>>,
        lifecycle: &mut Option<tokio::sync::OwnedMutexGuard<()>>,
    ) -> Result<()> {
        if lifecycle.is_none() {
            *lifecycle = Some(
                tokio::time::timeout(invocation.remaining()?, self.lock_lifecycle_owned())
                    .await
                    .context("native_usage_busy")?,
            );
        }
        invocation.remaining()?;
        let store = self.clone();
        let profile_owned = invocation.profile.clone();
        let digest_check = active_digest.to_owned();
        let owned_obs = observation.take();
        let owned_life = lifecycle.take();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let _observation = owned_obs;
            let _lifecycle = owned_life;
            store
                .validate_native_usage(&profile_owned)
                .context("native_usage_profile_changed")?;
            store
                .validate_host_installation(
                    &profile_owned.provider_id,
                    &digest_check,
                    revision.as_ref(),
                )
                .context("native_usage_installation_changed")?;
            Ok(())
        })
        .await
        .context("native_usage_installation_changed")??;
        Ok(())
    }

    #[allow(clippy::too_many_lines)] // One fenced native usage collection flow.
    pub async fn collect_native_usage(&self, invocation: Invocation) -> Result<serde_json::Value> {
        let profile = &invocation.profile;
        let observation = tokio::time::timeout(
            invocation.remaining()?,
            self.native_observations
                .account(&profile.account_id)
                .lock_owned(),
        )
        .await
        .context("native_usage_busy")?;
        let cancel_tx = self.native_observations.cancel_channel(&profile.account_id);
        let cancel_rx = cancel_tx.subscribe();
        let mut lifecycle = Some(
            tokio::time::timeout(invocation.remaining()?, self.lock_lifecycle_owned())
                .await
                .context("native_usage_busy")?,
        );
        invocation.remaining()?;
        let mut observation = Some(observation);
        let prepared = {
            let store = self.clone();
            let profile_owned = profile.clone();
            let owned_obs = observation.take().context("native_usage_busy")?;
            let owned_life = lifecycle.take().context("native_usage_busy")?;
            let (result, owned_obs, owned_life) = tokio::task::spawn_blocking(move || {
                let result = store.prepare_native_usage_blocking(&profile_owned);
                (result, owned_obs, owned_life)
            })
            .await
            .context("native_usage_collector_unavailable")?;
            observation = Some(owned_obs);
            lifecycle = Some(owned_life);
            result?
        };
        let (active_digest, mut resolved, payload) = match prepared {
            PreparedNativeUsage::NamedNative {
                active_digest,
                installation_revision,
                command,
                args,
                home,
                network,
            } => {
                let obs_ref = observation.as_ref().context("native_usage_busy")?;
                let usage = self
                    .collect_named_native_usage(
                        &invocation,
                        &command,
                        &args,
                        &home,
                        network,
                        obs_ref,
                        &mut lifecycle,
                        installation_revision.is_some(),
                        cancel_tx,
                        cancel_rx,
                    )
                    .await?;
                self.finish_native_usage_validation(
                    &invocation,
                    &active_digest,
                    installation_revision,
                    &mut observation,
                    &mut lifecycle,
                )
                .await?;
                return Ok(usage);
            }
            PreparedNativeUsage::Direct {
                active_digest,
                resolved,
                payload,
            } => (active_digest, *resolved, payload),
        };
        invocation.remaining()?;
        let release_lifecycle = resolved.installation_revision.is_some();
        let output = resolved
            .run_bound(&serde_json::to_vec(&payload)?, || {
                if release_lifecycle {
                    drop(lifecycle.take());
                }
            })
            .await
            .map_err(|failure| {
                if failure.error.to_string() == "containment_unavailable" {
                    failure.error
                } else {
                    failure.error.context("native_usage_collector_failed")
                }
            })?;
        if lifecycle.is_none() {
            lifecycle = Some(
                tokio::time::timeout(invocation.remaining()?, self.lock_lifecycle_owned())
                    .await
                    .context("native_usage_busy")?,
            );
        }
        invocation.remaining()?;
        {
            let store = self.clone();
            let profile_owned = profile.clone();
            let digest_check = active_digest.clone();
            let revision = resolved.installation_revision.clone();
            let owned_obs = observation.take();
            let owned_life = lifecycle.take();
            tokio::task::spawn_blocking(move || -> Result<()> {
                let _observation = owned_obs;
                let _lifecycle = owned_life;
                store
                    .validate_native_usage(&profile_owned)
                    .context("native_usage_profile_changed")?;
                store
                    .validate_host_installation(
                        &profile_owned.provider_id,
                        &digest_check,
                        revision.as_ref(),
                    )
                    .context("native_usage_installation_changed")?;
                Ok(())
            })
            .await
            .context("native_usage_installation_changed")??;
        }
        // Only known reason codes leave the Machine. Never return collector
        // stderr, filesystem paths or native credentials in the response.
        // The account the collector read from the credential must be the
        // login's; otherwise nothing is published.
        decode_host_response(&output)
            .map_err(|error| {
                if error
                    .error
                    .to_string()
                    .contains("Claude Code usage authentication required.")
                {
                    anyhow::anyhow!("native_usage_authentication_required")
                } else {
                    anyhow::anyhow!("native_usage_collector_failed")
                }
            })
            .and_then(|usage| {
                verify_reported_identity(&resolved.environment, &usage).map(|()| usage)
            })
    }

    /// Spend one banked usage reset the owner confirmed, through the same
    /// signed collector, CLI identity, account home guard and deadline as
    /// [`Self::collect_native_usage`], on exactly the release the Controller
    /// selected (checked under the lifecycle lock, held until the reset ends
    /// as Service resets do). In the same invocation, immediately before the
    /// spend, the collector's own report must name the login's account. No
    /// collector starts after the Controller's dispatch expiry. `started` on a
    /// failure means the collector may have reached the Provider; such an
    /// outcome is unknown and never retried. Only the closed reply leaves.
    fn prepare_native_reset_step_blocking(
        &self,
        profile: &NativeProfileReceipt,
        dispatch: &crate::machine_protocol::NativeResetDispatch,
        operation: PluginHostOperation,
        mut payload: serde_json::Value,
    ) -> Result<(ResolvedPluginHostInvocation, serde_json::Value)> {
        let (active, active_digest) = self.selected_release(profile, dispatch)?;
        // An account-sandbox credential never leaves its daemon's custody.
        ensure!(
            !account_sandbox::sandboxed(&active),
            "native_reset_unsupported"
        );
        let mut resolved = self
            .resolve_host_invocation(
                &profile.provider_id,
                &active.manifest.version,
                &active_digest,
                HostAuthentication::Native(profile),
                operation,
                &mut payload,
            )
            .context("native_usage_collector_unavailable")?;
        verify_live_login(&active, profile, &resolved.environment)?;
        resolved.floor_unit = crate::machine_floor::process::plugin_until(
            &profile.provider_id,
            &mut resolved.command,
            Some(dispatch.expires_at_ms),
            &mut resolved.environment,
        )?
        .map(FloorUnit::prepare)
        .transpose()?;
        Ok((resolved, payload))
    }

    #[allow(clippy::too_many_lines)] // One fenced two-step native reset flow.
    pub async fn consume_native_reset(
        &self,
        invocation: Invocation,
        request: &crate::machine_protocol::NativeResetRequest,
        dispatch: &crate::machine_protocol::NativeResetDispatch,
    ) -> std::result::Result<serde_json::Value, PluginHostInvocationFailure> {
        let refuse = |code: &'static str| Err(anyhow::anyhow!(code).into());
        let profile = &invocation.profile;
        if !request.valid() {
            return refuse("native_reset_request_invalid");
        }
        // The two-start reset needs the Controller's spacing (protocol 51),
        // kept here from the identity read's actual start.
        let Some(spacing) = dispatch.min_spacing_ms.filter(|spacing| *spacing >= 0) else {
            return refuse("native_reset_unsupported");
        };
        let mut observation = Some(
            tokio::time::timeout(
                invocation.remaining()?,
                self.native_observations
                    .account(&profile.account_id)
                    .lock_owned(),
            )
            .await
            .context("native_usage_busy")?,
        );
        let mut lifecycle = Some(
            tokio::time::timeout(invocation.remaining()?, self.lock_lifecycle_owned())
                .await
                .context("native_usage_busy")?,
        );
        before_expiry(&invocation, dispatch)?;
        let (mut checked, check) = {
            let store = self.clone();
            let profile_owned = profile.clone();
            let dispatch_owned = dispatch.clone();
            let owned_obs = observation.take().context("native_usage_busy")?;
            let owned_life = lifecycle.take().context("native_usage_busy")?;
            let (result, owned_obs, owned_life) = tokio::task::spawn_blocking(move || {
                let result = store.prepare_native_reset_step_blocking(
                    &profile_owned,
                    &dispatch_owned,
                    PluginHostOperation::CollectUsage,
                    serde_json::json!({"operation": "collect"}),
                );
                (result, owned_obs, owned_life)
            })
            .await
            .context("native_usage_collector_unavailable")?;
            observation = Some(owned_obs);
            lifecycle = Some(owned_life);
            result?
        };
        if !checked
            .environment
            .contains_key("CLAUDE_SECURESTORAGE_CONFIG_DIR")
        {
            return refuse("native_reset_unsupported");
        }
        before_expiry(&invocation, dispatch)?;
        let report = run_unstarted(&mut checked, &check).await?;
        if let Some(lease) = crate::account_admission::current() {
            // The spend cannot start while the identity collector's tree is
            // still alive. Keep the account reservation between stages.
            lease
                .advance(self)
                .await
                .context("account_exit_unconfirmed")?;
        }
        verify_reported_identity(&checked.environment, &report)?;
        // systemd-run may have waited arbitrarily before starting the collector.
        // Confirm its successful exit and identity before starting the pacing clock.
        let wait = spend_wait(dispatch, spacing, unix_ms())?;
        if !wait.is_zero() {
            // Never hold the installation lifecycle across the paced wait;
            // after it, the exact selected release must still be active.
            drop(lifecycle.take());
            wait_for_reset_pacing(wait).await?;
            let remaining =
                u64::try_from(dispatch.expires_at_ms.saturating_sub(unix_ms())).unwrap_or(0);
            lifecycle = Some(
                tokio::time::timeout(
                    Duration::from_millis(remaining),
                    self.lock_lifecycle_owned(),
                )
                .await
                .context("native_usage_busy")?,
            );
        }
        before_expiry(&invocation, dispatch)?;
        let initial_payload = serde_json::to_value(request).map_err(anyhow::Error::from)?;
        let (mut resolved, payload) = {
            let store = self.clone();
            let profile_owned = profile.clone();
            let dispatch_owned = dispatch.clone();
            let owned_obs = observation.take().context("native_usage_busy")?;
            let owned_life = lifecycle.take().context("native_usage_busy")?;
            let (result, owned_obs, owned_life) = tokio::task::spawn_blocking(move || {
                let result = store.prepare_native_reset_step_blocking(
                    &profile_owned,
                    &dispatch_owned,
                    PluginHostOperation::ResetUsage,
                    initial_payload,
                );
                (result, owned_obs, owned_life)
            })
            .await
            .context("native_usage_collector_unavailable")?;
            observation = Some(owned_obs);
            lifecycle = Some(owned_life);
            result?
        };
        let _observation = observation;
        before_expiry(&invocation, dispatch)?;
        let output = resolved
            .run_bound(
                &serde_json::to_vec(&payload).map_err(anyhow::Error::from)?,
                || {},
            )
            .await
            .map_err(|failure| reset_failure(failure.started, &failure.error))?;
        // Held through the spend, as Service resets do.
        drop(lifecycle);
        // The collector answers every reset, refused or not, on stdout. Only
        // the closed projection leaves the Machine; never collector text.
        decode_host_response(&output)
            .map(|reply| crate::machine_protocol::project_native_reset_reply(&reply))
            .map_err(|_| PluginHostInvocationFailure {
                started: true,
                error: anyhow::anyhow!("native_reset_outcome_unknown"),
            })
    }

    /// The login is unchanged and exactly the release the Controller selected
    /// is active; the caller holds the installation lifecycle.
    fn selected_release(
        &self,
        profile: &NativeProfileReceipt,
        dispatch: &crate::machine_protocol::NativeResetDispatch,
    ) -> Result<(ProviderPackage, String)> {
        self.validate_native_usage(profile)
            .context("native_usage_profile_changed")?;
        let (active, active_digest) = self
            .active_package(&profile.provider_id)?
            .context("native_usage_collector_unavailable")?;
        ensure!(
            active.manifest.version == dispatch.plugin_version
                && active_digest == dispatch.generation_digest,
            "native_usage_installation_changed"
        );
        Ok((active, active_digest))
    }

    pub(super) fn validate_native_usage(&self, profile: &NativeProfileReceipt) -> Result<()> {
        // A native profile receipt exists only for a Provider whose signed
        // login recipe verified the identity; the receipt is the capability.
        ensure!(
            !profile.account_id.is_default(),
            "named native account required"
        );
        ensure!(
            self.observe_native_profile(
                &profile.account_id,
                &profile.provider_id,
                profile.generation,
                &profile.request_id
            )? == *profile,
            "native usage profile changed"
        );
        Ok(())
    }

    /// Serialize native logout against bounded usage processes sharing its home.
    pub async fn native_observation_guard(&self) -> tokio::sync::OwnedMutexGuard<()> {
        self.native_observations
            .account(&self.account_id)
            .lock_owned()
            .await
    }

    /// Signal any in-flight native usage collector for `account_id` to stop
    /// and wait until its per-account observation slot drains (proving the
    /// collector process and transient `cowboy-usage-*` unit have exited).
    pub async fn cancel_and_drain_native_usage(
        &self,
        account_id: &ProviderAccountId,
    ) -> Result<()> {
        self.native_observations.trigger_cancel(account_id);
        let guard = tokio::time::timeout(
            Duration::from_secs(15),
            self.native_observations.account(account_id).lock_owned(),
        )
        .await
        .context("native usage collector for account did not exit")?;
        self.reconcile_direct_usage_unit_locked(account_id, &guard)
            .await?;
        Ok(())
    }

    /// Acquire the per-account usage observation slot without waiting, failing
    /// closed when a usage collector is still active on the account's home.
    pub fn try_lock_native_usage(
        &self,
        account_id: &ProviderAccountId,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        self.native_observations
            .account(account_id)
            .try_lock_owned()
            .map_err(|_| anyhow::anyhow!("native usage collector is active for account"))
    }
}

/// Wait the full spacing after confirmed identity completion, or until
/// the Controller's absolute slot if later. Refuse an impossible deadline.
fn spend_wait(
    dispatch: &crate::machine_protocol::NativeResetDispatch,
    spacing: i64,
    now_ms: i64,
) -> Result<Duration> {
    let millis = |value: i64| Duration::from_millis(u64::try_from(value).unwrap_or(0));
    let wait = millis(dispatch.spend_not_before_ms.saturating_sub(now_ms)).max(millis(spacing));
    let wait_ms = i64::try_from(wait.as_millis()).unwrap_or(i64::MAX);
    ensure!(
        now_ms.saturating_add(wait_ms) < dispatch.expires_at_ms,
        "native_reset_expired"
    );
    Ok(wait)
}

/// Stop revokes the reset before its irreversible second start. Keep the
/// ordinary pacing path unchanged when there is no serialized reservation.
async fn wait_for_reset_pacing(wait: Duration) -> Result<()> {
    if let Some(lease) = crate::account_admission::current() {
        let mut cancelled = lease.cancelled();
        tokio::select! {
            biased;
            _ = cancelled.wait_for(|cancelled| *cancelled) => {
                bail!("native_reset_preflight_failed");
            }
            () = tokio::time::sleep(wait) => {
                lease.check().context("native_reset_preflight_failed")?;
            }
        }
    } else {
        tokio::time::sleep(wait).await;
    }
    Ok(())
}

/// Refuse to start anything once the invocation or the Controller's dispatch
/// expiry has passed.
fn before_expiry(
    invocation: &Invocation,
    dispatch: &crate::machine_protocol::NativeResetDispatch,
) -> Result<()> {
    ensure!(unix_ms() < dispatch.expires_at_ms, "native_reset_expired");
    // The invocation's connection must still be current; its relative
    // deadline does not bound a paced wait the Controller granted.
    ensure!(
        invocation.connected.load(Ordering::Acquire),
        "native_usage_admission_expired"
    );
    Ok(())
}

pub(super) fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(i64::MAX, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

fn reset_failure(started: bool, error: &anyhow::Error) -> PluginHostInvocationFailure {
    let code = if started {
        "native_reset_outcome_unknown"
    } else {
        match error.to_string().as_str() {
            "native_reset_expired" => "native_reset_expired",
            "containment_unavailable" => "containment_unavailable",
            _ => "native_reset_preflight_failed",
        }
    };
    PluginHostInvocationFailure {
        started,
        error: anyhow::anyhow!(code),
    }
}

/// Run a read-only collector invocation that must not have reached anything
/// yet from the caller's point of view: any failure is "not started".
async fn run_unstarted(
    resolved: &mut ResolvedPluginHostInvocation,
    payload: &serde_json::Value,
) -> Result<serde_json::Value> {
    let output = resolved
        .run_bound(&serde_json::to_vec(payload)?, || {})
        .await
        .map_err(|failure| reset_failure(false, &failure.error).error)?;
    // An authentication failure keeps its category so the Service backs off.
    decode_host_response(&output).map_err(|failure| {
        if failure
            .error
            .to_string()
            .contains("Claude Code usage authentication required.")
        {
            anyhow::anyhow!("native_usage_authentication_required")
        } else {
            // The identity read failed before any spend: unsent.
            anyhow::anyhow!("native_reset_preflight_failed")
        }
    })
}

fn text(value: &serde_json::Value) -> Option<&str> {
    value.as_str().map(str::trim).filter(|v| !v.is_empty())
}

/// The account the collector reports from the credential (its auth status:
/// email and organization) must be the account the native home's login
/// metadata names, whose stable IDs [`verify_live_login`] matched to the
/// receipt. A report without an email is not evidence and is refused.
fn verify_reported_identity(
    environment: &BTreeMap<String, String>,
    report: &serde_json::Value,
) -> Result<()> {
    // Only a collector that reads the credential itself (Claude's
    // enrichment and reset) reports through this check.
    if !environment.contains_key("CLAUDE_SECURESTORAGE_CONFIG_DIR") {
        return Ok(());
    }
    let home = Path::new(
        environment
            .get("HOME")
            .context("native_usage_home_unsupported")?,
    );
    // Streamed with bounded memory: the config grows with projects and MCP.
    let path = |leaf: &str| vec!["oauthAccount".to_owned(), leaf.to_owned()];
    let (email_path, organization_path) = (path("emailAddress"), path("organizationName"));
    let login =
        native_identity::read_live_fields(home, ".claude.json", &[&email_path, &organization_path])
            .map_err(|_| anyhow::anyhow!("native_usage_profile_changed"))?;
    let reported = &report["account"]["account"];
    let email = text(&login["oauthAccount"]["emailAddress"]);
    ensure!(
        email.is_some()
            && text(&reported["email"]).map(str::to_ascii_lowercase)
                == email.map(str::to_ascii_lowercase),
        "native_usage_profile_changed"
    );
    if let (Some(reported), Some(expected)) = (
        text(&reported["organization"]),
        text(&login["oauthAccount"]["organizationName"]),
    ) {
        ensure!(reported == expected, "native_usage_profile_changed");
    }
    Ok(())
}

/// The native home must still hold exactly the receipt's login before a
/// collector reads its credential or spends a reset: every declared credential
/// file present there is a private regular file, checked from descriptor
/// metadata only (never read into the Machine), and the login's signed
/// identity recipe reads exactly the receipt's identity from the live home's
/// login metadata (another login in the same home is refused).
fn verify_live_login(
    active: &ProviderPackage,
    profile: &NativeProfileReceipt,
    environment: &BTreeMap<String, String>,
) -> Result<()> {
    native_only_environment(environment).context("native_usage_home_unsupported")?;
    let home = Path::new(
        environment
            .get("HOME")
            .context("native_usage_home_unsupported")?,
    );
    let auth = &active.manifest.authentication;
    for file in &auth.credential_files {
        native_identity::credential_file_safe(home, &file.relative_path)
            .map_err(|_| anyhow::anyhow!("native_usage_home_unsupported"))?;
    }
    let recipe = auth
        .methods
        .iter()
        .find(|method| method.id == profile.method)
        .and_then(|method| method.native_identity.as_ref())
        .context("native_usage_profile_changed")?;
    let live = native_identity::read_live(home, recipe, &profile.account_id)
        .map_err(|_| anyhow::anyhow!("native_usage_profile_changed"))?;
    ensure!(live == profile.identity, "native_usage_profile_changed");
    Ok(())
}

fn native_only_environment(environment: &BTreeMap<String, String>) -> Result<()> {
    let home = environment
        .get("HOME")
        .context("native usage home missing")?
        .clone();
    // The signed Claude collector reads this account's own credential file,
    // read-only, for its reset-credit, prepaid-balance and plan-tier
    // enrichment and for an owner-confirmed reset, after the native CLI had
    // its chance to refresh the token. Native Claude must resolve the exact
    // same .claude home, never another account's or a shared one: any other
    // layout refuses the whole query. Other Providers' collectors read their
    // native home through HOME alone.
    if let Some(directory) = environment.get("CLAUDE_SECURESTORAGE_CONFIG_DIR") {
        ensure!(
            Path::new(directory) == Path::new(&home).join(".claude"),
            "native usage credential layout unsupported"
        );
    }
    Ok(())
}

impl ResolvedPluginHostInvocation {
    async fn run_bound(
        &mut self,
        input: &[u8],
        on_started: impl FnOnce(),
    ) -> std::result::Result<
        crate::plugin_process::PluginCommandOutput,
        crate::plugin_process::PluginCommandFailure,
    > {
        let failure = |error| crate::plugin_process::PluginCommandFailure {
            started: false,
            timed_out: false,
            error,
        };
        let (program, args) = self
            .command
            .split_first()
            .context("native_usage_collector_unavailable")
            .map_err(failure)?;
        if let Some(unit) = &self.floor_unit {
            unit.bind().map_err(failure)?;
        }
        let result = crate::account_admission::run_plugin(
            program,
            args,
            input,
            &self.environment,
            on_started,
        )
        .await;
        let result = if self.floor_unit.is_some() {
            result.and_then(crate::plugin_process::floor_reply::decode)
        } else {
            result
        };
        FloorUnit::finish_optional(self.floor_unit.take())
            .await
            .map_err(|error| crate::plugin_process::PluginCommandFailure {
                started: result.as_ref().map_or_else(|f| f.started, |_| true),
                timed_out: false,
                error,
            })?;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn account_admission_stop_interrupts_reset_pacing_before_spend() {
        use crate::machine_protocol::account_admission::HolderKind;
        let temp = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new_for_account_fence_test(temp.path());
        let account = ProviderAccountId::default();
        store
            .admissions
            .mark_serialized_for_test("fixture", &account);
        let lease = store
            .admissions
            .reserve("fixture", &account, HolderKind::Usage, "reset", None)
            .unwrap()
            .unwrap();
        let wait = crate::account_admission::finite(
            Some(lease),
            &store,
            wait_for_reset_pacing(Duration::from_hours(1)),
        );
        tokio::pin!(wait);
        assert!(futures::poll!(&mut wait).is_pending());
        let now = tokio::time::Instant::now();
        let ticket = store
            .admissions
            .begin_stop(
                &store
                    .admissions
                    .query("fixture", &account)
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
        let (result, stopped) = tokio::join!(wait, async {
            ticket.stop_processes(&store).await?;
            ticket.finish(&store).await
        });
        stopped.unwrap();
        let failure = PluginHostInvocationFailure::from(result.unwrap_err());
        assert!(!failure.started);
        assert!(crate::machine_protocol::reset_refusal_unsent(
            Some(failure.started),
            &failure.error.to_string()
        ));
        assert_eq!(
            tokio::time::Instant::now(),
            now,
            "stop must not wait for the pacing slot"
        );
        assert!(
            store
                .admissions
                .query("fixture", &account)
                .unwrap()
                .is_none()
        );
    }
    #[tokio::test]
    async fn floor_collector_refusal_survives_reset_reply_and_cannot_be_forged() {
        use crate::plugin_process::{floor_reply, run_floor_collector};
        let expired = run_floor_collector("true", &[], b"", &BTreeMap::new(), Some(1)).await;
        let reply = floor_reply::encode(expired).unwrap();
        let imitation = crate::plugin_process::PluginCommandOutput {
            status: reply.status,
            stdout: reply.stdout.clone(),
            stderr: Vec::new(),
        };
        let refusal = floor_reply::decode(reply).unwrap_err();
        let failure = reset_failure(refusal.started, &refusal.error);
        let code = crate::machine_protocol::native_usage_error_code(&failure.error.to_string());
        assert_eq!(code, "native_reset_expired");
        assert!(!failure.started);
        assert!(crate::machine_protocol::reset_refusal_unsent(
            Some(failure.started),
            code
        ));
        let output = floor_reply::decode(floor_reply::encode(Ok(imitation)).unwrap()).unwrap();
        assert!(!output.status.success());
        assert!(decode_host_response(&output).is_err());
    }

    #[tokio::test]
    async fn native_home_guard_blocks_its_account_but_not_other_accounts_or_installations() {
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap();
        let first: ProviderAccountId = "11111111-1111-4111-8111-111111111111".parse().unwrap();
        let second: ProviderAccountId = "22222222-2222-4222-8222-222222222222".parse().unwrap();
        let first_store = store.for_account(&first).unwrap();
        let _logout = first_store.native_observation_guard().await;
        assert!(
            store
                .native_observations
                .account(&first)
                .try_lock_owned()
                .is_err()
        );
        assert!(
            store
                .for_account(&second)
                .unwrap()
                .native_observations
                .account(&second)
                .try_lock_owned()
                .is_ok()
        );
        assert!(store.lifecycle.try_lock().is_ok());
    }

    #[test]
    fn native_usage_cannot_use_a_shared_or_missing_credential_home() {
        let mut environment = BTreeMap::from([
            ("HOME".into(), "/accounts/otter/home".into()),
            (
                "CLAUDE_SECURESTORAGE_CONFIG_DIR".into(),
                "/accounts/lynx/.claude".into(),
            ),
        ]);
        assert!(native_only_environment(&environment).is_err());
        environment.insert(
            "CLAUDE_SECURESTORAGE_CONFIG_DIR".into(),
            "/accounts/otter/home/.claude".into(),
        );
        // The account's own credential directory is admitted, and stays in
        // the collector environment for its read-only enrichment.
        native_only_environment(&environment).unwrap();
        // A relative or nested spelling is not the account's .claude home.
        for other in [
            "accounts/otter/home/.claude",
            "/accounts/otter/home/.claude/x",
        ] {
            let mut spelled = environment.clone();
            spelled.insert("CLAUDE_SECURESTORAGE_CONFIG_DIR".into(), other.into());
            assert!(native_only_environment(&spelled).is_err(), "{other}");
        }
        // Providers without a separate credential directory read HOME alone.
        environment.remove("CLAUDE_SECURESTORAGE_CONFIG_DIR");
        native_only_environment(&environment).unwrap();
        environment.remove("HOME");
        assert!(native_only_environment(&environment).is_err());
    }

    #[test]
    fn a_linked_credential_or_another_login_in_the_home_is_refused() {
        let source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(
            include_str!("../../../../plugins/claude-code/provider.json"),
        )
        .unwrap();
        let package = cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap();
        let profile: NativeProfileReceipt = serde_json::from_value(serde_json::json!({
            "account_id":"11111111-1111-4111-8111-111111111111",
            "provider_id":"claude-code","request_id":"login","generation":1,
            "method":"claude-subscription","provider_version":"1","generation_digest":"digest",
            "auth_contract_fingerprint":"contract",
            "identity":{"authority":"claude-ai","subject":"otter","tenant":"org-a"}
        }))
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        fs::create_dir_all(home.join(".claude")).unwrap();
        let login = |subject: &str| {
            fs::write(
                home.join(".claude.json"),
                serde_json::to_vec(&serde_json::json!({"oauthAccount":
                    {"accountUuid": subject, "organizationUuid": "org-a"}}))
                .unwrap(),
            )
            .unwrap();
        };
        let environment =
            BTreeMap::from([("HOME".to_owned(), home.to_string_lossy().into_owned())]);
        login("otter");
        fs::write(home.join(".claude/.credentials.json"), b"{}").unwrap();
        verify_live_login(&package, &profile, &environment).unwrap();
        // Another login in the same home.
        login("lynx");
        assert_eq!(
            verify_live_login(&package, &profile, &environment)
                .unwrap_err()
                .to_string(),
            "native_usage_profile_changed"
        );
        login("otter");
        // The collector's report must name the login's account.
        let claude = BTreeMap::from([
            ("HOME".to_owned(), home.to_string_lossy().into_owned()),
            (
                "CLAUDE_SECURESTORAGE_CONFIG_DIR".to_owned(),
                home.join(".claude").to_string_lossy().into_owned(),
            ),
        ]);
        fs::write(
            home.join(".claude.json"),
            serde_json::to_vec(&serde_json::json!({"oauthAccount": {"accountUuid": "otter",
                "organizationUuid": "org-a", "emailAddress": "Otter@example.com",
                "organizationName": "Otter Org"}}))
            .unwrap(),
        )
        .unwrap();
        let report = |email: Option<&str>| serde_json::json!({"account": {"account": {"email": email, "organization": "Otter Org"}}});
        verify_reported_identity(&claude, &report(Some("otter@example.com"))).unwrap();
        for wrong in [Some("lynx@example.com"), None] {
            assert_eq!(
                verify_reported_identity(&claude, &report(wrong))
                    .unwrap_err()
                    .to_string(),
                "native_usage_profile_changed"
            );
        }
        // A credential linked to another subscription's file.
        let other = dir.path().join("other-credentials.json");
        fs::write(&other, b"{}").unwrap();
        fs::remove_file(home.join(".claude/.credentials.json")).unwrap();
        std::os::unix::fs::symlink(&other, home.join(".claude/.credentials.json")).unwrap();
        assert_eq!(
            verify_live_login(&package, &profile, &environment)
                .unwrap_err()
                .to_string(),
            "native_usage_home_unsupported"
        );
    }

    #[tokio::test]
    async fn a_reset_that_cannot_be_admitted_never_starts_the_collector() {
        let dir = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(dir.path(), Platform::Linux, "x86_64".into()).unwrap();
        let profile: NativeProfileReceipt = serde_json::from_value(serde_json::json!({
            "account_id":"11111111-1111-4111-8111-111111111111",
            "provider_id":"claude-code","request_id":"login","generation":1,
            "method":"native","provider_version":"1","generation_digest":"digest",
            "auth_contract_fingerprint":"contract","identity":{"authority":"claude","subject":"otter"}
        }))
        .unwrap();
        let request = crate::machine_protocol::NativeResetRequest {
            provider: "anthropic".into(),
            idempotency_key: "cowboy-reset-1-2-3".into(),
            expected_credit_id: Some("grant:1".into()),
        };
        let invalid = crate::machine_protocol::NativeResetRequest {
            idempotency_key: "not a key".into(),
            ..request.clone()
        };
        let dispatch = crate::machine_protocol::NativeResetDispatch {
            plugin_version: "1".into(),
            generation_digest: "digest".into(),
            expires_at_ms: i64::MAX,
            spend_not_before_ms: 0,
            min_spacing_ms: Some(0),
        };
        let unspaced = crate::machine_protocol::NativeResetDispatch {
            min_spacing_ms: None,
            ..dispatch.clone()
        };
        for (request, dispatch, code) in [
            (invalid, &dispatch, "native_reset_request_invalid"),
            // Without an enforceable spacing (protocol 51) nothing starts.
            (request.clone(), &unspaced, "native_reset_unsupported"),
            // No verified login of this generation exists in its home.
            (request, &dispatch, "native_usage_profile_changed"),
        ] {
            let invocation = Invocation::new(profile.clone(), Arc::new(AtomicBool::new(true)));
            let failure = store
                .consume_native_reset(invocation, &request, dispatch)
                .await
                .unwrap_err();
            assert!(!failure.started, "{code}");
            assert_eq!(failure.error.to_string(), code);
        }
    }

    /// The spend keeps a full spacing from confirmed identity completion
    /// and is refused (unsent) if it could then not start before expiry.
    #[test]
    fn the_spend_keeps_the_spacing_from_confirmed_identity_completion() {
        let dispatch =
            |expires_at_ms, spend_not_before_ms| crate::machine_protocol::NativeResetDispatch {
                plugin_version: "1".into(),
                generation_digest: "digest".into(),
                expires_at_ms,
                spend_not_before_ms,
                min_spacing_ms: Some(60_000),
            };
        let now = 1_000_000;
        // Even if the wrapper started more than one interval ago, none of
        // that delay counts toward the interval after the identity collector.
        let wait = spend_wait(&dispatch(i64::MAX, now - 90_000), 60_000, now).unwrap();
        assert_eq!(wait, Duration::from_secs(60));
        // A later absolute slot still wins.
        assert_eq!(
            spend_wait(&dispatch(i64::MAX, now + 90_000), 60_000, now).unwrap(),
            Duration::from_secs(90)
        );
        assert_eq!(
            spend_wait(&dispatch(now + 30_000, now), 60_000, now)
                .unwrap_err()
                .to_string(),
            "native_reset_expired"
        );
    }

    #[test]
    fn nothing_starts_after_the_controller_dispatch_expiry() {
        let profile: NativeProfileReceipt = serde_json::from_value(serde_json::json!({
            "account_id":"11111111-1111-4111-8111-111111111111",
            "provider_id":"claude-code","request_id":"login","generation":1,
            "method":"native","provider_version":"1","generation_digest":"digest",
            "auth_contract_fingerprint":"contract","identity":{"authority":"claude","subject":"otter"}
        }))
        .unwrap();
        let invocation = Invocation::new(profile, Arc::new(AtomicBool::new(true)));
        let dispatch = |expires_at_ms| crate::machine_protocol::NativeResetDispatch {
            plugin_version: "1".into(),
            generation_digest: "digest".into(),
            expires_at_ms,
            spend_not_before_ms: 0,
            min_spacing_ms: None,
        };
        before_expiry(&invocation, &dispatch(i64::MAX)).unwrap();
        assert_eq!(
            before_expiry(&invocation, &dispatch(1))
                .unwrap_err()
                .to_string(),
            "native_reset_expired"
        );
    }

    #[tokio::test]
    async fn stale_connection_cannot_wait_for_a_new_admission() {
        let profile = serde_json::from_value(serde_json::json!({
            "account_id":"11111111-1111-4111-8111-111111111111",
            "provider_id":"claude-code","request_id":"login","generation":1,
            "method":"native","provider_version":"1","generation_digest":"digest",
            "auth_contract_fingerprint":"contract","identity":{"authority":"claude","subject":"otter"}
        })).unwrap();
        let connected = Arc::new(AtomicBool::new(true));
        let invocation = Invocation::new(profile, Arc::clone(&connected));
        assert!(invocation.remaining().is_ok());
        connected.store(false, Ordering::Release);
        assert!(invocation.remaining().is_err());
    }

    #[test]
    fn phase4b_legacy_antigravity_fallback_strictly_gates_on_pre_0_2_52() {
        assert!(is_pre_phase4b_antigravity_version("0.2.44"));
        assert!(is_pre_phase4b_antigravity_version("0.2.51"));
        assert!(!is_pre_phase4b_antigravity_version("0.2.52"));
        assert!(!is_pre_phase4b_antigravity_version("0.2.53"));
        assert!(!is_pre_phase4b_antigravity_version("1.0.0"));
        assert!(!is_pre_phase4b_antigravity_version("malformed"));
    }
}
