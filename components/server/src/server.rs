//! HTTP / WebSocket server composition and Agent API surface.
//!
//! Runtime state, session/machine handlers, managed calls, and MCP bindings
//! live in `cowboy-server-runtime` and are re-exported here so `routes.rs`,
//! `serve()`, and `agent_api` compile in parallel via Cargo pipelining.

use matrix_server_runtime::actor_runtime::guard;
pub use matrix_server_runtime::server::*;
mod blueprints;
use cowboy::portolan::mirror::Mirror;

use tower_http::compression::CompressionLayer;
use tower_http::trace::TraceLayer;

use matrix_server_agent_api::server::agent_api;
use persistence_lifetime::{FatalPersistenceTeardown, PersistenceLifetime};

fn start_frontend_performance_store(
    data_dir: &std::path::Path,
) -> Option<crate::logs::SqliteStore> {
    crate::logs::SqliteStore::open_with_policy(
        data_dir.join("frontend-performance"),
        true,
        crate::logs::storage::Policy {
            retain_seconds: 30 * 86_400,
            segment_bytes: 1024 * 1024,
            max_bytes: 16 * 1024 * 1024,
            ..Default::default()
        },
    )
    .inspect_err(|error| tracing::warn!(%error, "local frontend performance store unavailable"))
    .ok()
}

fn start_ui_logs(
    url: Option<&str>,
    vela: Option<crate::vela::sql::Reader>,
) -> anyhow::Result<crate::ui_logs::UiLogs> {
    match (url, vela) {
        (Some(url), Some(vela)) => crate::ui_logs::UiLogs::new(url, vela),
        _ => Ok(crate::ui_logs::UiLogs::disabled()),
    }
}

fn service_configuration(
    data_dir: &std::path::Path,
) -> anyhow::Result<(PathBuf, crate::config::Handle, tokio::task::JoinHandle<()>)> {
    startup_phases::done("controller_hosts");
    // An invalid Service configuration refuses startup before any state is
    // touched, so a rolling update keeps the previous instance serving.
    let scope = crate::config::Scope::Service;
    let path = scope.path_in(data_dir);
    let config = crate::config::Handle::new(crate::config::load(scope, &path)?);
    let watcher = config.watch(scope, path.clone());
    Ok((path, config, watcher))
}

fn start_controller_logging(
    args: &ServeArgs,
    log_guard: &mut Option<crate::logs::Guard>,
) -> anyhow::Result<PathBuf> {
    startup_phases::done("catalog_and_identity");
    init_tracing();
    let log_directory = crate::logs::directory(&args.data_dir);
    *log_guard = Some(
        crate::logs::init(
            log_directory.clone(),
            crate::logs::Context::new("cowboy-controller"),
        )?
        .track_outcome(),
    );
    if args.cardea_oidc_config.is_some() && !args.product_auth_enabled {
        tracing::warn!("Cardea OIDC is configured but product authentication is disabled");
    }
    if args.auth_config.is_some() && !args.product_auth_enabled {
        tracing::warn!(
            "authentication Plugins are configured but product authentication is disabled"
        );
    }
    log_runtime_configuration();
    startup_phases::done("logging");
    Ok(log_directory)
}

