//! One read-only projection for HTTP and the product Agent API. The same
//! authenticated scope is used for the cache and for every fresh journal read.

#[cfg(target_os = "linux")]
mod view;
#[cfg(target_os = "linux")]
pub use view::view_release;

use super::*;
use cowboy::analytical_query::{OperationKind, ResolvedUpgradeQuery, UPGRADE_QUERY_FIELDS};
use cowboy::upgrade_overview::{
    Admission, FleetPlan, LifecycleObservation, LifecycleObservations, OverviewQuery,
    OverviewSnapshot, PrincipalScope, UnresolvedOperations,
};

use crate::machine_convergence::plugin_plan::ConvergeStep;
use crate::machine_protocol::{
    MachineSummary,
    plugin_install::{InstallTargetObservation, InstallTargetQuery},
};
use crate::plugin_catalog::{PluginCatalog, PluginCatalogEntry};
use cowboy_plugin_sdk::PluginKind;
use cowboy_provider_sdk::PlatformTarget;
use std::{collections::VecDeque, time::Duration};
use tokio::time::Instant;

const TTL: Duration = Duration::from_secs(5);
const REFRESH_INTERVAL: Duration = Duration::from_secs(3);
const CACHE_ENTRIES: usize = 16;
const UNRESOLVED_LIMIT: usize = 50;

fn principal_scope(
    state: &AppState,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    headers: &HeaderMap,
) -> Result<PrincipalScope, StatusCode> {
    // The internal MCP route adapter supplies the live product identity.
    // HTTP middleware leaves this absent only for the separate admin branch.
    if let Some(Extension(auth)) = authenticated {
        if !auth.principal.can_reorder() {
            return Err(StatusCode::FORBIDDEN);
        }
        return Ok(PrincipalScope::Product {
            user_id: auth.principal.user_id,
            restrict_sessions: state.product_auth_enabled,
        });
    }
    require_admin_role(&state.hub, headers, crate::admin::AdminRole::Operator)?;
    Ok(PrincipalScope::Admin)
}

fn lifecycle_observations(fences: &PluginLifecycleFences) -> LifecycleObservations {
    fences
        .read()
        .iter()
        .filter_map(|(key, fence)| {
            let observation = match fence {
                PluginFenceState::Installing => LifecycleObservation::Installing,
                PluginFenceState::Uninstalling => LifecycleObservation::Uninstalling,
                PluginFenceState::NeedsReconcile => LifecycleObservation::NeedsReconcile,
                // A successfully removed slot may be admitted for a new install;
                // this is not an active or uncertain lifecycle operation.
                PluginFenceState::Uninstalled => return None,
            };
            Some((key.clone(), observation))
        })
        .collect()
}

