use std::path::Path;
use std::sync::Arc;

use axum::{Extension, http::StatusCode};
use serde_json::{Value, json};

use crate::config::{Config, Handle, Scope};
use crate::core::{Hub, Inbound, Outbound, SessionOrigin, SessionRegistration};
use crate::machine_convergence::{
    ConvergenceFreeze, ConvergenceState, DesiredComponentSource, PluginDesiredSource,
};
use crate::server::agent_api_bridge::Invocation;
use crate::server::machine_connection::MachineSnapshots;
use crate::server::{
    AppState, AuthenticatedProductRequest, MachineControl, Observability, ProductPrincipal,
    RuntimeRouter, Supervisor, UsageService, WebPushService, client_ws, provider_accounts,
    session_tasks, state::AppStateInputs, subagents,
};
use crate::store::subagents::{
    AdmitSubagentStart, AdmitSubagentStartOutcome, AdmitSubagentTurn, AdmitSubagentTurnOutcome,
    SettleSubagentTurn, SubagentState, SubagentStopTarget, SubagentTurnState,
    SubagentWorkspaceMode,
};
use crate::store::{ProductUser, Store};

const OWNER: &str = "11111111111111111111111111111111";
const PARENT: &str = "sess-stop-parent";
const CHILD: &str = "sess-stop-child";
const SUBAGENT: &str = "sub-22222222222222222222222222222222";
const MACHINE: &str = "hawk";

pub(crate) async fn app_state(store: Store, data: &Path) -> Arc<AppState> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let hub = Hub::new();
    let service = crate::service_identity::load_or_create(data).unwrap();
    let service_id = service.as_str().to_owned();
    let machine_control = Arc::new(MachineControl::new(service));
    let runtime_router = RuntimeRouter::new();
    let service_config = Handle::new(Config::defaults(Scope::Service));
    let plugin_catalog = Arc::new(crate::plugin_catalog::PluginCatalog::open(data, None).unwrap());
    let desired_components = Arc::new(DesiredComponentSource::load(None, 0).unwrap());
    let component_convergence = Arc::new(ConvergenceState::default());
    let convergence_freeze = Arc::new(ConvergenceFreeze::new(data));
    let desired_plugins = Arc::new(PluginDesiredSource::new(data));
    let machine_snapshots = MachineSnapshots {
        store: Some(store.clone()),
        hub: hub.clone(),
        machine_control: Arc::clone(&machine_control),
        runtime_router: Arc::clone(&runtime_router),
        desired_components: Arc::clone(&desired_components),
        component_convergence: Arc::clone(&component_convergence),
        convergence_freeze: Arc::clone(&convergence_freeze),
        desired_plugins: Arc::clone(&desired_plugins),
        product_auth_enabled: true,
        revision: Arc::default(),
        service_config: service_config.clone(),
    };
    AppState::build(AppStateInputs {
        service_id: service_id.clone(),
        service_config_path: Scope::Service.path_in(data),
        service_config,
        supervisor: Arc::new(Supervisor::new(
            hub.clone(),
            data.to_path_buf(),
            0,
            Arc::clone(&runtime_router),
        )),
        hub,
        store: Some(store.clone()),
        persistence_health: None,
        shutdown: tokio::sync::watch::channel(false).1,
        runtime_health: Arc::default(),
        runtime_router,
        machine_control,
        machine_snapshots,
        plugin_storage: store.plugin_storage(plugin_catalog.plugin_dir.clone()),
        provider_catalog: Arc::new(
            crate::provider_catalog::ProviderCatalog::open(data, Arc::clone(&plugin_catalog))
                .unwrap(),
        ),
        plugin_catalog,
        provider_auth: provider_accounts::retirement::open_provider_auth(data).unwrap(),
        telemetry_binding_fence: crate::telemetry_binding::LegacyFence::recover(None, &service_id)
            .await
            .unwrap(),
        telemetry_writer_admission: None,
        plugin_lifecycle_fences: Arc::default(),
        desired_machine_components: desired_components,
        component_convergence,
        convergence_freeze,
        desired_machine_plugins: desired_plugins,
        web_root: data.join("web"),
        usage: UsageService::new(Some(store), None),
        code_cache: crate::code_cache::CodeCache::open(data.join("code-cache"), 1_000_000).unwrap(),
        code_navigation_admission: false,
        project_placement: crate::project_placement::Store::new(data, None).unwrap(),
        colocated_machines: Default::default(),
        allow_colocated_trusted_unattended: false,
        zed_adapter_socket: None,
        observability: Observability::start(None, crate::logs::Fanout(Vec::new()), None),
        ui_logs: crate::ui_logs::UiLogWriter::disabled(),
        web_push: WebPushService::open(data).unwrap(),
        product_auth_enabled: true,
        product_authentication: Arc::new(crate::auth_plugins::ProductAuthentication::disabled()),
        agent_api: Arc::new(matrix_server_agent_api::server::agent_api::Bridge),
    })
}