/// Start the HTTP/WebSocket server and the agent supervisor.
pub async fn serve(mut args: ServeArgs) -> anyhow::Result<()> {
    let mut lifetime = PersistenceLifetime::default();
    let mut log_guard = None;
    let mut capture_task = None;
    let result = async {
        if !args.check_plugin_catalog {
            args.resolve_existing_database()?;
        }
        let runtime_restrictions = Arc::new(args.runtime_restrictions()?);
        if args.check_startup_admission {
            return check_startup_admission(&args).await;
        }
        let runtime_preferences = Arc::new(crate::project_placement::RuntimePreferences::parse(
            &args.provider_preferred_runtime_machines,
        )?);
        let intake_config = external_intake::Config::from_serve_args(&args)?;
        if args.check_plugin_catalog {
            return print_plugin_catalog_preflight(&args);
        }
        let (plugin_catalog, product_authentication, core_security) =
            crate::plugin_activation::prepare_controller_hosts(&args)?;
        if args.check_plugin_hosts {
            let mut report = plugin_catalog.host_preflight_report()?;
            report.telemetry = Some(crate::telemetry_plugin::controller_policy::inspect(&args)?);
            println!("{}", serde_json::to_string_pretty(&report)?);
            return Ok(());
        }
        anyhow::ensure!(
            args.product_auth_enabled,
            "Device authentication is mandatory; authentication cannot be disabled"
        );
        let (service_config_path, service_config, _service_config_watch) =
            service_configuration(&args.data_dir)?;
        plugin_catalog.initialize()?;
        let plugin_dir = crate::plugin_dir::PluginDir::open(&args.data_dir)
            .context("opening plugin directory")?;
        lifetime.install_lock(crate::core_security::ControllerLock::acquire(&plugin_dir)?);
        let plugin_catalog = Arc::new(plugin_catalog);
        let product_authentication = Arc::new(product_authentication);
        let service_identity = crate::service_identity::load_or_create(&args.data_dir)
            .context("loading Cowboy Service identity")?;
        let service_id = service_identity.as_str().to_owned();
        let crate::telemetry_plugin::controller_policy::ControllerPolicy {
            writer: telemetry_writer_admission,
            background: managed_export_policy,
        } = crate::telemetry_plugin::controller_policy::ControllerPolicy::load(&args, &service_id)?;
        let desired_machine_components =
            Arc::new(crate::machine_convergence::DesiredComponentSource::load(
                args.machine_components_manifest.as_deref(),
                now_ms(),
            )?);
        let component_convergence =
            Arc::new(crate::machine_convergence::ConvergenceState::default());
        let convergence_freeze = Arc::new(crate::machine_convergence::ConvergenceFreeze::new(
            &args.data_dir,
        ));
        let desired_machine_plugins = Arc::new(
            crate::machine_convergence::PluginDesiredSource::new(&args.data_dir),
        );
        let log_directory = start_controller_logging(&args, &mut log_guard)?;
        let code_cache = open_code_cache(&args)?;
        let web_push = WebPushService::open(&args.data_dir).context("opening Web Push service")?;
        let provider_catalog = Arc::new(crate::provider_catalog::ProviderCatalog::open(
            &args.data_dir,
            Arc::clone(&plugin_catalog),
        )?);
        let provider_auth = provider_accounts::retirement::open_provider_auth(&args.data_dir)?;
        let (shutdown_tx, shutdown_rx, stop, starts) = begin_starts(&args.data_dir);
        let runtime_health = Arc::new(RuntimeHealth::default());
        // Durable admission fences are restored before any writer, sweeper,
        // Plugin host or runtime starts (see open_persistence).
        let Persistence {
            hub,
            store,
            health: persistence_health,
            session_id_floor,
            plugin_lifecycle_fences,
            telemetry_binding_fence,
            managed_export_activation,
        } = open_persistence(
            &args,
            core_security.as_ref(),
            &plugin_dir,
            (&service_id, &provider_auth),
            managed_export_policy,
            &runtime_health,
            &mut lifetime,
        )
        .await?;
        let mut store = automation_store(store, Arc::clone(&runtime_restrictions));
        startup_restore::locate_domains(&args, store.as_ref()).await?;
        let (project_placement, home_work) = open_home_files(&args, store.as_ref()).await?;
        let (mirror, portolan) = start_portolan(&args, &store, &shutdown_rx).await?;
        let plugin_storage = match store.as_ref() {
            Some(store) => store.plugin_storage(plugin_dir.clone()),
            None => crate::plugin_storage::PluginStorage::sqlite_files(plugin_dir.clone()),
        };
        let plugin_runtime = match plugin_catalog.activate_runtime(&plugin_storage).await {
            Ok(runtime) => runtime,
            Err(error) if plugin_catalog.strict_host_activation() => {
                return Err(error).context("activating selected Plugin hosts");
            }
            Err(error) => {
                tracing::error!(%error, "plugin host activation failed");
                plugin_catalog.install_empty_runtime()
            }
        };
        if let Some(store) = store
            .as_mut()
            .filter(|store| core_security.is_none() && !store.sign_ins_lost())
        {
            let namespace = plugin_runtime
                .namespace_for_capability(crate::core_passkeys::STORAGE_CAPABILITY)
                .context("WebAuthn plugin storage is unavailable")?;
            store
                .attach_passkey_storage(namespace)
                .await
                .context("binding core Passkey storage at the legacy namespace")?;
        }
        let machine_control = Arc::new(MachineControl::new(service_identity));
        let usage = UsageService::with_plugin_catalog(
            store.clone(),
            Some(args.data_dir.join("usage-snapshot.json")),
            Arc::clone(&plugin_catalog),
            Arc::clone(&machine_control),
        )
        .with_config(service_config.clone())
        .with_runtime_restrictions(Arc::clone(&runtime_restrictions))
        .with_retired_service_accounts(crate::store::provider_accounts::legacy_cards::CARDS);
        usage.restore_execution_settings().await?;
        let runtime_router = RuntimeRouter::new();
        // Usage collectors and authenticated Machine connections must share this
        // registry; a second instance leaves collectors permanently without routes.
        // Built here rather than through a constructor: every field is a clone of
        // something this scope already owns, and the list is long enough that
        // naming each one at the call site reads better than an argument order.
        let machine_snapshots = MachineSnapshots {
            store: store.clone(),
            hub: hub.clone(),
            runtime_router: Arc::clone(&runtime_router),
            machine_control: Arc::clone(&machine_control),
            desired_components: Arc::clone(&desired_machine_components),
            component_convergence: Arc::clone(&component_convergence),
            convergence_freeze: Arc::clone(&convergence_freeze),
            desired_plugins: Arc::clone(&desired_machine_plugins),
            product_auth_enabled: args.product_auth_enabled,
            revision: Arc::new(AtomicU64::new(0)),
            service_config: service_config.clone(),
        };
        let machine_presence_task =
            spawn_machine_presence_sweeper(store.as_ref(), &machine_snapshots, &shutdown_rx);
        restore_provider_reset_schedules(&usage, store.as_ref()).await?;
        let reset_task = start_provider_reset_timer(&usage, store.as_ref(), &shutdown_rx);
        let supervisor = Arc::new(
            Supervisor::new(
                hub.clone(),
                args.workspace_root.clone(),
                session_id_floor,
                Arc::clone(&runtime_router),
            )
            .with_runtime_restrictions(runtime_restrictions)
            .with_runtime_preferences(runtime_preferences),
        );
        session_create_replay::p10_startup_reconcile(&supervisor, store.as_ref()).await?;
        let observability = Observability::start_with_wait_cache(
            store.clone(),
            crate::logs::Fanout(local_evidence_sinks(&args, log_directory.clone())?),
            match managed_export_activation {
                Some(crate::telemetry_plugin::background_policy::Activation::Active(policy)) => {
                    Some(telemetry_binding::background::exporter(
                        policy,
                        store
                            .clone()
                            .context("managed telemetry requires a durable store")?,
                        Arc::clone(&machine_control),
                        Arc::clone(&plugin_catalog),
                        Arc::clone(&plugin_lifecycle_fences),
                    ))
                }
                Some(crate::telemetry_plugin::background_policy::Activation::Stopped) => None,
                None => crate::telemetry_plugin::controller_exporter(
                    args.telemetry_plugin_config.as_deref(),
                    Arc::clone(&machine_control),
                    Arc::clone(&plugin_catalog),
                    telemetry_binding_fence.clone(),
                )?,
            },
            Some(log_directory),
            start_frontend_performance_store(&args.data_dir),
        );
        let telemetry_shutdown = observability.clone();
        let vela = args.vela_reader();
        let ui_logs = start_ui_logs(args.ui_logs_vela_url.as_deref(), vela.clone())?;

        // Background dispatcher: the Hub owns each session's send-queue but can't
        // call the Supervisor (which holds the Hub) — that cycle is why the queue
        // used to live client-side. The Hub now makes the drain decision under its
        // lock and hands each ready prompt over this channel; we send it to the
        // agent here, off the lock. Wired before any client connects.
        let (dispatch_tx, dispatch_rx) = mpsc::channel::<DispatchReq>(1_024);
        hub.set_dispatch_tx(dispatch_tx);

        let scheduler_task = start_scheduler(&hub, store.as_ref(), &runtime_health).await;
        let runtime_reconciliation_task = spawn_runtime_reconciliation(
            &hub,
            store.as_ref(),
            &machine_control,
            &runtime_router,
            &shutdown_rx,
        );

        tracing::info!(
            workspace = %args.workspace_root.display(),
            data_dir = %args.data_dir.display(),
            plugin_dir = %plugin_dir.root().display(),
            plugin_storage = ?plugin_storage.kind(),
            "matrix serving",
        );

        // Start only after runtime/storage setup. The observer owns no install
        // authority, stops on the HTTP signal and drains before storage teardown.
        let catalog_watcher = crate::plugin_catalog::spawn_catalog_watcher(
            Arc::clone(&plugin_catalog),
            plugin_storage.clone(),
            Arc::clone(&provider_catalog),
            shutdown_rx.clone(),
        );
        let state = AppState::build(state::AppStateInputs {
            service_id,
            service_config_path,
            service_config,
            hub,
            supervisor,
            store,
            persistence_health,
            shutdown: shutdown_rx,
            runtime_health,
            runtime_router,
            machine_control,
            machine_snapshots,
            plugin_catalog,
            plugin_storage,
            provider_catalog,
            provider_auth,
            telemetry_binding_fence,
            telemetry_writer_admission,
            plugin_lifecycle_fences,
            desired_machine_components,
            component_convergence,
            convergence_freeze,
            desired_machine_plugins,
            web_root: args.web_root,
            usage,
            code_cache,
            code_navigation_admission: args.code_navigation_admission
                == crate::serve_args::CodeNavigationAdmission::Candidate,
            project_placement,
            colocated_machines: args.colocated_machines.iter().cloned().collect(),
            allow_colocated_trusted_unattended: args.allow_colocated_trusted_unattended,
            zed_adapter_socket: args.zed_adapter_socket,
            observability,
            ui_logs,
            web_push,
            product_auth_enabled: args.product_auth_enabled,
            product_authentication,
            agent_api: Arc::new(agent_api::Bridge),
        });
        let url = args.evals_vela_url.as_deref();
        capture_task = evals::install(&state, lifetime.store_shutdown(), url, vela)?;
        crate::register_active_app_state(&state);
        let web_push_task = spawn_notifications(&state);
        let dispatcher_task = spawn_dispatcher(&state, dispatch_rx, &starts);
        let automations_task = automations::engine::spawn(&state);
        let code_holdings_task = tokio::spawn(agent_api::maintain_holdings(Arc::clone(&state)));

        let (runtime_router, hub) = (Arc::clone(&state.runtime_router), state.hub.clone());
        let serving = serve_axum(
            (args.bind, args.home_admission_config, home_work),
            args.data_dir.clone(),
            state,
            (shutdown_tx, starts),
            mirror,
            intake_config,
            &mut lifetime,
        );
        let served = stop.within(stop_deadline::SERVING, "serving", serving);
        let result = served.await.unwrap_or(Ok(()));
        if result
            .as_ref()
            .is_err_and(|error| error.is::<FatalPersistenceTeardown>())
        {
            return result;
        }
        let exported = finish_portolan(portolan, result.is_err());
        let tasks = ControllerTasks {
            hub,
            scheduler_task,
            automations_task,
            reset_task,
            runtime_reconciliation_task,
            web_push_task,
            dispatcher_task,
            machine_presence_task,
            telemetry_shutdown,
        };
        stop_tasks(
            &stop,
            exported,
            code_holdings_task,
            &runtime_router,
            catalog_watcher,
            tasks,
        )
        .await;
        result
    }
    .await;
    let result = lifetime.finish(result).await;
    if !result
        .as_ref()
        .is_err_and(|error| error.is::<FatalPersistenceTeardown>())
    {
        finish_capture(capture_task).await;
    }
    match log_guard {
        Some(guard) => guard.finish(result),
        None => result,
    }
}