/// The same signed generic and Agent Provider capability checks as install
/// admission. The Catalog already validated and derived the outer requirements.
fn sdk_compatible(
    machine: &MachineSummary,
    entry: &PluginCatalogEntry,
    catalog: &PluginCatalog,
) -> bool {
    let target = serde_json::from_value::<PlatformTarget>(serde_json::json!({
        "os": machine.platform, "architecture": machine.architecture
    }));
    let (Some(contracts), Some(requirements), Ok(target)) = (
        machine.plugin_contracts.as_ref(),
        entry.compatibility_requirements.as_ref(),
        target,
    ) else {
        return false;
    };
    if contracts
        .compatibility_problem(
            requirements,
            &entry.plugin_id,
            &entry.plugin_version,
            &entry.supported_platforms,
            &target,
        )
        .is_some()
    {
        return false;
    }
    if !entry.plugin_kind.machine_installable() {
        return false; // Service-only Plugin; no Machine install is admitted.
    }
    if entry.plugin_kind != PluginKind::AgentProvider {
        return true;
    }
    let Some(contracts) = machine.provider_contracts.as_ref() else {
        return false;
    };
    let Ok(desired) = catalog.resolve(
        &entry.plugin_id,
        Some(&entry.plugin_version),
        entry.artifact_digest.as_deref(),
    ) else {
        return false;
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(&desired.package_base64)
    else {
        return false;
    };
    let Ok(package) = desired.release.validate_bytes(&bytes) else {
        return false;
    };
    let (Some(provider), Ok(binding)) = (
        package.agent_provider(),
        desired.release.agent_provider_binding(&package),
    ) else {
        return false;
    };
    contracts
        .compatibility_problem(provider, &binding, &target)
        .is_none()
}

async fn admission(
    machine: &MachineSummary,
    step: &ConvergeStep,
    control: &MachineControl,
    service: &str,
    deadline: Instant,
    entry: Option<&PluginCatalogEntry>,
    catalog: &PluginCatalog,
) -> Admission {
    // Inventory absence is not an observed Vacant installation target. Ask
    // the existing read-only Machine gate for exactly this slot; never send
    // a mutation or retain a target as future execution authority.
    if Instant::now() >= deadline {
        return Admission::NoTarget;
    }
    let Ok(connection) = control.operation_connection(&machine.id) else {
        return Admission::NoTarget;
    };
    let query = InstallTargetQuery {
        schema: 1,
        service_id: service.to_owned(),
        machine_id: machine.id.clone(),
        plugin_id: step.plugin.clone(),
    };
    let observed = tokio::time::timeout_at(
        deadline,
        control.plugin_installation_target(&connection, &query),
    )
    .await;
    if !matches!(
        observed,
        Ok(Ok(InstallTargetObservation::Observed {
            admission_enabled: true,
            ..
        }))
    ) || !control.is_current(&connection)
    {
        return Admission::NoTarget;
    }
    if !entry.is_some_and(|entry| sdk_compatible(machine, entry, catalog)) {
        return Admission::Incompatible;
    }
    Admission::Ready
}

/// Only planned installs/upgrades need a read-only probe. Share one
/// deadline and bound concurrency even if every Machine is degraded.
async fn observe_admissions(
    fleet: &FleetPlan,
    state: &AppState,
) -> BTreeMap<(String, String), Admission> {
    let deadline = Instant::now() + Duration::from_secs(2);
    // Do not queue read probes behind a known lifecycle operation on the
    // Machine. The live fence projection below takes precedence anyway.
    let fences = lifecycle_observations(&state.plugin_lifecycle_fences);
    let mut pending = futures::stream::FuturesUnordered::new();
    let mut admissions = BTreeMap::new();
    for (machine, step, entry) in fleet.candidates() {
        let key = (machine.id.clone(), step.plugin.clone());
        if fences.contains_key(&key) {
            continue;
        }
        pending.push(async move {
            let observed = admission(
                machine,
                step,
                &state.machine_control,
                &state.service_id,
                deadline,
                entry,
                &state.plugin_catalog,
            )
            .await;
            (key, observed)
        });
        if pending.len() == 32
            && let Some((key, observed)) = pending.next().await
        {
            admissions.insert(key, observed);
        }
    }
    while let Some((key, observed)) = pending.next().await {
        admissions.insert(key, observed);
    }
    admissions
}

async fn observe(
    state: Arc<AppState>,
    scope: PrincipalScope,
    collect_view: bool,
) -> anyhow::Result<OverviewSnapshot> {
    let machines = state.machine_snapshots.load().await?;
    let desired = state.desired_machine_plugins.current();
    let components = state.desired_machine_components.current();
    let fleet = FleetPlan::new(
        machines,
        state.plugin_catalog.inventory().entries,
        &desired.value,
    );
    let admissions = observe_admissions(&fleet, &state).await;
    let mut snapshot = fleet.complete(
        &state.plugin_catalog,
        &desired,
        &components,
        state.convergence_freeze.current(),
        &admissions,
        collect_view,
    );
    snapshot.attach_trailing(&state.hub, &scope);
    Ok(snapshot)
}

async fn read_unresolved(
    store: &Store,
    service: &str,
    scope: &PrincipalScope,
) -> anyhow::Result<UnresolvedOperations> {
    let (installs, uninstalls) = tokio::try_join!(
        store.unresolved_plugin_install_operations(service, UNRESOLVED_LIMIT),
        store.unresolved_plugin_uninstall_operations(service, UNRESOLVED_LIMIT),
    )?;
    let (install_count, uninstall_count) = tokio::try_join!(
        async {
            if installs.len() == UNRESOLVED_LIMIT {
                store.unresolved_plugin_install_count(service).await
            } else {
                Ok(installs.len())
            }
        },
        async {
            if uninstalls.len() == UNRESOLVED_LIMIT {
                store.unresolved_plugin_uninstall_count(service).await
            } else {
                Ok(uninstalls.len())
            }
        },
    )?;
    let total = install_count.max(installs.len()) + uninstall_count.max(uninstalls.len());
    Ok(UnresolvedOperations::new(
        installs, uninstalls, scope, total,
    ))
}

async fn attach_history(
    snapshot: &mut OverviewSnapshot,
    store: &Store,
    service: &str,
    scope: &PrincipalScope,
    query: &ResolvedUpgradeQuery,
) -> anyhow::Result<()> {
    let Some(operations) = &query.operations else {
        return Ok(());
    };
    let page = crate::store::PluginOperationPage {
        machines: query.filters.machines.clone(),
        plugins: query.filters.plugins.clone(),
        from_ms: operations.from_ms,
        to_ms: operations.to_ms,
        after: operations
            .after
            .as_ref()
            .map(|cursor| (cursor.created_at_ms, cursor.operation_id.clone())),
        // Install sorts after uninstall only for identical creation keys.
        include_equal: operations
            .after
            .as_ref()
            .is_some_and(|cursor| cursor.kind == OperationKind::Uninstall),
        limit: operations.limit + 1,
    };
    let installs = store.page_plugin_install_operations(service, &page);
    let uninstall_page = crate::store::PluginOperationPage {
        include_equal: false,
        ..page.clone()
    };
    let (installs, uninstalls) = tokio::try_join!(
        installs,
        store.page_plugin_uninstall_operations(service, &uninstall_page)
    )?;
    snapshot.attach_history(installs, uninstalls, scope, operations.limit);
    Ok(())
}

async fn overview(
    state: Arc<AppState>,
    #[cfg(target_os = "linux")] principal: Option<crate::product_auth::ProductPrincipal>,
    scope: PrincipalScope,
    query: ResolvedUpgradeQuery,
) -> Result<serde_json::Value, &'static str> {
    let store = state.store.as_ref().ok_or("upgrade journals unavailable")?;
    // This is intentionally independent of include_operations and the
    // cache. A newly unresolved operation or fence must not disappear behind
    // today's timeline limit or a previous reader's fleet snapshot.
    let unresolved = read_unresolved(store, &state.service_id, &scope)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "reading unresolved upgrade operations failed");
            "upgrade journals unavailable"
        })?;
    #[cfg(target_os = "linux")]
    let host = if principal.is_some() {
        view::active().await
    } else {
        Ok(None)
    };
    #[cfg(target_os = "linux")]
    let collect_view = matches!(host, Ok(Some(_)));
    #[cfg(not(target_os = "linux"))]
    let collect_view = false;
    let snapshot = state
        .upgrade_overview_cache
        .get(
            scope.clone(),
            query.refresh,
            collect_view,
            observe(Arc::clone(&state), scope.clone(), collect_view),
        )
        .await?;
    // Timeline pages are fresh reads, selected at SQL before the limit;
    // arbitrary cursors/filters must not alias a cached fleet snapshot.
    let mut snapshot = (*snapshot).clone();
    attach_history(&mut snapshot, store, &state.service_id, &scope, &query)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "reading upgrade operation history failed");
            "upgrade journals unavailable"
        })?;
    let fences = lifecycle_observations(&state.plugin_lifecycle_fences);
    #[cfg(target_os = "linux")]
    if host.is_err() {
        return snapshot
            .project(&query, unresolved, &fences)
            .map(view::fallback)
            .map_err(|error| {
                tracing::warn!(%error,"projecting upgrade overview failed");
                "upgrade overview evidence unavailable"
            });
    }
    #[cfg(target_os = "linux")]
    if let (Some(principal), Ok(Some(host))) = (principal, host) {
        let fact = snapshot.view_input(&query, &unresolved, &fences);
        return view::project(host, principal, fact, || {
            snapshot.project(&query, unresolved, &fences)
        })
        .await;
    }
    snapshot
        .project(&query, unresolved, &fences)
        .map_err(|error| {
            tracing::warn!(%error, "projecting upgrade overview failed");
            "upgrade overview evidence unavailable"
        })
}

