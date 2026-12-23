//! Controller services, including independent memory and MCP policy owners.
use super::*;

#[derive(Default)]
pub struct SessionExtensions {
    pub memory: memory_relay::Relay,
    pub bindings: mcp_bindings::Policies,
    pub launches: mcp_bindings::launch::Launches,
    pub mcp: mcp_bindings::relay::Relay,
}

pub struct AppState {
    #[cfg(any(test, feature = "test-support"))]
    pub query_fixture: parking_lot::RwLock<cowboy::portolan::cards::Profile>,
    pub service_id: String,
    pub service_config_path: PathBuf,
    /// The Service configuration file, with live fields following edits.
    pub service_config: crate::config::Handle,
    pub hub: Hub,
    pub supervisor: Arc<Supervisor>,
    /// Kept for read-only storage metrics (`/api/metrics`). `None` in-memory.
    pub store: Option<Store>,
    pub persistence_health: Option<Arc<PersistenceHealth>>,
    pub shutdown: watch::Receiver<bool>,
    pub runtime_health: Arc<RuntimeHealth>,
    pub runtime_router: Arc<RuntimeRouter>,
    pub machine_control: Arc<MachineControl>,
    pub machine_snapshots: MachineSnapshots,
    pub session_maintenance: session_maintenance::Coordinator,
    pub session_supervisor: session_supervisor::Runtime,
    pub plugin_catalog: Arc<crate::plugin_catalog::PluginCatalog>,
    pub plugin_storage: crate::plugin_storage::PluginStorage,
    pub provider_catalog: Arc<crate::provider_catalog::ProviderCatalog>,
    pub provider_auth: Arc<crate::provider_service::ProviderAuthService>,
    pub provider_auth_executors: Arc<parking_lot::Mutex<HashMap<String, ProviderAuthExecutor>>>,
    pub accounts: Arc<AccountsState>,
    pub plugins: Arc<PluginsState>,
    pub telemetry_resolution_plans: Arc<telemetry_binding::resolution::surface::Plans>,
    pub telemetry_recovery_plans: Arc<telemetry_binding::recovery::surface::Plans>,
    pub telemetry_binding_plans: Arc<telemetry_binding::surface::Plans>,
    pub telemetry_binding_fence: crate::telemetry_binding::LegacyFence,
    pub telemetry_writer_admission:
        Option<Arc<crate::telemetry_plugin::writer_admission::WriterAdmission>>,
    pub plugin_lifecycle_fences: PluginLifecycleFences,
    pub(super) peer_watches: peer_notices::Registry,
    pub(super) sol_delegation_gate: sol_delegation::gate::State,
    pub session_create_replays: Arc<session_create_replay::Replays>,
    pub desired_machine_components: Arc<crate::machine_convergence::DesiredComponentSource>,
    pub component_convergence: Arc<crate::machine_convergence::ConvergenceState>,
    pub convergence_freeze: Arc<crate::machine_convergence::ConvergenceFreeze>,
    pub desired_machine_plugins: Arc<crate::machine_convergence::PluginDesiredSource>,
    pub web_root: PathBuf,
    pub web_roots: web_roots::WebRoots,
    pub usage: UsageService,
    pub code: Arc<CodeState>,
    pub code_buffers: Arc<code_buffers::Owners>,
    pub code_navigation_admission: bool,
    pub project_placement: crate::project_placement::Store,
    pub execution_preparations: parking_lot::Mutex<std::collections::HashSet<String>>,
    pub workspace_preparations: parking_lot::Mutex<std::collections::HashSet<String>>,
    pub execution_readiness: execution::recovery::Readiness,
    pub lost_turns: execution::recovery::LostTurns,
    pub execution_closures:
        Arc<parking_lot::Mutex<std::collections::HashMap<String, execution::Maintenance>>>,
    pub managed_calls: Arc<managed_calls::Coordinator>,
    pub swarms: swarms::Swarms,
    pub background_commands: Arc<background_commands::Coordinator>,
    pub extensions: SessionExtensions,
    /// Machines permitted to have their Code reads executed on the
    /// Controller's own filesystem. A hello's declared connection mode is a
    /// request; this set is the permission.
    pub colocated_machines: std::collections::BTreeSet<String>,
    /// Explicit host startup opt-in permitting colocated `trusted_unattended`
    /// Automations (`--allow-colocated-trusted-unattended`).
    pub allow_colocated_trusted_unattended: bool,
    pub automations: automations::Coordinator,
    pub zed_adapter_socket: Option<PathBuf>,
    pub observability: Observability,
    pub frontend_performance_store: Option<crate::logs::SqliteStore>,
    pub logs_dir: Option<PathBuf>,
    pub observability_cache: Arc<cowboy::observability_overview::ObservabilityOverviewCache>,
    pub performance_reader: cowboy::performance_query::Reader,
    pub upgrade_overview_cache: Arc<upgrade_api::UpgradeOverviewCache>,
    pub ui_logs: crate::ui_logs::UiLogs,
    pub web_push: Arc<WebPushService>,
    pub notifications: notifications::Presence,
    pub public_origins: Arc<Vec<String>>,
    pub product_auth_enabled: bool,
    pub product_authentication: Arc<crate::auth_plugins::ProductAuthentication>,
    pub oidc_transactions: Arc<crate::oidc::OidcTransactions>,
    pub oidc_native_handoffs: Arc<crate::oidc::NativeHandoffs>,
    pub device_authorizations: Arc<crate::client_auth::DeviceAuthorizations>,
    pub device_access: Arc<crate::client_auth::DeviceAccessSessions>,
    pub capacity_runtime: Arc<ActiveCapacityRuntime>,
    pub evals: evals::Evals,
    pub agent_api: Arc<dyn agent_api_bridge::AgentApiBridge>,
}