async fn fence_revoked_peers(state: &AppState, revoked: &[String]) -> anyhow::Result<()> {
    let mut publish = false;
    let mut failure = None;
    for id in revoked {
        let reg_guard = machine_handshake::machine_registration_lock(id).await;
        if let Some(store) = state.store.as_ref() {
            if id != "local" {
                match store.revoke_machine(id).await {
                    Ok(()) => publish = true,
                    Err(error) if error.to_string() == "unknown or already revoked Machine" => {}
                    Err(error) => {
                        tracing::error!(%error, peer = ?id, "Home Machine revocation failed");
                        failure.get_or_insert(error);
                    }
                }
            }
            if let Err(error) = store
                .revoke_user_device(id, chrono::Utc::now().timestamp_millis())
                .await
            {
                tracing::error!(%error, peer = ?id, "Home device revocation failed");
                failure.get_or_insert(error);
            }
        }
        // Even on storage failure, evict all live bindings and keep trying
        // the rest of the batch. The HTTP host retains unacknowledged IDs.
        state.machine_control.disconnect(id);
        state.runtime_router.remove(id);
        state.component_convergence.forget(id);
        state.device_access.revoke_device(id);
        drop(reg_guard);
    }
    if publish {
        state.machine_snapshots.publish().await;
    }
    failure.map_or(Ok(()), Err)
}

fn home_disconnect(state: &Arc<AppState>) -> home_admission_http::startup::Disconnect {
    let state = state.clone();
    // HomeAdmissionHost runs on a blocking thread with the admission writer
    // serialized until both durable and in-memory fences have completed.
    Arc::new(move |revoked| {
        tokio::runtime::Handle::current().block_on(fence_revoked_peers(&state, revoked))
    })
}

type HomeService = Option<Arc<home_admission_http::startup::OpenedHomeAdmission>>;

async fn reconcile_home_service(
    opened: home_admission_http::startup::OpenedHomeAdmission,
) -> anyhow::Result<HomeService> {
    // A previous process may have stopped after the floor rename but before
    // the Controller Store committed the corresponding revocations.
    opened
        .reconcile_pending()
        .await
        .context("reconciling Home revocations")?;
    Ok(Some(Arc::new(opened)))
}

const HOME_MAINTENANCE: std::time::Duration = std::time::Duration::from_secs(300);

async fn open_home_service(
    config: Option<&std::path::Path>,
    state: &Arc<AppState>,
    runs_session_actors: bool,
) -> anyhow::Result<HomeService> {
    let Some(path) = config else {
        return Ok(None);
    };
    let opened = home_admission_http::startup::open_from_config_file_with_cardea(
        path,
        home_disconnect(state),
        state
            .product_authentication
            .provider("cardea")
            .cloned()
            .zip(state.store.clone()),
        home_admission_http::startup::Beside {
            origins: state.store.as_ref().map(|store| store.origins().clone()),
            // No release does yet.
            sessions: runs_session_actors.then(|| state.hub.clone()),
        },
    )
    .await
    .context("opening Home admission")?;
    let home = reconcile_home_service(opened).await?;
    if let Some(home) = &home {
        if let Some(store) = &state.store {
            home.service.show_origins(store.origins().clone()).await;
        }
        home.service
            .start_maintenance(HOME_MAINTENANCE, state.shutdown.clone())
            .await?;
    }
    Ok(home)
}

