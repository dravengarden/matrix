use super::*;
use std::collections::BTreeSet;

#[test]
fn review_open_uses_owned_sync_tabs_and_original_operation() {
    let hub = crate::core::Hub::new();
    fixture(&hub, "own", Some("owner"), false);
    let input = json!({"session_id":"own","path":"docs/design.md"});
    let command = command_value("sessions.review_open", &input, "open-doc").unwrap();
    assert_eq!(
        command,
        json!({"type":"sync","state":"mobile-review:own","name":"open","args":{"path":"docs/design.md","reveal":true},"id":"open-doc"})
    );
    for _ in 0..2 {
        hub.sync_apply(
            "mobile-review:own",
            "open-doc".into(),
            "open",
            &command["args"],
        )
        .unwrap();
    }
    let state = hub.sync_value("mobile-review:own");
    assert_eq!(state["active"], "docs/design.md");
    assert_eq!(state["mode"], "files");
    assert_eq!(state["tabs"].as_array().unwrap().len(), 1);
    assert_eq!(state["open_revision"], 1);
    assert_eq!(state["reveal_revision"], 1);
    hub.sync_apply(
        "mobile-review:own",
        "reopen-doc".into(),
        "open",
        &command["args"],
    )
    .unwrap();
    assert_eq!(hub.sync_value("mobile-review:own")["reveal_revision"], 2);
    for path in ["../secret", "/etc/passwd", "docs/../../secret"] {
        assert!(
            hub.sync_apply(
                "mobile-review:own",
                format!("invalid-{path}"),
                "open",
                &json!({"path":path})
            )
            .is_err()
        );
    }
    assert_eq!(
        hub.sync_value("mobile-review:own")["active"],
        "docs/design.md"
    );
    for input in [
        json!({"path":"README.md"}),
        json!({"session_id":"own"}),
        json!({"session_id":"own","path":"README.md","state":"foreign"}),
        json!({"session_id":"own","path":"README.md","line":0}),
        json!({"session_id":"own","path":"README.md","line":"12"}),
    ] {
        assert!(command_value("sessions.review_open", &input, "bad").is_err());
    }
}

#[test]
fn review_open_line_is_bound_to_its_reveal() {
    let hub = crate::core::Hub::new();
    fixture(&hub, "own", Some("owner"), false);
    let input = json!({"session_id":"own","path":"src/lib.rs","line":42});
    let command = command_value("sessions.review_open", &input, "open-line").unwrap();
    assert_eq!(
        command["args"],
        json!({"path":"src/lib.rs","reveal":true,"line":42})
    );
    hub.sync_apply(
        "mobile-review:own",
        "open-line".into(),
        "open",
        &command["args"],
    )
    .unwrap();
    let state = hub.sync_value("mobile-review:own");
    assert_eq!(
        state["reveal"],
        json!({"path":"src/lib.rs","line":42,"revision":state["reveal_revision"]})
    );
    // A plain open moves `active` but leaves the reveal it did not make.
    hub.sync_apply(
        "mobile-review:own",
        "browse".into(),
        "open",
        &json!({"path":"README.md"}),
    )
    .unwrap();
    let state = hub.sync_value("mobile-review:own");
    assert_eq!(
        (state["active"].as_str(), state["reveal"]["path"].as_str()),
        (Some("README.md"), Some("src/lib.rs"))
    );
    assert!(
        hub.sync_apply(
            "mobile-review:own",
            "no-reveal".into(),
            "open",
            &json!({"path":"a.rs","line":3})
        )
        .is_err()
    );
}

#[tokio::test]
async fn slow_admitted_writer_survives_the_short_submission_reply() {
    let (release, blocked) = tokio::sync::oneshot::channel::<()>();
    let (written, completed) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        blocked.await.unwrap();
        written.send(true).unwrap();
        Ok(json!({"status":"accepted"}))
    });
    let pending = json!({"status":"pending","outcome":"unknown","domain_operation":"original"});
    assert_eq!(
        submission_reply(task, pending.clone(), Duration::from_millis(1))
            .await
            .unwrap(),
        pending
    );
    release.send(()).unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(1), completed)
            .await
            .unwrap()
            .unwrap()
    );
}

