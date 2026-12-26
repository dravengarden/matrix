//! Local Controller fixture shared with the Agent API capability tests.

use super::super::*;
use crate::config::{Config, Handle, Scope};
use crate::core::{SessionMeta, SessionRegistration};
use crate::execution_environment::ExecutionBinding;
use crate::machine_convergence::{
    ConvergenceFreeze, ConvergenceState, DesiredComponentSource, PluginDesiredSource,
};
use serde_json::json;

pub const OWNER_ID: &str = "0123456789abcdef0123456789abcdef";

/// A test that makes this directory beside its database keeps the keys in it: every later
/// Controller opens them, and only one at a time can.
pub(in crate::server) const KEPT_KEYS: &str = "kept-keys";

pub struct Fixture {
    pub state: Arc<AppState>,
    pub _root: tempfile::TempDir,
}

impl Fixture {
    pub async fn new(agent_api: Arc<dyn agent_api_bridge::AgentApiBridge>) -> Self {
        Self::with_hub(agent_api, Hub::new(), "capability-test").await
    }

    pub async fn with_hub(
        agent_api: Arc<dyn agent_api_bridge::AgentApiBridge>,
        hub: Hub,
        service: &str,
    ) -> Self {
        Self::with_hub_url(agent_api, hub, service, None, None).await
    }

    pub async fn with_hub_url(
        agent_api: Arc<dyn agent_api_bridge::AgentApiBridge>,
        hub: Hub,
        service: &str,
        url: Option<&str>,
        shutdown: Option<watch::Receiver<bool>>,
    ) -> Self {
        Self::with_pins(agent_api, hub, service, url, shutdown, &[]).await
    }

    pub async fn with_pins(
        agent_api: Arc<dyn agent_api_bridge::AgentApiBridge>,
        hub: Hub,
        service: &str,
        url: Option<&str>,
        shutdown: Option<watch::Receiver<bool>>,
        pins: &[String],
    ) -> Self {
        Self::build_fixture(agent_api, hub, service, url, shutdown, pins, None).await
    }

    pub(in crate::server) async fn build_fixture(
        agent_api: Arc<dyn agent_api_bridge::AgentApiBridge>,
        hub: Hub,
        service: &str,
        url: Option<&str>,
        shutdown: Option<watch::Receiver<bool>>,
        pins: &[String],
        catalog_copy: Option<&std::path::Path>,
    ) -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let sqlite = format!(
            "sqlite://{}?mode=rwc",
            path.join("capabilities.sqlite").display()
        );
        let store = Store::connect(url.unwrap_or(&sqlite), path.join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        if catalog_copy.is_none() {
            store
                .insert_user(&crate::store::ProductUser {
                    id: OWNER_ID.into(),
                    username: "owner".into(),
                    password_algo: "fixture".into(),
                    password_hash: "unused".into(),
                    created_at_ms: 1,
                    updated_at_ms: 1,
                    disabled_at_ms: None,
                })
                .await
                .unwrap();
            store
            .execute_for_test(
                "INSERT INTO machines(id, display_name, connection_mode, platform, architecture, status) VALUES ('ovh', 'OVH', 'outbound_wss', 'linux', 'x86_64', 'offline')",
            )
            .await
            .unwrap();
        }
        Self::assemble(
            root,
            store,
            agent_api,
            hub,
            service,
            shutdown,
            pins,
            catalog_copy,
        )
        .await
    }