async fn home_transport(
    State((transport, service)): State<(Arc<secure_transport::SecureTransport>, HomeService)>,
    peer: ConnectInfo<SocketAddr>,
    mut request: axum::extract::Request,
    next: Next,
) -> Response {
    if let Some(service) = service {
        request.extensions_mut().insert(service.service.clone());
    }
    // The router has already selected a Home endpoint. Give the short aliases
    // the same transport policy as their canonical paths, including HTTPS.
    let canonical = match request.uri().path() {
        "/v1/home/diagnostics" => Some("/api/home-admission/v1/diagnostics"),
        "/v1/home/packs/deploy" => Some("/api/home-admission/v1/packs/deploy"),
        "/v1/home/status" => Some("/api/home-admission/v1/status"),
        "/v1/home/admit" => Some("/api/home-admission/v1/sessions"),
        "/v1/home/netmap/revocations" => Some("/api/home-admission/v1/netmap/revocations"),
        _ => None,
    };
    if let Some(path) = canonical {
        let uri = match request.uri().query() {
            Some(query) => format!("{path}?{query}").parse().expect("valid Home URI"),
            None => Uri::from_static(path),
        };
        *request.uri_mut() = uri;
    }
    let headers = request.headers();
    if peer.0.ip().is_loopback()
        && !crate::product_auth::has_forwarded_client_headers(headers)
        && !headers.contains_key("forwarded")
        && !headers.contains_key(header::ORIGIN)
        && !headers.contains_key("sec-fetch-site")
    {
        request
            .extensions_mut()
            .insert(home_admission_http::VerifiedHomeAdmissionOrigin::LocalLoopback);
    }
    secure_transport::enforce(State(transport), peer, request, next).await
}

#[cfg(test)]
mod home_admission_tests {
    use super::*;
    use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
    use capability_exposure::test_support::{Fixture, OWNER_ID};
    use home_admission_http::startup::{Disconnect, netmap_fixture, open_from_config_json};
    use serde_json::json;

    const DEVICE: &str = "1234567890abcdef1234567890abcdef";
    const TOKEN: &str = "peer-refresh";

