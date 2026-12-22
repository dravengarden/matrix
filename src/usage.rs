//! Provider usage aggregation.
//!
//! Account-level limits are deliberately separate from ACP session usage. ACP
//! reports context/cost for one session; provider collectors add plan windows,
//! reset times, credits, and account activity when an official interface exists.

#![warn(clippy::pedantic)]
#![allow(clippy::assert_is_empty)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::machine_protocol::portable_usage::{
    UsageFailureKind, classify_usage_failure, provider_throttled,
};
use crate::machine_protocol::{PluginHostOperation, PluginInstallationState, PluginInventory};
use crate::model::SessionMeta;
use crate::plugin_host::PluginUsageSpec;
use crate::plugin_process::run_plugin_command;

pub mod eval_snapshots;
mod execution;
pub mod limiter;
pub mod native;
mod reset;
use reset::consume_plugin_reset;
pub use reset::{ResetError, ResetReservation, ResetResult, ResetSchedule, parse_reset_response};
pub mod portable;
pub const AUTO_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_mins(5);
// All collection entry points share the same budget, including failed attempts.
const MANUAL_REFRESH_COOLDOWN: std::time::Duration = AUTO_REFRESH_INTERVAL;
const TRANSIENT_RETRY_INTERVAL: std::time::Duration = AUTO_REFRESH_INTERVAL;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProviderRefreshState {
    pub last_attempt_at_ms: i64,
    pub manual_refresh_after_ms: i64,
    pub next_auto_refresh_at_ms: i64,
    pub stale: bool,
    /// Consecutive failed attempts since the last success. Clients stay quiet
    /// until the quick retries are exhausted.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub failures: u32,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(value: &u32) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderUsage {
    pub provider: &'static str,
    pub status: &'static str,
    pub source: &'static str,
    pub observed_at_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate_limits: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh: Option<ProviderRefreshState>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedUsageSnapshot {
    refreshed_at_ms: i64,
    next_refresh_at_ms: i64,
    refresh_interval_ms: i64,
    providers: Vec<CachedProviderUsage>,
    #[serde(default)]
    reset_schedules: BTreeMap<String, ResetSchedule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedProviderUsage {
    provider: String,
    status: String,
    source: String,
    observed_at_ms: i64,
    #[serde(default)]
    account: Option<Value>,
    #[serde(default)]
    rate_limits: Option<Value>,
    #[serde(default)]
    activity: Option<Value>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    refresh: Option<ProviderRefreshState>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UsageSnapshot {
    pub refreshed_at_ms: i64,
    pub next_refresh_at_ms: i64,
    pub refresh_interval_ms: i64,
    pub providers: Vec<ProviderUsage>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub reset_schedules: BTreeMap<String, ResetSchedule>,
    /// Accounts whose collection is in flight. The Controller owns this state
    /// so every client shows the same progress, including after reopening.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub refreshing: Vec<String>,
}

#[derive(Clone)]
pub struct UsageService {
    pub native: native::Cache,
    pub limiter: limiter::Limiter,
    bindings: UsageBindingSource,
    machine_control: Arc<crate::machine_control::MachineControl>,
    store: Option<crate::store::Store>,
    snapshot: Arc<Mutex<UsageSnapshot>>,
    /// Accounts being collected. One collection per account at a time:
    /// concurrent requests join it instead of starting another.
    in_flight: Arc<parking_lot::Mutex<BTreeSet<String>>>,
    /// Bumped whenever the snapshot or its refresh state changes.
    changes: Arc<tokio::sync::watch::Sender<u64>>,
    reset_lock: Arc<Mutex<()>>,
    reset_schedules: Arc<Mutex<BTreeMap<String, ResetSchedule>>>,
    cache_path: Option<PathBuf>,
    warming: Arc<AtomicBool>,
    execution_machines: Arc<parking_lot::RwLock<BTreeMap<String, String>>>,
    runtime_restrictions: Arc<crate::project_placement::RuntimeRestrictions>,
    /// Retired legacy default cards: accounts the Service no longer
    /// collects, refreshes, resets or reports (`docs/legacy-card-retirement.md`).
    retired: Arc<BTreeSet<String>>,
}

enum PluginCommandRoute {
    Bootstrap,
    Machine {
        machine_id: String,
        plugin: PluginInventory,
    },
    Unavailable(String),
}

#[derive(Clone)]
enum UsageBindingSource {
    #[cfg(any(test, feature = "test-support"))]
    Static(Arc<Vec<PluginUsageSpec>>),
    Catalog(Arc<crate::plugin_catalog::PluginCatalog>),
}

impl UsageBindingSource {
    fn current(&self) -> Vec<PluginUsageSpec> {
        match self {
            #[cfg(any(test, feature = "test-support"))]
            Self::Static(bindings) => bindings.as_ref().clone(),
            Self::Catalog(catalog) => catalog
                .runtime()
                .map_or_else(Vec::new, |runtime| runtime.usage_bindings()),
        }
    }
}

impl UsageService {
    /// A Service state file beside the usage cache, if usage persists.
    #[must_use]
    pub fn state_file(&self, name: &str) -> Option<PathBuf> {
        self.cache_path
            .as_ref()
            .map(|path| path.with_file_name(name))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn new(store: Option<crate::store::Store>, cache_path: Option<PathBuf>) -> Self {
        Self::with_bindings(store, cache_path, Vec::new())
    }

    #[must_use]
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_bindings(
        store: Option<crate::store::Store>,
        cache_path: Option<PathBuf>,
        bindings: Vec<PluginUsageSpec>,
    ) -> Self {
        Self::with_binding_source(
            store,
            cache_path,
            UsageBindingSource::Static(Arc::new(bindings)),
            Arc::new(crate::machine_control::MachineControl::default()),
        )
    }

    #[must_use]
    pub fn with_plugin_catalog(
        store: Option<crate::store::Store>,
        cache_path: Option<PathBuf>,
        catalog: Arc<crate::plugin_catalog::PluginCatalog>,
        machine_control: Arc<crate::machine_control::MachineControl>,
    ) -> Self {
        Self::with_binding_source(
            store,
            cache_path,
            UsageBindingSource::Catalog(catalog),
            machine_control,
        )
    }

    fn with_binding_source(
        store: Option<crate::store::Store>,
        cache_path: Option<PathBuf>,
        bindings: UsageBindingSource,
        machine_control: Arc<crate::machine_control::MachineControl>,
    ) -> Self {
        let initial_bindings = bindings.current();
        let mut snapshot = cache_path
            .as_deref()
            .and_then(load_cached_snapshot)
            .unwrap_or_else(|| UsageSnapshot {
                refreshed_at_ms: 0,
                next_refresh_at_ms: 0,
                refresh_interval_ms: i64::try_from(AUTO_REFRESH_INTERVAL.as_millis())
                    .unwrap_or(i64::MAX),
                providers: initial_bindings.iter().map(placeholder_usage).collect(),
                reset_schedules: BTreeMap::new(),
                refreshing: Vec::new(),
            });
        align_snapshot_bindings(&mut snapshot, &initial_bindings);
        Self {
            native: cache_path
                .as_ref()
                .map_or_else(native::Cache::default, |path| {
                    native::Cache::persistent(path.with_file_name("usage-named.json"))
                }),
            limiter: limiter::Limiter::new(
                cache_path
                    .as_ref()
                    .map(|path| path.with_file_name("usage-rate-limits.json")),
            ),
            bindings,
            machine_control,
            store,
            snapshot: Arc::new(Mutex::new(snapshot)),
            in_flight: Arc::default(),
            changes: Arc::new(tokio::sync::watch::channel(0).0),
            reset_lock: Arc::new(Mutex::new(())),
            reset_schedules: Arc::new(Mutex::new(BTreeMap::new())),
            cache_path,
            warming: Arc::new(AtomicBool::new(false)),
            execution_machines: Arc::default(),
            runtime_restrictions: Arc::default(),
            retired: Arc::default(),
        }
    }

    /// Retire the Service collection of the legacy default card `accounts`:
    /// no scheduled, manual or credential-triggered collection, no Service
    /// reset and no row in the Service snapshot. Named accounts keep reading
    /// the same presentation bindings through [`Self::plugin_bindings`].
    #[must_use]
    pub fn with_retired_service_accounts(mut self, accounts: &[&str]) -> Self {
        self.retired = Arc::new(
            accounts
                .iter()
                .map(|account| (*account).to_owned())
                .collect(),
        );
        // Drop cached rows now: readers of the raw snapshot (`cached_view`)
        // must not see a retired card before the next alignment.
        if let Ok(mut snapshot) = self.snapshot.try_lock() {
            snapshot
                .providers
                .retain(|usage| !self.retired.contains(usage.provider));
        }
        self
    }

    /// The bindings the Service itself collects: all but retired cards and
    /// `named-native` collectors (which run exclusively per named account in
    /// the account's native home).
    fn service_bindings(&self) -> Vec<PluginUsageSpec> {
        let mut bindings = self.bindings.current();
        bindings.retain(|binding| {
            !self.retired.contains(&binding.account) && !binding.collector.is_named_native()
        });
        bindings
    }

    #[must_use]
    pub fn with_config(mut self, config: crate::config::Handle) -> Self {
        self.limiter = self.limiter.with_config(config);
        self
    }

    #[must_use]
    pub fn with_runtime_restrictions(
        mut self,
        restrictions: Arc<crate::project_placement::RuntimeRestrictions>,
    ) -> Self {
        self.runtime_restrictions = restrictions;
        self
    }

    #[must_use]
    pub fn plugin_bindings(&self) -> Vec<PluginUsageSpec> {
        self.bindings.current()
    }

    fn command_route(&self, account: &str, operation: PluginHostOperation) -> PluginCommandRoute {
        #[cfg(not(any(test, feature = "test-support")))]
        let UsageBindingSource::Catalog(catalog) = &self.bindings;
        #[cfg(any(test, feature = "test-support"))]
        let catalog = match &self.bindings {
            UsageBindingSource::Static(_) => return PluginCommandRoute::Bootstrap,
            UsageBindingSource::Catalog(catalog) => catalog,
        };
        let Some(runtime) = catalog.runtime() else {
            return PluginCommandRoute::Unavailable(
                "Plugin host is temporarily unavailable: runtime is not active".to_owned(),
            );
        };
        let released_hosts = runtime.exact_usage_hosts(account);
        let preferred_machine = self.execution_machines.read().get(account).cloned();
        if released_hosts.is_empty() {
            // Controller-local bootstrap needs a positive match: a current
            // default host still declaring this account whose Provider host
            // policy admits vendor requests from `local` (Claude only when
            // `local` is pinned). A binding whose declaration a catalog
            // reload removed never runs.
            let declaring = runtime.default_hosts().into_iter().filter(|host| {
                host.usage
                    .as_ref()
                    .is_some_and(|usage| usage.account == account)
            });
            let admitted = preferred_machine.is_none()
                && bootstrap_admitted(
                    declaring.map(|host| host.id.as_str()),
                    &self.runtime_restrictions,
                );
            return if admitted {
                PluginCommandRoute::Bootstrap
            } else {
                PluginCommandRoute::Unavailable(
                    "Usage Machine policy requires a released Plugin host".to_owned(),
                )
            };
        }
        let hosts = released_hosts
            .iter()
            .filter(|host| {
                host.usage.as_ref().is_some_and(|usage| match operation {
                    PluginHostOperation::ExportTelemetry
                    | PluginHostOperation::ExportOtlp
                    | PluginHostOperation::RenewCredential
                    | PluginHostOperation::TranslateBlocks => false,
                    PluginHostOperation::CollectUsage => !usage.collector_argv.is_empty(),
                    PluginHostOperation::ResetUsage => !usage.reset_argv.is_empty(),
                    PluginHostOperation::DecorateActivity => {
                        usage.activity && !usage.collector_argv.is_empty()
                    }
                })
            })
            .collect::<Vec<_>>();
        if hosts.is_empty() {
            return PluginCommandRoute::Unavailable(
                "Released Plugin host does not support this usage operation".to_owned(),
            );
        }
        let installed = self.machine_control.connected_plugin_inventory();
        let candidates = hosts
            .into_iter()
            .flat_map(|host| {
                installed
                    .iter()
                    .filter(move |installed| {
                        installed.plugin.state == PluginInstallationState::Active
                            && host.id == installed.plugin.plugin_id
                            && host.plugin_version.as_deref()
                                == Some(installed.plugin.plugin_version.as_str())
                            && host.artifact_digest.as_deref()
                                == Some(installed.plugin.generation_digest.as_str())
                    })
                    .map(move |installed| {
                        (
                            host.plugin_version.as_deref().unwrap_or_default(),
                            installed.machine_id.clone(),
                            installed.plugin.clone(),
                        )
                    })
            })
            .collect::<Vec<_>>();
        execution::select_candidate(preferred_machine.as_deref(), candidates, &self.runtime_restrictions).map_or_else(
            || {
                PluginCommandRoute::Unavailable(
                    preferred_machine.map_or_else(
                        || "Plugin host is temporarily unavailable: no connected Machine has a matching exact generation".to_owned(),
                        |machine| format!("Configured usage Machine {machine} is temporarily unavailable or has no matching active Plugin generation"),
                    ),
                )
            },
            |(_, machine_id, plugin)| PluginCommandRoute::Machine { machine_id, plugin },
        )
    }

    /// Let the signed collector add Provider-owned, data-only projections to
    /// an activity response. A missing or incompatible transform degrades to
    /// the generic Matrix aggregate instead of breaking the activity surface.
    pub async fn decorate_activity(&self, provider: &str, activity: Value) -> Value {
        let bindings = self.bindings.current();
        let Some(binding) = bindings.iter().find(|binding| {
            binding.account == provider && binding.activity && !binding.collector_argv.is_empty()
        }) else {
            return activity;
        };
        let request = json!({
            "operation": "decorate_activity",
            "provider": provider,
            "activity": activity,
        });
        let result = async {
            let response =
                match self.command_route(&binding.account, PluginHostOperation::DecorateActivity) {
                    PluginCommandRoute::Machine { machine_id, plugin } => self
                        .machine_control
                        .plugin_host_request(
                            &machine_id,
                            &plugin,
                            PluginHostOperation::DecorateActivity,
                            request.clone(),
                        )
                        .await
                        .map_err(|error| anyhow::anyhow!(error.detail))?,
                    PluginCommandRoute::Unavailable(detail) => bail!(detail),
                    PluginCommandRoute::Bootstrap => {
                        let (program, args) = binding
                            .collector_argv
                            .split_first()
                            .context("plugin activity transform argv is empty")?;
                        let encoded = serde_json::to_vec(&request)?;
                        let output = run_plugin_command(program, args, &encoded)
                            .await
                            .map_err(|failure| failure.error)?;
                        anyhow::ensure!(
                            output.status.success(),
                            "plugin activity transform exited {}: {}",
                            output.status,
                            String::from_utf8_lossy(&output.stderr).trim()
                        );
                        serde_json::from_slice(&output.stdout)
                            .context("parsing plugin activity transform JSON")?
                    }
                };
            let transformed: PluginActivityTransform = serde_json::from_value(response)
                .context("parsing plugin activity transform response")?;
            Ok::<_, anyhow::Error>(transformed.activity)
        }
        .await;
        match result {
            Ok(transformed) => transformed,
            Err(error) => {
                tracing::warn!(%error, provider, "plugin activity transform is unavailable");
                request.get("activity").cloned().unwrap_or(Value::Null)
            }
        }
    }

    /// The reset lanes of the retired cards' Service collectors: a schedule
    /// left on one is cancelled at upgrade, never fired.
    #[must_use]
    pub fn retired_reset_provider_ids(&self) -> Vec<String> {
        let live = self.reset_provider_ids();
        self.plugin_bindings()
            .into_iter()
            .filter(|binding| self.retired.contains(&binding.account))
            .filter_map(|binding| binding.reset)
            .filter(|reset| !live.contains(reset))
            .collect()
    }

    #[must_use]
    pub fn reset_provider_ids(&self) -> Vec<String> {
        self.service_bindings()
            .iter()
            .filter_map(|binding| binding.reset.clone())
            .collect()
    }

    #[must_use]
    #[cfg(any(test, feature = "test-support"))]
    pub fn exposes_activity(&self, account: &str) -> bool {
        self.bindings
            .current()
            .iter()
            .any(|binding| binding.account == account && binding.activity)
    }

    #[must_use]
    pub fn reset_claims_before_attempt(&self, reset_id: &str) -> bool {
        self.service_bindings()
            .iter()
            .find(|binding| binding.reset.as_deref() == Some(reset_id))
            .is_some_and(PluginUsageSpec::claims_reset_before_attempt)
    }

    async fn collect_binding(&self, binding: &PluginUsageSpec) -> (ProviderUsage, bool) {
        let mut local_failure = false;
        let usage = if !binding.collector_argv.is_empty() || binding.collector.is_command() {
            let route = self.command_route(&binding.account, PluginHostOperation::CollectUsage);
            local_failure = matches!(route, PluginCommandRoute::Unavailable(_));
            collect_command(binding, self.store.as_ref(), route, &self.machine_control).await
        } else if binding.collector.is_session() || binding.collector.is_named_native() {
            placeholder_usage(binding)
        } else {
            local_failure = true;
            crate::provider_info::error(
                intern_usage_str(binding.account.clone()),
                intern_usage_str(binding.product_label().to_owned()),
                format!(
                    "usage collector {} has no plugin command",
                    binding.collector.as_str()
                ),
            )
        };
        (bind_collected_usage(usage, binding), local_failure)
    }

    pub async fn snapshot(&self) -> UsageSnapshot {
        let bindings = self.service_bindings();
        let reset_schedules = self.reset_schedules.lock().await.clone();
        let mut snapshot = self.snapshot.lock().await.clone();
        align_snapshot_bindings(&mut snapshot, &bindings);
        apply_reset_schedules(&mut snapshot, &reset_schedules);
        snapshot.providers.retain(|usage| {
            bindings
                .iter()
                .any(|binding| binding.account == usage.provider)
        });
        self.maybe_warm(&snapshot);
        snapshot.refreshing = self.in_flight.lock().iter().cloned().collect();
        snapshot
    }

    /// Project cached observations without starting a collector or cloning
    /// unrelated account activity. The callback must stay bounded and synchronous.
    pub async fn cached_view<T>(
        &self,
        read: impl FnOnce(&UsageSnapshot, &[PluginUsageSpec], &BTreeSet<String>) -> T,
    ) -> T {
        let bindings = self.service_bindings();
        let refreshing = self.in_flight.lock().clone();
        let snapshot = self.snapshot.lock().await;
        read(&snapshot, &bindings, &refreshing)
    }

    /// Non-blocking read-only copy of cached service-account provider usage
    /// rows without starting any collection or waiting on an active refresh.
    #[must_use]
    pub fn try_cached_providers(&self) -> Option<Vec<ProviderUsage>> {
        self.snapshot
            .try_lock()
            .ok()
            .map(|snapshot| snapshot.providers.clone())
    }

    /// Wakes on every snapshot or refresh-state change; the Controller fans
    /// the current snapshot out to every connected client.
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }

    fn notify(&self) {
        self.changes
            .send_modify(|revision| *revision = revision.wrapping_add(1));
    }

    /// Claim the due, idle accounts among `candidates` for one collection.
    /// The manual cooldown and the in-flight set together rate-limit and
    /// debounce every caller, whichever client or schedule asked.
    async fn claim_due(
        &self,
        candidates: Vec<PluginUsageSpec>,
        policy: RefreshPolicy,
    ) -> Vec<PluginUsageSpec> {
        let bindings = self.service_bindings();
        let mut current = self.snapshot.lock().await;
        align_snapshot_bindings(&mut current, &bindings);
        let attempted_at_ms = now_ms();
        let claimed: Vec<PluginUsageSpec> = {
            let mut in_flight = self.in_flight.lock();
            candidates
                .into_iter()
                .filter(PluginUsageSpec::refreshable)
                .filter(|binding| {
                    provider_refresh_due(
                        find_provider(&current, &binding.account),
                        attempted_at_ms,
                        policy,
                    )
                })
                .filter(|binding| in_flight.insert(binding.account.clone()))
                .collect()
        };
        if !claimed.is_empty() {
            // Reserve before launching a collector so a restart during an
            // attempt retains its cooldown. Keep the snapshot lock through
            // claiming to prevent a stale reader claiming just-completed work.
            for binding in &claimed {
                if let Some(provider) = current
                    .providers
                    .iter_mut()
                    .find(|provider| provider.provider == binding.account)
                {
                    let stale = provider.refresh.as_ref().is_some_and(|state| state.stale);
                    provider.refresh =
                        Some(refresh_state(attempted_at_ms, AUTO_REFRESH_INTERVAL, stale));
                }
            }
            if !self.persist_snapshot(&current) {
                let mut in_flight = self.in_flight.lock();
                for binding in &claimed {
                    in_flight.remove(&binding.account);
                }
                return Vec::new();
            }
            self.notify();
        }
        claimed
    }

    /// Collect one claimed account outside any lock, then fold its result into
    /// the shared snapshot and release the claim.
    async fn collect_and_store(&self, binding: &PluginUsageSpec) {
        let key = limiter::Limiter::account_key("service", &binding.account);
        let permit = match self.limiter.start(&binding.account, &key, now_ms()) {
            Ok(permit) => permit,
            Err(budget) => {
                let retry_at_ms = budget.retry_at_ms(now_ms());
                let stopped = budget.next_allowed_ms == i64::MAX;
                let mut snapshot = self.snapshot.lock().await;
                if let Some(usage) = snapshot
                    .providers
                    .iter_mut()
                    .find(|usage| usage.provider == binding.account)
                {
                    usage.refresh = Some(ProviderRefreshState {
                        last_attempt_at_ms: budget.last_attempt_ms,
                        manual_refresh_after_ms: retry_at_ms,
                        next_auto_refresh_at_ms: retry_at_ms,
                        stale: stopped || usage.refresh.as_ref().is_some_and(|state| state.stale),
                        failures: usage.refresh.as_ref().map_or(0, |state| state.failures),
                    });
                    if stopped {
                        usage.error = Some("Usage collection is paused. The Service admission ledger needs repair and a restart.".into());
                    }
                }
                self.persist_snapshot(&snapshot);
                self.in_flight.lock().remove(&binding.account);
                self.notify();
                return;
            }
        };
        let (attempt, local_failure) = self.collect_binding(binding).await;
        let completed_at_ms = now_ms();
        let detail = attempt.error.as_deref().unwrap_or("");
        let outcome = if matches!(attempt.status, "available" | "exhausted") {
            limiter::Outcome::Success
        } else if classify_usage_failure(detail) == UsageFailureKind::Authentication {
            limiter::Outcome::Authentication
        } else if local_failure
            || classify_usage_failure(detail) == UsageFailureKind::Configuration
            || never_dispatched(detail)
        {
            limiter::Outcome::LocalFailure
        } else if provider_throttled(detail) {
            limiter::Outcome::Throttled
        } else {
            limiter::Outcome::Failure
        };
        permit.finish(outcome, completed_at_ms);
        let budget = self.limiter.view(&binding.account, &key, completed_at_ms);
        let failures = self.limiter.account_failures(&key);
        let quick_retry = outcome != limiter::Outcome::Authentication
            && (1..=limiter::QUICK_RETRIES).contains(&failures);
        let bindings = self.service_bindings();
        {
            let mut snapshot = self.snapshot.lock().await;
            align_snapshot_bindings(&mut snapshot, &bindings);
            reconcile_provider_attempt(&mut snapshot, attempt, completed_at_ms, &bindings);
            eval_snapshots::legacy(self.store.as_ref(), &snapshot, &binding.account, outcome);
            if let Some(refresh) = snapshot
                .providers
                .iter_mut()
                .find(|usage| usage.provider == binding.account)
                .and_then(|usage| usage.refresh.as_mut())
            {
                refresh.failures = failures;
                if quick_retry {
                    // Retry at the limiter's quick deadline rather than the
                    // ordinary transient interval.
                    refresh.manual_refresh_after_ms = budget.retry_at_ms(completed_at_ms);
                    refresh.next_auto_refresh_at_ms = budget.retry_at_ms(completed_at_ms);
                } else {
                    refresh.manual_refresh_after_ms = refresh
                        .manual_refresh_after_ms
                        .max(budget.retry_at_ms(completed_at_ms));
                    refresh.next_auto_refresh_at_ms = refresh
                        .next_auto_refresh_at_ms
                        .max(budget.retry_at_ms(completed_at_ms));
                }
            }
            update_snapshot_refresh_times(&mut snapshot, completed_at_ms, &bindings);
            self.persist_snapshot(&snapshot);
        }
        self.in_flight.lock().remove(&binding.account);
        self.notify();
    }

    /// Start a manual refresh and return at once with the refreshing state.
    /// Results reach every client through [`Self::subscribe`].
    ///
    /// # Errors
    /// If `provider` names no usage account.
    pub async fn request_refresh(&self, provider: Option<&str>) -> Result<UsageSnapshot> {
        let bindings = self.service_bindings();
        let candidates: Vec<PluginUsageSpec> = match provider {
            Some(provider) => vec![
                bindings
                    .iter()
                    .find(|binding| binding.account == provider)
                    .cloned()
                    .context("unknown usage provider")?,
            ],
            None => bindings,
        };
        let claimed = self.claim_due(candidates, RefreshPolicy::Manual).await;
        if !claimed.is_empty() {
            let this = self.clone();
            tokio::spawn(async move {
                futures::future::join_all(
                    claimed
                        .iter()
                        .map(|binding| this.collect_and_store(binding)),
                )
                .await;
            });
        }
        Ok(self.snapshot().await)
    }

    /// Wait until none of `accounts` is being collected.
    async fn wait_settled(&self, accounts: &[String]) {
        let mut changes = self.subscribe();
        while {
            let in_flight = self.in_flight.lock();
            accounts.iter().any(|account| in_flight.contains(account))
        } {
            if changes.changed().await.is_err() {
                return;
            }
        }
    }

    /// Coalesces concurrent manual/automatic refreshes. All API callers share
    /// the same per-provider cooldown and persisted last-good value.
    pub async fn refresh(&self) -> UsageSnapshot {
        self.refresh_with_policy(false).await
    }

    /// Automatic refreshes favor a flat memory profile over minimum wall time.
    /// Plugin collectors are separate, short-lived but potentially heavy
    /// processes; running them one after another prevents their RSS peaks
    /// from stacking inside the controller service cgroup. Explicit user
    /// refreshes keep the concurrent path above.
    /// The Service credential of `plugin_id` changed (login or promoted
    /// refresh). An account waiting out an authentication failure becomes due
    /// again under the ordinary budget, without waiting for a client to poll.
    pub async fn credentials_changed(&self, plugin_id: &str) {
        #[cfg(not(any(test, feature = "test-support")))]
        let UsageBindingSource::Catalog(catalog) = &self.bindings;
        #[cfg(any(test, feature = "test-support"))]
        let catalog = match &self.bindings {
            UsageBindingSource::Static(_) => return,
            UsageBindingSource::Catalog(catalog) => catalog,
        };
        let Some(runtime) = catalog.runtime() else {
            return;
        };
        let now = now_ms();
        let mut released = false;
        {
            let mut snapshot = self.snapshot.lock().await;
            for binding in self.service_bindings() {
                if !runtime
                    .exact_usage_hosts(&binding.account)
                    .iter()
                    .any(|host| host.id == plugin_id)
                {
                    continue;
                }
                let key = limiter::Limiter::account_key("service", &binding.account);
                if !self.limiter.credentials_changed(&key) {
                    continue;
                }
                if let Some(refresh) = snapshot
                    .providers
                    .iter_mut()
                    .find(|usage| usage.provider == binding.account)
                    .and_then(|usage| usage.refresh.as_mut())
                {
                    refresh.manual_refresh_after_ms = now;
                    refresh.next_auto_refresh_at_ms = now;
                }
                tracing::info!(
                    account = binding.account,
                    plugin_id,
                    "new credentials released usage authentication backoff"
                );
                released = true;
            }
            if released {
                self.persist_snapshot(&snapshot);
            }
        }
        if released {
            self.notify();
            let snapshot = self.snapshot.lock().await.clone();
            self.maybe_warm(&snapshot);
        }
    }

    pub async fn refresh_background(&self) -> UsageSnapshot {
        self.refresh_with_policy(true).await
    }

    async fn refresh_with_policy(&self, low_peak: bool) -> UsageSnapshot {
        let bindings = self.service_bindings();
        let policy = if low_peak {
            RefreshPolicy::Background
        } else {
            RefreshPolicy::Manual
        };
        let accounts: Vec<String> = bindings
            .iter()
            .map(|binding| binding.account.clone())
            .collect();
        let claimed = self.claim_due(bindings, policy).await;
        // Subprocess collectors are comparatively heavy. Background refreshes
        // run them one after another so RSS peaks do not stack. Manual refresh
        // keeps the concurrent path.
        if !claimed.is_empty() {
            let this = self.clone();
            // The Service owns dispatch, even if an HTTP caller disconnects.
            // Otherwise a dropped request can strand its in-flight marker.
            let task = tokio::spawn(async move {
                if low_peak {
                    for binding in &claimed {
                        this.collect_and_store(binding).await;
                    }
                } else {
                    futures::future::join_all(
                        claimed
                            .iter()
                            .map(|binding| this.collect_and_store(binding)),
                    )
                    .await;
                }
            });
            let _ = task.await;
        }
        // Callers that wait observe any collection another request started.
        if !low_peak {
            self.wait_settled(&accounts).await;
        }
        self.snapshot().await
    }

    fn maybe_warm(&self, snapshot: &UsageSnapshot) {
        if self.cache_path.is_none() || tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let current_time_ms = now_ms();
        if !self.service_bindings().iter().any(|binding| {
            binding.refreshable()
                && provider_refresh_due(
                    find_provider(snapshot, &binding.account),
                    current_time_ms,
                    RefreshPolicy::Background,
                )
        }) {
            return;
        }
        if self
            .warming
            .compare_exchange(false, true, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
        {
            return;
        }
        let this = self.clone();
        tokio::spawn(async move {
            this.refresh_background().await;
            this.warming.store(false, Ordering::Relaxed);
        });
    }

    fn persist_snapshot(&self, snapshot: &UsageSnapshot) -> bool {
        let Some(path) = self.cache_path.as_ref() else {
            return true;
        };
        save_cached_snapshot(path, snapshot)
    }

    /// Refresh one provider adapter without making unrelated cards wait on a
    /// slower account API. Session-only providers are recomputed by the HTTP
    /// response overlay and therefore keep their adapter placeholder here.
    pub async fn refresh_provider(&self, provider: &str) -> Result<UsageSnapshot> {
        self.refresh_provider_with_policy(provider, RefreshPolicy::Manual)
            .await
    }

    async fn refresh_provider_with_policy(
        &self,
        provider: &str,
        policy: RefreshPolicy,
    ) -> Result<UsageSnapshot> {
        let bindings = self.service_bindings();
        let Some(binding) = bindings
            .iter()
            .find(|binding| binding.account == provider)
            .cloned()
        else {
            bail!("unknown usage provider");
        };
        if !binding.refreshable() {
            return Ok(self.snapshot().await);
        }
        for claimed in self.claim_due(vec![binding], policy).await {
            let this = self.clone();
            tokio::spawn(async move {
                this.collect_and_store(&claimed).await;
            });
        }
        // A collection another client started is joined, not repeated.
        self.wait_settled(&[provider.to_owned()]).await;
        Ok(self.snapshot().await)
    }

    pub async fn set_reset_schedule(&self, provider: &str, schedule: Option<ResetSchedule>) {
        let mut schedules = self.reset_schedules.lock().await;
        if let Some(schedule) = schedule {
            schedules.insert(provider.to_owned(), schedule);
        } else {
            schedules.remove(provider);
        }
    }

    /// Consume exactly the earliest-expiring available credit. Callers cannot
    /// supply an id, so stale clients and concurrent sessions cannot select a
    /// later credit. The lock serializes the final refresh/select/consume path.
    pub async fn consume_nearest_reset(
        &self,
        provider: &str,
        idempotency_key: &str,
        expected_credit_id: Option<&str>,
    ) -> std::result::Result<ResetResult, ResetError> {
        self.consume_reset_with(provider, idempotency_key, expected_credit_id, None)
            .await
    }

    /// Reserve a paced reset before an irreversible one-shot claim, so pacing
    /// can only delay a scheduled reset and never discard it.
    pub async fn reserve_reset(
        &self,
        provider: &str,
    ) -> std::result::Result<ResetReservation, ResetError> {
        let serial = Arc::clone(&self.reset_lock).lock_owned().await;
        let bindings = self.service_bindings();
        let binding = bindings
            .iter()
            .find(|candidate| candidate.reset.as_deref() == Some(provider))
            .ok_or_else(|| ResetError {
                call_may_have_reached_provider: false,
                credit_id: None,
                source: anyhow::anyhow!("provider does not support usage resets"),
            })?;
        let key = limiter::Limiter::account_key("service", &binding.account);
        self.limiter
            .start_action(&binding.account, &key, now_ms())
            .map(|permit| ResetReservation::new(binding.account.clone(), permit, serial))
            .map_err(|budget| ResetError {
                call_may_have_reached_provider: false,
                credit_id: None,
                source: anyhow::anyhow!(
                    "Usage requests to this Provider are paced; no reset was sent. Try again in {} seconds.",
                    (budget.retry_at_ms(now_ms()) - now_ms()).max(1_000) / 1_000
                ),
            })
    }

    pub async fn consume_reserved_reset(
        &self,
        reservation: ResetReservation,
        provider: &str,
        idempotency_key: &str,
    ) -> std::result::Result<ResetResult, ResetError> {
        self.consume_reset_with(provider, idempotency_key, None, Some(reservation))
            .await
    }

    async fn consume_reset_with(
        &self,
        provider: &str,
        idempotency_key: &str,
        expected_credit_id: Option<&str>,
        reservation: Option<ResetReservation>,
    ) -> std::result::Result<ResetResult, ResetError> {
        // The reservation holds the reset serialization through the invocation.
        let mut reservation = match reservation {
            Some(reservation) => reservation,
            None => self.reserve_reset(provider).await?,
        };
        let bindings = self.service_bindings();
        let Some(binding) = bindings
            .iter()
            .find(|candidate| candidate.reset.as_deref() == Some(provider))
        else {
            return Err(ResetError {
                call_may_have_reached_provider: false,
                credit_id: None,
                source: anyhow::anyhow!("provider does not support usage resets"),
            });
        };
        if !binding.reset_argv.is_empty() {
            // A reset runs the collector's native usage read and private
            // subscription calls. It shares the Provider's request pacing.
            let permit = reservation.take(&binding.account)?;
            let result = consume_plugin_reset(
                binding,
                idempotency_key,
                expected_credit_id,
                self.command_route(&binding.account, PluginHostOperation::ResetUsage),
                &self.machine_control,
            )
            .await;
            // A refused or changed reset is an answer, not an outage. Only
            // authentication failures back off; pacing still bounds retries.
            let outcome = match &result {
                Err(error)
                    if classify_usage_failure(&error.source.to_string())
                        == UsageFailureKind::Authentication =>
                {
                    limiter::Outcome::Authentication
                }
                _ => limiter::Outcome::Success,
            };
            permit.finish(outcome, now_ms());
            return result;
        }
        Err(ResetError {
            call_may_have_reached_provider: false,
            credit_id: None,
            source: anyhow::anyhow!("provider reset has no plugin command"),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefreshPolicy {
    Manual,
    Background,
}

/// Whether Controller-local bootstrap may run an account's collector: some
/// current default host still declares it, and every declaring Provider's
/// host policy admits vendor requests from `local`.
fn bootstrap_admitted<'a>(
    mut declaring: impl Iterator<Item = &'a str>,
    restrictions: &crate::project_placement::RuntimeRestrictions,
) -> bool {
    let Some(first) = declaring.next() else {
        return false;
    };
    std::iter::once(first)
        .chain(declaring)
        .all(|host| restrictions.allows_vendor_request(host, "local"))
}

fn duration_ms(duration: std::time::Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

fn find_provider<'a>(snapshot: &'a UsageSnapshot, provider: &str) -> Option<&'a ProviderUsage> {
    snapshot
        .providers
        .iter()
        .find(|candidate| candidate.provider == provider)
}

/// A failure the Machine reports before invoking the collector: nothing
/// reached the Provider, so it must not pause the Provider's other accounts.
fn never_dispatched(detail: &str) -> bool {
    let detail = detail.to_ascii_lowercase();
    detail.contains("changed before host invocation")
        || detail.contains("has no matching active plugin generation")
}

fn provider_refresh_due(
    usage: Option<&ProviderUsage>,
    current_time_ms: i64,
    policy: RefreshPolicy,
) -> bool {
    let Some(refresh) = usage.and_then(|usage| usage.refresh.as_ref()) else {
        return true;
    };
    // Old cache files may contain the former 30-second manual cooldown. A
    // pending quick retry is due by its own deadline; the durable limiter
    // still enforces the Provider window and spacing.
    let quick_retry = (1..=limiter::QUICK_RETRIES).contains(&refresh.failures);
    if !quick_retry
        && current_time_ms
            < refresh
                .last_attempt_at_ms
                .saturating_add(duration_ms(AUTO_REFRESH_INTERVAL))
    {
        return false;
    }
    match policy {
        RefreshPolicy::Manual => current_time_ms >= refresh.manual_refresh_after_ms,
        RefreshPolicy::Background => current_time_ms >= refresh.next_auto_refresh_at_ms,
    }
}

fn provider_has_cached_value(usage: &ProviderUsage) -> bool {
    matches!(usage.status, "available" | "exhausted")
        && (usage.account.is_some() || usage.rate_limits.is_some() || usage.activity.is_some())
}

fn public_usage_error(
    bindings: &[PluginUsageSpec],
    provider: &str,
    failure: UsageFailureKind,
    retained_cached_value: bool,
) -> String {
    let binding = bindings
        .iter()
        .find(|candidate| candidate.account == provider);
    let product = binding.map_or("Provider", PluginUsageSpec::product_label);
    match failure {
        UsageFailureKind::Transient if retained_cached_value => {
            format!("{product} usage is temporarily unavailable. Showing the last update.")
        }
        UsageFailureKind::Transient => {
            format!("{product} usage is temporarily unavailable. Matrix will retry automatically.")
        }
        UsageFailureKind::Authentication => binding
            .and_then(|candidate| candidate.error_auth.clone())
            .unwrap_or_else(|| format!("{product} usage authorization expired. Sign in again.")),
        UsageFailureKind::Configuration => binding
            .and_then(|candidate| candidate.error_config.clone())
            .unwrap_or_else(|| {
                format!("{product} usage is not configured on this Matrix Service.")
            }),
        UsageFailureKind::Other => binding
            .and_then(|candidate| candidate.error_fetch.clone())
            .unwrap_or_else(|| format!("{product} usage could not be refreshed.")),
    }
}

fn refresh_state(
    attempted_at_ms: i64,
    next_auto_interval: std::time::Duration,
    stale: bool,
) -> ProviderRefreshState {
    ProviderRefreshState {
        last_attempt_at_ms: attempted_at_ms,
        manual_refresh_after_ms: attempted_at_ms
            .saturating_add(duration_ms(MANUAL_REFRESH_COOLDOWN)),
        next_auto_refresh_at_ms: attempted_at_ms.saturating_add(duration_ms(next_auto_interval)),
        stale,
        failures: 0,
    }
}

fn reconcile_provider_attempt(
    snapshot: &mut UsageSnapshot,
    mut attempt: ProviderUsage,
    attempted_at_ms: i64,
    bindings: &[PluginUsageSpec],
) {
    let previous = find_provider(snapshot, attempt.provider).cloned();
    let failed = !matches!(attempt.status, "available" | "exhausted");
    let replacement = if failed {
        let detail = attempt
            .error
            .take()
            .unwrap_or_else(|| "provider returned no usage data".to_owned());
        let failure = classify_usage_failure(&detail);
        let retain_cached_value = failure == UsageFailureKind::Transient
            && previous.as_ref().is_some_and(provider_has_cached_value);
        tracing::warn!(
            provider = attempt.provider,
            failure = ?failure,
            retained_cached_value = retain_cached_value,
            error = %detail,
            "provider usage refresh failed"
        );
        let public_error =
            public_usage_error(bindings, attempt.provider, failure, retain_cached_value);
        if retain_cached_value {
            let mut cached = previous.expect("cached value was checked above");
            cached.error = Some(public_error);
            cached.refresh = Some(refresh_state(
                attempted_at_ms,
                TRANSIENT_RETRY_INTERVAL,
                true,
            ));
            cached
        } else {
            attempt.error = Some(public_error);
            attempt.refresh = Some(refresh_state(attempted_at_ms, AUTO_REFRESH_INTERVAL, false));
            attempt
        }
    } else {
        attempt.error = None;
        attempt.refresh = Some(refresh_state(attempted_at_ms, AUTO_REFRESH_INTERVAL, false));
        attempt
    };

    if let Some(slot) = snapshot
        .providers
        .iter_mut()
        .find(|candidate| candidate.provider == replacement.provider)
    {
        *slot = replacement;
    } else {
        snapshot.providers.push(replacement);
    }
}

fn update_snapshot_refresh_times(
    snapshot: &mut UsageSnapshot,
    refreshed_at_ms: i64,
    bindings: &[PluginUsageSpec],
) {
    snapshot.refreshed_at_ms = refreshed_at_ms;
    snapshot.next_refresh_at_ms = snapshot
        .providers
        .iter()
        .filter(|usage| {
            bindings
                .iter()
                .any(|binding| binding.account == usage.provider && binding.refreshable())
        })
        .filter_map(|usage| usage.refresh.as_ref())
        .map(|refresh| refresh.next_auto_refresh_at_ms)
        .min()
        .unwrap_or_else(|| refreshed_at_ms.saturating_add(duration_ms(AUTO_REFRESH_INTERVAL)));
    snapshot.refresh_interval_ms = duration_ms(AUTO_REFRESH_INTERVAL);
}

fn align_snapshot_bindings(snapshot: &mut UsageSnapshot, bindings: &[PluginUsageSpec]) {
    let mut aligned = Vec::with_capacity(bindings.len());
    for binding in bindings {
        if aligned
            .iter()
            .any(|usage: &ProviderUsage| usage.provider == binding.account)
        {
            continue;
        }
        aligned.push(
            snapshot
                .providers
                .iter()
                .find(|usage| usage.provider == binding.account)
                .cloned()
                .unwrap_or_else(|| placeholder_usage(binding)),
        );
    }
    // A temporarily absent plugin must not erase an unexpired reservation.
    // snapshot() filters these cache-only rows from the client projection.
    let current_time_ms = now_ms();
    for usage in &snapshot.providers {
        if !bindings
            .iter()
            .any(|binding| binding.account == usage.provider)
            && usage.refresh.as_ref().is_some_and(|refresh| {
                current_time_ms
                    < refresh
                        .last_attempt_at_ms
                        .saturating_add(duration_ms(AUTO_REFRESH_INTERVAL))
            })
        {
            aligned.push(usage.clone());
        }
    }
    snapshot.providers = aligned;
}

fn apply_reset_schedules(
    snapshot: &mut UsageSnapshot,
    schedules: &BTreeMap<String, ResetSchedule>,
) {
    snapshot.reset_schedules.clone_from(schedules);
}

/// Overlay the newest live ACP usage per provider onto the account snapshot.
/// This is evaluated at response time so token/cost updates stay push-fresh and
/// never wait for the slower account collector.
pub fn with_session_usage(
    snapshot: UsageSnapshot,
    sessions: &[SessionMeta],
    catalog: &crate::provider_catalog::ProviderCatalog,
    bindings: &[PluginUsageSpec],
) -> UsageSnapshot {
    crate::provider_info::overlay_session_usage(snapshot, sessions, catalog, bindings)
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

pub fn intern_usage_str(value: String) -> &'static str {
    match value.as_str() {
        "available" => "available",
        "unavailable" => "unavailable",
        "exhausted" => "exhausted",
        "session-only" => "session-only",
        "error" => "error",
        _ => intern_dynamic(value),
    }
}

fn intern_dynamic(value: String) -> &'static str {
    static INTERN: std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeSet<&'static str>>> =
        std::sync::OnceLock::new();
    let mut interned = INTERN
        .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeSet::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(existing) = interned.get(value.as_str()).copied() {
        return existing;
    }
    let leaked: &'static str = Box::leak(value.into_boxed_str());
    interned.insert(leaked);
    leaked
}

fn load_cached_snapshot(path: &Path) -> Option<UsageSnapshot> {
    let bytes = std::fs::read(path).ok()?;
    let mut cached: CachedUsageSnapshot = serde_json::from_slice(&bytes).ok()?;
    // Older caches may contain a fail-closed admission sentinel. Admission is
    // still enforced by the ledger; cache hints must not disable recovery.
    if cached.next_refresh_at_ms == i64::MAX {
        cached.next_refresh_at_ms = 0;
    }
    for refresh in cached
        .providers
        .iter_mut()
        .filter_map(|provider| provider.refresh.as_mut())
    {
        if refresh.manual_refresh_after_ms == i64::MAX {
            refresh.manual_refresh_after_ms = 0;
        }
        if refresh.next_auto_refresh_at_ms == i64::MAX {
            refresh.next_auto_refresh_at_ms = 0;
        }
    }
    let reset_schedules = cached.reset_schedules;
    Some(UsageSnapshot {
        refreshed_at_ms: cached.refreshed_at_ms,
        next_refresh_at_ms: cached.next_refresh_at_ms,
        refresh_interval_ms: cached.refresh_interval_ms,
        providers: cached
            .providers
            .into_iter()
            .map(|provider| ProviderUsage {
                provider: intern_usage_str(provider.provider),
                status: intern_usage_str(provider.status),
                source: intern_usage_str(provider.source),
                observed_at_ms: provider.observed_at_ms,
                account: provider.account,
                rate_limits: provider.rate_limits,
                activity: provider.activity,
                error: provider.error,
                refresh: provider.refresh,
            })
            .collect(),
        reset_schedules,
        refreshing: Vec::new(),
    })
}

fn save_cached_snapshot(path: &Path, snapshot: &UsageSnapshot) -> bool {
    let save = || -> std::io::Result<()> {
        use std::io::Write as _;
        let bytes = serde_json::to_vec(snapshot)?;
        let tmp = path.with_extension("json.tmp");
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(tmp, path)?;
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        std::fs::File::open(parent)?.sync_all()
    };
    match save() {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(%error, "usage cache could not be persisted; refusing new collection");
            false
        }
    }
}

fn placeholder_usage(binding: &PluginUsageSpec) -> ProviderUsage {
    crate::provider_info::unavailable(
        intern_usage_str(binding.account.clone()),
        "Provider adapter",
        "Not refreshed yet",
    )
}

fn bind_collected_usage(mut usage: ProviderUsage, binding: &PluginUsageSpec) -> ProviderUsage {
    usage.provider = intern_usage_str(binding.account.clone());
    usage.source = intern_usage_str(binding.product_label().to_owned());
    usage
}
#[cfg(test)]
#[cfg(any(test, feature = "test-support"))]
fn unavailable_providers() -> Vec<ProviderUsage> {
    crate::plugin_runtime_args::usage_accounts()
        .into_iter()
        .map(|provider| {
            crate::provider_info::unavailable(provider, "Provider adapter", "Not refreshed yet")
        })
        .collect()
}

async fn collect_command(
    binding: &PluginUsageSpec,
    store: Option<&crate::store::Store>,
    route: PluginCommandRoute,
    machine_control: &crate::machine_control::MachineControl,
) -> ProviderUsage {
    let product = intern_usage_str(binding.product_label().to_owned());
    let account = intern_usage_str(binding.account.clone());
    let attached_activity = if binding.activity {
        Some(collector_activity(store, &binding.account).await)
    } else {
        None
    };
    let request = json!({
        "operation": "collect",
        "provider": binding.account,
        "product": binding.product_label(),
        "activity": attached_activity,
    });
    let result = async {
        let response = match route {
            PluginCommandRoute::Machine { machine_id, plugin } => {
                tracing::info!(
                    account,
                    machine_id,
                    plugin_id = plugin.plugin_id,
                    "dispatching account usage collection"
                );
                machine_control
                    .plugin_host_request(
                        &machine_id,
                        &plugin,
                        PluginHostOperation::CollectUsage,
                        request,
                    )
                    .await
                    .map_err(|error| anyhow::anyhow!(error.detail))?
            }
            PluginCommandRoute::Unavailable(detail) => bail!(detail),
            PluginCommandRoute::Bootstrap => {
                let (program, args) = binding
                    .collector_argv
                    .split_first()
                    .context("plugin collector argv is empty")?;
                let request = serde_json::to_vec(&request)?;
                let output = run_plugin_command(program, args, &request)
                    .await
                    .map_err(|failure| failure.error)?;
                anyhow::ensure!(
                    output.status.success(),
                    "plugin collector exited {}: {}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr).trim()
                );
                serde_json::from_slice(&output.stdout)
                    .context("parsing plugin collector usage JSON")?
            }
        };
        let collected: CachedProviderUsage =
            serde_json::from_value(response).context("parsing plugin collector usage response")?;
        Ok(ProviderUsage {
            provider: intern_usage_str(collected.provider),
            status: intern_usage_str(collected.status),
            source: intern_usage_str(collected.source),
            observed_at_ms: collected.observed_at_ms,
            account: collected.account,
            rate_limits: collected.rate_limits,
            activity: collected.activity.or(attached_activity),
            error: collected.error,
            refresh: collected.refresh,
        })
    }
    .await;
    match result {
        Ok(value) => value,
        Err(error) => crate::provider_info::error(account, product, format!("{error:#}")),
    }
}

async fn collector_activity(store: Option<&crate::store::Store>, account: &str) -> Value {
    let Some(store) = store else {
        return json!({
            "source": "cowboy",
            "windowDays": 14,
            "retentionDays": 30,
            "availableAgents": [],
            "summary": null,
            "coverage": { "producers": [] },
            "unavailableReason": "Matrix persistence is disabled",
        });
    };
    match store.provider_usage_summary(account, 14, 30).await {
        Ok(activity) => activity,
        Err(error) => {
            tracing::warn!(%error, provider = account, "plugin usage telemetry is unavailable");
            json!({
                "source": "cowboy",
                "windowDays": 14,
                "retentionDays": 30,
                "availableAgents": [],
                "summary": null,
                "coverage": { "producers": [] },
                "telemetryError": "Matrix request telemetry is unavailable",
            })
        }
    }
}

#[derive(Debug, Deserialize)]
struct PluginActivityTransform {
    activity: Value,
}

#[cfg(test)]
mod tests {
    #[test]
    fn controller_bootstrap_needs_a_current_declaring_and_admitted_host() {
        use crate::project_placement::RuntimeRestrictions;
        let none = RuntimeRestrictions::parse(&[]).unwrap();
        // A binding whose declaration a reload removed never runs locally.
        assert!(!bootstrap_admitted(std::iter::empty(), &none));
        assert!(bootstrap_admitted(["codex"].into_iter(), &none));
        // Pinned native-only Providers reach their vendor from the Controller
        // only if `local` is pinned explicitly.
        for provider in ["claude-code", "antigravity"] {
            assert!(!bootstrap_admitted([provider].into_iter(), &none));
            let ovh = RuntimeRestrictions::parse(&[format!("{provider}=ovh")]).unwrap();
            assert!(!bootstrap_admitted([provider].into_iter(), &ovh));
            let local = RuntimeRestrictions::parse(&[format!("{provider}=local")]).unwrap();
            assert!(bootstrap_admitted([provider].into_iter(), &local));
        }
    }

    use super::*;
    use crate::plugin_host::{UsageCollectorKind, UsageErrorKind};

    #[tokio::test]
    async fn cached_views_neither_start_collectors_nor_rewrite_observations() {
        let root = tempfile::tempdir().unwrap();
        let cache = root.path().join("usage.json");
        let service =
            UsageService::with_bindings(None, Some(cache.clone()), vec![openai_usage_binding()]);
        let changes = service.subscribe();
        let observed = service
            .cached_view(|snapshot, bindings, refreshing| {
                assert_eq!(bindings[0].account, "openai");
                assert!(refreshing.is_empty());
                snapshot.providers[0].observed_at_ms
            })
            .await;
        assert_eq!(
            service
                .cached_view(|snapshot, _, _| snapshot.providers[0].observed_at_ms)
                .await,
            observed
        );
        assert!(!service.warming.load(Ordering::Relaxed));
        assert!(service.in_flight.lock().is_empty());
        assert!(!changes.has_changed().unwrap());
        assert!(!cache.exists());
    }

    #[test]
    fn reset_claim_and_ids_follow_plugin_bindings() {
        let service = UsageService::with_bindings(
            None,
            None,
            vec![openai_usage_binding(), xai_like_binding("xai")],
        );
        assert_eq!(service.reset_provider_ids(), ["codex", "xai"]);
        assert!(!service.reset_claims_before_attempt("codex"));
        assert!(service.reset_claims_before_attempt("xai"));
        assert!(!service.reset_claims_before_attempt("missing"));
        assert!(!service.exposes_activity("xai"));
        assert!(!service.exposes_activity("deepseek"));
    }

    #[tokio::test]
    async fn retired_cards_offer_no_usage_executor() {
        let mut openai = openai_usage_binding();
        openai.collector_argv = vec!["must-not-run".to_owned()];
        let mut xai = xai_like_binding("xai");
        xai.collector_argv = vec!["must-not-run".to_owned()];
        let service = UsageService::with_bindings(None, None, vec![openai, xai])
            .with_retired_service_accounts(&["openai"]);
        let settings = service.execution_settings().await.unwrap();
        assert!(!settings.providers.contains_key("openai"));
        assert!(settings.providers.contains_key("xai"));
        let refused = service
            .set_execution_machine("openai", None)
            .await
            .unwrap_err()
            .to_string();
        assert_eq!(refused, "account has no usage collector");
    }

    #[tokio::test]
    async fn retired_cards_leave_the_service_but_keep_their_presentation_binding() {
        let service = UsageService::with_bindings(
            None,
            None,
            vec![openai_usage_binding(), xai_like_binding("xai")],
        )
        .with_retired_service_accounts(&["openai"]);
        // Named accounts still read the retired card's binding.
        assert_eq!(service.plugin_bindings().len(), 2);
        // The Service neither reports, refreshes nor resets it.
        let snapshot = service.snapshot().await;
        assert!(
            snapshot
                .providers
                .iter()
                .all(|usage| usage.provider != "openai")
        );
        assert!(
            snapshot
                .providers
                .iter()
                .any(|usage| usage.provider == "xai")
        );
        assert_eq!(service.reset_provider_ids(), ["xai"]);
        assert_eq!(service.retired_reset_provider_ids(), ["codex"]);
        assert!(service.reserve_reset("codex").await.is_err());
        assert!(service.refresh_provider("openai").await.is_err());
        assert!(
            service
                .cached_view(|snapshot, bindings, _| {
                    snapshot
                        .providers
                        .iter()
                        .all(|usage| usage.provider != "openai")
                        && bindings.iter().all(|binding| binding.account != "openai")
                })
                .await
        );
    }

    #[test]
    fn activity_endpoint_follows_plugin_activity_capability() {
        let service = UsageService::with_bindings(
            None,
            None,
            vec![
                openai_usage_binding(),
                PluginUsageSpec {
                    account: "custom-ds".to_owned(),
                    collector: UsageCollectorKind::Named("future-command".to_owned()),
                    reset: None,
                    product: Some("DeepSeek".to_owned()),
                    parser: crate::plugin_host::UsageLimitParserKind::new("generic-buckets"),
                    error: UsageErrorKind::new("raw"),
                    error_auth: None,
                    error_config: None,
                    error_fetch: None,
                    order: None,
                    top_bar_windows: Vec::new(),
                    widget: crate::plugin_host::UsageWidgetKind::new("deepseek-balance"),
                    widget_shape: crate::plugin_host::UsageWidgetShape::Balance,
                    widget_window: None,
                    reset_claim: crate::plugin_host::UsageResetClaim::AfterSuccess,
                    session_overlay: crate::plugin_host::UsageSessionOverlay::new("none"),
                    session_rate_limits: None,
                    empty: None,
                    available_status: Some("API".to_owned()),
                    omit_empty_limits: true,
                    limit_id_prefix: None,
                    limit_labels: Vec::new(),
                    widget_balance_label: None,
                    widget_spend_label: None,
                    activity_agents: Vec::new(),
                    activity_models: Vec::new(),
                    cache_protection: None,
                    collector_sidecars: Vec::new(),
                    collector_argv: Vec::new(),
                    named_native_command: None,
                    named_native_args: Vec::new(),
                    reset_argv: Vec::new(),
                    activity: true,
                },
            ],
        );
        assert!(service.exposes_activity("custom-ds"));
        assert!(!service.exposes_activity("deepseek"));
        assert!(!service.exposes_activity("openai"));
    }

    #[tokio::test]
    async fn failed_collection_cannot_be_retried_through_other_entry_points() {
        let runs = tempfile::NamedTempFile::new().unwrap();
        let mut binding = openai_usage_binding();
        binding.collector = UsageCollectorKind::Command;
        binding.collector_argv = vec![
            "sh".to_owned(),
            "-c".to_owned(),
            format!(
                "read -r _request || true; echo run >> {}; exit 1",
                runs.path().display()
            ),
        ];
        let account = binding.account.clone();
        let service = UsageService::with_bindings(None, None, vec![binding]);
        service.refresh_provider(&account).await.unwrap();
        for _ in 0..10 {
            tokio::join!(service.refresh(), service.refresh_background());
            service.refresh_provider(&account).await.unwrap();
            service.request_refresh(Some(&account)).await.unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(runs.path())
                .unwrap()
                .lines()
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn unwritable_reservation_never_starts_a_collection() {
        let directory = tempfile::tempdir().unwrap();
        let cache = directory.path().join("cache");
        std::fs::create_dir(&cache).unwrap();
        let mut binding = openai_usage_binding();
        binding.collector = UsageCollectorKind::Command;
        binding.collector_argv = vec!["must-not-run".to_owned()];
        // Renaming a file over a directory deterministically fails, even as root.
        let service = UsageService::with_bindings(None, Some(cache), vec![binding.clone()]);
        assert!(
            service
                .claim_due(vec![binding], RefreshPolicy::Manual)
                .await
                .is_empty()
        );
        assert!(service.in_flight.lock().is_empty());
    }

    #[tokio::test]
    async fn repaired_admission_ledger_is_not_blocked_by_the_cached_failure() {
        let directory = tempfile::tempdir().unwrap();
        let cache = directory.path().join("usage.json");
        let ledger = directory.path().join("usage-rate-limits.json");
        std::fs::write(&ledger, b"corrupt").unwrap();
        let mut binding = openai_usage_binding();
        binding.collector = UsageCollectorKind::Command;
        binding.collector_argv = vec!["must-not-run".into()];
        let service = UsageService::with_bindings(None, Some(cache.clone()), vec![binding.clone()]);
        service.collect_and_store(&binding).await;
        let snapshot = load_cached_snapshot(&cache).unwrap();
        let usage = find_provider(&snapshot, &binding.account).unwrap();
        let retry = usage.refresh.as_ref().unwrap().next_auto_refresh_at_ms;
        assert!(retry < now_ms() + 120_000);
        assert!(usage.refresh.as_ref().unwrap().stale);
        assert!(usage.error.as_ref().unwrap().contains("paused"));
        assert_eq!(std::fs::read(&ledger).unwrap(), b"corrupt");

        std::fs::remove_file(&ledger).unwrap(); // simulate an operator repairing only the ledger
        let restarted = UsageService::with_bindings(None, Some(cache), vec![binding.clone()]);
        let key = limiter::Limiter::account_key("service", &binding.account);
        let due = restarted
            .limiter
            .view(&binding.account, &key, now_ms())
            .next_allowed_ms;
        for policy in [RefreshPolicy::Manual, RefreshPolicy::Background] {
            assert!(provider_refresh_due(Some(usage), due, policy));
        }
        restarted
            .limiter
            .start(&binding.account, &key, due)
            .unwrap_or_else(|_| panic!("recovered"))
            .finish(limiter::Outcome::Success, due);
    }

    #[tokio::test]
    async fn detached_refresh_observer_still_publishes_and_reuses_its_result() {
        let root = tempfile::tempdir().unwrap();
        let started = root.path().join("started");
        let mut binding = openai_usage_binding();
        binding.collector = UsageCollectorKind::Command;
        binding.collector_argv = vec![
            "sh".into(),
            "-c".into(),
            format!(
                "read -r _request; touch '{}'; sleep 0.2; printf '%s' '{{\"provider\":\"openai\",\"status\":\"available\",\"source\":\"fixture\",\"observed_at_ms\":7}}'",
                started.display()
            ),
        ];
        let service = UsageService::with_bindings(None, None, vec![binding]);
        let collector = service.clone();
        let observer = tokio::spawn(async move { collector.refresh_provider("openai").await });
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !started.exists() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        observer.abort();
        assert!(observer.await.unwrap_err().is_cancelled());
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            service.wait_settled(&["openai".into()]),
        )
        .await
        .unwrap();
        let cached = service.refresh_provider("openai").await.unwrap();
        assert!(cached.refreshing.is_empty());
        assert_eq!(find_provider(&cached, "openai").unwrap().observed_at_ms, 7);
    }

    #[tokio::test]
    async fn claimed_attempt_survives_restart_and_blocks_every_refresh_path() {
        let directory = tempfile::tempdir().unwrap();
        let cache = directory.path().join("usage.json");
        let mut binding = openai_usage_binding();
        binding.collector = UsageCollectorKind::Command;
        binding.collector_argv = vec!["must-not-run".to_owned()];
        let service = UsageService::with_bindings(None, Some(cache.clone()), vec![binding.clone()]);
        assert_eq!(
            service
                .claim_due(vec![binding.clone()], RefreshPolicy::Manual)
                .await
                .len(),
            1
        );
        let absent = UsageService::with_bindings(None, Some(cache.clone()), Vec::new());
        assert!(absent.snapshot().await.providers.is_empty());
        {
            let snapshot = absent.snapshot.lock().await;
            assert!(absent.persist_snapshot(&snapshot));
        }
        let restarted = UsageService::with_bindings(None, Some(cache), vec![binding.clone()]);
        for policy in [RefreshPolicy::Manual, RefreshPolicy::Background] {
            assert!(
                restarted
                    .claim_due(vec![binding.clone()], policy)
                    .await
                    .is_empty()
            );
        }
        let snapshot = restarted.snapshot.lock().await;
        let usage = find_provider(&snapshot, &binding.account).unwrap();
        let attempted = usage.refresh.as_ref().unwrap().last_attempt_at_ms;
        for policy in [RefreshPolicy::Manual, RefreshPolicy::Background] {
            assert!(!provider_refresh_due(
                Some(usage),
                attempted + 299_999,
                policy
            ));
            assert!(provider_refresh_due(
                Some(usage),
                attempted + 300_000,
                policy
            ));
        }
    }

    #[tokio::test]
    async fn manual_refresh_returns_at_once_and_coalesces_one_collection() {
        let runs = tempfile::NamedTempFile::new().unwrap();
        let mut binding = openai_usage_binding();
        binding.account = "future".to_owned();
        binding.collector = UsageCollectorKind::Command;
        binding.collector_argv = vec![
            "sh".to_owned(),
            "-c".to_owned(),
            format!(
                "read -r _request || true; echo run >> {}; sleep 1; printf '%s' '{{\"provider\":\"future\",\"status\":\"available\",\"source\":\"cmd\",\"observed_at_ms\":7}}'",
                runs.path().display()
            ),
        ];
        let service = UsageService::with_bindings(None, None, vec![binding]);
        let mut changes = service.subscribe();

        let started = std::time::Instant::now();
        let first = service.request_refresh(Some("future")).await.unwrap();
        let second = service.request_refresh(Some("future")).await.unwrap();
        assert!(started.elapsed() < std::time::Duration::from_millis(500));
        assert_eq!(first.refreshing, vec!["future".to_owned()]);
        assert_eq!(second.refreshing, vec!["future".to_owned()]);

        while !service.snapshot().await.refreshing.is_empty() {
            tokio::time::timeout(std::time::Duration::from_secs(10), changes.changed())
                .await
                .expect("refresh completion is announced")
                .unwrap();
        }
        let done = service.snapshot().await;
        let future = find_provider(&done, "future").expect("future usage");
        assert_eq!(future.status, "available");
        assert_eq!(future.observed_at_ms, 7);
        // Two requests while it ran started exactly one collection.
        assert_eq!(
            std::fs::read_to_string(runs.path())
                .unwrap()
                .lines()
                .count(),
            1
        );
        // The manual cooldown now holds further requests to the cached value.
        let cooled = service.request_refresh(Some("future")).await.unwrap();
        assert!(cooled.refreshing.is_empty());
        assert!(service.request_refresh(Some("unknown")).await.is_err());
    }

    #[tokio::test]
    async fn collector_argv_parses_plugin_json_stdout() {
        let mut binding = openai_usage_binding();
        binding.account = "future".to_owned();
        binding.collector = UsageCollectorKind::Command;
        binding.collector_argv = vec![
            "sh".to_owned(),
            "-c".to_owned(),
            "read -r _request || true; printf '%s' '{\"provider\":\"future\",\"status\":\"available\",\"source\":\"cmd\",\"observed_at_ms\":1}'"
                .to_owned(),
        ];
        let control = crate::machine_control::MachineControl::default();
        let usage = collect_command(&binding, None, PluginCommandRoute::Bootstrap, &control).await;
        assert_eq!(usage.provider, "future");
        assert_eq!(usage.status, "available");
        assert_eq!(usage.source, "cmd");
        assert_eq!(usage.observed_at_ms, 1);
    }

    #[tokio::test]
    async fn signed_collector_can_decorate_filtered_activity() {
        let mut binding = openai_usage_binding();
        binding.account = "future".to_owned();
        binding.activity = true;
        binding.collector_argv = vec![
            "sh".to_owned(),
            "-c".to_owned(),
            "read -r _request || true; printf '%s' '{\"activity\":{\"requests\":3,\"price\":\"signed\"}}'"
                .to_owned(),
        ];
        let service = UsageService::with_bindings(None, None, vec![binding]);
        let activity = service
            .decorate_activity("future", json!({ "requests": 3 }))
            .await;
        assert_eq!(activity["requests"], 3);
        assert_eq!(activity["price"], "signed");
    }

    #[tokio::test]
    async fn reset_argv_parses_plugin_success() {
        let mut binding = openai_usage_binding();
        binding.reset_argv = vec![
            "sh".to_owned(),
            "-c".to_owned(),
            "read -r _request || true; printf '%s' '{\"outcome\":\"consumed\",\"credit_id\":\"credit-1\"}'"
                .to_owned(),
        ];
        let control = crate::machine_control::MachineControl::default();
        let result = consume_plugin_reset(
            &binding,
            "attempt-1",
            Some("credit-1"),
            PluginCommandRoute::Bootstrap,
            &control,
        )
        .await
        .expect("plugin reset result");
        assert_eq!(result.outcome, "consumed");
        assert_eq!(result.credit_id.as_deref(), Some("credit-1"));
    }

    #[tokio::test]
    async fn reset_argv_preserves_plugin_failure_ambiguity() {
        let mut binding = openai_usage_binding();
        binding.reset_argv = vec![
            "sh".to_owned(),
            "-c".to_owned(),
            "read -r _request || true; printf '%s' '{\"error\":{\"message\":\"provider outcome is unknown\",\"call_may_have_reached_provider\":true,\"credit_id\":\"credit-2\"}}'"
                .to_owned(),
        ];
        let control = crate::machine_control::MachineControl::default();
        let error = consume_plugin_reset(
            &binding,
            "attempt-2",
            Some("credit-2"),
            PluginCommandRoute::Bootstrap,
            &control,
        )
        .await
        .expect_err("plugin reset failure");
        assert!(error.call_may_have_reached_provider);
        assert_eq!(error.credit_id.as_deref(), Some("credit-2"));
        assert_eq!(error.to_string(), "provider outcome is unknown");
    }

    pub(super) fn openai_usage_binding() -> PluginUsageSpec {
        PluginUsageSpec {
            account: "openai".to_owned(),
            collector: UsageCollectorKind::Command,
            reset: Some("codex".to_owned()),
            product: Some("OpenAI".to_owned()),
            parser: crate::plugin_host::UsageLimitParserKind::new("generic-buckets"),
            error: crate::plugin_host::UsageErrorKind::new("openai-auth"),
            error_auth: Some(
                "OpenAI usage authorization expired. Sign in to Codex again.".to_owned(),
            ),
            error_config: None,
            error_fetch: None,
            order: Some(0),
            top_bar_windows: vec![300, 10_080],
            widget: crate::plugin_host::UsageWidgetKind::new("openai-weekly"),
            widget_shape: crate::plugin_host::UsageWidgetShape::Percent,
            widget_window: Some(10_080),
            reset_claim: crate::plugin_host::UsageResetClaim::AfterSuccess,
            session_overlay: crate::plugin_host::UsageSessionOverlay::new("none"),
            session_rate_limits: None,
            empty: None,
            available_status: None,
            omit_empty_limits: false,
            limit_id_prefix: None,
            limit_labels: Vec::new(),
            widget_balance_label: None,
            widget_spend_label: None,
            activity_agents: Vec::new(),
            activity_models: Vec::new(),
            cache_protection: None,
            collector_sidecars: Vec::new(),
            collector_argv: Vec::new(),
            named_native_command: None,
            named_native_args: Vec::new(),
            reset_argv: Vec::new(),
            activity: false,
        }
    }

    fn successful_usage(provider: &'static str, observed_at_ms: i64) -> ProviderUsage {
        ProviderUsage {
            provider,
            status: "available",
            source: "test collector",
            observed_at_ms,
            account: Some(json!({ "plan": "test" })),
            rate_limits: Some(json!({ "remaining": 80 })),
            activity: None,
            error: None,
            refresh: None,
        }
    }

    fn failed_usage(provider: &'static str, detail: &str) -> ProviderUsage {
        ProviderUsage {
            provider,
            status: "unavailable",
            source: "test collector",
            observed_at_ms: 200,
            account: None,
            rate_limits: None,
            activity: None,
            error: Some(detail.to_owned()),
            refresh: None,
        }
    }

    #[test]
    fn unavailable_snapshot_is_explicit() {
        let providers = unavailable_providers();
        let accounts = crate::plugin_runtime_args::usage_accounts();
        assert_eq!(providers.len(), accounts.len());
        assert_eq!(
            providers
                .iter()
                .map(|provider| provider.provider)
                .collect::<Vec<_>>(),
            accounts
        );
        assert!(
            providers
                .iter()
                .all(|p| p.status == "unavailable" && p.error.is_some())
        );
    }

    #[tokio::test]
    async fn empty_bindings_do_not_invent_account_cards() {
        let service = UsageService::with_bindings(None, None, Vec::new());
        let snapshot = service.snapshot().await;
        assert!(snapshot.providers.is_empty());
    }

    #[test]
    fn usage_failures_separate_transient_and_authentication_errors() {
        assert_eq!(
            classify_usage_failure(
                "account/rateLimits/read: 503 Service Unavailable; Unable to check usage"
            ),
            UsageFailureKind::Transient
        );
        assert_eq!(
            classify_usage_failure(
                "Plugin installation or authentication changed during host observation"
            ),
            UsageFailureKind::Transient,
            "a collector's own credential refresh must keep the cached value"
        );
        assert_eq!(
            classify_usage_failure(
                "active Plugin or authentication generation changed before host invocation"
            ),
            UsageFailureKind::Transient
        );
        assert_eq!(
            classify_usage_failure("Plugin requires install attempt reconciliation"),
            UsageFailureKind::Transient,
            "an interrupted installation must not hide the account's usage"
        );
        assert_eq!(
            classify_usage_failure("account/read: 401 Unauthorized"),
            UsageFailureKind::Authentication
        );
        assert_eq!(
            classify_usage_failure("managed Grok Build CLI is not configured"),
            UsageFailureKind::Configuration
        );
        assert_eq!(
            classify_usage_failure(r#"request failed with {"status":502}"#),
            UsageFailureKind::Transient
        );
        assert_eq!(
            classify_usage_failure(
                "DeepSeek balance adapter rejected request: HTTP status server error (502 Bad Gateway)"
            ),
            UsageFailureKind::Transient
        );
        assert_eq!(
            classify_usage_failure("request id 503123 has an unknown error"),
            UsageFailureKind::Other
        );
    }

    #[test]
    fn transient_failure_retains_last_good_provider_value() {
        let mut snapshot = UsageSnapshot {
            refreshed_at_ms: 100,
            next_refresh_at_ms: 400,
            refresh_interval_ms: 300,
            providers: vec![successful_usage("openai", 100)],
            reset_schedules: BTreeMap::new(),
            refreshing: Vec::new(),
        };

        reconcile_provider_attempt(
            &mut snapshot,
            failed_usage("openai", "503 Service Unavailable"),
            200,
            &[openai_usage_binding()],
        );

        let usage = find_provider(&snapshot, "openai").expect("OpenAI usage");
        assert_eq!(usage.status, "available");
        assert_eq!(usage.observed_at_ms, 100);
        assert_eq!(usage.rate_limits, Some(json!({ "remaining": 80 })));
        assert_eq!(
            usage.error.as_deref(),
            Some("OpenAI usage is temporarily unavailable. Showing the last update.")
        );
        let refresh = usage.refresh.as_ref().expect("refresh metadata");
        assert!(refresh.stale);
        assert_eq!(
            refresh.manual_refresh_after_ms,
            200 + duration_ms(MANUAL_REFRESH_COOLDOWN)
        );
        assert_eq!(
            refresh.next_auto_refresh_at_ms,
            200 + duration_ms(TRANSIENT_RETRY_INTERVAL)
        );
    }

    #[test]
    fn authentication_failure_never_reuses_cached_limits() {
        let mut snapshot = UsageSnapshot {
            refreshed_at_ms: 100,
            next_refresh_at_ms: 400,
            refresh_interval_ms: 300,
            providers: vec![successful_usage("openai", 100)],
            reset_schedules: BTreeMap::new(),
            refreshing: Vec::new(),
        };

        reconcile_provider_attempt(
            &mut snapshot,
            failed_usage("openai", "account/read: 401 Unauthorized"),
            200,
            &[openai_usage_binding()],
        );

        let usage = find_provider(&snapshot, "openai").expect("OpenAI usage");
        assert_eq!(usage.status, "unavailable");
        assert!(usage.rate_limits.is_none());
        assert_eq!(
            usage.error.as_deref(),
            Some("OpenAI usage authorization expired. Sign in to Codex again.")
        );
        assert!(!usage.refresh.as_ref().expect("refresh metadata").stale);
    }

    #[test]
    fn intern_usage_str_does_not_hardcode_account_ids() {
        assert!(std::ptr::eq(
            intern_usage_str("available".to_owned()),
            intern_usage_str("available".to_owned())
        ));
        assert!(std::ptr::eq(
            intern_usage_str("openai".to_owned()),
            intern_usage_str("openai".to_owned())
        ));
        assert!(std::ptr::eq(
            intern_usage_str("custom-ds".to_owned()),
            intern_usage_str("custom-ds".to_owned())
        ));
    }

    #[test]
    fn collected_usage_is_rekeyed_to_the_plugin_account() {
        let usage =
            bind_collected_usage(successful_usage("xai", 1), &xai_like_binding("custom-xai"));
        assert_eq!(usage.provider, "custom-xai");
        let usage = bind_collected_usage(
            successful_usage("deepseek", 1),
            &PluginUsageSpec {
                account: "custom-ds".to_owned(),
                collector: UsageCollectorKind::Named("future-command".to_owned()),
                reset: None,
                product: Some("DeepSeek".to_owned()),
                parser: crate::plugin_host::UsageLimitParserKind::new("generic-buckets"),
                error: UsageErrorKind::new("raw"),
                error_auth: None,
                error_config: None,
                error_fetch: None,
                order: None,
                top_bar_windows: Vec::new(),
                widget: crate::plugin_host::UsageWidgetKind::new("deepseek-balance"),
                widget_shape: crate::plugin_host::UsageWidgetShape::Balance,
                widget_window: None,
                reset_claim: crate::plugin_host::UsageResetClaim::AfterSuccess,
                session_overlay: crate::plugin_host::UsageSessionOverlay::new("none"),
                session_rate_limits: None,
                empty: None,
                available_status: Some("API".to_owned()),
                omit_empty_limits: true,
                limit_id_prefix: None,
                limit_labels: Vec::new(),
                widget_balance_label: None,
                widget_spend_label: None,
                activity_agents: Vec::new(),
                activity_models: Vec::new(),
                cache_protection: None,
                collector_sidecars: Vec::new(),
                collector_argv: Vec::new(),
                named_native_command: None,
                named_native_args: Vec::new(),
                reset_argv: Vec::new(),
                activity: false,
            },
        );
        assert_eq!(usage.provider, "custom-ds");
    }

    fn xai_like_binding(account: &str) -> PluginUsageSpec {
        PluginUsageSpec {
            account: account.to_owned(),
            collector: UsageCollectorKind::Command,
            reset: Some("xai".to_owned()),
            product: Some("Grok Build".to_owned()),
            parser: crate::plugin_host::UsageLimitParserKind::new("xai-credits"),
            error: UsageErrorKind::new("xai-billing"),
            error_auth: Some(
                "Sign in to Grok Build in Machines, then refresh xAI usage.".to_owned(),
            ),
            error_config: Some("Grok Build usage is not configured on this Machine.".to_owned()),
            error_fetch: Some("Grok Build could not fetch xAI usage.".to_owned()),
            order: None,
            top_bar_windows: Vec::new(),
            widget: crate::plugin_host::UsageWidgetKind::new("xai-included"),
            widget_shape: crate::plugin_host::UsageWidgetShape::Percent,
            widget_window: None,
            reset_claim: crate::plugin_host::UsageResetClaim::BeforeAttempt,
            session_overlay: crate::plugin_host::UsageSessionOverlay::new("none"),
            session_rate_limits: None,
            empty: None,
            available_status: None,
            omit_empty_limits: false,
            limit_id_prefix: None,
            limit_labels: Vec::new(),
            widget_balance_label: None,
            widget_spend_label: None,
            activity_agents: Vec::new(),
            activity_models: Vec::new(),
            cache_protection: None,
            collector_sidecars: Vec::new(),
            collector_argv: Vec::new(),
            named_native_command: None,
            named_native_args: Vec::new(),
            reset_argv: Vec::new(),
            activity: false,
        }
    }

    #[test]
    fn public_usage_errors_follow_plugin_error_kind() {
        let custom = xai_like_binding("custom-xai");
        assert_eq!(
            public_usage_error(
                std::slice::from_ref(&custom),
                "custom-xai",
                UsageFailureKind::Authentication,
                false,
            ),
            "Sign in to Grok Build in Machines, then refresh xAI usage."
        );
        assert_eq!(
            public_usage_error(
                &[custom],
                "custom-xai",
                UsageFailureKind::Configuration,
                false,
            ),
            "Grok Build usage is not configured on this Machine."
        );
        assert_eq!(
            public_usage_error(
                &[openai_usage_binding()],
                "openai",
                UsageFailureKind::Authentication,
                false,
            ),
            "OpenAI usage authorization expired. Sign in to Codex again."
        );
        let generic = PluginUsageSpec {
            account: "future".to_owned(),
            collector: UsageCollectorKind::Session,
            reset: None,
            product: Some("Future".to_owned()),
            parser: crate::plugin_host::UsageLimitParserKind::new("generic-buckets"),
            error: UsageErrorKind::new("raw"),
            error_auth: None,
            error_config: None,
            error_fetch: None,
            order: None,
            top_bar_windows: Vec::new(),
            widget: crate::plugin_host::UsageWidgetKind::new("none"),
            widget_shape: crate::plugin_host::UsageWidgetShape::None,
            widget_window: None,
            reset_claim: crate::plugin_host::UsageResetClaim::AfterSuccess,
            session_overlay: crate::plugin_host::UsageSessionOverlay::new("none"),
            session_rate_limits: None,
            empty: None,
            available_status: None,
            omit_empty_limits: false,
            limit_id_prefix: None,
            limit_labels: Vec::new(),
            widget_balance_label: None,
            widget_spend_label: None,
            activity_agents: Vec::new(),
            activity_models: Vec::new(),
            cache_protection: None,
            collector_sidecars: Vec::new(),
            collector_argv: Vec::new(),
            named_native_command: None,
            named_native_args: Vec::new(),
            reset_argv: Vec::new(),
            activity: false,
        };
        assert_eq!(
            public_usage_error(
                &[generic],
                "future",
                UsageFailureKind::Authentication,
                false,
            ),
            "Future usage authorization expired. Sign in again."
        );
    }

    #[test]
    fn provider_refresh_metadata_enforces_shared_manual_and_background_limits() {
        let mut usage = successful_usage("openai", 100);
        usage.refresh = Some(refresh_state(1_000, AUTO_REFRESH_INTERVAL, false));

        assert!(!provider_refresh_due(
            Some(&usage),
            1_000 + duration_ms(MANUAL_REFRESH_COOLDOWN) - 1,
            RefreshPolicy::Manual,
        ));
        assert!(provider_refresh_due(
            Some(&usage),
            1_000 + duration_ms(MANUAL_REFRESH_COOLDOWN),
            RefreshPolicy::Manual,
        ));
        assert!(!provider_refresh_due(
            Some(&usage),
            1_000 + duration_ms(AUTO_REFRESH_INTERVAL) - 1,
            RefreshPolicy::Background,
        ));
        usage.refresh = Some(ProviderRefreshState {
            last_attempt_at_ms: 1_000,
            manual_refresh_after_ms: 31_000,
            next_auto_refresh_at_ms: 61_000,
            stale: true,
            failures: 0,
        });
        for policy in [RefreshPolicy::Manual, RefreshPolicy::Background] {
            assert!(!provider_refresh_due(Some(&usage), 300_999, policy));
            assert!(provider_refresh_due(Some(&usage), 301_000, policy));
        }
        // A pending quick retry is due at its own deadline, before the
        // ordinary interval; once retries are exhausted the interval returns.
        for (failures, due_at_61s) in [(1, true), (2, true), (3, false)] {
            usage.refresh = Some(ProviderRefreshState {
                last_attempt_at_ms: 1_000,
                manual_refresh_after_ms: 61_000,
                next_auto_refresh_at_ms: 61_000,
                stale: true,
                failures,
            });
            assert_eq!(
                provider_refresh_due(Some(&usage), 61_000, RefreshPolicy::Background),
                due_at_61s,
                "{failures} failures"
            );
            assert!(!provider_refresh_due(
                Some(&usage),
                60_999,
                RefreshPolicy::Background
            ));
        }
    }

    #[test]
    fn quick_retries_skip_throttling_and_failures_that_never_left_the_machine() {
        assert!(never_dispatched(
            "active Plugin or authentication generation changed before host invocation"
        ));
        assert!(never_dispatched(
            "Configured usage Machine ovh is temporarily unavailable or has no matching active Plugin generation"
        ));
        assert!(!never_dispatched("Machine Plugin host request timed out"));
        assert!(provider_throttled(
            "GET /usage failed: status 429 Too Many Requests"
        ));
        assert!(!provider_throttled(
            "failed to fetch codex rate limits: Machine Plugin host request timed out"
        ));
    }

    #[test]
    fn usage_snapshot_cache_round_trips_without_a_collector() {
        let path = std::env::temp_dir().join(format!(
            "cowboy-usage-cache-{}-{}.json",
            std::process::id(),
            now_ms()
        ));
        let snapshot = UsageSnapshot {
            refreshed_at_ms: 42,
            next_refresh_at_ms: 99,
            refresh_interval_ms: 1_000,
            providers: unavailable_providers(),
            reset_schedules: BTreeMap::new(),
            refreshing: Vec::new(),
        };
        let mut snapshot = snapshot;
        snapshot.providers[0].refresh = Some(refresh_state(42, AUTO_REFRESH_INTERVAL, false));
        save_cached_snapshot(&path, &snapshot);
        let loaded = load_cached_snapshot(&path).expect("cached snapshot");
        assert_eq!(loaded.refreshed_at_ms, 42);
        assert_eq!(loaded.providers.len(), snapshot.providers.len());
        assert_eq!(loaded.providers[0].refresh, snapshot.providers[0].refresh);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn legacy_usage_cache_without_provider_refresh_metadata_still_loads() {
        let path = std::env::temp_dir().join(format!(
            "cowboy-legacy-usage-cache-{}-{}.json",
            std::process::id(),
            now_ms()
        ));
        std::fs::write(
            &path,
            br#"{"refreshed_at_ms":42,"next_refresh_at_ms":99,"refresh_interval_ms":1000,"providers":[{"provider":"openai","status":"available","source":"test","observed_at_ms":41}]}"#,
        )
        .expect("write legacy cache");
        let loaded = load_cached_snapshot(&path).expect("legacy cached snapshot");
        assert!(loaded.providers[0].refresh.is_none());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn legacy_fail_closed_cache_does_not_disable_admission_recovery() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), serde_json::to_vec(&json!({
            "refreshed_at_ms":0, "next_refresh_at_ms":i64::MAX, "refresh_interval_ms":300_000,
            "providers":[{"provider":"openai","status":"unavailable","source":"fixture","observed_at_ms":0,
                "refresh":{"last_attempt_at_ms":0, "manual_refresh_after_ms":i64::MAX,
                    "next_auto_refresh_at_ms":i64::MAX,"stale":true}}]
        })).unwrap()).unwrap();
        let snapshot = load_cached_snapshot(file.path()).unwrap();
        assert_eq!(snapshot.next_refresh_at_ms, 0);
        for policy in [RefreshPolicy::Manual, RefreshPolicy::Background] {
            assert!(provider_refresh_due(
                Some(&snapshot.providers[0]),
                now_ms(),
                policy
            ));
        }
    }

    #[tokio::test]
    async fn reset_schedules_are_isolated_by_provider() {
        let service = UsageService::new(None, None);
        service
            .set_reset_schedule("codex", Some(ResetSchedule { fire_at_ms: 100 }))
            .await;
        service
            .set_reset_schedule("xai", Some(ResetSchedule { fire_at_ms: 200 }))
            .await;
        let snapshot = service.snapshot().await;
        assert_eq!(
            snapshot
                .reset_schedules
                .get("codex")
                .map(|value| value.fire_at_ms),
            Some(100)
        );
        assert_eq!(
            snapshot
                .reset_schedules
                .get("xai")
                .map(|value| value.fire_at_ms),
            Some(200)
        );

        service.set_reset_schedule("xai", None).await;
        let snapshot = service.snapshot().await;
        assert_eq!(
            snapshot
                .reset_schedules
                .get("codex")
                .map(|value| value.fire_at_ms),
            Some(100)
        );
        assert!(!snapshot.reset_schedules.contains_key("xai"));
    }

    #[test]
    fn cached_reset_schedules_remain_plugin_keyed() {
        let mut reset_schedules = BTreeMap::new();
        reset_schedules.insert("future".to_owned(), ResetSchedule { fire_at_ms: 100 });
        let cached = CachedUsageSnapshot {
            refreshed_at_ms: 1,
            next_refresh_at_ms: 2,
            refresh_interval_ms: 3,
            providers: Vec::new(),
            reset_schedules,
        };
        assert_eq!(
            cached
                .reset_schedules
                .get("future")
                .map(|value| value.fire_at_ms),
            Some(100)
        );
    }

    #[tokio::test]
    async fn phase4b_named_native_usage_collector_is_excluded_from_service_routing() {
        let binding: PluginUsageSpec = serde_json::from_value(serde_json::json!({
            "account": "antigravity",
            "collector": "named-native",
            "named_native_command": "agy-proxy",
            "named_native_args": ["--cowboy-usage"],
            "product": "Antigravity"
        }))
        .unwrap();
        let service = UsageService::with_bindings(None, None, vec![binding]);
        assert!(service.service_bindings().is_empty());
        assert_eq!(service.plugin_bindings().len(), 1);
        let snap = service.snapshot().await;
        assert!(snap.providers.is_empty());
        assert!(service.refresh_provider("antigravity").await.is_err());
    }
}