#[cfg(target_os = "linux")]
fn rust_rules(mut value: serde_json::Value) -> serde_json::Value {
    value["rules"] = serde_json::json!({"source":"rust"});
    value
}

pub async fn api_upgrade_overview(
    State(state): State<Arc<AppState>>,
    authenticated: Option<Extension<AuthenticatedProductRequest>>,
    headers: HeaderMap,
    query: Result<Query<OverviewQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    #[cfg(target_os = "linux")]
    let principal = authenticated
        .as_ref()
        .filter(|Extension(auth)| auth.caller.is_person())
        .map(|Extension(auth)| auth.principal.clone());
    let scope = match principal_scope(&state, authenticated, &headers) {
        Ok(scope) => scope,
        Err(status) => return ([(header::CACHE_CONTROL, "no-store")], status).into_response(),
    };
    let Query(query) = match query {
        Ok(query) => query,
        Err(_) => return super::observability_api::analytical_bad_request(UPGRADE_QUERY_FIELDS),
    };
    let query = match query.resolve(cowboy::logs::now_ms(), &(&state.service_id, &scope)) {
        Ok(query) => query,
        Err(message) => return super::observability_api::analytical_bad_request(message),
    };
    let response = match overview(
        state,
        #[cfg(target_os = "linux")]
        principal,
        scope,
        query,
    )
    .await
    {
        Ok(value) => Json(value).into_response(),
        Err("upgrade view busy") => (
            StatusCode::TOO_MANY_REQUESTS,
            [("retry-after", "2"), ("x-matrix-view", "busy")],
            Json(serde_json::json!({"error":"upgrade view busy, retry after 2s"})),
        )
            .into_response(),
        Err("upgrade overview refresh rate limited" | "upgrade overview readers busy") => (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "2")],
            Json(serde_json::json!({"error":"upgrade overview readers busy; retry after 2s"})),
        )
            .into_response(),
        Err(error) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({"error":error})),
        )
            .into_response(),
    };
    ([(header::CACHE_CONTROL, "no-store")], response).into_response()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CacheKey {
    scope: PrincipalScope,
    collect_view: bool,
}