    fn settings(dir: &std::path::Path) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "schema":"dravengarden.matrix.home-admission/v1","home_id":"home","daily_budget_cap_minor":10,
            "state_dir":dir.join("home"),
            "owner_keys":["MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEYMV9VFi39S4cMH4XRVUja1BSVlK3Mbzk8ZDfRkLeLMECyUBdXRVhXRpCu9oKkQY05oA99a4VuwUtGA8M244fVg"],
            "netmap_verifier_keys":[netmap_fixture::pin()]
        })).unwrap()
    }

    async fn from_bytes(bytes: &[u8], disconnect: Disconnect) -> anyhow::Result<HomeService> {
        let opened = open_from_config_json(bytes, disconnect).await?;
        reconcile_home_service(opened).await
    }

    async fn listen(
        state: &AppState,
        service: HomeService,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let transport = Arc::new(
            secure_transport::SecureTransport::new(
                state.store.clone().unwrap(),
                vec!["https://example.com".into()],
            )
            .unwrap(),
        );
        let app: Router = home_admission_http::routes().layer(middleware::from_fn_with_state(
            (transport, service),
            home_transport,
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1/home", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        (url, server)
    }

    #[tokio::test]
    async fn runtime_routes_require_direct_loopback() {
        let fixture = Fixture::new(Arc::new(agent_api::Bridge)).await;
        let state = &fixture.state;
        let client = reqwest::Client::new();
        for enabled in [false, true] {
            let service = if enabled {
                from_bytes(&settings(fixture._root.path()), home_disconnect(state))
                    .await
                    .unwrap()
            } else {
                None
            };
            let (url, server) = listen(state, service).await;
            let deploy = || {
                client.post(format!("{url}/packs/deploy")).json(&json!({
                    "artifact_base64":"e30=", "release_id":"v1", "artifact_digest":"a".repeat(64)
                }))
            };
            let diagnostics = || client.get(format!("{url}/diagnostics"));
            if enabled {
                // Plain forwarded HTTP stops at the HTTPS policy. Claiming
                // HTTPS still cannot manufacture a verified local origin.
                for request in [diagnostics(), deploy()] {
                    assert_eq!(
                        request
                            .header("x-forwarded-for", "127.0.0.1")
                            .send()
                            .await
                            .unwrap()
                            .status(),
                        StatusCode::UPGRADE_REQUIRED
                    );
                }
                for request in [diagnostics(), deploy()] {
                    assert_eq!(
                        request
                            .header("x-forwarded-for", "127.0.0.1")
                            .header("x-forwarded-proto", "https")
                            .send()
                            .await
                            .unwrap()
                            .status(),
                        StatusCode::UNAUTHORIZED
                    );
                }
                let response = diagnostics().send().await.unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                let body = response.json::<serde_json::Value>().await.unwrap();
                assert!(body["epoch"].is_i64());
                assert!(body["wal_frames"].is_u64());
                assert_eq!(body["in_flight"], 0);
                assert_eq!(body["unsettled_effects"], 0);
                let response = deploy().send().await.unwrap();
                assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
                assert_eq!(
                    response.json::<serde_json::Value>().await.unwrap(),
                    json!({"error":"pack_unavailable"})
                );
            } else {
                for request in [diagnostics(), deploy()] {
                    assert_eq!(
                        request.send().await.unwrap().status(),
                        StatusCode::SERVICE_UNAVAILABLE
                    );
                }
                assert!(!fixture._root.path().join("home").exists());
            }
            server.abort();
            let _ = server.await;
        }
    }

    /// What startup, activation and health checks ask for answers as before.
    #[tokio::test]
    async fn no_route_takes_a_turn() {
        let fixture = Fixture::new(Arc::new(agent_api::Bridge)).await;
        let state = &fixture.state;
        let bytes = settings(fixture._root.path());
        let service = from_bytes(&bytes, home_disconnect(state)).await.unwrap();
        let home = service.as_ref().unwrap().service.clone();
        let (url, server) = listen(state, service).await;
        let long = url.replace("/v1/home", "/api/home-admission/v1");
        // The routes alone, as the transport refuses an unknown short path first.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bare = format!("http://{}", listener.local_addr().unwrap());
        let routes = home_admission_http::routes::<()>().into_make_service();
        let alone = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let client = reqwest::Client::new();
        let components = [
            "automation",
            "quota-hold",
            "session-supervisor",
            "swarm",
            "session",
            "library",
            "principal",
        ];
        let bare = ["/v1/home", "/api/home-admission/v1"].map(|path| format!("{bare}{path}"));
        for (path, refused) in [
            (&url, StatusCode::UPGRADE_REQUIRED),
            (&long, StatusCode::NOT_FOUND),
            (&bare[0], StatusCode::NOT_FOUND),
            (&bare[1], StatusCode::NOT_FOUND),
        ] {
            for component in components.map(Some).into_iter().chain([None]) {
                let body = json!({
                    "actor":"first","component_id":component,"op_id":"test","input":{}
                });
                let turn = client.post(format!("{path}/actors/turn")).json(&body);
                let status = turn.send().await.unwrap().status();
                assert_eq!(status, refused, "{path} {component:?}");
            }
        }
        for path in [&url, &long] {
            for read in ["status", "diagnostics"] {
                let answer = client.get(format!("{path}/{read}")).send().await.unwrap();
                assert_eq!(answer.status(), StatusCode::OK, "{path} {read}");
            }
        }
        assert!(home.local_state("first").await.unwrap().is_none());
        alone.abort();
        server.abort();
        let _ = server.await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn pack_startup_requires_cardea_v4() {
        let fixture = Fixture::new(Arc::new(agent_api::Bridge)).await;
        let state = &fixture.state;
        let dir = fixture._root.path();
        let mut config: serde_json::Value = serde_json::from_slice(&settings(dir)).unwrap();
        let binary = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join("workerd"))
            .find(|path| path.is_file())
            .expect("pinned workerd");
        config["pack_runtime"] = json!({"workerd_binary":binary, "component_id":"test",
            "max_memory_mb":64, "policy_revision":"p1"});
        let path = dir.join("config");
        std::fs::write(&path, config.to_string()).unwrap();
        assert!(
            state
                .product_authentication
                .provider("cardea")
                .and_then(|provider| provider.v4())
                .is_none()
        );
        assert!(open_home_service(Some(&path), state, false).await.is_err());
        // Temp files also fail the production owner check. Exercise the bytes
        // directly so the test independently covers missing deploy credentials.
        assert!(
            from_bytes(config.to_string().as_bytes(), home_disconnect(state))
                .await
                .is_err()
        );
        assert!(!dir.join("home").exists());
    }

    #[tokio::test]
    async fn disabled_and_direct_loopback_only() {
        let fixture = Fixture::new(Arc::new(agent_api::Bridge)).await;
        let state = &fixture.state;
        let dir = fixture._root.path();
        let bytes = settings(dir);
        let client = reqwest::Client::new();
        for enabled in [false, true] {
            let service = if enabled {
                let path = dir.join("config");
                std::fs::write(&path, &bytes).unwrap();
                #[cfg(unix)]
                assert!(open_home_service(Some(&path), state, false).await.is_err());
                assert!(!dir.join("home").exists());
                from_bytes(&bytes, home_disconnect(state)).await.unwrap()
            } else {
                open_home_service(None, state, false).await.unwrap()
            };
            let (url, server) = listen(state, service).await;
            let status = client
                .get(format!("{url}/status"))
                .send()
                .await
                .unwrap()
                .status();
            let admit = client
                .post(format!("{url}/admit"))
                .send()
                .await
                .unwrap()
                .status();
            if enabled {
                assert_eq!(status, StatusCode::OK);
                assert_eq!(admit, StatusCode::BAD_REQUEST);
                let forwarded = client
                    .get(format!("{url}/status"))
                    .header("x-forwarded-proto", "https")
                    .send()
                    .await
                    .unwrap();
                assert_eq!(forwarded.status(), StatusCode::UNAUTHORIZED);
            } else {
                assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
                assert_eq!(admit, StatusCode::SERVICE_UNAVAILABLE);
                assert!(!dir.join("home").exists());
            }
            server.abort();
            let _ = server.await;
        }
    }

    async fn enroll_machine(state: &AppState, key_byte: u8) {
        let store = state.store.as_ref().unwrap();
        let key = STANDARD.encode([key_byte; 32]);
        let token = store
            .create_machine_enrollment("peer", "Peer", 60)
            .await
            .unwrap();
        store
            .consume_machine_enrollment(&token, &format!("ssh-ed25519 {key}"), &key)
            .await
            .unwrap();
        state.runtime_router.install(
            "peer".into(),
            RemoteRuntime::for_test(state.hub.clone(), Vec::new()),
        );
    }

    async fn enroll(state: &AppState) {
        enroll_machine(state, 9).await;
        let store = state.store.as_ref().unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        let device = crate::store::ProductDevice {
            id: DEVICE.into(),
            user_id: OWNER_ID.into(),
            name: "Device".into(),
            public_key: URL_SAFE_NO_PAD.encode([5u8; 32]),
            created_at_ms: now,
            last_used_at_ms: None,
            revoked_at_ms: None,
        };
        let token = crate::store::ProductDeviceRefreshToken {
            token_hash: TOKEN.into(),
            device_id: DEVICE.into(),
            family_id: DEVICE.into(),
            created_at_ms: now,
            expires_at_ms: now + 60_000,
            used_at_ms: None,
            revoked_at_ms: None,
        };
        store
            .admit_user_device(&device, &token, 8, true)
            .await
            .unwrap();
    }

    async fn assert_machine_fenced(state: &AppState, expected: bool) {
        let store = state.store.as_ref().unwrap();
        let machine = store
            .list_machines()
            .await
            .unwrap()
            .into_iter()
            .find(|m| m.id == "peer")
            .unwrap();
        assert_eq!(machine.revoked, expected);
        assert_eq!(state.runtime_router.runtime("peer").is_none(), expected);
    }

    async fn assert_fenced(state: &AppState, expected: bool) {
        assert_machine_fenced(state, expected).await;
        let store = state.store.as_ref().unwrap();
        let (device, token) = store
            .user_device_refresh_by_hash(TOKEN)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(device.revoked_at_ms.is_some(), expected);
        assert_eq!(token.revoked_at_ms.is_some(), expected);
    }

    async fn post_revocations(
        state: &AppState,
        service: HomeService,
        generation: u64,
    ) -> StatusCode {
        let (url, server) = listen(state, service).await;
        let seq = match generation {
            3 => 7,
            5 => 8,
            _ => unreachable!(),
        };
        let map = json!({"seq":seq, "not_after_ms":1, "entries":[], "revocations":[
            {"node_id":"peer","revoked_generation":generation},
            {"node_id":DEVICE,"revoked_generation":1}
        ]});
        let signed =
            json!({"signed_netmap": netmap_fixture::sign(&serde_json::to_vec(&map).unwrap())});
        let response = reqwest::Client::new()
            .post(format!("{url}/netmap/revocations"))
            .header("connection", "close")
            .json(&signed)
            .send()
            .await
            .unwrap();
        let status = response.status();
        response.bytes().await.unwrap();
        server.abort();
        let _ = server.await;
        status
    }

    #[tokio::test]
    async fn signed_update_fences_machine_and_device_before_ack() {
        let fixture = Fixture::new(Arc::new(agent_api::Bridge)).await;
        let state = &fixture.state;
        enroll(state).await;
        assert_fenced(state, false).await;
        let service = from_bytes(&settings(fixture._root.path()), home_disconnect(state))
            .await
            .unwrap();
        assert_eq!(post_revocations(state, service, 3).await, StatusCode::OK);
        assert_fenced(state, true).await;
    }

    #[tokio::test]
    async fn reenrollment_survives_restart_until_a_higher_generation_is_revoked() {
        let fixture = Fixture::new(Arc::new(agent_api::Bridge)).await;
        let state = &fixture.state;
        enroll(state).await;
        let bytes = settings(fixture._root.path());
        let service = from_bytes(&bytes, home_disconnect(state)).await.unwrap();
        assert_eq!(post_revocations(state, service, 3).await, StatusCode::OK);
        assert_fenced(state, true).await;

        enroll_machine(state, 11).await;
        let reopened = from_bytes(&bytes, home_disconnect(state)).await.unwrap();
        assert_machine_fenced(state, false).await;
        assert_eq!(
            post_revocations(state, reopened.clone(), 3).await,
            StatusCode::OK
        );
        assert_machine_fenced(state, false).await;
        assert_eq!(post_revocations(state, reopened, 5).await, StatusCode::OK);
        assert_fenced(state, true).await;
    }

    #[tokio::test]
    async fn startup_reconciles_floors_left_before_store_fencing() {
        let fixture = Fixture::new(Arc::new(agent_api::Bridge)).await;
        let state = &fixture.state;
        enroll(state).await;
        let bytes = settings(fixture._root.path());
        // Simulate an interruption after writing the floor but before touching Store.
        let interrupted = || -> Disconnect { Arc::new(|_| anyhow::bail!("interrupted fence")) };
        let service = from_bytes(&bytes, interrupted()).await.unwrap();
        assert_eq!(
            post_revocations(state, service, 3).await,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_fenced(state, false).await;
        assert!(from_bytes(&bytes, interrupted()).await.is_err());
        let reopened = from_bytes(&bytes, home_disconnect(state)).await.unwrap();
        assert_fenced(state, true).await;
        drop(reopened);

        enroll_machine(state, 11).await;
        let _restarted = from_bytes(&bytes, home_disconnect(state)).await.unwrap();
        assert_machine_fenced(state, false).await;
    }
}

fn start_session_recovery(state: &Arc<AppState>) {
    execution::sessions::start_recovery(state);
    workspace_preparation::start_recovery(state);
    colocated_preparation::start_recovery(state);
    managed_calls::Coordinator::start(state);
    if let Some(store) = state.store.clone() {
        let hub = state.hub.clone();
        tokio::spawn(async move { background_tasks::repair_call_anchors(&hub, &store).await });
    }
}

/// The files of the Home, the notices that wait for it, and where its alarms go.
type HomeWork = (
    home_domains::Files,
    Option<crate::store::notices::start::NoticeHold>,
    Option<PathBuf>,
);

/// From here on the notices wait, if they are to move into the Home.
async fn open_home_files(
    args: &ServeArgs,
    store: Option<&Store>,
) -> anyhow::Result<(crate::project_placement::Store, HomeWork)> {
    let (placement, files) = home_domains::open_placement(args)?;
    let hold = home_domains::hold_work(store, &files).await;
    Ok((placement, (files, hold, args.alarm_directory.clone())))
}

/// Before the actors, so that it sees what stops them.
async fn start_alarms(
    home: Option<&home_admission_http::startup::OpenedHomeAdmission>,
    state: &AppState,
    directory: Option<PathBuf>,
) -> guard::Alarms {
    let ledger = match home {
        Some(home) => home.service.ledger().await,
        None => None,
    };
    guard::start(state.store.clone(), ledger, directory)
}

async fn start_home_actors(
    home: Option<&home_admission_http::startup::OpenedHomeAdmission>,
    state: &Arc<AppState>,
    (files, hold, _): HomeWork,
) -> Option<Arc<home_domains::HomeDomains>> {
    startup_phases::done("home");
    let mut domains = None;
    // Before anything that edits them once they are in the Home.
    if let Some(home) = home {
        let (store, placement) = (state.store.as_ref(), &state.project_placement);
        home_domains::move_work(store, hold.as_ref(), &files, &home.service).await;
        let sessions = state.session_maintenance.commands.clone();
        let deliveries = &state.notifications.deliveries;
        let service = &home.service;
        domains =
            home_domains::connect(store, placement, files, deliveries, service, sessions).await;
        principal::start(state.store.as_ref(), &home.service).await;
        matrix_server_runtime::server::doc_translation::start(state.store.as_ref(), &home.service)
            .await;
        library::start(state.store.as_ref(), &home.service, &state.hub).await;
    }
    matrix_server_runtime::server::session_supervisor::start(
        state,
        home.map(|opened| &opened.service),
    )
    .await;
    let service = home.map(|opened| &opened.service);
    principal::connect_acknowledgements(state.store.as_ref(), service).await;
    notifications::connect(state, service).await;
    // The Home has opened the ledger, or there is none.
    provider_accounts::controls::files_observed(&state.accounts);
    let home = home?;
    quota_actor::start(&state.accounts, &home.service).await;
    let mut effects = swarms::install(state, &home.service).await;
    effects.extend(automations::install(state, &home.service).await);
    let effects = notifications::handlers(effects, state);
    let mut effects =
        matrix_server_runtime::server::background_commands::start_effect::handlers(effects, state);
    if let Some(sessions) = &home.service.sessions {
        let floor = domains.as_ref().and_then(|domains| domains.ledger().1);
        let transcripts =
            matrix_server_runtime::transcript::import::Gate::new(floor.unwrap_or_default());
        effects = sessions.begin(state, effects, transcripts).await;
        if let Some(store) = &state.store {
            let actors = &state.session_maintenance.commands;
            library::settle_transfers(store, &home.service, &state.hub, actors).await;
        }
    }
    home.service
        .start_actors(effects, state.shutdown.clone())
        .await;
    if let Some(store) = state.store.clone() {
        let (stop, hub) = (state.shutdown.clone(), state.hub.clone());
        tokio::spawn(peer_notices::follow_moved_notices(hub, store, stop));
    }
    domains
}

fn product_auth_state(
    state: &AppState,
    setup: Arc<crate::admin::AdminSetupState>,
) -> ProductAuthState {
    ProductAuthState {
        service_config: state.service_config.clone(),
        hub: state.hub.clone(),
        store: state.store.clone(),
        rate_limits: Arc::new(crate::product_auth::AuthRateLimiter::default()),
        public_origins: state.public_origins.clone(),
        runtime_health: Some(state.runtime_health.clone()),
        persistence_health: state.persistence_health.clone(),
        runtime_router: Some(state.runtime_router.clone()),
        plugin_catalog: Some(state.plugin_catalog.clone()),
        plugin_storage: Some(state.plugin_storage.clone()),
        provider_catalog: Some(state.provider_catalog.clone()),
        passkeys: Arc::new(crate::passkey::PasskeyCeremonies::default()),
        setup,
        setup_lock: Arc::new(tokio::sync::Mutex::new(())),
        product_auth_enabled: state.product_auth_enabled,
        product_authentication: state.product_authentication.clone(),
        oidc_transactions: state.oidc_transactions.clone(),
        oidc_native_handoffs: state.oidc_native_handoffs.clone(),
        device_authorizations: state.device_authorizations.clone(),
        device_access: state.device_access.clone(),
        capacity_runtime: state.capacity_runtime.clone(),
    }
}

fn application_routes(state: &Arc<AppState>, mirror: Option<Mirror>) -> Router<Arc<AppState>> {
    Router::new()
        .merge(blueprints::routes(mirror))
        .merge(matrix_server_routes::platform_routes(state))
        .merge(matrix_server_routes::preference_routes())
        .merge(matrix_server_routes::provider_routes(state))
        .merge(matrix_server_routes::machine_routes(state))
        .merge(machine_api::owner_command::routes())
        .merge(matrix_server_routes::session_routes(state))
        .merge(matrix_server_routes::code_routes(state))
        .merge(matrix_server_agent_api::server::routes::product_routes())
        .merge(matrix_server_agent_api::server::routes::machine_post_edit_routes())
}

async fn serve_axum(
    (bind, home_config, home_work): (SocketAddr, Option<PathBuf>, HomeWork),
    data_dir: PathBuf,
    state: Arc<AppState>,
    stopping: Stopping,
    mirror: Option<Mirror>,
    intake_config: external_intake::Config,
    lifetime: &mut PersistenceLifetime,
) -> anyhow::Result<()> {
    startup_phases::done("runtime");
    let home = open_home_service(
        home_config.as_deref(),
        &state,
        lifetime.runs_session_actors(),
    )
    .await?;
    lifetime.connect_ledger(home.as_deref(), &state).await;
    home_domains::start_usage(
        state.store.as_ref(),
        &home_work.0,
        home.as_deref().map(|opened| &opened.service),
    )
    .await;
    let alarms = start_alarms(home.as_deref(), &state, home_work.2.clone()).await;
    let home_domains = start_home_actors(home.as_deref(), &state, home_work).await;
    let transcript_moves = home_domains.as_ref().and_then(|domains| {
        let (ledger, floor) = domains.ledger();
        transcript_moves::TranscriptMoves::new(&state, ledger, floor)
    });
    let session_moves = session_moves(&state, home.as_deref(), home_domains.as_ref()).await;
    agents::policy::install(&state);
    agents::startup(&state).await;
    provider_accounts::browser::install_observer(&state.accounts);
    standalone_browsers::start(&state.accounts);
    session_maintenance::start(&state);
    session_maintenance::crashed_workers::start(&state);
    session_reclaim::listen_for_wakes(&state);
    memory_reclaim::start(&state);
    let secure_transport = Arc::new(secure_transport::SecureTransport::new(
        state
            .store
            .clone()
            .context("Device authentication requires durable storage")?,
        state.public_origins.as_ref().clone(),
    )?);
    start_session_recovery(&state);
    let setup = prepare_admin_setup(&state, data_dir.clone()).await?;
    let auth_state = product_auth_state(&state, setup);
    let home_layer =
        middleware::from_fn_with_state((secure_transport.clone(), home.clone()), home_transport);
    let app = application_routes(&state, mirror)
        // Everything else: the separately deployed SPA, with index.html
        // fallback for client-side routes.
        .fallback(static_handler)
        .with_state(state.clone())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            enforce_product_api,
        ))
        .merge(product_auth_router(auth_state))
        .merge(external_intake::routes(external_intake::Service::new(
            Arc::clone(&state),
            intake_config,
        )))
        .layer(middleware::from_fn_with_state(
            secure_transport,
            secure_transport::enforce,
        ))
        .merge(home_admission_http::routes().layer(home_layer))
        .layer(web_compression())
        .layer(TraceLayer::new_for_http());

    lifetime.check_writer_ready()?;
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .with_context(|| format!("binding {bind}"))?;
    lifetime.check_writer_ready()?;
    tracing::info!(addr = %bind, "WS/HTTP listening");
    startup_phases::finish("routes");

    #[cfg(unix)]
    let local_operator = local_operator::start(
        &data_dir,
        Arc::clone(&state),
        home_domains,
        (transcript_moves.clone(), session_moves.clone()),
    )?;

    lifetime.spawn_native_gc(&state)?;
    // Start retention only once the HTTP/WS listener exists. Its first sweep
    // waits out the Machine/client reconnect grace instead of competing with
    // auth snapshots, Machine presence and bootstrap on startup's SQLite pool.
    let purge_task = spawn_purge_sweeper(
        state.store.as_ref(),
        &state.runtime_health,
        state.service_config.clone(),
    );

    // Converge signed automatic components and keep the Service-side Plugin
    // document fresh for as long as the Controller serves. A Controller with
    // neither configured simply finds nothing to do on each pass.
    let convergence_task = tokio::spawn(run_component_convergence(
        Arc::clone(&state),
        state.machine_snapshots.clone(),
        state.shutdown.clone(),
    ));

    // Aborted together once the server stops serving.
    let background_tasks = spawn_background_tasks(&state);
    let code_buffers = Arc::clone(&state.code_buffers);
    let result = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal(stopping))
    .await
    .context("axum serve");
    if home.is_some() {
        library::settle(state.store.as_ref(), &state.hub).await;
    }
    stop_moves(
        &state,
        transcript_moves.as_deref(),
        session_moves.as_deref(),
    )
    .await;
    alarms.stop().await;
    if let Some(home) = home
        && let Err(error) = home.shutdown().await
    {
        tracing::error!(%error, "Home admission shutdown failed");
    }
    lifetime.stop_native_gc().await?;
    #[cfg(unix)]
    local_operator.shutdown().await;
    if let Some(task) = purge_task {
        task.abort();
        let _ = task.await;
    }
    convergence_task.abort();
    for task in background_tasks {
        task.abort();
    }
    code_buffers.shutdown().await;
    result
}