    /// The routes over the Store and Hub of another test.
    #[cfg(test)]
    pub(in crate::server) async fn over(store: Store, hub: Hub) -> Self {
        let root = tempfile::tempdir().unwrap();
        let agent_api = Arc::new(peer_notices::tests::UnusedAgentApi);
        let service = "service-test";
        Self::assemble(root, store, agent_api, hub, service, None, &[], None).await
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::server) async fn assemble(
        root: tempfile::TempDir,
        store: Store,
        agent_api: Arc<dyn agent_api_bridge::AgentApiBridge>,
        hub: Hub,
        service: &str,
        shutdown: Option<watch::Receiver<bool>>,
        pins: &[String],
        catalog_copy: Option<&std::path::Path>,
    ) -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let path = root.path();
        // Each Controller has a vault of its own, unless the test made one to be kept.
        let kept_keys = catalog_copy.map(|dir| dir.join(KEPT_KEYS));
        let kept_keys = kept_keys.filter(|keys| keys.is_dir());
        let service_config = Handle::new(Config::defaults(Scope::Service));
        let runtime_router = RuntimeRouter::new();
        // A Machine prepares MCP servers only for a real Service ID.
        let machine_control = if crate::service_identity::valid_service_id(service) {
            std::fs::write(path.join("service-id"), service).unwrap();
            let identity = crate::service_identity::load_or_create(path).unwrap();
            assert_eq!(identity.as_str(), service);
            MachineControl::new(identity)
        } else {
            MachineControl::default()
        };
        let machine_control = Arc::new(machine_control);
        let desired_components = Arc::new(DesiredComponentSource::load(None, 0).unwrap());
        let component_convergence = Arc::new(ConvergenceState::default());
        let convergence_freeze = Arc::new(ConvergenceFreeze::new(path));
        let desired_plugins = Arc::new(PluginDesiredSource::new(path));
        let machine_snapshots = MachineSnapshots {
            store: Some(store.clone()),
            hub: hub.clone(),
            runtime_router: runtime_router.clone(),
            machine_control: machine_control.clone(),
            desired_components: desired_components.clone(),
            component_convergence: component_convergence.clone(),
            convergence_freeze: convergence_freeze.clone(),
            desired_plugins: desired_plugins.clone(),
            product_auth_enabled: true,
            revision: Arc::default(),
            service_config: service_config.clone(),
        };
        let plugin_storage =
            store.plugin_storage(crate::plugin_dir::PluginDir::open(path).unwrap());
        let plugin_catalog = Arc::new(
            crate::plugin_catalog::PluginCatalog::open(catalog_copy.unwrap_or(path), None).unwrap(),
        );
        let provider_catalog = Arc::new(
            crate::provider_catalog::ProviderCatalog::open(
                catalog_copy.unwrap_or(path),
                plugin_catalog.clone(),
            )
            .unwrap(),
        );
        let supervisor = Arc::new(
            Supervisor::new(hub.clone(), path.to_owned(), 0, runtime_router.clone())
                .with_runtime_restrictions(Arc::new(
                    crate::project_placement::RuntimeRestrictions::parse(pins).unwrap(),
                )),
        );
        let state = AppState::build(state::AppStateInputs {
            service_id: service.into(),
            service_config_path: path.join("service.toml"),
            service_config,
            hub,
            supervisor,
            store: Some(store),
            persistence_health: None,
            shutdown: shutdown.unwrap_or_else(|| watch::channel(false).1),
            runtime_health: Arc::default(),
            runtime_router,
            machine_control,
            machine_snapshots,
            plugin_catalog,
            plugin_storage,
            provider_catalog,
            provider_auth: provider_accounts::retirement::open_provider_auth(
                kept_keys.as_deref().unwrap_or(path),
            )
            .unwrap(),
            telemetry_binding_fence: crate::telemetry_binding::LegacyFence::recover(None, service)
                .await
                .unwrap(),
            telemetry_writer_admission: None,
            plugin_lifecycle_fences: Arc::default(),
            desired_machine_components: desired_components,
            component_convergence,
            convergence_freeze,
            desired_machine_plugins: desired_plugins,
            web_root: path.to_owned(),
            usage: UsageService::new(None, None),
            code_cache: crate::code_cache::CodeCache::open(path.join("code-cache"), 1024).unwrap(),
            code_navigation_admission: false,
            project_placement: crate::project_placement::Store::new(path, None).unwrap(),
            colocated_machines: BTreeSet::from(["hawk".to_owned()]),
            allow_colocated_trusted_unattended: false,
            zed_adapter_socket: None,
            observability: Observability::start(None, crate::logs::Fanout(vec![]), None),
            ui_logs: crate::ui_logs::UiLogs::disabled(),
            web_push: WebPushService::open(path).unwrap(),
            product_auth_enabled: true,
            product_authentication: Arc::new(
                crate::auth_plugins::ProductAuthentication::test_default(None),
            ),
            agent_api,
        });
        Self { state, _root: root }
    }

    pub async fn add(&self, id: &str, provider: &str, remote: bool) -> SessionMeta {
        let meta = register(&self.state.hub, id, provider, remote);
        self.state
            .store
            .as_ref()
            .unwrap()
            .insert_session(&meta)
            .await
            .unwrap();
        meta
    }
}

pub fn register(hub: &Hub, id: &str, provider: &str, remote: bool) -> SessionMeta {
    let execution_binding = remote.then(|| {
        ExecutionBinding::from_record(json!({
            "schema": 1, "id": "binding-one", "revision": 1,
            "runtime": {"machine_id": "ovh", "cwd": "/runtime/session"},
            "environment": {
                "machine_id": "hawk", "id": "environment-one", "incarnation": "incarnation-one",
                "executor_digest": format!("sha256:{}", "ab".repeat(32)), "protocol": 1,
            },
            "workspace": {
                "id": "cowboy", "worktree_id": id, "source_path": "/sources/cowboy",
                "cwd": "/tasks/cowboy",
            },
            "access": "project",
        }))
    });
    hub.create_session(SessionRegistration {
        id: id.into(),
        provider: provider.into(),
        provider_version: "0.2.59".into(),
        provider_generation_digest: "sha256:test".into(),
        provider_account_id: Default::default(),
        provider_auth_generation: None,
        provider_behavior: None,
        machine_id: if remote { "ovh".into() } else { "hawk".into() },
        workspace_id: Some("cowboy".into()),
        workspace_name: None,
        workspace_source_path: Some("/sources/cowboy".into()),
        execution_binding,
        cwd: "/tasks/cowboy".into(),
        title: "Capability fixture".into(),
        origin: SessionOrigin::Api,
        system: false,
        owner_user_id: Some(OWNER_ID.into()),
        owner_username: None,
    });
    hub.session_info(id).unwrap().meta
}