#[test]
fn product_api_and_commands_must_be_covered_or_have_an_owned_exception() {
    let mut coverage: Value = serde_json::from_str(include_str!(
        "../../../../../contracts/agent-api-coverage.json"
    ))
    .unwrap();
    for (handler, operation) in [
        ("agent_api::query::product_query", "matrix.query"),
        ("list", "ci.fleet_state"),
        ("status", "ci.fleet_state"),
        ("fleet", "ci.fleet_state"),
        ("submit", "ci.change_submit"),
        ("revise", "ci.change_revise"),
        ("withdraw", "ci.change_withdraw"),
        ("bundle", "ci.bundle_submit"),
    ] {
        assert!(
            coverage["http"]
                .as_object_mut()
                .unwrap()
                .insert(handler.into(), json!(operation))
                .is_none()
        );
    }
    coverage["merged_routers"]["ci_routes::routes"] = json!("ci.fleet_state");
    // Portolan reviews are bound to the interactive owner's browser. The
    // Controller cannot substitute an Agent session for that confirmation.
    assert!(
        coverage["merged_routers"]
            .as_object_mut()
            .unwrap()
            .insert(
                "blueprints::routes".into(),
                json!("exception: Controller Portolan checkout and approval require a private interactive owner browser and fresh step-up for earlier deletion")
            )
            .is_none()
    );
    // The Agents router owns its read adapters and person-only writes.
    assert!(
        coverage["merged_routers"]
            .as_object_mut()
            .unwrap()
            .insert("agents::routes".into(), json!("agents.list"))
            .is_none()
    );
    let app = include_str!("../../../../server/src/server.rs")
        .split("    let app = Router::new()")
        .nth(1)
        .unwrap()
        .split("    let listener =")
        .next()
        .unwrap();
    // The route table is split across domain crates so Axum monomorphization
    // compiles off the critical path; serve_axum merges them with layers.
    let server = &format!(
        "{}{}{}{}{}{}{app}",
        include_str!("../../../../server-routes/src/lib.rs"),
        include_str!("../../../../server-accounts/src/server/routes.rs"),
        include_str!("../../../../server-code/src/server/routes.rs"),
        include_str!("../../../../server-plugins/src/server/routes.rs"),
        include_str!("../ci_routes.rs"),
        include_str!("../routes.rs"),
    );
    let pattern =
        regex::Regex::new(r"\b(?:get|post|put|patch|delete|any)\(\s*([a-z_][a-zA-Z0-9_:]*)\s*\)")
            .unwrap();
    let handlers: BTreeSet<_> = pattern
        .captures_iter(server)
        .map(|m| m[1].to_owned())
        .collect();
    let core = include_str!("../../../../../src/core.rs")
        .split("pub enum Inbound {")
        .nth(1)
        .unwrap()
        .split("pub enum Outbound")
        .next()
        .unwrap();
    let pattern = regex::Regex::new(r"(?m)^    ([A-Z][a-zA-Z0-9_]+)(?:\s*[\{,])").unwrap();
    let commands: BTreeSet<_> = pattern
        .captures_iter(core)
        .map(|m| m[1].to_owned())
        .collect();
    let pattern = regex::Regex::new(r"\.merge\(([a-z_:]+)\(").unwrap();
    let merges: BTreeSet<_> = pattern
        .captures_iter(server)
        .map(|m| m[1].to_owned())
        .filter(|name| {
            !name.starts_with("routes::")
                && !name.starts_with("matrix_server_routes::")
                && !name.starts_with("matrix_server_accounts::")
                && !name.starts_with("matrix_server_code::")
                && !name.starts_with("matrix_server_plugins::")
                && !name.starts_with("matrix_server_agent_api::")
        })
        .collect();
    for (surface, actual) in [
        ("http", handlers),
        ("websocket", commands),
        ("merged_routers", merges),
    ] {
        let entries = coverage[surface].as_object().unwrap();
        assert_eq!(
            actual,
            entries.keys().cloned().collect(),
            "unclassified or stale {surface} capability"
        );
        for (name, target) in entries {
            let target = target.as_str().unwrap();
            assert!(
                catalog::find(target).is_some()
                    // Query has its own typed overloads and batches across the
                    // private broker barrier. It is not a control.read verb.
                    || (target == "matrix.query"
                        && include_str!("blitz_sdk.js").contains("query: ast => pull(ast)")
                        && include_str!("blitz_sdk.js").contains(r#"call("query.batch","#)
                        && include_str!("../agent_api.rs").contains(r#""query.batch" => query::batch"#))
                    || crate::agent_api::READ_OPERATIONS.contains(&target)
                    || crate::agent_api::INVOKE_OPERATIONS.contains(&target)
                    || (target.starts_with("exception:") && target.len() > 50),
                "{surface}/{name}: missing MCP operation or concrete owner exception"
            );
        }
    }
}

#[test]
fn adapter_paths_retain_the_product_route_and_permission_policy() {
    let server = concat!(
        include_str!("../../../../server-runtime/src/server/agents.rs"),
        include_str!("../../../../server/src/server.rs"),
        include_str!("../../../../server-routes/src/lib.rs"),
        include_str!("../../../../server-accounts/src/server/routes.rs"),
        include_str!("../../../../server-code/src/server/routes.rs"),
        include_str!("../../../../server-plugins/src/server/routes.rs"),
        include_str!("../ci_routes.rs"),
        include_str!("../routes.rs")
    );
    let parameters = regex::Regex::new(r"\{[a-z_]+\}").unwrap();
    let root = parameters.replace_all(server, "{id}");
    let principal = |role| crate::product_auth::ProductPrincipal {
        user_id: "owner".into(),
        username: "owner".into(),
        role,
    };
    for op in catalog::OPERATIONS {
        let Some((method, path)) = substate_routes::route_meta(op.name) else {
            continue;
        };
        let normalized = parameters.replace_all(path, "{id}");
        assert!(
            root.contains(&format!("\"{normalized}\"")),
            "unregistered path {path}"
        );
        let path = parameters.replace_all(path, "target");
        assert!(
            route_permission(
                op.name,
                &principal(AdminRole::Owner),
                &method.parse().unwrap(),
                &path
            )
            .is_ok(),
            "owner can't call {}",
            op.name
        );
    }
    for (name, path) in [
        ("plugins.operations", "/api/machines/m/plugins/p/operations"),
        (
            "plugins.history",
            "/api/machines/m/plugins/p/lifecycle-history",
        ),
        ("machines.durable_state", "/api/machines/m/durable-state"),
        ("diagnostics.log", "/api/logs/log"),
        ("diagnostics.upgrade_overview", "/api/upgrades/overview"),
        (
            "diagnostics.observability_overview",
            "/api/observability/overview",
        ),
        (
            "diagnostics.ui_anomalies",
            "/api/observability/ui-anomalies",
        ),
    ] {
        assert!(route_permission(name, &principal(AdminRole::Viewer), &Method::GET, path).is_err());
        assert!(
            route_permission(name, &principal(AdminRole::Operator), &Method::GET, path).is_ok()
        );
    }
    assert!(
        route_permission(
            "tools.defaults_set",
            &principal(AdminRole::Operator),
            &Method::PUT,
            "/api/agent-tools/codex"
        )
        .is_err()
    );
    assert!(
        route_permission(
            "arbitrary",
            &principal(AdminRole::Owner),
            &Method::POST,
            "/api/admin/accounts"
        )
        .is_err()
    );
}

fn fixture(hub: &crate::core::Hub, id: &str, owner: Option<&str>, system: bool) -> SessionMeta {
    hub.create_session(crate::core::SessionRegistration {
        id: id.into(),
        provider: "codex".into(),
        provider_account_id: Default::default(),
        provider_version: "1".into(),
        provider_generation_digest: "generation".into(),
        provider_auth_generation: None,
        provider_behavior: None,
        machine_id: "machine".into(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: None,
        cwd: "/worktree".into(),
        title: id.into(),
        origin: crate::core::SessionOrigin::Web,
        system,
        owner_user_id: owner.map(str::to_owned),
        owner_username: None,
    });
    hub.session_info(id).unwrap().meta
}

fn delegation_session(
    hub: &crate::core::Hub,
    id: &str,
    provider: &str,
    binding: crate::execution_environment::ExecutionBinding,
) -> SessionMeta {
    let runtime = binding
        .preparation()
        .map(|intent| intent.runtime)
        .unwrap_or_else(|| binding.decode().unwrap().runtime);
    hub.create_session(crate::core::SessionRegistration {
        id: id.into(),
        provider: provider.into(),
        provider_account_id: Default::default(),
        provider_version: "1".into(),
        provider_generation_digest: "generation".into(),
        provider_auth_generation: None,
        provider_behavior: None,
        machine_id: runtime.machine_id,
        workspace_id: Some("cowboy".into()),
        workspace_name: Some("Cowboy".into()),
        workspace_source_path: Some("/sources/cowboy".into()),
        execution_binding: Some(binding),
        cwd: runtime.cwd,
        title: id.into(),
        origin: crate::core::SessionOrigin::Web,
        system: false,
        owner_user_id: Some(web::capability_exposure::test_support::OWNER_ID.into()),
        owner_username: None,
    });
    hub.session_info(id).unwrap().meta
}

#[test]
fn delegate_with_inherited_mcp_can_choose_only_a_runtime_that_mounts_it() {
    for colocated in [false, true] {
        for provider in ["antigravity", "codex", "claude-code", "claude-deepseek"] {
            assert_eq!(
                delegate::mcp_runtime_allowed(true, colocated, false, provider, "hawk", "hawk"),
                colocated && provider == "antigravity",
                "{provider}/{colocated}"
            );
            for (required, local, runtime) in [
                (true, true, "hawk"),
                (true, false, "ovh"),
                (false, false, "hawk"),
            ] {
                assert!(delegate::mcp_runtime_allowed(
                    required, colocated, local, provider, runtime, "hawk"
                ));
            }
        }
    }
}

#[tokio::test]
async fn agent_creation_accepts_astra_above_high_but_still_refuses_retired_models() {
    let fixture =
        web::capability_exposure::test_support::Fixture::new(Arc::new(super::super::Bridge)).await;
    let state = &fixture.state;
    let parent = delegation_session(
        &state.hub,
        "planner",
        "claude-code",
        crate::execution_environment::fixture(),
    );
    let create = |model| json!({"body":{"provider":"codex","config":{"model":model,"reasoning_effort":"max"}}});
    admit_write(
        state,
        &parent,
        "sessions.create",
        &create("gpt-6.3-astra"),
        true,
    )
    .await
    .unwrap();
    assert_eq!(
        admit_write(
            state,
            &parent,
            "sessions.create",
            &create("gpt-6.2-astra"),
            true
        )
        .await
        .unwrap_err()
        .code,
        "model_retired"
    );
}

#[tokio::test]
async fn delegate_copies_effective_agent_tools_capabilities_and_mcp_before_preparation() {
    use crate::core::settings_keys::{AGENT_TOOLS_PREFIX, SESSION_CAPABILITIES_PREFIX};
    use crate::execution_environment::{ExecutionBinding, PreparationV1, RuntimeLocation};
    use web::agent_tools::{self, AgentTools};
    use web::capability_exposure::{
        self,
        test_support::{Fixture, OWNER_ID},
    };
    let fixture = Fixture::new(Arc::new(super::super::Bridge)).await;
    let state = &fixture.state;
    let hub = &state.hub;
    let parent = delegation_session(
        hub,
        "planner",
        "claude-code",
        crate::execution_environment::fixture(),
    );
    let principal = crate::product_auth::ProductPrincipal {
        user_id: OWNER_ID.into(),
        username: "owner".into(),
        role: AdminRole::Owner,
    };
    let mut auth = web::AuthenticatedProductRequest {
        principal,
        caller: crate::prompt_origin::RequestCaller::Person,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    };
    let actor = web::folder_actor(state, &auth.principal);
    hub.sync_apply_as(
        &actor,
        "folders",
        "create-f".into(),
        "create",
        &json!({"id":"work","name":"Work"}),
    )
    .unwrap();
    hub.sync_apply_as(
        &actor,
        "folders",
        "place-f".into(),
        "place",
        &json!({"session_ids":[parent.id],"folder":"work"}),
    )
    .unwrap();
    // Both enabled switches and denials must survive a change of defaults.
    let mut codex = AgentTools::builtin("codex");
    codex.memory.tools = false;
    codex.calls.enabled = false;
    codex.calls.images = false;
    hub.set_setting(format!("{AGENT_TOOLS_PREFIX}codex"), json!(codex));
    agent_tools::store_session(
        hub,
        &parent.id,
        Some(json!({
            "schema":1, "memory":{"recall":false}, "calls":{
                "self_images":true,"max_per_turn":9,"targets":[{"agent":"codex"},{"agent":"antigravity"}],
                "default":"codex","review":{"gpt":["sol"],"claude_effort":"standard"}
            }
        })),
    );
    let report = crate::config::check_text(
        crate::config::Scope::Service,
        r#"
        schema = 1
        [capabilities]
        commands = ["claude-code:remote"]
        subagents = ["codex:remote"]
        swarm = ["claude-code:remote"]
        workflows = ["codex:remote"]
        code_extras = ["claude-code:*"]
    "#,
        None,
    );
    state.service_config.reload(&report).unwrap();
    hub.set_setting(
        format!("{SESSION_CAPABILITIES_PREFIX}{}", parent.id),
        json!({
            "schema":1,"revision":4,"commands":true,"code_reads":false,"post_edit":"off","workflows":false
        }),
    );
    let bindings = json!([{"name":"suger","server":{"plugin_id":"suger",
        "generation_digest":format!("sha256:{}", "b".repeat(64))},"tools":["suger_status"],"sources":["github"]}]);
    // Use the normal owner writer to establish an explicit, scoped policy.
    let response = web::mcp_bindings::configure(
        web::State(state.clone()),
        web::Extension(auth.clone()),
        web::Path(parent.id.clone()),
        web::Json(
            serde_json::from_value(json!({"expected_epoch":null,"bindings":bindings})).unwrap(),
        ),
    )
    .await;
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    auth.caller = crate::prompt_origin::RequestCaller::agent(&parent.id);
    let (create, delegation) = delegate::Delegate::prepare(hub, &actor, &parent, json!({
        "preset":"codex/sol-max", "title":"Execute", "task_id":"t2", "brief":"Implement the change."
    })).unwrap();
    assert_eq!(
        write_gate(state, &parent, "sessions.create", &create, false).map_err(|error| error.code),
        Err("tools_widening_denied")
    );
    assert_eq!(
        write_gate(state, &parent, "sessions.create", &create, true).map_err(|error| error.code),
        Ok(())
    );
    assert!(web::mcp_bindings::defaults::requires_bound_execution(hub, &parent).unwrap());
    assert_eq!(delegation["contract"], "v4");
    assert!(
        product_request(
            "POST",
            "/api/sessions",
            "sessions.create",
            &create,
            &auth,
            None
        )
        .unwrap()
        .extensions()
        .get::<web::SessionCreationInheritance>()
        .is_none()
    );
    let request = delegate::delegated_product_request(
        "POST",
        "/api/sessions",
        "sessions.create",
        &create,
        &auth,
        Some((&parent, &delegation)),
    )
    .unwrap();
    assert!(
        request
            .extensions()
            .get::<web::SessionDelegationTask>()
            .is_some()
    );
    let inheritance = request
        .extensions()
        .get::<web::SessionCreationInheritance>()
        .unwrap();
    assert_eq!(inheritance.source_session_id, parent.id);
    assert!(inheritance.delegated);

    let target = delegation_session(
        hub,
        "executor",
        "codex",
        ExecutionBinding::from_record(json!(PreparationV1 {
            schema: 1,
            phase: "preparing".into(),
            runtime: RuntimeLocation {
                machine_id: "ovh".into(),
                cwd: "/runtime/executor".into()
            },
            machine_id: "hawk".into(),
            workspace_id: "cowboy".into(),
            source_path: "/sources/cowboy".into(),
            executor_digest: format!("sha256:{}", "ab".repeat(32)),
        })),
    );
    hub.set_config_preference(&parent.id, "model".into(), json!("planner-model"))
        .unwrap();
    web::apply_creation_settings(
        state,
        &auth.principal,
        &target.id,
        create["body"]["folder_id"].as_str(),
        std::collections::BTreeMap::from([
            ("model".into(), "executor-model".into()),
            ("reasoning_effort".into(), "max".into()),
        ]),
        Some(inheritance),
    )
    .await
    .unwrap();
    // The Codex executor may call the agents its Claude planner may. Codex is
    // now itself, so the planner's fixed default and its grant to spend its
    // own account for images do not carry over.
    let mut expected = agent_tools::effective(state, &parent);
    assert!(expected.calls.self_images);
    assert_eq!(expected.calls.default, "codex");
    expected.calls.default = agent_tools::AUTO.into();
    expected.calls.self_images = false;
    assert_eq!(agent_tools::effective(state, &target), expected);
    assert!(expected.calls.enabled && expected.calls.images && expected.memory.tools);
    assert!(!expected.memory.recall);
    assert_eq!(
        expected
            .calls
            .targets
            .iter()
            .map(|target| target.agent.as_str())
            .collect::<Vec<_>>(),
        ["codex", "antigravity", "claude-code"]
    );
    let expected = capability_exposure::policy(state, &parent);
    assert_eq!(capability_exposure::policy(state, &target), expected);
    // A legacy enable cannot be carried into a non-Antigravity delegate, and a
    // Claude planner has no Swarm to pass on.
    assert!(!expected.commands && !expected.swarm && expected.code_extras);
    assert!(!expected.subagents && !expected.workflows && !expected.code_reads);
    assert_eq!(
        hub.setting(&format!("{SESSION_CAPABILITIES_PREFIX}{}", target.id))
            .unwrap()["revision"],
        0
    );
    assert_eq!(
        hub.setting(&format!("{SESSION_CAPABILITIES_PREFIX}{}", target.id))
            .unwrap()["commands"],
        false
    );
    assert_eq!(
        web::mcp_bindings::defaults::observation(hub, &target.id),
        json!({"state":"pending","bindings":bindings,"required":true})
    );
    assert_eq!(
        hub.session_folder_placement(&target.id).as_deref(),
        Some("work")
    );
    let preferences = hub.config_preferences(&target.id).unwrap();
    assert_eq!(preferences["model"], "executor-model");
    assert_eq!(preferences["reasoning_effort"], "max");
    assert!(
        preferences.get("prompt-suggestions").is_none(),
        "unknown pinned generation"
    );
    assert!(!state.supervisor.has_live_worker(&target.id));
    assert_eq!(hub.status(&target.id), Some(crate::core::Status::Starting));
    assert!(
        state.execution_preparations.lock().is_empty(),
        "settings were applied before scheduling"
    );
}

#[tokio::test]
async fn delegate_preserves_inherited_mcp_while_colocated_worktree_is_pending() {
    use crate::core::settings_keys::{SESSION_MCP_BINDINGS_PREFIX, SESSION_MCP_DEFAULT_PREFIX};
    use crate::execution_environment::{
        COLOCATED_PENDING_PHASE, ColocatedPendingV1, ExecutionBinding, WorkspaceLocation,
    };
    use web::capability_exposure::test_support::{Fixture, OWNER_ID};
    let fixture = Fixture::new(Arc::new(super::super::Bridge)).await;
    let state = &fixture.state;
    let hub = &state.hub;
    let source = delegation_session(
        hub,
        "planner",
        "claude-code",
        crate::execution_environment::fixture(),
    );
    let bindings = json!([{"name":"suger","server":{"plugin_id":"suger",
        "generation_digest":format!("sha256:{}", "b".repeat(64))},"tools":["suger_status"]}]);
    hub.set_setting(
        format!("{SESSION_MCP_DEFAULT_PREFIX}{}", source.id),
        json!({"state":"pending","bindings":bindings}),
    );
    let pending = ColocatedPendingV1 {
        schema: 1,
        phase: COLOCATED_PENDING_PHASE.into(),
        preparation_id: "prep".into(),
        session_id: "colocated-executor".into(),
        machine_id: "hawk".into(),
        workspace_id: "cowboy".into(),
        source_path: "/sources/cowboy".into(),
        account_id: "5f5f8e08-c104-4982-be58-717f0be79f01".parse().unwrap(),
        base_session_id: None,
        include_uncommitted: None,
    };
    let mut target = source.clone();
    target.id = pending.session_id.clone();
    target.provider = "antigravity".into();
    target.provider_account_id = pending.account_id.clone();
    target.machine_id = pending.machine_id.clone();
    target.cwd = pending.source_path.clone();
    target.execution_binding = Some(ExecutionBinding::from_record(json!(pending)));
    assert!(hub.project_persisted_session(target.clone()));
    let principal = crate::product_auth::ProductPrincipal {
        user_id: OWNER_ID.into(),
        username: "owner".into(),
        role: AdminRole::Owner,
    };
    let inheritance = web::SessionCreationInheritance {
        source_session_id: source.id,
        delegated: true,
    };
    web::apply_creation_settings(
        state,
        &principal,
        &target.id,
        None,
        Default::default(),
        Some(&inheritance),
    )
    .await
    .unwrap();
    let expected = json!({"state":"pending","bindings":bindings,"required":true});
    assert_eq!(
        web::mcp_bindings::defaults::observation(hub, &target.id),
        expected
    );
    // No policy epoch or launch receipt can be committed against the source checkout.
    web::mcp_bindings::defaults::apply(state, &target.id).await;
    assert_eq!(
        web::mcp_bindings::defaults::observation(hub, &target.id),
        expected
    );
    assert!(
        hub.setting(&format!("{SESSION_MCP_BINDINGS_PREFIX}{}", target.id))
            .is_none()
    );
    assert!(web::launch_mcp(hub, &target).is_err());
    let finalized = pending
        .finalize(
            WorkspaceLocation {
                id: pending.workspace_id.clone(),
                worktree_id: pending.session_id.clone(),
                source_path: pending.source_path.clone(),
                cwd: "/worktrees/colocated-executor".into(),
            },
            "incarnation".into(),
        )
        .unwrap();
    hub.publish_colocated_workspace(&finalized).unwrap();
    let meta = hub.session_info(&target.id).unwrap().meta;
    assert!(web::mcp_bindings::defaults::requires_bound_execution(hub, &meta).unwrap());
    assert!(web::launch_mcp(hub, &meta).is_err());
}

#[tokio::test]
async fn delegate_keeps_required_mcp_policy_when_launch_preparation_fails() {
    use crate::core::settings_keys::{SESSION_MCP_BINDINGS_PREFIX, SESSION_MCP_DEFAULT_PREFIX};
    use web::capability_exposure::test_support::Fixture;
    let fixture = Fixture::new(Arc::new(super::super::Bridge)).await;
    let state = &fixture.state;
    let hub = &state.hub;
    let target = delegation_session(
        hub,
        "executor",
        "codex",
        crate::execution_environment::fixture(),
    );
    let bindings = json!([{"name":"suger","server":{"plugin_id":"suger",
        "generation_digest":format!("sha256:{}", "b".repeat(64))},"tools":["suger_status"],"sources":["github"]}]);
    hub.set_setting(
        format!("{SESSION_MCP_DEFAULT_PREFIX}{}", target.id),
        json!({"state":"pending","required":true,"bindings":bindings}),
    );
    let policy_key = format!("{SESSION_MCP_BINDINGS_PREFIX}{}", target.id);
    // Neither Machine is connected. No launch should proceed without the
    // inherited MCP policy, and retrying must not replace its epoch.
    let mut epoch = None;
    for _ in 0..2 {
        web::mcp_bindings::defaults::apply(state, &target.id).await;
        let pending = web::mcp_bindings::defaults::observation(hub, &target.id);
        assert_eq!(pending["state"], "pending");
        assert_eq!(pending["required"], true);
        assert_eq!(pending["bindings"], bindings);
        assert!(pending["reason"].is_string());
        let policy = hub.setting(&policy_key).unwrap();
        assert_eq!(policy["bindings"], bindings);
        assert!(policy.get("apps").is_none());
        if let Some(previous) = epoch.replace(policy["epoch"].clone()) {
            assert_eq!(policy["epoch"], previous);
        }
        assert!(web::launch_mcp(hub, &target).is_err());
    }
}

#[test]
fn sync_and_direct_commands_cannot_target_foreign_system_or_missing_sessions() {
    let hub = crate::core::Hub::new();
    let parent = fixture(&hub, "parent", Some("owner"), false);
    fixture(&hub, "own", Some("owner"), false);
    fixture(&hub, "foreign", Some("else"), false);
    fixture(&hub, "unowned", None, false);
    fixture(&hub, "system", Some("owner"), true);
    for id in ["own", "foreign", "unowned", "system", "missing"] {
        for (name, input) in [
            (
                "sessions.review_open",
                json!({"session_id":id,"path":"docs/design.md"}),
            ),
            ("sessions.rename", json!({"session_id":id,"title":"x"})),
            (
                "drafts.move",
                json!({"session_id":"parent","id":"draft","to_session":id}),
            ),
            (
                "sync.apply",
                json!({"state":"title","name":"rename","args":{"session_id":id,"title":"x"}}),
            ),
            (
                "sync.apply",
                json!({"state":"order","name":"reorder","args":{"order":[id]}}),
            ),
            (
                "sync.apply",
                json!({"state":"folders","name":"place","args":{"session_ids":[id],"folder":null}}),
            ),
            (
                "sync.apply",
                json!({"state":format!("mobile-review:{id}"),"name":"setDirectory","args":{"directory":null}}),
            ),
        ] {
            assert_eq!(
                scoped_targets(&hub, &parent, name, &input).is_ok(),
                id == "own",
                "{name}/{id}"
            );
        }
    }
    assert!(parent_current(&hub, &parent));
    hub.set_agent_session_id("parent", "replacement-native".into());
    assert!(!parent_current(&hub, &parent));
}

#[test]
fn commands_preserve_real_payloads_and_reject_unsupported_fields() {
    let inputs = [
        (
            "sessions.configure",
            json!({"session_id":"s","config_id":"model","value":"model-v2"}),
        ),
        (
            "queue.submit",
            json!({"session_id":"s","text":"queued","front":true,"force":false}),
        ),
        (
            "queue.reorder",
            json!({"session_id":"s","order":["two","one"]}),
        ),
        (
            "drafts.move",
            json!({"session_id":"s","id":"draft","to_session":"other"}),
        ),
        (
            "drafts.schedule",
            json!({"session_id":"s","text":"scheduled","fire_at_ms":1792310000000u64,"delivery":"front"}),
        ),
        (
            "drafts.edit",
            json!({"session_id":"s","id":"draft","text":"edited","content":[{"type":"image","data":"AA==","mimeType":"image/png"}]}),
        ),
        (
            "sync.apply",
            json!({"state":"folders","name":"rename","args":{"id":"folder","name":"new"}}),
        ),
    ];
    for (name, input) in inputs {
        let value = command_value(name, &input, "stable").unwrap();
        let _typed: crate::core::Inbound = serde_json::from_value(value.clone()).unwrap();
        for (key, data) in input.as_object().unwrap() {
            assert_eq!(&value[key], data);
        }
        assert_eq!(
            value[if name == "sync.apply" { "id" } else { "cmid" }],
            "stable"
        );
        let mut injected = input;
        injected["owner_user_id"] = json!("foreign");
        assert!(command_value(name, &injected, "stable").is_err());
    }
    for id in [".", "..", "a/b", "a?b", "a%2fb", "a#b", "a\\b"] {
        assert!(uri("/api/logs/{id}", &json!({"id":id})).is_err());
    }
    assert_eq!(
        uri("/api/logs/{id}", &json!({"id":"machine:log-1"})).unwrap(),
        "/api/logs/machine:log-1"
    );
}

#[test]
fn explicit_send_intent_preserves_queue_default_and_rejects_contradictions() {
    for (delivery, force) in [("next_turn", false), ("interrupt", true)] {
        let value = command_value(
            "queue.submit",
            &json!({"session_id":"s","text":"message","delivery":delivery}),
            "stable",
        )
        .unwrap();
        assert_eq!(value["force"], force);
        assert_eq!(value["cmid"], "stable");
    }
    for input in [
        json!({"session_id":"s","text":"message","delivery":"next_turn","force":true}),
        json!({"session_id":"s","text":"message","delivery":"current_turn"}),
        json!({"session_id":"s","text":"message","delivery":"next_tool_call"}),
    ] {
        assert!(command_value("queue.submit", &input, "stable").is_err());
    }
}

#[test]
fn discovery_and_receipts_do_not_dump_the_whole_catalog_or_result() {
    let index = catalog::list(None);
    assert!(index.get("operations").is_none());
    assert!(serde_json::to_vec(&index).unwrap().len() < 1600);
    let domain = catalog::list(Some("usage"));
    assert!(domain.get("exceptions").is_none());
    assert!(
        domain["operations"]
            .as_array()
            .unwrap()
            .iter()
            .all(|op| op["name"].as_str().unwrap().starts_with("usage."))
    );
    let large = json!({"status":"accepted","result":{"text":"中".repeat(20000)}});
    let summary = receipt_view(large.clone());
    assert_eq!(summary["partial"], true);
    assert!(serde_json::to_vec(&summary).unwrap().len() < 512);
    let page = json_reads::select(
        &large,
        &json!({"path":"/result/text","offset":10,"chars":20}),
    )
    .unwrap();
    assert_eq!(page["data"], "中".repeat(20));
    assert_eq!(page["range"]["next"], 30);
}

#[test]
fn advertised_tools_documents_match_the_typed_policy_readers() {
    use crate::server::agent_tools::{AgentTools, AgentUpdate, SessionTools};

    // Use the field names advertised in each operation rather than silently
    // constructing a correct document independently of discovery.
    fn document(types: &str, name: &str, values: [Value; 3]) -> Value {
        let declaration = types
            .lines()
            .find_map(|line| line.strip_prefix(&format!("type {name}={{")))
            .unwrap()
            .split_once("};")
            .unwrap()
            .0;
        // Split only top-level members (the policy objects themselves contain
        // commas). The three slots are schema, memory switches and call policy.
        let mut depth = 0;
        let fields = declaration.split(|character| {
            match character {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            depth == 0 && character == ','
        });
        let keys: Vec<_> = fields
            .map(|field| field.split_once(':').unwrap().0.trim_end_matches('?'))
            .collect();
        assert_eq!(keys.len(), values.len(), "{name}");
        Value::Object(keys.into_iter().map(str::to_owned).zip(values).collect())
    }

    let expected = AgentTools::builtin("codex");
    let defaults = serde_json::to_value(&expected).unwrap();
    let session = json!({"schema":1,"memory":{"tools":false,"recall":false},
                         "calls":{"enabled":false,"max_per_turn":1}});
    for operation in ["tools.defaults_set", "tools.session_set"] {
        let discovery = catalog::describe(operation).unwrap();
        let types = discovery["types"].as_str().unwrap();
        let body = document(
            types,
            "AgentTools",
            [
                defaults["schema"].clone(),
                defaults["memory"].clone(),
                defaults["calls"].clone(),
            ],
        );
        let update: AgentUpdate = serde_json::from_value(json!({"settings":body})).unwrap();
        assert_eq!(update.tools().unwrap(), Some(expected.clone()));
        let body = document(
            types,
            "SessionTools",
            [
                session["schema"].clone(),
                session["memory"].clone(),
                session["calls"].clone(),
            ],
        );
        let parsed: SessionTools = serde_json::from_value(body).unwrap();
        assert!(parsed.validate());
        assert_eq!(
            parsed,
            serde_json::from_value::<SessionTools>(session.clone()).unwrap()
        );
    }
}

mod machine_scope_and_tools {
    use super::super::{machine_scope, tools_widening};
    use crate::core::{Hub, SessionMeta, SessionOrigin, SessionRegistration};
    use crate::execution_environment::{ExecutionBinding, fixture};
    use serde_json::{Value, json};
    use std::collections::BTreeSet;

    fn add(hub: &Hub, id: &str, machine: &str, binding: Option<ExecutionBinding>) -> SessionMeta {
        hub.create_session(SessionRegistration {
            id: id.into(),
            provider: "codex".into(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: machine.into(),
            workspace_id: None,
            workspace_name: None,
            workspace_source_path: None,
            execution_binding: binding,
            cwd: "/tmp".into(),
            title: String::new(),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: Some("owner".into()),
            owner_username: None,
        });
        hub.session_info(id).unwrap().meta
    }

    /// `ovh-parent` runs and executes on OVH. `bridged` keeps its runtime on
    /// OVH but executes on Hawk, which is how production runs Claude.
    fn fleet() -> (Hub, SessionMeta, SessionMeta, BTreeSet<String>) {
        let hub = Hub::new();
        let parent = add(&hub, "ovh-parent", "ovh", None);
        add(&hub, "ovh-peer", "ovh", None);
        add(&hub, "hawk-plain", "hawk", None);
        let bridged = add(&hub, "bridged", "ovh", Some(fixture()));
        (hub, parent, bridged, BTreeSet::from(["hawk".to_owned()]))
    }

    fn scope(
        (hub, colocated): (&Hub, &BTreeSet<String>),
        parent: &SessionMeta,
        name: &str,
        input: Value,
    ) -> Result<(), &'static str> {
        machine_scope(hub, colocated, parent, name, &input)
    }

    #[test]
    fn a_remote_parent_cannot_reach_another_execution_machine() {
        const DENIED: Result<(), &str> = Err("machine_scope_denied");
        let (hub, parent, _, colocated) = fleet();
        let at = (&hub, &colocated);
        let submit = |id: &str| json!({"session_id":id,"text":"x"});
        assert_eq!(
            scope(at, &parent, "queue.submit", submit("hawk-plain")),
            DENIED
        );
        // Same runtime Machine, different execution Machine.
        assert_eq!(
            scope(at, &parent, "queue.submit", submit("bridged")),
            DENIED
        );
        assert_eq!(
            scope(at, &parent, "queue.submit", submit("ovh-peer")),
            Ok(())
        );
        assert_eq!(
            scope(
                at,
                &parent,
                "drafts.move",
                json!({"session_id":"ovh-peer","id":"d","to_session":"hawk-plain"})
            ),
            DENIED
        );
        assert_eq!(
            scope(
                at,
                &parent,
                "sync.apply",
                json!({"state":"order","name":"reorder","args":{"order":["ovh-peer","hawk-plain"]}})
            ),
            DENIED
        );
        assert_eq!(
            scope(
                at,
                &parent,
                "sessions.trash",
                json!({"session_ids":["ovh-peer"],"folder_ids":["any-machine"]})
            ),
            DENIED
        );
    }

    #[test]
    fn a_remote_parent_creates_only_on_its_own_execution_machine() {
        const DENIED: Result<(), &str> = Err("machine_scope_denied");
        let (hub, parent, _, colocated) = fleet();
        let at = (&hub, &colocated);
        let create = |body: Value| scope(at, &parent, "sessions.create", json!({"body":body}));
        assert_eq!(
            create(json!({"machine_id":"ovh","runtime_machine_id":"ovh"})),
            Ok(())
        );
        assert_eq!(create(json!({"machine_id":"hawk"})), DENIED);
        // A folder or Service default would pick the runtime after this check.
        assert_eq!(create(json!({"machine_id":"ovh"})), DENIED);
        // Omitted placement would resolve through mutable folder defaults.
        assert_eq!(create(json!({"folder_id":"f"})), DENIED);
        assert_eq!(
            create(json!({"machine_id":"ovh","runtime_machine_id":"hawk"})),
            DENIED
        );
        assert_eq!(
            scope(
                at,
                &parent,
                "sessions.context_set",
                json!({"session_id":"ovh-peer","body":{"revision":1,"sources":[],
                    "next_agent":{"machine_id":"hawk"}}})
            ),
            DENIED
        );
    }

    #[test]
    fn a_remote_parent_has_no_global_writes_even_naming_its_own_session() {
        let (hub, parent, _, colocated) = fleet();
        let at = (&hub, &colocated);
        for name in [
            "configuration.service_set",
            "plugins.call",
            "plugins.install",
            "plugins.uninstall_plan",
            "plugins.uninstall",
            "projects.policy_set",
            "folders.create",
            "folders.defaults_set",
            "tools.defaults_set",
            "usage.reset",
            "usage.reset_schedule",
            "usage.reset_cancel",
            "usage.account_reset",
            "usage.account_reset_schedule",
            "usage.account_reset_cancel",
            "usage.executor_set",
        ] {
            assert_eq!(
                scope(at, &parent, name, json!({"session_id":"ovh-parent"})),
                Err("machine_scope_denied"),
                "{name}"
            );
        }
        for state in ["folders", "workspace-order"] {
            assert_eq!(
                scope(
                    at,
                    &parent,
                    "sync.apply",
                    json!({"state":state,"name":"remove","args":{"session_id":"ovh-parent"}})
                ),
                Err("machine_scope_denied"),
                "{state}"
            );
        }
        assert_eq!(
            scope(at, &parent, "machines.refresh", json!({"machine":"hawk"})),
            Err("machine_scope_denied")
        );
        assert_eq!(
            scope(at, &parent, "machines.refresh", json!({"machine":"ovh"})),
            Ok(())
        );
    }

    #[test]
    fn a_parent_executing_on_the_controller_host_is_unchanged() {
        let (hub, _, bridged, colocated) = fleet();
        let plain = hub.session_info("hawk-plain").unwrap().meta;
        let at = (&hub, &colocated);
        for parent in [&bridged, &plain] {
            for (name, input) in [
                ("queue.submit", json!({"session_id":"ovh-peer","text":"x"})),
                ("sessions.create", json!({"body":{"machine_id":"ovh"}})),
                ("configuration.service_set", json!({})),
                ("plugins.install", json!({})),
                ("tools.defaults_set", json!({})),
            ] {
                assert_eq!(scope(at, parent, name, input), Ok(()), "{name}");
            }
        }
    }

    #[test]
    fn an_unreadable_binding_never_grants_colocated_authority() {
        let (hub, _, _, colocated) = fleet();
        let parent = add(
            &hub,
            "unknown",
            "hawk",
            Some(ExecutionBinding::from_record(json!({"schema":99}))),
        );
        assert_eq!(
            scope((&hub, &colocated), &parent, "tools.defaults_set", json!({})),
            Err("machine_scope_denied")
        );
    }

    #[test]
    fn a_finalized_colocated_parent_resolves_its_machine_and_workspace_while_pending_fails_closed()
    {
        let (hub, _, _, colocated_machines) = fleet();
        let account: crate::provider_account::ProviderAccountId =
            "5f5f8e08-c104-4982-be58-717f0be79f01".parse().unwrap();
        let pending = crate::execution_environment::ColocatedPendingV1 {
            schema: 1,
            phase: crate::execution_environment::COLOCATED_PENDING_PHASE.into(),
            preparation_id: "prep-1".into(),
            session_id: "colocated-ag".into(),
            machine_id: "hawk".into(),
            workspace_id: "columbus".into(),
            source_path: "/source/columbus".into(),
            account_id: account.clone(),
            base_session_id: None,
            include_uncommitted: None,
        };
        let finalized = pending
            .finalize(
                crate::execution_environment::WorkspaceLocation {
                    id: "columbus".into(),
                    worktree_id: "colocated-ag".into(),
                    source_path: "/source/columbus".into(),
                    cwd: "/worktrees/colocated-ag".into(),
                },
                "incarnation-1".into(),
            )
            .unwrap();
        let register_colocated = |id: &str, cwd: &str, record: Value| {
            hub.create_session(crate::core::SessionRegistration {
                id: id.into(),
                provider: "antigravity".into(),
                provider_account_id: account.clone(),
                provider_version: "0.2.74".into(),
                provider_generation_digest: "sha256:gen".into(),
                provider_auth_generation: Some(17),
                provider_behavior: None,
                machine_id: "hawk".into(),
                workspace_id: None,
                workspace_name: None,
                workspace_source_path: None,
                execution_binding: Some(ExecutionBinding::from_record(record)),
                cwd: cwd.into(),
                title: "Colocated".into(),
                origin: SessionOrigin::Web,
                system: false,
                owner_user_id: Some("owner".into()),
                owner_username: None,
            });
            hub.session_info(id).unwrap().meta
        };
        let pending_meta = register_colocated(
            "colocated-pending",
            "/source/columbus",
            serde_json::to_value(&pending).unwrap(),
        );
        assert_eq!(
            scope(
                (&hub, &colocated_machines),
                &pending_meta,
                "tools.defaults_set",
                json!({})
            ),
            Err("machine_scope_denied")
        );

        let finalized_meta = register_colocated(
            "colocated-ag",
            "/worktrees/colocated-ag",
            serde_json::to_value(&finalized).unwrap(),
        );
        assert_eq!(
            scope(
                (&hub, &colocated_machines),
                &finalized_meta,
                "tools.defaults_set",
                json!({})
            ),
            Ok(())
        );
        let actor = crate::session_folders::FolderActor::local();
        let (create, _) = super::delegate::Delegate::prepare(
            &hub,
            &actor,
            &finalized_meta,
            json!({
                "preset": "codex/astra-6-3-high",
                "title": "Fix bug",
                "task_id": "t-colocated",
                "brief": "Do work"
            }),
        )
        .unwrap();
        assert_eq!(create["body"]["machine_id"], "hawk");
        assert_eq!(create["body"]["cwd"], "columbus");
        // GPT 6.2 is retired for new delegations.
        for retired in ["codex/sol-6-2-max", "codex/astra-max", "codex/astra-medium"] {
            let refused = super::delegate::Delegate::prepare(
                &hub,
                &actor,
                &finalized_meta,
                json!({"preset": retired, "title": "Fix bug", "task_id": "t-colocated", "brief": "Do work"}),
            )
            .unwrap_err();
            assert_eq!(refused.code, "model_retired", "{retired}");
        }
    }

    fn calls_off(hub: &Hub, id: &str) {
        hub.set_setting(
            format!("{}{id}", crate::core::settings_keys::SESSION_TOOLS_PREFIX),
            json!({"schema":1,"memory":{"tools":false},"calls":{"enabled":false}}),
        );
    }

    fn set(hub: &Hub, parent: &SessionMeta, id: &str, body: Value) -> Result<(), &'static str> {
        tools_widening(
            hub,
            parent,
            "tools.session_set",
            &json!({"session_id":id,"body":body}),
        )
        .map_err(|error| error.code)
    }

    fn stage(hub: &Hub, id: &str, machine: &str, runtime: &str, inherit: bool) {
        hub.set_setting(
            crate::session_context::key(id),
            json!({"revision":1,"next_agent":{"provider":"codex",
                "provider_account_id":"default","machine_id":machine,"cwd":"/tmp",
                "runtime_machine_id":runtime,"inherit_settings":inherit}}),
        );
    }

    #[test]
    fn a_stored_destination_is_judged_when_it_is_sent() {
        let (hub, parent, _, colocated) = fleet();
        let at = (&hub, &colocated);
        let send = json!({"session_id":"ovh-peer","text":"x"});
        stage(&hub, "ovh-peer", "hawk", "hawk", true);
        assert_eq!(
            scope(at, &parent, "sessions.context_send", send.clone()),
            Err("machine_scope_denied")
        );
        stage(&hub, "ovh-peer", "ovh", "ovh", true);
        assert_eq!(scope(at, &parent, "sessions.context_send", send), Ok(()));
    }

    #[test]
    fn agents_cannot_shed_tools_through_defaults_or_continuations() {
        const DENIED: Result<(), &str> = Err("tools_widening_denied");
        let hub = Hub::new();
        let parent = add(&hub, "parent", "hawk", None);
        add(&hub, "continued", "hawk", None);
        hub.set_continued_from("continued", Some("parent".to_owned()));
        assert_eq!(
            tools_widening(
                &hub,
                &parent,
                "tools.defaults_set",
                &json!({"settings":null})
            )
            .map_err(|error| error.code),
            DENIED
        );
        let shed =
            json!({"session_id":"continued","body":{"next_agent":{"inherit_settings":false}}});
        assert_eq!(
            tools_widening(&hub, &parent, "sessions.context_set", &shed)
                .map_err(|error| error.code),
            DENIED
        );
        let send = json!({"session_id":"continued"});
        stage(&hub, "continued", "hawk", "hawk", false);
        assert_eq!(
            tools_widening(&hub, &parent, "sessions.context_send", &send)
                .map_err(|error| error.code),
            DENIED
        );
        stage(&hub, "continued", "hawk", "hawk", true);
        assert_eq!(
            tools_widening(&hub, &parent, "sessions.context_send", &send)
                .map_err(|error| error.code),
            Ok(())
        );
        let create = json!({"body":{"provider":"codex"}});
        assert_eq!(
            tools_widening(&hub, &parent, "sessions.create", &create).map_err(|error| error.code),
            Ok(())
        );
        calls_off(&hub, "parent");
        assert_eq!(
            tools_widening(&hub, &parent, "sessions.create", &create).map_err(|error| error.code),
            DENIED
        );
    }

    #[test]
    fn a_missing_ancestor_never_reads_as_an_unrelated_session() {
        let hub = Hub::new();
        let parent = add(&hub, "parent", "hawk", None);
        add(&hub, "orphan", "hawk", None);
        hub.set_continued_from("orphan", Some("purged".to_owned()));
        calls_off(&hub, "orphan");
        assert_eq!(
            set(
                &hub,
                &parent,
                "orphan",
                json!({"schema":1,"calls":{"enabled":true}})
            ),
            Err("tools_widening_denied")
        );
    }

    #[test]
    fn an_agent_cannot_widen_its_own_tools_or_its_lineage() {
        const DENIED: Result<(), &str> = Err("tools_widening_denied");
        let hub = Hub::new();
        let parent = add(&hub, "parent", "hawk", None);
        add(&hub, "continued", "hawk", None);
        hub.set_continued_from("continued", Some("parent".to_owned()));
        add(&hub, "stranger", "hawk", None);
        for id in ["parent", "continued", "stranger"] {
            calls_off(&hub, id);
        }
        let enable = json!({"schema":1,"calls":{"enabled":true}});
        assert_eq!(set(&hub, &parent, "parent", enable.clone()), DENIED);
        assert_eq!(
            set(&hub, &parent, "parent", json!({"schema":1})),
            DENIED,
            "clearing a restrictive override widens too"
        );
        assert_eq!(
            set(
                &hub,
                &parent,
                "parent",
                json!({"schema":1,"calls":{"enabled":false},"memory":{"tools":true}})
            ),
            DENIED
        );
        assert_eq!(set(&hub, &parent, "continued", enable.clone()), DENIED);
        let continued = hub.session_info("continued").unwrap().meta;
        assert_eq!(set(&hub, &continued, "parent", enable.clone()), DENIED);
        // A copy or a created session shares no lineage, and is no way around it.
        assert_eq!(set(&hub, &parent, "stranger", enable), DENIED);
        // Keeping or narrowing policy stays available to the agent.
        assert_eq!(
            set(
                &hub,
                &parent,
                "parent",
                json!({"schema":1,"calls":{"enabled":false},"memory":{"tools":false,"recall":false}})
            ),
            Ok(())
        );
    }

    #[test]
    fn a_new_call_target_is_a_widening_but_a_review_preference_is_not() {
        let hub = Hub::new();
        let parent = add(&hub, "parent", "hawk", None);
        hub.set_setting(
            format!("{}parent", crate::core::settings_keys::SESSION_TOOLS_PREFIX),
            json!({"schema":1,"calls":{"targets":[{"agent":"claude-code"}]}}),
        );
        assert_eq!(
            set(
                &hub,
                &parent,
                "parent",
                json!({"schema":1,"calls":{"targets":[{"agent":"claude-code"},{"agent":"grok"}]}})
            ),
            Err("tools_widening_denied")
        );
        assert_eq!(
            set(
                &hub,
                &parent,
                "parent",
                json!({"schema":1,"calls":{"targets":[{"agent":"claude-code"}],
                    "review":{"claude":["opus"]}}})
            ),
            Ok(())
        );
    }

    #[test]
    fn an_agent_may_lower_but_never_raise_its_calls_per_turn_limit() {
        let hub = Hub::new();
        let parent = add(&hub, "parent", "hawk", None);
        let limit = |limit: u16| json!({"schema":1,"calls":{"max_per_turn":limit}});
        let default = crate::server::agent_tools::DEFAULT_MAX_PER_TURN;
        assert_eq!(
            set(&hub, &parent, "parent", limit(default + 1)),
            Err("tools_widening_denied"),
            "the per-turn limit is a runaway guard the agent must not lift"
        );
        assert_eq!(set(&hub, &parent, "parent", limit(default)), Ok(()));
        assert_eq!(set(&hub, &parent, "parent", limit(4)), Ok(()));
        // An owner-raised limit stays: replacing it with a lower one narrows.
        hub.set_setting(
            format!("{}parent", crate::core::settings_keys::SESSION_TURN_BUDGET_PREFIX),
            json!({"max_per_turn": 64, "document": crate::managed_calls::canonical_digest(&Value::Null)}),
        );
        assert_eq!(set(&hub, &parent, "parent", limit(64)), Ok(()));
        assert_eq!(set(&hub, &parent, "parent", limit(48)), Ok(()));
        assert_eq!(
            set(&hub, &parent, "parent", limit(65)),
            Err("tools_widening_denied")
        );
        // A fresh session must not shed a lower limit either.
        let create = json!({"body":{"provider":"codex"}});
        let shed = json!({"session_id":"parent","body":{"inherit_settings":false}});
        assert_eq!(
            tools_widening(&hub, &parent, "sessions.create", &create).map_err(|error| error.code),
            Ok(())
        );
        hub.set_setting(
            format!("{}parent", crate::core::settings_keys::SESSION_TURN_BUDGET_PREFIX),
            json!({"max_per_turn": 4, "document": crate::managed_calls::canonical_digest(&Value::Null)}),
        );
        for (name, input) in [("sessions.create", &create), ("sessions.duplicate", &shed)] {
            assert_eq!(
                tools_widening(&hub, &parent, name, input).map_err(|error| error.code),
                Err("tools_widening_denied"),
                "{name}"
            );
        }
    }
}

#[test]
fn agent_api_rejects_wrap_up_delivery_for_peer_and_automation_callers() {
    let err = command_value(
        "queue.submit",
        &json!({"session_id": "own", "text": "finish up", "delivery": "wrap_up"}),
        "op-wrap-1",
    )
    .unwrap_err();
    assert_eq!(err.code, "invalid_argument");

    assert!(crate::wrap_up::is_antigravity_provider("antigravity"));
    assert!(!crate::wrap_up::is_antigravity_provider("codex"));
}

#[tokio::test]
async fn experiments_anti_self_promotion_blocks_direct_and_transitive_lineage_and_respects_route_auth()
 {
    use crate::store::experiments::{
        ArmOverrides, ArmRole, ArmSpec, CommitProposalInput, CowboyMcpOverride,
        CreateProposalInput, EndpointReadiness, ExperimentActorKind, ExperimentLayer,
        ExperimentPolicyFloors, ExperimentSpec, GuardrailsSpec, PlannedCell, PreregistrationSpec,
        ProposalAction, SessionEnrollmentInput, TargetingSpec,
    };

    // Route classification: reads are Product, writes require ProductOperator.
    assert!(
        route_permission(
            "experiments.list",
            &crate::product_auth::ProductPrincipal {
                user_id: "u".into(),
                username: "u".into(),
                role: AdminRole::Viewer,
            },
            &Method::GET,
            "/api/experiments",
        )
        .is_ok()
    );
    assert!(
        route_permission(
            "experiments.pause",
            &crate::product_auth::ProductPrincipal {
                user_id: "u".into(),
                username: "u".into(),
                role: AdminRole::Viewer,
            },
            &Method::POST,
            "/api/experiments/exp-1/pause",
        )
        .is_err()
    );
    assert!(
        route_permission(
            "experiments.pause",
            &crate::product_auth::ProductPrincipal {
                user_id: "u".into(),
                username: "u".into(),
                role: AdminRole::Operator,
            },
            &Method::POST,
            "/api/experiments/exp-1/pause",
        )
        .is_ok()
    );

    // Transitive anti-self-promotion check across parent -> forked child -> grandchild.
    let dir = tempfile::tempdir().unwrap();
    let store = crate::store::Store::connect("sqlite::memory:", dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let owner = "0123456789abcdef0123456789abcdef";
    store
        .insert_user(&crate::store::ProductUser {
            id: owner.into(),
            username: "owner".into(),
            password_algo: "fixture".into(),
            password_hash: "unused".into(),
            created_at_ms: 1,
            updated_at_ms: 1,
            disabled_at_ms: None,
        })
        .await
        .unwrap();
    let floors = ExperimentPolicyFloors::default();
    let spec = ExperimentSpec {
        schema: 1,
        id: "anti-self-promo-test".into(),
        name: "Anti self promo".into(),
        description: String::new(),
        layer: ExperimentLayer::CowboyMcp,
        seed: "seed".into(),
        allocation_mode: Default::default(),
        targeting: TargetingSpec::default(),
        preregistration: PreregistrationSpec {
            primary_metric: "mcp_calls_per_session".into(),
            primary_direction: Default::default(),
            min_relative_gain: 0.10,
            planned_cells: vec![PlannedCell {
                provider: "codex".into(),
                model: "*".into(),
            }],
            horizon_days: 7,
            min_sessions_per_arm: 20,
            min_sessions_per_cell_arm: 10,
            non_inferiority_margin: 0.05,
            monitoring_mode: Default::default(),
        },
        arms: vec![
            ArmSpec {
                id: "control".into(),
                role: ArmRole::Control,
                weight_bps: 5_000,
                overrides: ArmOverrides {
                    cowboy_mcp: Some(CowboyMcpOverride {
                        profile: "v1_current".into(),
                        features: Default::default(),
                        min_shim_version: None,
                    }),
                    ..Default::default()
                },
            },
            ArmSpec {
                id: "v2_compact".into(),
                role: ArmRole::Treatment,
                weight_bps: 5_000,
                overrides: ArmOverrides {
                    cowboy_mcp: Some(CowboyMcpOverride {
                        profile: "v2_compact".into(),
                        features: Default::default(),
                        min_shim_version: None,
                    }),
                    ..Default::default()
                },
            },
        ],
        guardrails: GuardrailsSpec::default(),
    };
    let created = store
        .create_experiment(
            owner,
            &spec,
            floors,
            ExperimentActorKind::Cli,
            None,
            r#"{"user":"owner"}"#,
            None,
            "init",
        )
        .await
        .unwrap();
    let prop = store
        .create_experiment_proposal(&CreateProposalInput {
            proposal_id: "prop-start-anti".into(),
            experiment_id: created.id.clone(),
            owner_user_id: owner.into(),
            expected_revision: created.revision,
            spec_sha256: created.spec_sha256.clone(),
            transition_action: ProposalAction::Start,
            payload_json: "{}".into(),
            proposer_kind: ExperimentActorKind::HumanUi,
            proposer_session_id: None,
            origin_principal_json: r#"{"user":"owner"}"#.into(),
        })
        .await
        .unwrap();
    store
        .commit_experiment_proposal(&CommitProposalInput {
            proposal_id: prop.proposal_id,
            owner_user_id: owner.into(),
            approver_kind: ExperimentActorKind::HumanUi,
            operation_id: "op-start-anti".into(),
            reason: "start".into(),
            floors,
        })
        .await
        .unwrap();

    let hub = crate::core::Hub::new();
    let mut enrolled_parent = fixture(&hub, "enrolled-parent", Some(owner), false);
    enrolled_parent.machine_id = "hawk".into();
    let _child = fixture(&hub, "child-of-enrolled", Some(owner), false);
    let _grandchild = fixture(&hub, "grandchild-of-enrolled", Some(owner), false);
    let _unrelated = fixture(&hub, "unrelated-sess", Some(owner), false);
    hub.record_auth_parent("child-of-enrolled", "enrolled-parent", true);
    hub.record_auth_parent("grandchild-of-enrolled", "child-of-enrolled", false);

    let mut readiness = std::collections::BTreeMap::new();
    readiness.insert("cowboy_mcp:v1_current".into(), EndpointReadiness::ready());
    readiness.insert("cowboy_mcp:v2_compact".into(), EndpointReadiness::ready());
    let enrollment = SessionEnrollmentInput {
        enabled: true,
        endpoint_readiness: readiness,
        ..Default::default()
    };
    let rows = store
        .insert_session_with_enrollment(&enrolled_parent, Some(&enrollment))
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);

    // Direct enrolled session is blocked.
    let direct_lineage =
        web::experiments_api::resolve_lineage_session_ids(&hub, "enrolled-parent").unwrap();
    assert!(
        store
            .any_session_enrolled_in_layer(&direct_lineage, ExperimentLayer::CowboyMcp)
            .await
            .unwrap()
    );
    // Transitive grandchild of enrolled session is ALSO blocked!
    let grandchild_lineage =
        web::experiments_api::resolve_lineage_session_ids(&hub, "grandchild-of-enrolled").unwrap();
    assert!(
        store
            .any_session_enrolled_in_layer(&grandchild_lineage, ExperimentLayer::CowboyMcp)
            .await
            .unwrap()
    );
    // Unrelated session is not blocked in CowboyMcp; enrolled session is not blocked in MatrixMcp.
    let unrelated_lineage =
        web::experiments_api::resolve_lineage_session_ids(&hub, "unrelated-sess").unwrap();
    assert!(
        !store
            .any_session_enrolled_in_layer(&unrelated_lineage, ExperimentLayer::CowboyMcp)
            .await
            .unwrap()
    );
    assert!(
        !store
            .any_session_enrolled_in_layer(&grandchild_lineage, ExperimentLayer::MatrixMcp)
            .await
            .unwrap()
    );
}

#[test]
fn peer_wait_replay_keeps_legacy_operation_identity() {
    let legacy =
        json!({"name":"queue.submit","input":{"session_id":"peer","text":"task","notify":true}});
    let mut opted_in = legacy.clone();
    opted_in["input"]["wait_ms_before_async"] = json!(10_000);
    assert_eq!(
        operation_digest(legacy.clone()),
        operation_digest(opted_in.clone())
    );
    opted_in["input"]["text"] = json!("different task");
    assert_ne!(operation_digest(legacy), operation_digest(opted_in));
}

#[test]
fn clio_diagnostics_are_read_only_query_envelope_routes() {
    for (name, path, query) in [
        (
            "diagnostics.upgrade_overview",
            "/api/upgrades/overview",
            json!({"compact":false,"status":"all","machines":"machine-one,machine-two","plugins":"codex,claude-code","layers":"plugins,operations","drift_status":"current,draining_leases","include_operations":true,"operations_limit":25,"operations_from_ms":1234567,"operations_to_ms":2345678,"operations_cursor":"opaque","refresh":true}),
        ),
        (
            "diagnostics.observability_overview",
            "/api/observability/overview",
            json!({"window":"2h","surface":"desktop,mobile","engine":"blink,webkit","operation":"session.switch,prompt.input","build":"cowboy-v12,cowboy-v11","milestone":"first_screen,end","budget_status":"warn,breach","include_trends":true,"refresh":true}),
        ),
        (
            "diagnostics.ui_anomalies",
            "/api/observability/ui-anomalies",
            json!({"from_ms":1234567,"to_ms":2345678,"domain":"transcript,draft","level":"warning,error","surface":"desktop,mobile,tablet,other","build":"cowboy-v12","code_prefix":"transcript.","trace_id":"s:fixture","cursor":"opaque","limit":30}),
        ),
        (
            "diagnostics.perf",
            "/api/observability/perf",
            json!({"kind":"series","metric_ids":"cowboy.client.performance.session_switch.duration","from_ms":1234567,"to_ms":2345678,"limit":24}),
        ),
    ] {
        assert!(!catalog::find(name).unwrap().write);
        let (method, pattern, _) = route(name).unwrap();
        assert_eq!((method, pattern), ("GET", path));
        let uri = uri(pattern, &json!({"query":query})).unwrap();
        assert!(uri.starts_with(&format!("{path}?")));
        let parsed = url::form_urlencoded::parse(uri.split_once('?').unwrap().1.as_bytes())
            .into_owned()
            .collect::<std::collections::BTreeMap<_, _>>();
        for (key, value) in query.as_object().unwrap() {
            let expected = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            assert_eq!(parsed[key], expected);
        }
        assert!(super::uri(pattern, &json!({"window":"1h"})).is_err());
    }
}

#[tokio::test]
async fn trace_perf_read_checks_access_and_projects_controller_evidence() {
    use web::capability_exposure::test_support::Fixture;
    let fixture = Fixture::new(Arc::new(super::super::Bridge)).await;
    let parent = fixture.add("perf-reader", "codex", false).await;
    let args = json!({"name":"diagnostics.perf","input":{"query":{"kind":"catalog"}},"selection":{"describe":false}});
    fixture.state.hub.set_setting(
        crate::admin::PERMISSIONS_SETTING.into(),
        json!({"default_role":"viewer","grants":[]}),
    );
    assert_eq!(
        read(&fixture.state, &parent, "control.read", args.clone())
            .await
            .unwrap_err(),
        "permission_denied"
    );
    fixture.state.hub.set_setting(
        crate::admin::PERMISSIONS_SETTING.into(),
        json!({"default_role":"operator","grants":[]}),
    );
    let result = read(&fixture.state, &parent, "control.read", args)
        .await
        .unwrap();
    let page = &result["page"]["data"];
    assert_eq!(page["schema"], "matrix.observability.perf/v1");
    assert_eq!(page["resolved_query"]["kind"], "catalog");
    assert_eq!(page["providers"][0]["acquisition"], "not_installed");
}

#[tokio::test]
async fn analytical_mcp_forwarding_preserves_fixed_http_400_and_retryable_http_429() {
    use web::capability_exposure::test_support::Fixture;
    let fixture = Fixture::new(Arc::new(super::super::Bridge)).await;
    let parent = fixture.add("analytical-caller", "codex", false).await;
    fixture.state.hub.set_setting(
        crate::admin::PERMISSIONS_SETTING.into(),
        json!({"default_role":"operator","grants":[{"account":"owner","role":"owner"}]}),
    );
    let call = |name: &str, query: Value| json!({"name":name,"input":{"query":query}});
    // These travel through the real scalar query encoder, Axum Query
    // extractors and response_value, not a parallel MCP validation grammar.
    for (name, query, guidance) in [
        (
            "diagnostics.observability_overview",
            json!({"window":"raw-user-sentinel"}),
            "window must be <N>(m|h|d) between 5m and 30d",
        ),
        (
            "diagnostics.observability_overview",
            json!({"unexpected_raw_user_sentinel":"raw-user-sentinel"}),
            cowboy::analytical_query::OVERVIEW_QUERY_FIELDS,
        ),
        (
            "diagnostics.observability_overview",
            json!({"include_trends":"raw-user-sentinel"}),
            cowboy::analytical_query::OVERVIEW_QUERY_FIELDS,
        ),
        (
            "diagnostics.ui_anomalies",
            json!({"code":"draft.anomaly.test","code_prefix":"draft."}),
            "pass either code or code_prefix, not both",
        ),
        (
            "diagnostics.ui_anomalies",
            json!({"unexpected":"raw-user-sentinel"}),
            cowboy::ui_logs::UI_QUERY_FIELDS,
        ),
        (
            "diagnostics.upgrade_overview",
            json!({"machine":"hawk","machines":"ovh"}),
            "pass machine or machines (CSV of up to 16 Machine IDs), not both",
        ),
        (
            "diagnostics.upgrade_overview",
            json!({"unexpected":"raw-user-sentinel"}),
            cowboy::analytical_query::UPGRADE_QUERY_FIELDS,
        ),
    ] {
        let error = read(&fixture.state, &parent, "control.read", call(name, query))
            .await
            .unwrap_err();
        assert_eq!(error, format!("http_400: {guidance}"));
        assert!(guidance.len() <= 280);
        assert!(!error.contains("raw-user-sentinel"));
    }
    // An uncacheable explicit refresh shares the same admission contract as
    // other uncached reads. Parallel refreshes must not amplify disk I/O.
    let args = call(
        "diagnostics.observability_overview",
        json!({"window":"2h","refresh":true}),
    );
    let (first, second) = tokio::join!(
        read(&fixture.state, &parent, "control.read", args.clone()),
        read(&fixture.state, &parent, "control.read", args)
    );
    assert!(first.is_ok() ^ second.is_ok(), "{first:?} / {second:?}");
    let error = first.err().or_else(|| second.err()).unwrap();
    assert_eq!(
        error,
        format!("http_429: {}", cowboy::analytical_query::BUSY_ERROR)
    );
}

#[tokio::test]
async fn evals_health_mcp_requires_operator_and_returns_the_fixed_shape() {
    use web::capability_exposure::test_support::Fixture;
    let fixture = Fixture::new(Arc::new(super::super::Bridge)).await;
    let parent = fixture.add("evals-reader", "codex", false).await;
    let args = json!({"name":"evals.health","input":{},"selection":{"describe":false}});
    fixture.state.hub.set_setting(
        crate::admin::PERMISSIONS_SETTING.into(),
        json!({"default_role":"viewer","grants":[]}),
    );
    assert_eq!(
        read(&fixture.state, &parent, "control.read", args.clone())
            .await
            .unwrap_err(),
        "permission_denied"
    );
    fixture.state.hub.set_setting(
        crate::admin::PERMISSIONS_SETTING.into(),
        json!({"default_role":"operator","grants":[]}),
    );
    let result = read(&fixture.state, &parent, "control.read", args)
        .await
        .unwrap();
    let health = &result["page"]["data"];
    assert_eq!(health["schema"], "matrix.evals.health/v1");
    assert_eq!(health["resolved_query"], json!({}));
    assert_eq!(health["mode"], "off");
    assert_eq!(
        health["ledger"],
        json!({"backend":"sqlite","rows":0,"bytes":null})
    );
    assert_eq!(
        health["capture"],
        json!({
            "emitted_total":0,"dropped_total":0,"emitted_24h":0,"dropped_24h":0,
        })
    );
    assert_eq!(health["projectors"], json!([]));
    assert_eq!(health["facts_24h"], json!([]));
    assert_eq!(
        health["rollups"],
        json!({
            "complete_through_ms":null,
            "dirty_hours":0,
            "session_daily":{"covered":[],"pending_days":0,"late_facts":0,"excluded_facts":0},
        })
    );
    assert_eq!(health["lanes_24h"], json!([]));
    assert_eq!(health["registry"]["packs"], json!([]));
    assert!(
        health["registry"]["digest"]
            .as_str()
            .unwrap()
            .starts_with("sha256:")
    );
    assert!(
        health["schemas"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| { row["family"] == "turn" && row["schema_version"].as_u64().is_some() })
    );
}

#[tokio::test]
async fn evals_reads_are_mode_gated_and_echo_resolved_query() {
    use crate::store::eval_facts::EvalsMode;
    use web::capability_exposure::test_support::Fixture;
    let fixture = Fixture::new(Arc::new(super::super::Bridge)).await;
    let parent = fixture.add("eval-reader", "codex", false).await;
    fixture.state.hub.set_setting(
        crate::admin::PERMISSIONS_SETTING.into(),
        json!({"default_role":"operator","grants":[]}),
    );
    for name in [
        "evals.overview",
        "evals.metric",
        "evals.compare",
        "evals.drilldown",
        "evals.exemplars",
    ] {
        let args = json!({"name":name,"input":{},"selection":{"describe":false}});
        assert_eq!(
            read(&fixture.state, &parent, "control.read", args)
                .await
                .unwrap_err(),
            "http_409: evals_off"
        );
    }
    fixture
        .state
        .store
        .as_ref()
        .unwrap()
        .set_evals_mode(EvalsMode::Monitor);
    let result = read(&fixture.state, &parent, "control.read", json!({
        "name":"evals.overview","input":{"query":{"window":"7d"}},"selection":{"describe":false},
    })).await.unwrap();
    let data = &result["page"]["data"];
    assert_eq!(data["schema"], "matrix.evals.overview/v1");
    assert_eq!(
        data["resolved_query"]["window"]["duration_ms"],
        7 * 24 * 3_600_000
    );
    assert_eq!(data["resolved_query"]["window"]["aligned"], true);
    assert!(
        data["resolved_query"]["registry_digest"]
            .as_str()
            .unwrap()
            .starts_with("sha256:")
    );
    assert!(data["resolved_query"]["complete_through_ms"].is_i64());
}

#[test]
fn browsers_default_machine_is_person_only() {
    use crate::config::{Scope, editable, patch};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("service.toml");
    let text = "schema = 1\n[browsers]\ndefault_machine = 'alpha'\n";
    std::fs::write(&path, text).unwrap();
    let config = editable(Scope::Service, &path).unwrap();
    let revision = config["revision"].as_str().unwrap();
    for change in [json!("beta"), json!(null)] {
        let error = patch(
            Scope::Service,
            &path,
            revision,
            &json!({"browsers.default_machine":change}),
        )
        .err()
        .unwrap();
        assert_eq!(error.to_string(), "operator_only_setting");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }
}

use web::capability_exposure::test_support::{Fixture, OWNER_ID};

async fn owner_fixture(pins: &[String]) -> (Fixture, SessionMeta) {
    let fixture = Fixture::with_pins(
        Arc::new(super::super::Bridge),
        crate::core::Hub::new(),
        "write-test",
        None,
        None,
        pins,
    )
    .await;
    let state = &fixture.state;
    let parent = fixture.add("parent", "codex", false).await;
    state.hub.set_setting(
        crate::admin::PERMISSIONS_SETTING.into(),
        json!({"default_role":"operator","grants":[{"account":"owner","role":"owner"}]}),
    );
    let worker=serde_json::from_value(json!({
        "session_id":parent.id,"worker_epoch":"worker","generation":"build","state":"running",
        "launch":{"session_id":parent.id,"provider":parent.provider,"provider_version":parent.provider_version,
        "provider_generation_digest":parent.provider_generation_digest,"cwd":parent.cwd,"generation":"build"}
    })).unwrap();
    let runtime = crate::remote_runtime::RemoteRuntime::for_test(state.hub.clone(), vec![worker]);
    runtime.connect_for_test();
    state
        .runtime_router
        .install(parent.machine_id.clone(), runtime);
    state.machine_control.install(
        parent.machine_id.clone(),
        "connection".into(),
        true,
        crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
        tokio::sync::mpsc::unbounded_channel().0,
    );
    assert!(control_supported(state, &parent));
    assert_eq!(
        identity(state, &parent, true).await.unwrap().principal.role,
        AdminRole::Owner
    );
    (fixture, parent)
}

async fn denied_before_reservation(
    state: &Arc<AppState>,
    parent: &SessionMeta,
    name: &str,
    input: &Value,
) {
    let args = json!({"name":name,"input":input});
    let result = apply(state, parent, args, "protected", (0, false)).await;
    assert_eq!(
        result.map_err(|e| e.code),
        Err("owner_only_preference"),
        "{name} {input}"
    );
    assert!(
        state
            .store
            .as_ref()
            .unwrap()
            .agent_operation_receipt(OWNER_ID, &parent.id, "protected")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn account_control_caller_matrix() {
    let (fixture, parent) = owner_fixture(&[]).await;
    let state = &fixture.state;
    for action in [
        "admit",
        "clear",
        "unblock",
        "logout",
        "block",
        "unadmit",
        "stop_units",
    ] {
        for revision in [0, 42] {
            let input = json!({"account":"account","body":{"action":action,"confirm":true,"expected_revision":revision}});
            if matches!(action, "block" | "unadmit" | "stop_units") {
                assert!(write_gate(state, &parent, "accounts.control", &input, false).is_ok());
            } else {
                denied_before_reservation(state, &parent, "accounts.control", &input).await;
            }
        }
    }
    for retire in [true, false] {
        let input = json!({"account":"account","body":{
            "machine_id":"hawk","expected_profile_revision":1,"expected_browser":"own","retire_placement":retire
        }});
        denied_before_reservation(state, &parent, "accounts.browser_reset", &input).await;
    }
    for name in [
        "accounts.browser_open",
        "accounts.browser_navigate",
        "accounts.browser_snapshot",
        "accounts.browser_hibernate",
        "usage.account_reset",
        "usage.account_reset_schedule",
        "usage.account_reset_cancel",
        "usage.refresh",
    ] {
        assert!(
            write_gate(state, &parent, name, &json!({}), false).is_ok(),
            "{name}"
        );
    }
    assert!(!catalog::find("accounts.cache_metrics").unwrap().write);
}

async fn refused_patch(state: &Arc<AppState>, parent: &SessionMeta, changes: Value) {
    let auth = identity(state, parent, true).await.unwrap();
    let config = || {
        crate::config::editable(crate::config::Scope::Service, &state.service_config_path).unwrap()
    };
    let before = config();
    let bytes = std::fs::read(&state.service_config_path).unwrap();
    let gate = state
        .service_config
        .get(&crate::config::schema::BROWSERS_STANDALONE);
    for revision in [before["revision"].clone(), json!("stale")] {
        let input = json!({"expected_revision":revision,"changes":changes});
        let name = "configuration.service_set";
        denied_before_reservation(state, parent, name, &input).await;
        assert_eq!(
            config_routes::dispatch_configuration(state, parent, name, &input, &auth).await,
            Err("owner_only_preference".into())
        );
        assert_eq!(config(), before);
        assert_eq!(std::fs::read(&state.service_config_path).unwrap(), bytes);
        assert_eq!(
            state
                .service_config
                .get(&crate::config::schema::BROWSERS_STANDALONE),
            gate
        );
    }
}

#[tokio::test]
async fn service_person_key_matrix() {
    let (fixture, parent) = owner_fixture(&[]).await;
    let state = &fixture.state;
    let path = &state.service_config_path;
    let report = crate::config::install(
        crate::config::Scope::Service,
        path,
        "schema = 1\n[browsers]\nstandalone = true\n",
    )
    .unwrap();
    state.service_config.reload(&report).unwrap();
    assert!(
        state
            .service_config
            .get(&crate::config::schema::BROWSERS_STANDALONE)
    );
    let viewer = state.service_config.subscribe_live_changes();
    for key in [
        "accounts.antigravity_admitted",
        "accounts.antigravity_orchestrator_grants",
        "accounts.machine_browser",
        "accounts.native_claude_future",
        "browsers.standalone",
    ] {
        for value in [json!(true), json!(false), Value::Null, json!([])] {
            refused_patch(
                state,
                &parent,
                json!({(key):value,"accounts.revocation_retry_interval":"2m"}),
            )
            .await;
        }
    }
    assert!(!viewer.has_changed().unwrap());
    let name = "configuration.service_set";
    let auth = identity(state, &parent, true).await.unwrap();
    let config = config_routes::dispatch_configuration(
        state,
        &parent,
        "configuration.service",
        &json!({}),
        &auth,
    )
    .await
    .unwrap();
    for key in [
        "browsers.default_machine",
        "diagnostics.signal_source_catalog",
        "experiments.enabled",
        "evals.mode",
    ] {
        let input = json!({"expected_revision":config["revision"],"changes":{(key):null}});
        assert_eq!(
            config_routes::dispatch_configuration(state, &parent, name, &input, &auth).await,
            Err("operator_only_setting".into())
        );
    }
    let input = json!({"expected_revision":config["revision"],"changes":{"accounts.revocation_retry_interval":"2m","accounts.antigravity_admission":true}});
    let mut operator = auth.clone();
    operator.principal.role = AdminRole::Operator;
    assert_eq!(
        config_routes::dispatch_configuration(state, &parent, name, &input, &operator).await,
        Err("permission_denied".into())
    );
    assert!(write_gate(state, &parent, name, &input, false).is_ok());
    config_routes::dispatch_configuration(state, &parent, name, &input, &auth)
        .await
        .unwrap();
    assert!(std::fs::read_to_string(path).unwrap().contains("2m"));
}

#[tokio::test]
async fn claude_placement_writes_refused_at_both_layers() {
    // Review every new Service field for a possible host restriction alias.
    for field in crate::config::Scope::Service.fields() {
        let protected = match field.key {
            "accounts.native_claude_sessions"
            | "accounts.native_claude_login"
            | "accounts.antigravity_admitted"
            | "accounts.antigravity_orchestrator_grants"
            | "accounts.machine_browser"
            | "browsers.standalone" => true,
            // Includes operator-only settings and preferences which cannot override the pin.
            "accounts.antigravity_admission"
            | "accounts.quota_holds"
            | "accounts.revocation_retry_interval"
            | "automations.default_timeout"
            | "automations.enabled"
            | "automations.manual_run_min_interval"
            | "automations.max_artifact_storage_bytes_per_owner"
            | "automations.max_automations_per_owner"
            | "automations.max_concurrent_per_account"
            | "automations.max_concurrent_runs"
            | "automations.max_consecutive_failures"
            | "automations.max_pending_revisions_per_automation"
            | "automations.max_retained_revisions_per_automation"
            | "automations.max_revision_storage_bytes_per_owner"
            | "automations.max_timeout"
            | "automations.min_interval"
            | "automations.run_ledger_retention"
            | "browsers.default_machine"
            | "capabilities.code_extras"
            | "capabilities.code_reads"
            | "capabilities.commands"
            | "capabilities.post_edit_inject"
            | "capabilities.post_edit_observe"
            | "capabilities.subagents"
            | "capabilities.swarm"
            | "capabilities.workflows"
            | "delegation.codex_min_remaining_percent"
            | "delegation.sol_max_active_per_parent"
            | "diagnostics.signal_digest_enabled"
            | "diagnostics.signal_digest_triage_session"
            | "diagnostics.signal_source_catalog"
            | "doc_translation.daily_token_budget"
            | "doc_translation.machine_order"
            | "doc_translation.max_concurrency"
            | "evals.hourly_retention_days"
            | "evals.mode"
            | "evals.raw_retention_days"
            | "experiments.ai_control_policy"
            | "experiments.enabled"
            | "experiments.facts_retention_days"
            | "experiments.hard_min_days"
            | "experiments.hard_min_sessions_per_arm"
            | "experiments.hard_srm_alpha"
            | "experiments.max_active_experiments"
            | "memory.home_machines"
            | "notifications.delivery"
            | "plugins.auto_update_idle_after"
            | "plugins.auto_update_idle_limit"
            | "plugins.auto_update_idle_sessions"
            | "plugins.catalog_keep_releases"
            | "plugins.disabled"
            | "plugins.generation_retention_interval"
            | "plugins.repin_dormant_after"
            | "plugins.repin_dormant_sessions"
            | "plugins.urgent_retention_cooldown"
            | "projects.picker_hidden"
            | "providers.antigravity.wrap_up_steering"
            | "sessions.cache_breaking_options"
            | "sessions.cache_preserving_options"
            | "sessions.memory_reclaim"
            | "sessions.memory_reclaim_below"
            | "sessions.memory_reclaim_min_idle"
            | "sessions.memory_reclaim_until"
            | "sessions.reclaim_min_idle"
            | "sessions.reclaim_on_capacity"
            | "sessions.supervisor_enabled"
            | "telemetry.frontend_performance_pilot"
            | "telemetry.frontend_performance_scope"
            | "usage.account_interval"
            | "usage.failure_backoff_max"
            | "usage.provider_window"
            | "usage.requests_per_window" => false,
            other => panic!("classify the placement effect of {other}"),
        };
        assert_eq!(
            config_routes::check_service_patch(&json!({"changes":{(field.key):null}})).is_err(),
            protected,
            "{}",
            field.key
        );
    }
    for pins in [vec![], vec!["claude-code=ovh".into()]] {
        let (fixture, parent) = owner_fixture(&pins).await;
        let state = &fixture.state;
        std::fs::write(&state.service_config_path, "schema = 1\n").unwrap();
        let policy = || {
            ["ovh", "hawk"].map(|machine| state.supervisor.runtime_allowed("claude-code", machine))
        };
        let before = policy();
        assert_eq!(before, [!pins.is_empty(), false]);
        for key in [
            "accounts.native_claude_sessions",
            "accounts.native_claude_login",
            "accounts.machine_browser",
            "runtime_restrictions",
            "runtime_restrictions.claude-code",
            "provider_runtime_machines",
            "auth.pinned_custody_allowed",
        ] {
            for value in [json!(true), Value::Null, json!(["claude-code=hawk"])] {
                refused_patch(state, &parent, json!({(key):value})).await;
                refused_patch(
                    state,
                    &parent,
                    json!({(key):value,"accounts.antigravity_admission":false}),
                )
                .await;
                assert_eq!(policy(), before);
                assert!(state.provider_auth_executors.lock().is_empty());
            }
        }
    }
}

#[tokio::test]
async fn agent_mutations_are_person_only() {
    let (fixture, parent) = owner_fixture(&[]).await;
    for action in ["create", "update", "patch", "duplicate", "archive"] {
        denied_before_reservation(
            &fixture.state,
            &parent,
            &format!("agents.{action}"),
            &json!({"id":"agt-test"}),
        )
        .await;
    }
}

#[tokio::test]
async fn ci_control_and_http_share_registry_and_permissions() {
    let (fixture, parent) = owner_fixture(&[]).await;
    let state = &fixture.state;
    let auth = identity(state, &parent, true).await.unwrap();
    let mut viewer = auth.clone();
    viewer.principal.role = AdminRole::Viewer;
    let app = web::ci_routes::routes().with_state(state.store.clone());
    let submit =
        json!({"repo":"demo","change_id":"first","intent":"one","revision_oid":"a".repeat(40)});
    assert!(!permitted("ci.change_submit", &viewer.principal));
    let request = product_request(
        "POST",
        "/api/ci/changes",
        "ci.change_submit",
        &json!({"body":submit}),
        &viewer,
        None,
    )
    .unwrap();
    assert_eq!(app.clone().oneshot(request).await.unwrap().status(), 403);
    let args = json!({"name":"ci.change_submit","input":{"body":submit}});
    for _ in 0..2 {
        let result = apply(state, &parent, args.clone(), "ci-submit", (0, false))
            .await
            .map_err(|e| e.code)
            .unwrap();
        assert_eq!(result["status"], "accepted", "{result}");
    }
    let call = async |method: &str, path: &str, body: Value| {
        let request =
            product_request(method, path, "", &json!({"body":body}), &auth, None).unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        response_value(response, false).await
    };
    let first = call("GET", "/api/ci/changes/first", Value::Null)
        .await
        .unwrap();
    assert_eq!(first["owner_session_id"], parent.id);
    assert_eq!(first["state"], "Queued");
    let revision = call(
        "POST",
        "/api/ci/changes/first/revise",
        json!({"revision_oid":"b".repeat(40)}),
    )
    .await
    .unwrap();
    assert_eq!(revision["current_revision"], 2);
    let second=call("POST","/api/ci/changes",json!({"repo":"demo","change_id":"second","intent":"two","depends_on":["first"],"revision_oid":"c".repeat(40),"risk_tier":"high"})).await.unwrap();
    assert_eq!(second["state"], "Holding");
    let mut bundle = json!({"bundle_id":"pair","planner_session_id":parent.id,"repo":"demo","target_branch":"main","change_ids":["second"]});
    assert!(
        call("POST", "/api/ci/bundles", bundle.clone())
            .await
            .is_err()
    );
    bundle["change_ids"] = json!(["second", "first"]);
    assert_eq!(
        call("POST", "/api/ci/bundles", bundle).await.unwrap()["change_ids"],
        json!(["first", "second"])
    );
    let filtered = call(
        "GET",
        "/api/ci/changes?repo=demo&state=holding",
        Value::Null,
    )
    .await
    .unwrap();
    assert_eq!(filtered["changes"], json!([second]));
    let fleet = call("GET", "/api/ci/fleet/state?repo=demo", Value::Null)
        .await
        .unwrap();
    let snapshot = read(
        state,
        &parent,
        "control.read",
        json!({"name":"ci.fleet_state","input":{"query":{"repo":"demo"}}}),
    )
    .await
    .unwrap();
    assert_eq!(
        snapshot["revision"],
        crate::managed_calls::canonical_digest(&fleet)
    );
    assert_eq!(fleet["changes"].as_array().unwrap().len(), 2);
    for field in ["jobs", "workers", "hosts", "train"] {
        assert_eq!(fleet[field], json!([]));
    }
    assert_eq!(
        call("GET", "/api/ci/fleet/state?repo=demo", Value::Null)
            .await
            .unwrap(),
        fleet
    );
    let empty = call("GET", "/api/ci/fleet/state?repo=other", Value::Null)
        .await
        .unwrap();
    assert_eq!(empty["changes"], json!([]));
    assert_eq!(
        call("POST", "/api/ci/changes/first/withdraw", json!({}))
            .await
            .unwrap()["state"],
        "Withdrawn"
    );
    assert!(
        call(
            "POST",
            "/api/ci/changes/first/revise",
            json!({"revision_oid":"d".repeat(40)})
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn agent_initiated_use_toggle_is_person_only() {
    use crate::store::provider_accounts::{Change, Mutation};
    use web::capability_exposure::test_support::{Fixture, OWNER_ID};
    let fixture = Fixture::new(Arc::new(super::Bridge)).await;
    let state = &fixture.state;
    let meta = fixture.add("parent", "codex", false).await;
    let store = state.store.as_ref().unwrap();
    store
        .mutate_provider_accounts(
            OWNER_ID,
            "seed",
            &Mutation {
                expected_revision: 0,
                change: Change::Create {
                    provider_id: "claude-code".into(),
                    label: "Claude".into(),
                },
            },
        )
        .await
        .unwrap();
    let registry = store.provider_accounts(OWNER_ID).await.unwrap();
    let id = registry.accounts[0].id.clone();
    // The fixture has no signed catalog; project the metadata row directly.
    store
        .backfill_account_metadata(
            OWNER_ID,
            &id,
            "claude-code",
            &cowboy_provider_sdk::backend::BackendMethod {
                id: "api-key".into(),
                kind: cowboy_provider_sdk::backend::CredentialKind::ApiKey,
                custody: cowboy_provider_sdk::backend::Custody::Portable,
                credential_schema: "key-v1".into(),
                requires_host_placement_pin: false,
                service_admission_required: false,
                network_constraints: vec![],
                identity_extractor: String::new(),
            },
            "anthropic",
        )
        .await
        .unwrap();
    let toggle = |revision, value| Mutation {
        expected_revision: revision,
        change: Change::SetAgentInitiatedUse {
            id: id.clone(),
            value,
        },
    };
    use crate::store::provider_accounts::agent_use::AgentInitiatedUse::{Allow, Deny};
    // The HTTP handler and the MCP adapter share this predicate.
    assert!(web::provider_accounts::requires_person(&toggle(
        registry.revision,
        Allow
    )));
    for value in ["allow", "deny"] {
        let result = super::account_actions::execute(
            state,
            &meta,
            "accounts.update",
            json!({"expected_revision":registry.revision,"change":{"type":"set_agent_initiated_use","id":id,"value":value}}),
            "agent-toggle",
        )
        .await;
        assert_eq!(result.map_err(|e| e.code), Err("owner_only_preference"));
    }
    let operation = super::actions::document_operation(&meta.id, "agent-toggle");
    assert!(
        store
            .provider_account_receipt(OWNER_ID, &operation)
            .await
            .unwrap()
            .is_none()
    );
    // A person's write goes through the shared writer and lands in metadata.
    web::provider_accounts::update_value(
        &state.accounts,
        OWNER_ID,
        "person-toggle",
        &toggle(registry.revision, Allow),
    )
    .await
    .unwrap();
    let row = store
        .account_metadata(OWNER_ID, id.as_str())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.agent_initiated_use.as_deref(), Some("allow"));
    let revision = store.provider_accounts(OWNER_ID).await.unwrap().revision;
    web::provider_accounts::update_value(
        &state.accounts,
        OWNER_ID,
        "person-toggle-2",
        &toggle(revision, Deny),
    )
    .await
    .unwrap();
    let row = store
        .account_metadata(OWNER_ID, id.as_str())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.agent_initiated_use.as_deref(), Some("deny"));
}