/// These write to the ledger, so they end before it.
async fn stop_moves(
    state: &AppState,
    transcripts: Option<&transcript_moves::TranscriptMoves>,
    sessions: Option<&session_actor::service::runs::SessionMoves>,
) {
    if let Some(moves) = transcripts {
        moves.shutdown().await;
    }
    if let Some(moves) = sessions {
        moves.shutdown().await;
    }
    state.session_maintenance.births.shutdown().await;
}

/// None without the actors of the sessions.
async fn session_moves(
    state: &Arc<AppState>,
    home: Option<&home_admission_http::startup::OpenedHomeAdmission>,
    domains: Option<&Arc<home_domains::HomeDomains>>,
) -> Option<Arc<session_actor::service::runs::SessionMoves>> {
    let actors = Arc::clone(home?.service.sessions.as_ref()?);
    let (_, floor) = domains?.ledger();
    let floor = floor.unwrap_or_default();
    let transcripts = matrix_server_runtime::transcript::import::Gate::new(floor.clone());
    let gate = matrix_server_runtime::session_rows::Gate::new(floor);
    let births = &state.session_maintenance.births;
    births.install(Arc::clone(&actors), gate.clone(), transcripts);
    let returns = Arc::clone(&actors);
    if let Err(error) = session_actor::returning::Returns::begin(state, returns, gate.clone()).await
    {
        let error = format!("{error:#}");
        tracing::error!(error, "drafts do not move between actors and the Hub");
    }
    let state = Arc::clone(state);
    Some(session_actor::service::runs::SessionMoves::new(
        state, actors, gate,
    ))
}