impl AppState {
    pub fn query_release(&self) -> cowboy::portolan::cards::Profile {
        #[cfg(any(test, feature = "test-support"))]
        {
            *self.query_fixture.read()
        }
        #[cfg(not(any(test, feature = "test-support")))]
        {
            cowboy::portolan::cards::RELEASE.profile()
        }
    }
    pub fn memory_relay(&self) -> &memory_relay::Relay {
        &self.extensions.memory
    }
}

impl AppState {
    pub fn telemetry_api_state(&self) -> telemetry_binding::http::ApiState {
        let state = self;
        telemetry_binding::http::ApiState {
            service: state.service_id.clone(),
            store: state.store.clone(),
            control: state.machine_control.clone(),
            plans: state.telemetry_resolution_plans.clone(),
            recovery_plans: state.telemetry_recovery_plans.clone(),
            binding_plans: state.telemetry_binding_plans.clone(),
            catalog: state.plugin_catalog.clone(),
            fences: state.plugin_lifecycle_fences.clone(),
            legacy_fence: state.telemetry_binding_fence.clone(),
            admission: state.telemetry_writer_admission.clone(),
            hub: state.hub.clone(),
            product_auth_enabled: state.product_auth_enabled,
            devices: state.device_access.clone(),
            authentication: state.product_authentication.clone(),
            #[cfg(any(test, feature = "test-support"))]
            fixture_write_admission: false,
            #[cfg(any(test, feature = "test-support"))]
            fixture_recovery_admission: false,
            #[cfg(any(test, feature = "test-support"))]
            fixture_binding_admission: false,
        }
    }
}

pub struct AppStateInputs {
    pub service_id: String,
    pub service_config_path: PathBuf,
    pub service_config: crate::config::Handle,
    pub hub: Hub,
    pub supervisor: Arc<Supervisor>,
    pub store: Option<Store>,
    pub persistence_health: Option<Arc<PersistenceHealth>>,
    pub shutdown: watch::Receiver<bool>,
    pub runtime_health: Arc<RuntimeHealth>,
    pub runtime_router: Arc<RuntimeRouter>,
    pub machine_control: Arc<MachineControl>,
    pub machine_snapshots: MachineSnapshots,
    pub plugin_catalog: Arc<crate::plugin_catalog::PluginCatalog>,
    pub plugin_storage: crate::plugin_storage::PluginStorage,
    pub provider_catalog: Arc<crate::provider_catalog::ProviderCatalog>,
    pub provider_auth: Arc<crate::provider_service::ProviderAuthService>,
    pub telemetry_binding_fence: crate::telemetry_binding::LegacyFence,
    pub telemetry_writer_admission:
        Option<Arc<crate::telemetry_plugin::writer_admission::WriterAdmission>>,
    pub plugin_lifecycle_fences: PluginLifecycleFences,
    pub desired_machine_components: Arc<crate::machine_convergence::DesiredComponentSource>,
    pub component_convergence: Arc<crate::machine_convergence::ConvergenceState>,
    pub convergence_freeze: Arc<crate::machine_convergence::ConvergenceFreeze>,
    pub desired_machine_plugins: Arc<crate::machine_convergence::PluginDesiredSource>,
    pub web_root: PathBuf,
    pub usage: UsageService,
    pub code_cache: crate::code_cache::CodeCache,
    pub code_navigation_admission: bool,
    pub project_placement: crate::project_placement::Store,
    pub colocated_machines: BTreeSet<String>,
    pub allow_colocated_trusted_unattended: bool,
    pub zed_adapter_socket: Option<PathBuf>,
    pub observability: Observability,
    pub ui_logs: crate::ui_logs::UiLogs,
    pub web_push: Arc<WebPushService>,
    pub product_auth_enabled: bool,
    pub product_authentication: Arc<crate::auth_plugins::ProductAuthentication>,
    pub agent_api: Arc<dyn agent_api_bridge::AgentApiBridge>,
}