type FlightResult = std::result::Result<Arc<OverviewSnapshot>, &'static str>;
type Flight = watch::Receiver<Option<FlightResult>>;

struct CacheEntry {
    key: CacheKey,
    started: Option<Instant>,
    cached: Option<(Instant, Arc<OverviewSnapshot>)>,
    flight: Option<Flight>,
}

#[derive(Default)]
pub struct UpgradeOverviewCache {
    entries: parking_lot::Mutex<VecDeque<CacheEntry>>,
}

impl UpgradeOverviewCache {
    /// Share the unfiltered observation, not the compact projection. A
    /// cancelled HTTP/MCP waiter does not cancel or restart the shared flight.
    async fn get(
        self: &Arc<Self>,
        scope: PrincipalScope,
        refresh: bool,
        collect_view: bool,
        compute: impl std::future::Future<Output = anyhow::Result<OverviewSnapshot>> + Send + 'static,
    ) -> FlightResult {
        let key = CacheKey {
            scope,
            collect_view,
        };
        let mut receiver = {
            let mut entries = self.entries.lock();
            let mut entry = if let Some(index) = entries.iter().position(|entry| entry.key == key) {
                entries.remove(index).expect("present")
            } else {
                if entries.len() == CACHE_ENTRIES {
                    let Some(index) = entries.iter().position(|entry| entry.flight.is_none())
                    else {
                        return Err("upgrade overview readers busy");
                    };
                    entries.remove(index);
                }
                CacheEntry {
                    key: key.clone(),
                    started: None,
                    cached: None,
                    flight: None,
                }
            };
            let limited = refresh
                && entry
                    .started
                    .is_some_and(|at| at.elapsed() < REFRESH_INTERVAL);
            if let Some(flight) = &entry.flight {
                let receiver = flight.clone();
                entries.push_back(entry);
                receiver
            } else if let Some((at, value)) = &entry.cached
                && at.elapsed() < TTL
                && (!refresh || limited)
            {
                let result = Arc::clone(value);
                entries.push_back(entry);
                return Ok(result);
            } else if limited {
                entries.push_back(entry);
                return Err("upgrade overview refresh rate limited");
            } else {
                let (sender, receiver) = watch::channel(None);
                entry.started = Some(Instant::now());
                entry.flight = Some(receiver.clone());
                entry.cached = None;
                entries.push_back(entry);
                let cache = Arc::clone(self);
                tokio::spawn(async move {
                    let result = match tokio::spawn(compute).await {
                        Ok(Ok(snapshot)) => Ok(Arc::new(snapshot)),
                        Ok(Err(error)) => {
                            tracing::warn!(%error, "upgrade overview evidence unavailable");
                            Err("upgrade overview evidence unavailable")
                        }
                        Err(_) => Err("upgrade overview evidence unavailable"),
                    };
                    // Publish and clear the flight together. No concurrent
                    // caller can miss the result between these two actions.
                    let mut entries = cache.entries.lock();
                    if let Some(entry) = entries.iter_mut().find(|entry| entry.key == key) {
                        entry.cached = result
                            .as_ref()
                            .ok()
                            .map(|data| (Instant::now(), Arc::clone(data)));
                        entry.flight = None;
                    }
                    sender.send_replace(Some(result));
                });
                receiver
            }
        };
        loop {
            if let Some(result) = receiver.borrow_and_update().as_ref() {
                return result.clone();
            }
            receiver
                .changed()
                .await
                .map_err(|_| "upgrade overview evidence unavailable")?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admin::AdminRole;
    use crate::plugin_operation::{
        self, Actor, Phase, Problem,
        installation::{self, InstallPhase, InstallProblem},
    };
    use serde_json::{Value, json};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tower::ServiceExt as _;

    fn product(user: &str) -> PrincipalScope {
        PrincipalScope::Product {
            user_id: user.into(),
            restrict_sessions: true,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn upgrade_overview_cache_shares_flights_refreshes_and_expires_without_caching_errors() {
        let cache = Arc::new(UpgradeOverviewCache::default());
        let calls = Arc::new(AtomicUsize::new(0));
        let work = || {
            let calls = calls.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(50)).await;
                Ok(OverviewSnapshot::default())
            }
        };
        let scope = product("caller");
        let query = OverviewQuery::default();
        let filtered = OverviewQuery {
            machine: Some("hawk".into()),
            plugin: Some("codex".into()),
            status: Some(cowboy::upgrade_overview::StatusFilter::All),
            compact: false,
            include_operations: Some(false),
            ..query.clone()
        };
        let (a, b) = tokio::join!(
            cache.get(scope.clone(), query.refresh, false, work()),
            cache.get(scope.clone(), filtered.refresh, false, work())
        );
        let a = a.unwrap();
        assert!(Arc::ptr_eq(&a, &b.unwrap()));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let refresh = OverviewQuery {
            refresh: true,
            ..query.clone()
        };
        assert!(Arc::ptr_eq(
            &a,
            &cache
                .get(scope.clone(), refresh.refresh, false, work())
                .await
                .unwrap()
        ));
        tokio::time::advance(REFRESH_INTERVAL).await;
        let fresh = cache
            .get(scope.clone(), refresh.refresh, false, work())
            .await
            .unwrap();
        assert!(!Arc::ptr_eq(&a, &fresh));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        tokio::time::advance(TTL).await;
        assert!(!Arc::ptr_eq(
            &fresh,
            &cache
                .get(scope.clone(), query.refresh, false, work())
                .await
                .unwrap()
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        let other = product("other-caller");
        assert!(
            cache
                .get(other.clone(), query.refresh, false, async {
                    anyhow::bail!("fixture error")
                })
                .await
                .is_err()
        );
        assert!(cache.get(other, query.refresh, false, work()).await.is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        // Timeline configuration is no longer a fleet-cache key. Histories
        // are read fresh, while the unfiltered fleet is shared per scope.
        let history = OverviewQuery {
            include_operations: Some(true),
            ..query.clone()
        };
        assert!(
            cache
                .get(scope.clone(), history.refresh, false, work())
                .await
                .is_ok()
        );
        let more = OverviewQuery {
            operations_limit: 50,
            ..history
        };
        assert!(cache.get(scope, more.refresh, false, work()).await.is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn upgrade_overview_cache_is_bounded_lru() {
        let cache = Arc::new(UpgradeOverviewCache::default());
        let query = OverviewQuery::default();
        for i in 0..CACHE_ENTRIES {
            cache
                .get(
                    product(&format!("caller-{i}")),
                    query.refresh,
                    false,
                    async { Ok(OverviewSnapshot::default()) },
                )
                .await
                .unwrap();
        }
        // A hit moves caller-0 to the MRU end.
        cache
            .get(product("caller-0"), query.refresh, false, async {
                panic!("cache hit must not compute")
            })
            .await
            .unwrap();
        cache
            .get(product("new-caller"), query.refresh, false, async {
                Ok(OverviewSnapshot::default())
            })
            .await
            .unwrap();
        let entries = cache.entries.lock();
        assert_eq!(entries.len(), CACHE_ENTRIES);
        assert!(entries.iter().any(|e| e.key.scope == product("caller-0")));
        assert!(!entries.iter().any(|e| e.key.scope == product("caller-1")));
    }

    #[tokio::test]
    async fn upgrade_overview_cache_cancelled_waiter_does_not_restart_flight() {
        let cache = Arc::new(UpgradeOverviewCache::default());
        let (started, working) = tokio::sync::oneshot::channel();
        let (release, finishing) = tokio::sync::oneshot::channel();
        let task = tokio::spawn({
            let cache = cache.clone();
            async move {
                cache
                    .get(PrincipalScope::Admin, false, false, async move {
                        started.send(()).unwrap();
                        finishing.await.unwrap();
                        Ok(OverviewSnapshot::default())
                    })
                    .await
            }
        });
        working.await.unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        release.send(()).unwrap();
        cache
            .get(PrincipalScope::Admin, false, false, async {
                panic!("must share flight")
            })
            .await
            .unwrap();
    }

    fn machine_summary() -> MachineSummary {
        serde_json::from_value(json!({
            "id":"hawk","display_name":"Hawk","platform":"linux","architecture":"x86_64",
            "status":"online","local":false,"connected":true,"schedulable":true,
            "health":{"state":"ready","reason":"runtime_connected","observed_at_ms":1},
            "plugin_contracts":cowboy_plugin_sdk::PluginContractInventory::current_machine(1),
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn upgrade_overview_admission_observes_exact_read_only_target_before_sdk_check() {
        use crate::machine_protocol::{
            MachineCommand, MachineEvent, plugin_install::InstallTarget,
        };
        use cowboy_plugin_sdk::{PluginCompatibilityRequirements, PluginContractInventory};
        let root = tempfile::tempdir().unwrap();
        let catalog = PluginCatalog::inspect(root.path(), None).unwrap();
        let mut machine = machine_summary();
        let sdk = PluginContractInventory::current_machine(1);
        let mut entry = catalog.inventory().entries.into_iter().next().unwrap();
        entry.plugin_id = "victoria".into();
        entry.plugin_kind = PluginKind::TelemetryBackend;
        entry.supported_platforms = vec![PlatformTarget {
            os: cowboy_provider_sdk::OperatingSystem::Linux,
            architecture: cowboy_provider_sdk::Architecture::X86_64,
        }];
        entry.compatibility_requirements = Some(PluginCompatibilityRequirements {
            plugin_sdk_version: Some(sdk.plugin_sdk_version.clone()),
            manifest_schema: sdk.min_manifest_schema,
            package_schema: sdk.min_package_schema,
            release_schema: 1,
            plugin_kind: PluginKind::TelemetryBackend,
            payload_schema: 1,
            host_bundle_schema: None,
            host_schema: None,
        });
        let step = ConvergeStep {
            kind: crate::machine_convergence::plugin_plan::StepKind::Install,
            plugin: "victoria".into(),
            from: None,
            to: entry.plugin_version.clone(),
            digest: format!("sha256:{}", "a".repeat(64)),
            operation_id: "fixture-plan".into(),
        };
        let control = MachineControl::default();
        let (tx, mut commands) = mpsc::unbounded_channel();
        let token = control.install(
            "hawk".into(),
            "fixture-epoch".into(),
            false,
            crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
            tx,
        );
        for (enabled, compatible, expected) in [
            (true, true, Admission::Ready),
            (true, false, Admission::Incompatible),
            (false, false, Admission::NoTarget),
        ] {
            machine.plugin_contracts = compatible.then_some(sdk.clone());
            let (observed, ()) = tokio::join!(
                admission(
                    &machine,
                    &step,
                    &control,
                    "service-test",
                    Instant::now() + Duration::from_secs(5),
                    Some(&entry),
                    &catalog
                ),
                async {
                    let MachineCommand::ObservePluginInstallation { request_id, query } =
                        commands.recv().await.unwrap()
                    else {
                        panic!("expected read-only admission probe")
                    };
                    assert_eq!(query.plugin_id, "victoria");
                    assert_eq!(query.machine_id, "hawk");
                    control.record_remote(
                        &token,
                        MachineEvent::PluginInstallationTarget {
                            request_id,
                            observation: Box::new(InstallTargetObservation::Observed {
                                query_digest: query.digest().unwrap(),
                                admission_enabled: enabled,
                                target: InstallTarget::Vacant {},
                            }),
                        },
                    );
                }
            );
            assert_eq!(observed, expected);
            assert!(commands.try_recv().is_err());
        }
    }

    pub(super) fn request(role: AdminRole, path: &str) -> axum::http::Request<Body> {
        let authenticated = AuthenticatedProductRequest {
            principal: ProductPrincipal {
                user_id: "private-owner-test".into(),
                username: "product-name-test".into(),
                role,
            },
            caller: crate::prompt_origin::RequestCaller::Person,
            cookie_session: None,
            device_identity: None,
            permissions: None,
        };
        axum::http::Request::builder()
            .uri(path)
            .extension(authenticated)
            .body(Body::empty())
            .unwrap()
    }

    async fn get_overview(app: &Router, query: &str) -> Value {
        let response = app
            .clone()
            .oneshot(request(
                AdminRole::Operator,
                &format!("/api/upgrades/overview{query}"),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        serde_json::from_slice(
            &axum::body::to_bytes(response.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn upgrade_overview_live_unresolved_and_fences_ignore_history_limit_and_cache() {
        let fixture = super::super::peer_notices::tests::fixture().await;
        let state = fixture.state.clone();
        let store = state.store.as_ref().unwrap();
        let key =
            crate::machine_auth::MachineIdentity::load_or_create(fixture._root.path()).unwrap();
        store
            .execute_for_test(&format!(
                "UPDATE machines SET public_key='{}' WHERE id='ovh'",
                key.public_key()
            ))
            .await
            .unwrap();
        let app = Router::new()
            .route("/api/upgrades/overview", get(api_upgrade_overview))
            .with_state(state.clone());
        let response = app
            .clone()
            .oneshot(request(AdminRole::Viewer, "/api/upgrades/overview"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");

        let before = get_overview(&app, "").await;
        assert_eq!(before["summary"]["operations_attention"], 0);
        let mut install = installation::fixture("overview-open-install");
        install.actor = Actor::Product {
            user_id: "private-owner-test".into(),
        };
        install.service_id = state.service_id.clone();
        install.machine_id = "ovh".into();
        install.plugin_id = "codex".into();
        store.begin_plugin_install(&install).await.unwrap();
        store
            .advance_plugin_install(
                &install,
                InstallPhase::Prepared,
                InstallPhase::NeedsAttention,
                Some(InstallProblem::Interrupted),
            )
            .await
            .unwrap();

        let mut uninstall = plugin_operation::fixture("overview-open-uninstall");
        uninstall.service_id = state.service_id.clone();
        uninstall.machine_id = "ovh".into();
        uninstall.plugin_id = "victoria".into();
        uninstall.actor = Actor::Admin {
            account: "unix-uid:4299".into(),
        };
        store.begin_plugin_uninstall(&uninstall).await.unwrap();
        store
            .advance_plugin_uninstall(
                &uninstall.operation_id,
                Phase::Prepared,
                Phase::NeedsAttention,
                Some(Problem::Interrupted),
            )
            .await
            .unwrap();

        state.plugin_lifecycle_fences.write().insert(
            ("ovh".into(), "codex".into()),
            PluginFenceState::NeedsReconcile,
        );
        let after = get_overview(&app, "").await;
        assert_eq!(
            after["generated_at_ms"], before["generated_at_ms"],
            "fleet observation was cached"
        );
        assert_eq!(after["summary"]["operations_attention"], 3);
        assert_eq!(after["summary"]["requires_reconciliation"], 1);
        assert!(after.get("operations").is_none());
        assert_eq!(after["unresolved_operations"].as_array().unwrap().len(), 2);
        assert!(
            after["machines"][0]["plugins"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["plugin_id"] == "codex" && row["requires_reconciliation"] == true)
        );

        // Terminal auth-sync status is history, never an unresolved receipt.
        let mut pending = installation::fixture("overview-auth-pending");
        pending.actor = Actor::Admin {
            account: "private-admin-test".into(),
        };
        pending.service_id = state.service_id.clone();
        pending.machine_id = "ovh".into();
        pending.plugin_id = "claude-code".into();
        store.begin_plugin_install(&pending).await.unwrap();
        for (from, to) in [
            (InstallPhase::Prepared, InstallPhase::Installing),
            (InstallPhase::Installing, InstallPhase::MachineAcknowledged),
            (
                InstallPhase::MachineAcknowledged,
                InstallPhase::AuthenticationPending,
            ),
        ] {
            store
                .advance_plugin_install(
                    &pending,
                    from,
                    to,
                    (to == InstallPhase::AuthenticationPending)
                        .then_some(InstallProblem::AuthenticationSyncFailed),
                )
                .await
                .unwrap();
        }
        let mut other = installation::fixture("overview-other-product");
        other.service_id = state.service_id.clone();
        other.machine_id = "ovh".into();
        other.plugin_id = "grok".into();
        other.actor = Actor::Product {
            user_id: "private-other-test".into(),
        };
        store.begin_plugin_install(&other).await.unwrap();
        let full = get_overview(
            &app,
            "?compact=false&status=all&include_operations=true&operations_limit=25",
        )
        .await;
        let history = full["operations"].as_array().unwrap();
        assert_eq!(history.len(), 4);
        for (plugin, initiator) in [
            ("codex", "self"),
            ("claude-code", "admin"),
            ("victoria", "host_operator"),
            ("grok", "other_product"),
        ] {
            assert!(
                history
                    .iter()
                    .any(|row| row["plugin_id"] == plugin && row["initiator"] == initiator)
            );
        }
        assert!(
            history
                .iter()
                .any(|row| row["phase"] == "authentication_pending"
                    && row["terminal"] == true
                    && row["needs_attention"] == false)
        );
        assert_eq!(full["summary"]["operations_attention"], 4);
        assert_eq!(full["unresolved_operations"].as_array().unwrap().len(), 3);
        let filtered = get_overview(
            &app,
            "?compact=false&status=all&include_operations=true&operations_limit=1",
        )
        .await;
        assert_eq!(filtered["operations"].as_array().unwrap().len(), 1);
        assert_eq!(filtered["summary"]["operations_attention"], 4);
        for view in [after, full, filtered] {
            let bytes = view.to_string();
            for private in [
                "\"actor\"",
                "private-owner-test",
                "private-other-test",
                "private-admin-test",
                "unix-uid:",
            ] {
                assert!(
                    !bytes.contains(private),
                    "private journal evidence leaked: {private}"
                );
            }
        }
        state.plugin_lifecycle_fences.write().clear();
        assert_eq!(
            get_overview(&app, "").await["summary"]["operations_attention"],
            3
        );
    }
    #[tokio::test]
    async fn analytical_upgrade_operation_cursor_uses_immutable_created_order_and_fresh_filtered_pages()
     {
        let fixture = super::super::peer_notices::tests::fixture().await;
        let state = fixture.state.clone();
        let store = state.store.as_ref().unwrap();
        let app = Router::new()
            .route("/api/upgrades/overview", get(api_upgrade_overview))
            .with_state(state.clone());
        let now = cowboy::logs::now_ms();
        let at = now - 120_000;
        let older = at - 60_000;
        // Same primary ID in install and uninstall journals is possible.
        // The merged order uses kind only to break that exact pair tie.
        let mut old = installation::fixture("fixture-older-install");
        old.service_id = state.service_id.clone();
        old.machine_id = "ovh".into();
        old.plugin_id = "codex".into();
        let mut tie = installation::fixture("fixture-same-id-tie");
        tie.service_id = state.service_id.clone();
        tie.machine_id = "hawk".into();
        tie.plugin_id = "claude-code".into();
        let mut excluded = installation::fixture("fixture-newer-excluded");
        excluded.service_id = state.service_id.clone();
        excluded.machine_id = "ovh".into();
        excluded.plugin_id = "grok".into();
        for (op, created) in [(&old, older), (&tie, at), (&excluded, at + 1)] {
            store.begin_plugin_install(op).await.unwrap();
            store.execute_for_test(&format!("UPDATE plugin_install_operations SET created_at_ms={created},updated_at_ms={created} WHERE operation_id='{}'",op.operation_id)).await.unwrap();
        }
        let mut removal = plugin_operation::fixture("fixture-same-id-tie");
        removal.operation_id = tie.operation_id.clone();
        removal.service_id = state.service_id.clone();
        removal.machine_id = "ovh".into();
        removal.plugin_id = "claude-code".into();
        store.begin_plugin_uninstall(&removal).await.unwrap();
        store.execute_for_test(&format!("UPDATE plugin_uninstall_operations SET created_at_ms={at},updated_at_ms={at} WHERE operation_id='{}'",removal.operation_id)).await.unwrap();

        let params = format!(
            "?compact=false&status=all&layers=operations&machines=hawk,ovh&plugins=codex,claude-code&operations_limit=1&operations_from_ms={}&operations_to_ms={now}",
            now - 300_000
        );
        let first = get_overview(&app, &params).await;
        assert_eq!(first["operations"][0]["kind"], "uninstall");
        assert_eq!(first["operations"][0]["operation_id"], removal.operation_id);
        assert_eq!(first["machines"], json!([]));
        assert_eq!(first["summary"]["unresolved_operations"], 4);
        assert_eq!(first["truncated"], true);
        assert!(first["next_hint"].is_string());
        let cursor = first["operations_next_cursor"].as_str().unwrap();
        // Advance an operation that was not on page 1, which would move it
        // ahead of a mutable updated_at_ms cursor and skip it.
        store
            .advance_plugin_install(&tie, InstallPhase::Prepared, InstallPhase::Installing, None)
            .await
            .unwrap();
        let second = get_overview(&app, &format!("{params}&operations_cursor={cursor}")).await;
        assert_eq!(second["operations"][0]["kind"], "install");
        assert_eq!(second["operations"][0]["operation_id"], tie.operation_id);
        assert_eq!(second["operations"][0]["phase"], "installing");
        assert_eq!(
            second["resolved_query"]["operations_window"],
            first["resolved_query"]["operations_window"]
        );
        assert_eq!(second["generated_at_ms"], first["generated_at_ms"]);
        let cursor = second["operations_next_cursor"].as_str().unwrap();
        let third = get_overview(&app, &format!("{params}&operations_cursor={cursor}")).await;
        assert_eq!(third["operations"][0]["operation_id"], old.operation_id);
        assert_eq!(third["operations_next_cursor"], Value::Null);
        let mismatched = format!(
            "/api/upgrades/overview?compact=false&layers=operations&plugins=grok&operations_cursor={cursor}"
        );
        let response = app
            .oneshot(request(AdminRole::Operator, &mismatched))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let body: Value = serde_json::from_slice(
            &axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(body["error"], cowboy::analytical_query::CURSOR_ERROR);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod review_tests;