async fn register_sessions(hub: &Hub, store: &Store) {
    store
        .insert_user(&ProductUser {
            id: OWNER.into(),
            username: "stop-test-owner".into(),
            password_algo: "disabled".into(),
            password_hash: "!test-login-disabled".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
            disabled_at_ms: None,
        })
        .await
        .unwrap();
    for id in [PARENT, CHILD] {
        hub.create_session(SessionRegistration {
            id: id.into(),
            provider: "antigravity".into(),
            provider_version: "1.0.0".into(),
            provider_generation_digest: "fixture".into(),
            provider_account_id: Default::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: MACHINE.into(),
            workspace_id: Some("test-workspace".into()),
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: None,
            cwd: "/tmp/stop-fixture".into(),
            title: "Stop fixture".into(),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: Some(OWNER.into()),
            owner_username: None,
        });
        store
            .insert_session(&hub.session_info(id).unwrap().meta)
            .await
            .unwrap();
    }
}

async fn start_subagent(store: &Store) {
    let start = store
        .admit_subagent_start(AdmitSubagentStart {
            subagent_id: SUBAGENT.into(),
            parent_session_id: PARENT.into(),
            child_session_id: CHILD.into(),
            operation_id: "start-first".into(),
            args_hash: "first-args".into(),
            owner_user_id: OWNER.into(),
            provider_account_id: String::new(),
            runtime_machine_id: MACHINE.into(),
            target_machine_id: MACHINE.into(),
            type_name: "research".into(),
            role: "Inspect".into(),
            workspace_mode: SubagentWorkspaceMode::Branch,
            model: None,
            enable_write_tools: true,
            enable_mcp_tools: false,
            prompt_preview: "First".into(),
            clear_generation: 0,
            now_ms: 2,
        })
        .await
        .unwrap();
    assert!(matches!(start, AdmitSubagentStartOutcome::Admitted(_)));
    store
        .mark_subagent_running(SUBAGENT, 1, Some("/tmp/child-fixture"), None, 6)
        .await
        .unwrap()
        .unwrap();
    record_turn_delivery(store, 1).await;
}

async fn record_turn_delivery(store: &Store, seq: i64) {
    store
        .record_subagent_turn_delivery(
            CHILD,
            &format!("subagent-turn:{SUBAGENT}:{seq}"),
            "worker-1",
            &format!("turn-{seq}"),
        )
        .await
        .unwrap();
}

async fn advance_child(store: &Store) {
    store
        .settle_subagent_turn(SettleSubagentTurn {
            subagent_id: SUBAGENT.into(),
            expected_turn_seq: 1,
            next_session_state: SubagentState::Idle,
            turn_state: SubagentTurnState::Completed,
            report: None,
            error: None,
            notice_text: None,
            current_parent_clear_generation: 0,
            now_ms: 7,
        })
        .await
        .unwrap()
        .unwrap();
    let second = store
        .admit_subagent_turn(AdmitSubagentTurn {
            parent_session_id: PARENT.into(),
            subagent_id: SUBAGENT.into(),
            operation_id: "start-second".into(),
            args_hash: "second-args".into(),
            prompt_preview: "Second".into(),
            now_ms: 8,
        })
        .await
        .unwrap();
    assert!(matches!(second, AdmitSubagentTurnOutcome::Admitted { .. }));
    record_turn_delivery(store, 2).await;
}