fn spawn_background_tasks(
    state: &Arc<AppState>,
) -> impl IntoIterator<Item = tokio::task::JoinHandle<()>> {
    let adoption_state = Arc::clone(state);
    // Aborted together once the server stops serving.
    [
        tokio::spawn(peer_notices::recover(Arc::clone(state))),
        tokio::spawn(recover_session_agent_advances(Arc::clone(state))),
        tokio::spawn(session_provider_updates::run(Arc::clone(state))),
        tokio::spawn(execution::reconciler::run(Arc::clone(state))),
        tokio::spawn(run_generation_retention(Arc::clone(state))),
        tokio::spawn(async move {
            adopt_shared_provider_authentication(&adoption_state).await;
        }),
        tokio::spawn(session_trash::run_retention(Arc::clone(state))),
        tokio::spawn(matrix_server_runtime::server::session_tasks::observe(
            Arc::clone(state),
        )),
        tokio::spawn(provider_accounts::run_recovery(Arc::clone(&state.accounts))),
        tokio::spawn(run_usage_broadcast(Arc::clone(state))),
        tokio::spawn(superagent::run(Arc::clone(state))),
        tokio::spawn(provider_accounts::usage::run(Arc::clone(&state.accounts))),
        tokio::spawn(run_account_resets(Arc::clone(&state.accounts))),
        tokio::spawn(session_context::rollover::observe(Arc::clone(state))),
        tokio::spawn(session_context::settlement::run(Arc::clone(state))),
        tokio::spawn(background_commands::reconcile::run_reconciler(
            Arc::clone(state),
            state.shutdown.clone(),
        )),
        tokio::spawn(
            matrix_server_runtime::server::subagents::reconcile::run_reconciler(
                Arc::clone(state),
                state.shutdown.clone(),
            ),
        ),
        tokio::spawn(
            matrix_server_runtime::server::workflows::reconcile::run_reconciler(
                Arc::clone(state),
                state.shutdown.clone(),
            ),
        ),
        tokio::spawn(
            matrix_server_runtime::server::experiments_api::run_guardrail_watcher(
                Arc::clone(state),
                state.shutdown.clone(),
            ),
        ),
    ]
    .into_iter()
    .chain(evals::start(state))
}