impl AppState {
    pub fn build(mut i: AppStateInputs) -> Arc<Self> {
        product_auth_api::select_cardea_profile(
            &i.hub,
            i.store.as_mut(),
            &i.product_authentication,
        );
        Self::install_option_filter(&i);
        let device_access = Arc::new(crate::client_auth::DeviceAccessSessions::default());
        let public_origins = Arc::new(crate::product_auth::load_public_origins());
        let provider_auth_sync = Arc::new(provider_auth_sync::Coordinator::default());
        let provider_auth_executors = Arc::new(parking_lot::Mutex::new(HashMap::new()));
        let plugins = Arc::new(PluginsState {
            service_id: i.service_id.clone(),
            hub: i.hub.clone(),
            store: i.store.clone(),
            supervisor: Arc::clone(&i.supervisor),
            machine_control: Arc::clone(&i.machine_control),
            plugin_catalog: Arc::clone(&i.plugin_catalog),
            plugin_storage: i.plugin_storage.clone(),
            provider_catalog: Arc::clone(&i.provider_catalog),
            provider_auth: Arc::clone(&i.provider_auth),
            provider_auth_sync: Arc::clone(&provider_auth_sync),
            plugin_lifecycle_fences: Arc::clone(&i.plugin_lifecycle_fences),
            desired_machine_plugins: Arc::clone(&i.desired_machine_plugins),
            plugin_uninstall_plans: parking_lot::Mutex::new(HashMap::new()),
            plugin_resolution_plans: plugin_uninstall::resolution::ResolutionPlans::default(),
            product_auth_enabled: i.product_auth_enabled,
            device_access: Arc::clone(&device_access),
            product_authentication: Arc::clone(&i.product_authentication),
        });
        let code = Arc::new(CodeState {
            service_id: i.service_id.clone(),
            hub: i.hub.clone(),
            store: i.store.clone(),
            supervisor: Arc::clone(&i.supervisor),
            machine_control: Arc::clone(&i.machine_control),
            code_cache: i.code_cache,
            diff_snapshots: DiffSnapshotCache::default(),
            file_cursors: code_reads::file_pages::PageCursors::default(),
            zed_adapter_socket: i.zed_adapter_socket.clone(),
            colocated_machines: i.colocated_machines.clone(),
            code_navigation_admission: i.code_navigation_admission,
            product_auth_enabled: i.product_auth_enabled,
            device_access: Arc::clone(&device_access),
            product_authentication: Arc::clone(&i.product_authentication),
        });
        let accounts = Arc::new(AccountsState {
            service_id: i.service_id.clone(),
            service_config_path: i.service_config_path.clone(),
            service_config: i.service_config.clone(),
            hub: i.hub.clone(),
            store: i.store.clone(),
            supervisor: Arc::clone(&i.supervisor),
            shutdown: i.shutdown.clone(),
            runtime_router: Arc::clone(&i.runtime_router),
            machine_control: Arc::clone(&i.machine_control),
            browsers: provider_accounts::browser::coordinator::Coordinator::default(),
            account_controls: Arc::default(),
            plugin_catalog: Arc::clone(&i.plugin_catalog),
            provider_catalog: Arc::clone(&i.provider_catalog),
            provider_auth: Arc::clone(&i.provider_auth),
            provider_auth_sync,
            provider_auth_executors: Arc::clone(&provider_auth_executors),
            plugin_lifecycle_fences: Arc::clone(&i.plugin_lifecycle_fences),
            usage: i.usage.clone(),
            public_origins: Arc::clone(&public_origins),
            product_auth_enabled: i.product_auth_enabled,
            device_access: Arc::clone(&device_access),
            product_authentication: Arc::clone(&i.product_authentication),
        });
        Arc::new(Self {
            service_id: i.service_id,
            service_config_path: i.service_config_path,
            service_config: i.service_config,
            hub: i.hub,
            supervisor: i.supervisor,
            store: i.store,
            persistence_health: i.persistence_health,
            shutdown: i.shutdown,
            runtime_health: i.runtime_health,
            runtime_router: i.runtime_router,
            machine_control: i.machine_control,
            machine_snapshots: i.machine_snapshots,
            session_maintenance: session_maintenance::Coordinator::default(),
            session_supervisor: session_supervisor::Runtime::default(),
            plugin_catalog: i.plugin_catalog,
            plugin_storage: i.plugin_storage,
            provider_catalog: i.provider_catalog,
            provider_auth: i.provider_auth,
            provider_auth_executors,
            accounts,
            plugins,
            telemetry_resolution_plans: Arc::default(),
            telemetry_recovery_plans: Arc::default(),
            telemetry_binding_plans: Arc::default(),
            telemetry_binding_fence: i.telemetry_binding_fence,
            telemetry_writer_admission: i.telemetry_writer_admission,
            plugin_lifecycle_fences: i.plugin_lifecycle_fences,
            peer_watches: Default::default(),
            sol_delegation_gate: Default::default(),
            session_create_replays: Arc::default(),
            desired_machine_components: i.desired_machine_components,
            component_convergence: i.component_convergence,
            convergence_freeze: i.convergence_freeze,
            desired_machine_plugins: i.desired_machine_plugins,
            web_roots: web_roots::WebRoots::new(i.web_root.clone()),
            web_root: i.web_root,
            usage: i.usage,
            code,
            code_buffers: Arc::default(),
            code_navigation_admission: i.code_navigation_admission,
            project_placement: i.project_placement,
            execution_preparations: parking_lot::Mutex::default(),
            workspace_preparations: parking_lot::Mutex::default(),
            execution_readiness: Default::default(),
            lost_turns: Default::default(),
            execution_closures: Arc::default(),
            managed_calls: Arc::default(),
            swarms: swarms::Swarms::default(),
            background_commands: Arc::default(),
            extensions: SessionExtensions::default(),
            colocated_machines: i.colocated_machines,
            allow_colocated_trusted_unattended: i.allow_colocated_trusted_unattended,
            automations: automations::Coordinator::default(),
            zed_adapter_socket: i.zed_adapter_socket,
            frontend_performance_store: i.observability.frontend_performance_store(),
            logs_dir: i.observability.log_directory(),
            observability_cache: Arc::default(),
            performance_reader: cowboy::performance_query::Reader::default(),
            upgrade_overview_cache: Arc::default(),
            observability: i.observability,
            ui_logs: i.ui_logs,
            web_push: i.web_push,
            notifications: notifications::Presence::default(),
            public_origins,
            product_auth_enabled: i.product_auth_enabled,
            product_authentication: i.product_authentication,
            oidc_transactions: Arc::new(crate::oidc::OidcTransactions::default()),
            oidc_native_handoffs: Arc::new(crate::oidc::NativeHandoffs::default()),
            device_authorizations: Arc::new(crate::client_auth::DeviceAuthorizations::default()),
            device_access,
            capacity_runtime: Arc::new(ActiveCapacityRuntime::default()),
            #[cfg(any(test, feature = "test-support"))]
            query_fixture: Default::default(),
            evals: evals::Evals::default(),
            agent_api: i.agent_api,
        })
    }
    fn install_option_filter(i: &AppStateInputs) {
        let provider_catalog = Arc::clone(&i.provider_catalog);
        let service_config = i.service_config.clone();
        i.hub
            .set_config_option_filter(Arc::new(move |meta, options| {
                session_configuration::filter_antigravity_orchestrator_options(
                    &provider_catalog,
                    &service_config,
                    meta,
                    options,
                );
            }));
    }
}