async fn http_stop(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    target: &SubagentStopTarget,
) {
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let address = listener.local_addr().unwrap();
    let router = session_tasks::routes()
        .with_state(Arc::clone(state))
        .layer(Extension(auth.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let reply = reqwest::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .unwrap()
        .post(format!(
            "http://{address}/api/sessions/{PARENT}/tasks/tier_b_durable:{SUBAGENT}:1/stop"
        ))
        .json(&json!({"expected_target": target, "operation_id": "stop-http"}))
        .send()
        .await
        .unwrap();
    assert_eq!(reply.status(), StatusCode::CONFLICT);
    let payload: Value = reply.json().await.unwrap();
    assert_eq!(payload["status"], "stale");
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}

async fn ws_stop(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    target: &SubagentStopTarget,
) {
    for target in [Some(target.clone()), None] {
        let message = serde_json::to_string(&Inbound::CancelSubagent {
            session_id: PARENT.into(),
            subagent_session_id: SUBAGENT.into(),
            expected_target: target,
            operation_id: Some("stop-ws".into()),
        })
        .unwrap();
        let mut frames = state.hub.subscribe();
        assert!(
            !client_ws::handle_command(
                state,
                &auth.principal,
                &auth.caller,
                &message,
                &mut Default::default(),
                None,
            )
            .await
        );
        let frame = frames.try_recv().unwrap();
        assert!(
            matches!(frame.outbound(), Outbound::Error { session_id: Some(id), message }
            if id == PARENT && message.starts_with("command failed: stale:")),
            "{frame:?}"
        );
    }
}

async fn mcp_stop(state: &Arc<AppState>, store: Store, target: &SubagentStopTarget) {
    let parent = state.hub.session_info(PARENT).unwrap().meta;
    let ledger =
        crate::managed_calls::service::Ledger::for_parent(store, &state.service_id, &parent)
            .unwrap();
    let reply = state
        .agent_api
        .invoke(
            state,
            &parent,
            &ledger,
            "subagents.stop",
            json!({"expected_target": target, "subagent_id": SUBAGENT}),
            Some("stop-mcp"),
            Invocation {
                clear_epoch: None,
                grant_id: "stop-fixture-grant".into(),
                worker_epoch: None,
                peer_wait_ms: 0,
                peer_wait_supported: false,
            },
        )
        .await;
    assert_eq!(reply["error"]["code"], "stale", "{reply}");
}

async fn turn_scoped_stop_entrypoints(url: &str) {
    let scratch = tempfile::tempdir().unwrap();
    let store = Store::connect(url, scratch.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let state = app_state(store.clone(), scratch.path()).await;
    register_sessions(&state.hub, &store).await;
    start_subagent(&store).await;
    let target = store
        .subagent_turn(SUBAGENT, 1)
        .await
        .unwrap()
        .unwrap()
        .stop_target()
        .unwrap();
    let mut plan_stops = subagents::plan_mode_stop_requests(&store, PARENT).await;
    assert_eq!(plan_stops.len(), 1);
    advance_child(&store).await;

    let auth = AuthenticatedProductRequest {
        principal: ProductPrincipal {
            user_id: OWNER.into(),
            username: "stop-test-owner".into(),
            role: crate::admin::AdminRole::Owner,
        },
        caller: crate::prompt_origin::RequestCaller::Person,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    };
    http_stop(&state, &auth, &target).await;
    ws_stop(&state, &auth, &target).await;
    mcp_stop(&state, store.clone(), &target).await;
    assert_eq!(
        plan_stops
            .pop()
            .unwrap()
            .request(&state)
            .await
            .unwrap_err()
            .code,
        "stale"
    );

    let current = store.subagent_turn(SUBAGENT, 2).await.unwrap().unwrap();
    assert_eq!(current.state, SubagentTurnState::Running);
    assert_eq!(current.delivery_turn_id.as_deref(), Some("turn-2"));
    assert_eq!(current.cancel_operation_id, None);
    assert_eq!(current.cancel_state, None);
    state.observability.drain().await;
}

#[tokio::test]
async fn sqlite_turn_scoped_stop_entrypoints() {
    turn_scoped_stop_entrypoints("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres"]
async fn postgres_turn_scoped_stop_entrypoints() {
    turn_scoped_stop_entrypoints(&std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap()).await;
}

mod promotion_tests {
    use super::*;
    use crate::admin::AdminRole;
    use crate::provider_account::{NativeIdentity, NativeProfileReceipt, ProviderAccountId};
    use crate::store::provider_accounts::{
        Change, Mutation, MutationResult,
        logins::{DispatchScope, NativeCompletion, Request as LoginRequest},
        portable::SignInLogin,
    };

    async fn seed_promotion(store: &Store, operation: &str) -> ProviderAccountId {
        let MutationResult::Applied(created) = store
            .mutate_provider_accounts(
                OWNER,
                "create-promotion",
                &Mutation {
                    expected_revision: 0,
                    change: Change::Create {
                        provider_id: "antigravity".into(),
                        label: "fixture".into(),
                    },
                },
            )
            .await
            .unwrap()
        else {
            panic!("create")
        };
        let id = created.account_id;
        // Synthetic enrollment, login receipt, and vault commit evidence.
        // The replay tests have no connected Machine or live credential.
        let public = "CAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAg=";
        let token = store
            .create_machine_enrollment(MACHINE, MACHINE, 60)
            .await
            .unwrap();
        store
            .consume_machine_enrollment(&token, &format!("ssh-ed25519 {public}"), public)
            .await
            .unwrap();
        let input = |method: &str| LoginRequest {
            account_id: id.clone(),
            machine_id: MACHINE.into(),
            method: method.into(),
            provider_version: "1".into(),
            generation_digest: "fixture".into(),
        };
        let claim = store
            .claim_native_provider_login(OWNER, "native", &input("google-subscription"))
            .await
            .unwrap();
        let fingerprint = crate::admin::hex_sha256(public.as_bytes());
        let scope = DispatchScope {
            registry_revision: created.registry.revision,
            recipient_fingerprint: fingerprint.clone(),
        };
        store
            .with_provider_login_dispatch(OWNER, "native", &claim, &scope, || Ok(()))
            .await
            .unwrap();
        let source = NativeCompletion {
            machine_id: MACHINE.into(),
            recipient_fingerprint: fingerprint,
            profile: NativeProfileReceipt {
                account_id: id.clone(),
                provider_id: "antigravity".into(),
                request_id: claim.receipt.request_id,
                generation: 1,
                provider_version: "1".into(),
                generation_digest: "fixture".into(),
                method: "google-subscription".into(),
                auth_contract_fingerprint: "fixture".into(),
                identity: NativeIdentity {
                    authority: "google".into(),
                    subject: id.as_str().into(),
                    tenant: None,
                },
            },
        };
        store
            .record_native_login_completion(OWNER, "native", &source)
            .await
            .unwrap();
        store
            .bind_native_login_identity(OWNER, "native", &source, created.registry.revision)
            .await
            .unwrap();
        let operation = format!(
            "promote-native-{}",
            crate::admin::hex_sha256(operation.as_bytes())
        );
        let claim = store
            .claim_native_promotion(OWNER, &operation, &input("google-account"))
            .await
            .unwrap();
        let scope = DispatchScope {
            registry_revision: store.provider_accounts(OWNER).await.unwrap().revision,
            ..scope
        };
        store
            .with_provider_login_dispatch(OWNER, &operation, &claim, &scope, || Ok(()))
            .await
            .unwrap();
        store
            .commit_native_promotion(
                OWNER,
                &id,
                (
                    SignInLogin {
                        request_id: &claim.receipt.request_id,
                        machine_id: MACHINE,
                    },
                    &source,
                ),
                || Ok(()),
                |floor| Ok(((), floor + 1)),
            )
            .await
            .unwrap();
        id
    }

    async fn http_promote(
        state: &Arc<AppState>,
        account: &ProviderAccountId,
        operation: &str,
        role: AdminRole,
        machine: &str,
    ) -> (StatusCode, Value) {
        let auth = AuthenticatedProductRequest {
            principal: ProductPrincipal {
                user_id: OWNER.into(),
                username: "stop-test-owner".into(),
                role,
            },
            caller: crate::prompt_origin::RequestCaller::Person,
            cookie_session: None,
            device_identity: None,
            permissions: None,
        };
        let routes = matrix_server_routes::provider_routes(state).with_state(state.clone());
        crate::server::AccountTestClient::new(routes, auth)
            .await
            .send(
                "POST",
                &format!(
                    "/api/provider-accounts/{}/promote-native-login",
                    account.as_str()
                ),
                json!({"operation":operation,"machine_id":machine}),
            )
            .await
    }

    #[tokio::test]
    async fn antigravity_http_promote_and_accounts_promote_native_login_are_owner_only_and_replay()
    {
        let scratch = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", scratch.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let state = app_state(store.clone(), scratch.path()).await;
        register_sessions(&state.hub, &store).await;
        let operation = "promote-once";
        // MCP names its operation by parent session. Replay that same
        // durable operation over HTTP as well.
        let scoped = format!(
            "agent-{}",
            crate::admin::hex_sha256(&serde_json::to_vec(&(PARENT, operation)).unwrap())
        );
        let account = seed_promotion(&store, &scoped).await;
        let parent = state.hub.session_info(PARENT).unwrap().meta;
        let ledger = crate::managed_calls::service::Ledger::for_parent(
            store.clone(),
            &state.service_id,
            &parent,
        )
        .unwrap();
        let call = |action: &'static str, args: Value| {
            state.agent_api.invoke(
                &state,
                &parent,
                &ledger,
                action,
                args,
                (action != "receipts.get").then_some(operation),
                Invocation {
                    clear_epoch: None,
                    grant_id: "promotion-fixture-grant".into(),
                    worker_epoch: None,
                    peer_wait_ms: 0,
                    peer_wait_supported: false,
                },
            )
        };
        let args = json!({"account_id":account,"machine_id":MACHINE});
        let expected = json!({"status":"committed","account_id":account,"machine_id":MACHINE,"provider_id":"antigravity","vault_generation":2});
        for role in [
            AdminRole::Operator,
            AdminRole::Viewer,
            AdminRole::Owner,
            AdminRole::Owner,
            AdminRole::Operator,
        ] {
            state.hub.load_settings(vec![(
                crate::admin::PERMISSIONS_SETTING.into(),
                json!({"default_role":role}),
            )]);
            let (status, body) = http_promote(&state, &account, &scoped, role, MACHINE).await;
            let result = call("accounts.promote_native_login", args.clone()).await;
            let receipt = call(
                "receipts.get",
                json!({"domain":"promotions","operation":operation}),
            )
            .await;
            assert_eq!(result["error"]["code"], "owner_only_preference", "{result}");
            if role == AdminRole::Owner {
                assert_eq!(status, StatusCode::OK);
                assert_eq!(body, expected);
                assert_eq!(receipt["value"], expected, "{receipt}");
            } else {
                assert_eq!(status, StatusCode::FORBIDDEN);
                assert_eq!(body["error"]["code"], "permission_denied");
                assert_eq!(receipt["error"]["code"], "permission_denied", "{receipt}");
            }
        }
        let (status, body) =
            http_promote(&state, &account, &scoped, AdminRole::Owner, "different").await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["error"]["code"], "operation_reused");
        assert_eq!(
            store.first_vault_sign_in(OWNER, &account).await.unwrap(),
            Some(2)
        );
    }
}

#[tokio::test]
async fn mounted_provider_auth_alias_caller_matrix() {
    use crate::machine_protocol::{MachineCommand, MachineEvent};
    use crate::server::{AccountTestClient, capability_exposure::test_support::Fixture};
    for pins in [vec![], vec!["claude-code=ovh".into()]] {
        let fixture = Fixture::with_pins(
            Arc::new(matrix_server_agent_api::server::agent_api::Bridge),
            Hub::new(),
            "provider-test",
            None,
            None,
            &pins,
        )
        .await;
        let state = &fixture.state;
        let routes = matrix_server_routes::provider_routes(state).with_state(state.clone());
        let (tx, mut commands) = tokio::sync::mpsc::unbounded_channel();
        let connection = state.machine_control.install(
            "hawk".into(),
            "epoch".into(),
            false,
            crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
            tx,
        );
        let event = |id: &str| MachineEvent::CommandResult {
            request_id: id.into(),
            accepted: true,
            detail: None,
            busy: None,
        };
        for id in ["request", "foreign"] {
            state.machine_control.record_remote(&connection, event(id));
        }
        for (auth, person) in crate::server::account_caller_cases() {
            let client = AccountTestClient::new(routes.clone(), auth).await;
            for alias in ["providers", "plugins"] {
                for (method, suffix, body, protected) in [
                    (
                        "POST",
                        "/start",
                        json!({"machine_id":"hawk","provider_version":"1","generation_digest":"digest","method":"native"}),
                        true,
                    ),
                    ("POST", "/request", json!({"code":"fixture"}), true),
                    ("POST", "", json!({"method":"native","values":{}}), true),
                    ("DELETE", "", Value::Null, true),
                    ("GET", "/request", Value::Null, false),
                    ("DELETE", "/request", Value::Null, false),
                ] {
                    let uri = format!("/api/{alias}/claude-code/auth{suffix}");
                    // Even a valid, active owner request must never forward an agent's code.
                    let active = suffix == "/request";
                    if active {
                        state.provider_auth_executors.lock().insert(
                            "request".into(),
                            crate::server::ProviderAuthExecutor {
                                native_login: None,
                                named_login: None,
                                cancel_requested: false,
                                owner_user_id: "owner".into(),
                                account_id: Default::default(),
                                machine_id: "hawk".into(),
                                connection: connection.clone(),
                                provider_id: "claude-code".into(),
                                provider_version: "1".into(),
                                generation_digest: "digest".into(),
                                auth_contract_fingerprint: "fixture".into(),
                                auth_method: "native".into(),
                                expected_generation: 0,
                                promotion_started: false,
                                expires_at_ms: i64::MAX,
                            },
                        );
                    }
                    let (status, value) = client.send(method, &uri, body).await;
                    if protected && !person {
                        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
                        assert_eq!(value["error"]["code"], "owner_only_preference");
                    } else if active {
                        match method {
                            "GET" => {
                                assert_eq!(status, StatusCode::OK);
                                assert_eq!(
                                    value,
                                    json!({"request_id":"request","events":[event("request")]})
                                );
                            }
                            "POST" => {
                                assert_eq!(status, StatusCode::ACCEPTED);
                                assert!(
                                    matches!(commands.try_recv().unwrap(), MachineCommand::SubmitLoginCode{request_id,code} if request_id=="request" && code=="fixture")
                                );
                            }
                            "DELETE" => {
                                assert_eq!(status, StatusCode::ACCEPTED);
                                assert!(
                                    matches!(commands.try_recv().unwrap(), MachineCommand::CancelLogin{request_id} if request_id=="request")
                                );
                            }
                            _ => unreachable!(),
                        }
                    } else {
                        // No live release or credentials. Require the exact domain
                        // check that follows authorization without starting login.
                        assert_eq!(status, StatusCode::BAD_REQUEST);
                        let expected = match (method, suffix) {
                            ("POST", "/start") => "Provider release is not in the Catalog",
                            ("POST", "") => provider_accounts::retirement::LOGIN_RETIRED,
                            ("DELETE", "") => {
                                "Provider is not authenticated at Matrix Service scope"
                            }
                            _ => unreachable!(),
                        };
                        assert_eq!(value, expected);
                    }
                    if active && method != "DELETE" {
                        let executor = state
                            .provider_auth_executors
                            .lock()
                            .remove("request")
                            .unwrap();
                        assert!(executor.active(&state.machine_control, 1));
                    }
                    assert!(matches!(
                        commands.try_recv(),
                        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
                    ));
                    assert!(state.provider_auth_executors.lock().is_empty());
                    assert_eq!(
                        state.supervisor.runtime_allowed("claude-code", "ovh"),
                        !pins.is_empty()
                    );
                    assert!(!state.supervisor.runtime_allowed("claude-code", "hawk"));
                }
            }
        }
    }
}