#[cfg(test)]
mod auth_start_tests;
#[cfg(test)]
mod persistence_tests;
#[cfg(test)]
mod session_marks_tests;

fn automation_store(
    store: Option<crate::store::Store>,
    policy: Arc<crate::project_placement::RuntimeRestrictions>,
) -> Option<crate::store::Store> {
    store.map(|store| {
        store.with_automation_runtime_policy(move |provider, machine| {
            policy.allows_vendor_request(provider, machine)
        })
    })
}

fn web_compression() -> CompressionLayer {
    CompressionLayer::new().quality(tower_http::CompressionLevel::Fastest)
}

#[tokio::test]
async fn static_web_compression_uses_fast_brotli_and_gzip() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let asset = || async { "export const x = 'some repeated javascript text';\n".repeat(4096) };
    let app = Router::new()
        .route("/assets/app-abcd1234.js", axum::routing::get(asset))
        .layer(web_compression())
        .merge(
            Router::new()
                .route("/reference", axum::routing::get(asset))
                .layer(CompressionLayer::new().quality(tower_http::CompressionLevel::Fastest)),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let client = reqwest::Client::new();
    for coding in ["br", "gzip"] {
        let fetch = async |path: &str| {
            let response = client
                .get(format!("http://{addr}/{path}"))
                .header("accept-encoding", coding)
                .send()
                .await
                .unwrap();
            assert_eq!(response.headers()["content-encoding"], coding);
            response.bytes().await.unwrap()
        };
        assert_eq!(
            fetch("assets/app-abcd1234.js").await,
            fetch("reference").await
        );
    }
    server.abort();
    let _ = server.await;
}

type ExportTask = tokio::task::JoinHandle<anyhow::Result<()>>;
async fn start_portolan(
    args: &ServeArgs,
    store: &Option<crate::store::Store>,
    shutdown_rx: &watch::Receiver<bool>,
) -> anyhow::Result<(Option<Mirror>, Option<ExportTask>)> {
    let portolan = if let Some(root) = args.config_dir.as_deref() {
        Some(
            cowboy::portolan::mirror::Mirror::start(
                root,
                args.config_remote.as_deref(),
                args.config_defaults_owner.as_deref(),
                args.config_reconcile,
                matrix_server_runtime::server::agent_tools::previous_group,
                store
                    .clone()
                    .context("portolan requires persistent storage")?,
                shutdown_rx.clone(),
            )
            .await?,
        )
    } else {
        if let Some(db) = store {
            db.suspend_capture().await?;
        }
        None
    };
    Ok(portolan.unzip())
}
/// Stop what still runs beside the requests, all of it before the deadline.
async fn stop_tasks(
    stop: &stop_deadline::StopDeadline,
    exported: impl Future<Output = ()>,
    code_holdings_task: tokio::task::JoinHandle<()>,
    runtime_router: &RuntimeRouter,
    catalog_watcher: crate::plugin_catalog::CatalogWatcher,
    tasks: ControllerTasks,
) {
    stop.within(stop_deadline::SERVING, "portolan", exported)
        .await;
    code_holdings_task.abort();
    let _ = code_holdings_task.await;
    // Persistence closes after this; events consumed later would be
    // acknowledged but never stored.
    runtime_router.disconnect_all();
    let watcher = catalog_watcher.shutdown();
    let watched = stop.within(stop_deadline::TASKS, "Catalog observer", watcher);
    if let Some(Err(error)) = watched.await {
        tracing::error!(%error, "Catalog observer failed during shutdown");
    }
    tasks.shutdown(stop).await;
}

async fn finish_capture(task: Option<tokio::task::JoinHandle<()>>) {
    let captured = evals::join_capture(task);
    if (tokio::time::timeout(stop_deadline::CAPTURE, captured).await).is_err() {
        tracing::warn!("eval capture collector was cut at the stop");
    }
}

async fn finish_portolan(portolan: Option<ExportTask>, failed: bool) {
    if let Some(task) = portolan {
        if !task.is_finished() && failed {
            task.abort();
        }
        if !matches!(task.await, Ok(Ok(()))) {
            tracing::error!("portolan shutdown incomplete");
        }
    }
}
fn open_code_cache(args: &ServeArgs) -> anyhow::Result<crate::code_cache::CodeCache> {
    let code_cache =
        crate::code_cache::CodeCache::open(args.data_dir.join("code-cache"), args.code_cache_bytes)
            .map_err(anyhow::Error::msg)
            .context("opening code content cache")?;
    Ok(code_cache)
}
