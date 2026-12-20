use super::*;
use crate::store::policy_profiles::{Sandbox, legacy_defaults_policy};
use agent_tools::{AgentTools, SessionTools};

#[test]
fn policy_profiles_shadow_legacy_sessions() {
    let builtin = AgentTools::builtin("codex");
    for (name, kind, partial) in [
        ("owner", Input::Session, json!({"memory":{"recall":false}})),
        (
            "managed_child",
            Input::Parent,
            json!({"calls":{"enabled":false}}),
        ),
        ("review", Input::Call, json!({"calls":{"targets":[]}})),
        (
            "automation",
            Input::Trigger,
            json!({"memory":{"tools":false},"calls":{"max_per_turn":1}}),
        ),
    ] {
        let mut document = json!(builtin);
        if name == "review" {
            document["calls"].as_object_mut().unwrap().remove("review");
        }
        let update:SessionTools=serde_json::from_value(json!({"schema":1,"memory":partial.get("memory").cloned().unwrap_or(json!({})),"calls":partial.get("calls").cloned().unwrap_or(json!({}))})).unwrap();
        for raw in [document, Value::Null] {
            let group =
                agent_tools::previous_group("codex", [raw.clone(), Value::Null, Value::Null]);
            let migrated = legacy_defaults_policy(&group).unwrap();
            let original: AgentTools =
                serde_json::from_value(raw).unwrap_or_else(|_| builtin.clone());
            let original = original.for_caller("codex");
            let mut legacy = tool_policy(&original);
            assert_eq!(migrated, legacy, "{name}");
            let mut overlay = tool_policy(&original.overlay(&update).for_caller("codex"));
            overlay.restrict(&legacy);
            if matches!(kind, Input::Parent | Input::Trigger) {
                overlay.sandboxes = Some([Sandbox::ReadOnly].into());
            }
            legacy.restrict(&overlay);
            let mut rows = [
                Input::Vendor,
                Input::Identity,
                Input::Credential,
                Input::Grant,
                Input::RuntimeMachine,
                Input::WorkspaceMachine,
                Input::RuntimeCapabilities,
                Input::WorkspaceCapabilities,
                Input::Runtime,
                Input::User,
                Input::Agent,
                Input::Workspace,
            ]
            .map(|k| floor(k, name, 1, EffectivePolicy::default()))
            .to_vec();
            rows.push(floor(Input::Global, name, 1, migrated));
            rows.push(floor(kind, name, 1, overlay));
            assert_eq!(EffectivePolicy::resolve(&rows).unwrap(), legacy, "{name}");
        }
    }
}

#[test]
fn policy_profiles_dispatch_bounds_and_memory_cache() {
    let mut agent:AgentRevision=serde_json::from_value(json!({
 "runtime":"codex","backend_id":"codex.openai","account_id":"account","model":"m","effort":"low","override_policy":{},"placement":{"runtime_machine_id":"hawk","execution_machine_id":["runner"]},"tools":["skills.load"],"mcp_bindings":[],"skills":[],"budgets":{},"concurrency":1,"roles":[],"unattended_eligible":false
 })).unwrap();
    let mut maximum = EffectivePolicy {
        tools: Some(agent.tools.iter().cloned().collect()),
        ..Default::default()
    };
    assert!(agent_bounds(&mut maximum, &agent, "hawk", "runner", None).is_ok());
    assert!(agent_bounds(&mut maximum, &agent, "hawk", "other", None).is_err());
    assert!(maximum.permits_tool("skills.load"));
    assert!(!maximum.permits_tool("calls.start"));
    for limit in [0, 1000] {
        agent.budgets.insert("spend_micros".into(), json!(limit));
        assert!(agent_bounds(&mut maximum, &agent, "hawk", "runner", None).is_err());
    }
    let hub = crate::core::Hub::new();
    let meta =
        crate::server::capability_exposure::test_support::register(&hub, "memory", "codex", true);
    hub.set_memory_ceiling(&meta.id, meta.active_agent_no, false, false);
    let launch = agent_tools::launch_extensions(&hub, &meta);
    assert!(!launch.memory_tools && !launch.memory_recall);
    assert_eq!(
        hub.memory_ceiling(&meta.id, meta.active_agent_no + 1),
        Some((false, false))
    );
}

#[tokio::test]
async fn policy_profiles_continuation_is_scoped_to_creation() {
    assert!(CONTINUATION.try_with(Clone::clone).is_err());
    CONTINUATION
        .scope("source".into(), async {
            assert_eq!(CONTINUATION.with(Clone::clone), "source");
        })
        .await;
    assert!(CONTINUATION.try_with(Clone::clone).is_err());
}

#[test]
fn policy_profiles_call_exceptions_do_not_override_gateway_denials() {
    let request = |purpose| {
        crate::managed_calls::Request::parse(json!({
        "schema":1,"request_id":"r-1","purpose":purpose,"instruction":"Do the task",
        "context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"}
    }).to_string().as_bytes()).unwrap()
    };
    let mut tools = AgentTools::builtin("codex");
    tools.calls.enabled = true;
    tools.calls.images = true;
    tools.calls.self_images = true;
    let mut frozen = tool_policy(&tools);
    eligibility::qualify(&mut frozen, "codex");
    let allows = |p: &EffectivePolicy, target, kind| {
        allows_call(p, "codex", target, &request(kind), &tools.calls)
    };
    assert!(allows(&frozen, "codex", "analysis"));
    assert!(allows(&frozen, "codex", "image_generate"));
    assert!(allows(&frozen, "antigravity", "analysis"));
    assert!(!allows(&frozen, "antigravity", "image_generate"));
    let mut reduced = tools.clone();
    reduced.calls.self_images = false;
    reduced.calls.targets.clear();
    let mut live = tool_policy(&reduced);
    eligibility::qualify(&mut live, "codex");
    frozen.restrict(&live);
    assert!(!allows(&frozen, "codex", "image_generate"));
    assert!(!allows(&frozen, "codex", "analysis"));
    assert!(allows(&frozen, "antigravity", "analysis"));
    frozen.tools = Some(BTreeSet::new());
    assert!(!allows(&frozen, "antigravity", "analysis"));
}

fn registration(id: &str, account: &str, machine: &str) -> crate::core::SessionRegistration {
    use crate::core::{SessionOrigin, SessionRegistration};
    use crate::server::capability_exposure::test_support::OWNER_ID;
    SessionRegistration {
        id: id.into(),
        provider: "codex".into(),
        provider_account_id: account.parse().unwrap(),
        provider_version: String::new(),
        provider_generation_digest: String::new(),
        provider_auth_generation: None,
        provider_behavior: None,
        machine_id: machine.into(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: None,
        cwd: "/tmp".into(),
        title: "local".into(),
        origin: SessionOrigin::Api,
        system: false,
        owner_user_id: Some(OWNER_ID.into()),
        owner_username: None,
    }
}

#[tokio::test]
async fn policy_profiles_managed_child_has_its_own_runtime() -> Result<()> {
    use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
    let fixture = Fixture::with_pins(
        Arc::new(peer_notices::tests::UnusedAgentApi),
        crate::core::Hub::new(),
        "placement-test",
        None,
        None,
        &["codex=hawk".into(), "codex=ovh".into()],
    )
    .await;
    let state = &fixture.state;
    let db = store(state)?;
    let (account, _, preset) = tests_support::legacy_variant(state).await?;
    let (tx, _commands) = tokio::sync::mpsc::unbounded_channel();
    for machine in ["hawk", "ovh", "other"] {
        db.execute_for_test(&format!("INSERT INTO machines(id,display_name,connection_mode,platform,architecture,status) VALUES ('{machine}','{machine}','outbound_wss','linux','x86_64','offline') ON CONFLICT(id) DO NOTHING")).await?;
        state
            .machine_control
            .install(machine.into(), machine.into(), true, 70, tx.clone());
    }
    let parent = registration("parent", &account, "hawk");
    reserve(
        state,
        &parent,
        None,
        Some(&preset.id),
        None,
        CallerKind::PersonInteractive,
        None,
    )
    .await
    .map_err(anyhow::Error::msg)?;
    let meta = crate::core::Hub::prepare_session(parent);
    db.insert_session(&meta).await?;
    assert!(state.hub.project_persisted_session(meta));
    let frozen = db.frozen_policy("parent").await?.unwrap();
    assert_eq!(frozen.maximum.placements, placement("hawk").placements);
    let child = registration("child", &account, "ovh");
    let lineage = Some(("parent", false));
    reserve(
        state,
        &child,
        None,
        Some(&preset.id),
        lineage,
        CallerKind::AgentInitiated,
        None,
    )
    .await
    .map_err(anyhow::Error::msg)?;
    db.registration_intent("child", OWNER_ID).await?;
    let meta = crate::core::Hub::prepare_session(child);
    db.insert_session(&meta).await?;
    assert!(state.hub.project_persisted_session(meta));
    let frozen = db.frozen_policy("child").await?.unwrap();
    assert_eq!(frozen.input_id(Input::Parent), Some("parent"));
    assert_eq!(frozen.maximum.placements, placement("ovh").placements);
    assert_eq!(
        current(state, "child").await?.unwrap().placements,
        placement("ovh").placements
    );
    assert!(!state.supervisor.runtime_allowed("codex", "other"));
    let denied = registration("denied", &account, "other");
    assert!(
        reserve(
            state,
            &denied,
            None,
            Some(&preset.id),
            lineage,
            CallerKind::AgentInitiated,
            None
        )
        .await
        .is_err()
    );
    assert!(db.registration_intent("denied", OWNER_ID).await.is_err());
    Ok(())
}

#[tokio::test]
async fn generated_agents_leave_call_concurrency_to_tools() -> Result<()> {
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let db = store(state)?;
    let (account, _, preset) = tests_support::legacy_variant(state).await?;
    db.execute_for_test("INSERT INTO machines(id,display_name,connection_mode,platform,architecture,status) VALUES ('hawk','hawk','outbound_wss','linux','x86_64','offline') ON CONFLICT(id) DO NOTHING").await?;
    let (tx, _commands) = tokio::sync::mpsc::unbounded_channel();
    state
        .machine_control
        .install("hawk".into(), "hawk".into(), true, 70, tx);
    let caller = registration("caller", &account, "hawk");
    reserve(
        state,
        &caller,
        None,
        Some(&preset.id),
        None,
        CallerKind::PersonInteractive,
        None,
    )
    .await
    .map_err(anyhow::Error::msg)?;
    let meta = crate::core::Hub::prepare_session(caller);
    db.insert_session(&meta).await?;
    assert!(state.hub.project_persisted_session(meta.clone()));
    // The frozen policy carries the Agent's placeholder, which is no limit.
    assert_eq!(
        current(state, "caller").await?.unwrap().concurrency,
        Some(1)
    );
    let calls = agent_tools::admitted_calls(state, &meta).await;
    assert!(calls.enabled);
    assert_eq!(calls.max_concurrent, 3);
    // The Tools setting still binds, also when it is one.
    let mut tools = agent_tools::agent_defaults(state, "codex").0;
    for limit in [1, 2] {
        tools.calls.max_concurrent = limit;
        state
            .hub
            .set_setting("agent_tools:codex".into(), json!(tools));
        let calls = agent_tools::admitted_calls(state, &meta).await;
        assert_eq!(calls.max_concurrent, limit);
    }
    Ok(())
}

#[tokio::test]
async fn policy_profiles_persistent_local_registration_pins_the_requested_preset() -> Result<()> {
    use crate::server::capability_exposure::test_support::OWNER_ID;
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let db = store(state)?;
    let (account, expected, preset) = tests_support::legacy_variant(state).await?;
    let principal = crate::product_auth::ProductPrincipal {
        user_id: OWNER_ID.into(),
        username: "owner".into(),
        role: crate::admin::AdminRole::Owner,
    };
    let name = format!("codex/{}", preset.id);
    let config = json!({"agent":{"preset":name}});
    assert_eq!(automation_preset(&config)?, Some(name.as_str()));
    assert!(automation_preset(&json!({"agent":{"preset":false}})).is_err());
    let auth = AuthenticatedProductRequest {
        principal,
        caller: crate::prompt_origin::RequestCaller::Person,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    };
    let req =
        serde_json::from_value(json!({"provider":"codex","machine_id":"local","preset":name}))?;
    assert!(state.machine_control.connection_protocol("local").is_none());
    assert!(state.runtime_router.runtime("local").is_none());
    let response = Box::pin(crate::server::session_api::create_local_session(
        state,
        &auth,
        req,
        "local-intent".into(),
        Some("/tmp".into()),
        account.parse().unwrap(),
        None,
    ))
    .await;
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 4096).await?;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        String::from_utf8_lossy(&body)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&body)?["launch_blocked"],
        "named_account_requires_enrolled_runtime"
    );
    let prompt = serde_json::from_value(
        json!({"provider":"codex","machine_id":"local","initial_prompt":"test"}),
    )?;
    let refused = Box::pin(crate::server::session_api::create_local_session(
        state,
        &auth,
        prompt,
        "local-prompt".into(),
        None,
        account.parse().unwrap(),
        None,
    ))
    .await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    assert!(state.hub.session_info("local-prompt").is_none());
    assert!(db.frozen_policy("local-prompt").await?.is_none());
    let meta = state.hub.session_info("local-intent").unwrap().meta;
    assert!(meta.require_runtime_launch().is_err());
    assert_eq!(meta.status, crate::agent_model::Status::Exited);
    assert!(db.registration_intent(&meta.id, OWNER_ID).await.is_err());
    let policy = db.frozen_policy(&meta.id).await?.unwrap();
    assert_eq!(policy.scope().agent, expected);
    assert_eq!(policy.input_id(Input::RuntimeMachine), Some("local"));
    assert_eq!(policy.input_id(Input::WorkspaceMachine), Some("local"));
    assert!(policy.maximum.permits_tool("skills.list"));
    assert_eq!(policy.maximum.mcp, Some(Vec::new()));
    assert!(
        live::machine_floors(state, "local", "hawk", None)
            .await
            .is_err()
    );
    let child = registration("orchestrated", &account, "local");
    reserve_orchestrated(state, &child, &meta)
        .await
        .map_err(anyhow::Error::msg)?;
    let child = crate::core::Hub::prepare_session(child);
    db.insert_session(&child).await?;
    let pinned = db.frozen_policy(&child.id).await?.unwrap();
    assert_eq!(pinned.input_id(Input::Parent), Some(meta.id.as_str()));
    assert_eq!(pinned.scope().agent, expected);
    assert_eq!(pinned.maximum.mcp, Some(Vec::new()));
    assert!(state.hub.project_persisted_session(child.clone()));
    agent_tools::store_session(
        &state.hub,
        &child.id,
        Some(json!({"schema":1,"calls":{"enabled":false},"memory":{}})),
    );
    let spawner = crate::server::swarms::spawn::policy_parent(state, &meta, &child.id).unwrap();
    let helper = registration("depth-two", &account, "local");
    reserve_orchestrated(state, &helper, &spawner)
        .await
        .map_err(anyhow::Error::msg)?;
    db.insert_session(&crate::core::Hub::prepare_session(helper))
        .await?;
    let frozen = db.frozen_policy("depth-two").await?.unwrap();
    assert_eq!(frozen.input_id(Input::Parent), Some(child.id.as_str()));
    assert!(frozen.maximum.denials.contains("calls"));
    assert!(!policy.maximum.denials.contains("calls"));
    queued_revocation(state, &meta).await?;
    Ok(())
}

async fn queued_revocation(state: &AppState, parent: &crate::core::SessionMeta) -> Result<()> {
    let request=crate::managed_calls::Request::parse(json!({
        "schema":1,"request_id":"policy-prep","purpose":"analysis","instruction":"Check",
        "context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"}
    }).to_string().as_bytes()).unwrap();
    let record = serde_json::from_value(json!({
        "schema":1,"call_id":"call-policy","request_id":request.request_id,
        "request_digest":request.digest(),"provider":"codex","purpose":request.purpose,"access":request.access,
        "labels":request.labels,"placement":{"service_id":"svc-1","parent_session_id":parent.id,"parent_revision":"r1","machine_id":"local","workspace_id":"project","cwd":"/tmp"},
        "child_session_id":"queued-child","state":"queued","revision":1,"created_at_ms":1,"updated_at_ms":1
    }))?;
    let record = store(state)?.admit_managed_call(&record, &request).await?;
    assert_eq!(resume_child(state, &record).await, Ok(()));
    agent_tools::store_session(
        &state.hub,
        &parent.id,
        Some(json!({"schema":1,"calls":{"enabled":false},"memory":{}})),
    );
    assert_eq!(resume_child(state, &record).await, Err("policy_refused"));
    Ok(())
}

#[tokio::test]
async fn fresh_head_conflict_precedes_even_attempted_link_capture() -> Result<()> {
    use crate::server::capability_exposure::test_support::OWNER_ID;
    use std::sync::atomic::{AtomicBool, Ordering};
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let db = store(state)?;
    let (_, account) = tests_support::seed(state, "codex").await?;
    tests_support::identity(state).await?;
    let definition = tests_support::signed_default(state, &account, true)?;
    let agent = db
        .create_agent(OWNER_ID, "Fresh", &definition, None)
        .await?;
    let auth = AuthenticatedProductRequest {
        principal: crate::product_auth::ProductPrincipal {
            user_id: OWNER_ID.into(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        },
        caller: crate::prompt_origin::RequestCaller::Person,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    };
    let mut req: crate::server::NewSessionRequest = serde_json::from_value(
        json!({"agent_id":agent,"agent_revision":1,"machine_id":"local","context_sources":["missing-link"]}),
    )?;
    super::super::prepare_session(state, &auth, &mut req)
        .await
        .map_err(anyhow::Error::msg)?;
    db.revise_agent(OWNER_ID, &agent, 1, "Updated", &definition, false)
        .await?;
    let changed = std::sync::Arc::new(AtomicBool::new(false));
    let id = "stale-create";
    let response = FRESH_WEB
        .scope(
            changed.clone(),
            Box::pin(crate::server::session_api::create_local_session(
                state,
                &auth,
                req,
                id.into(),
                Some("/tmp".into()),
                account.parse().unwrap(),
                None,
            )),
        )
        .await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert!(
        changed.load(Ordering::Acquire),
        "{:?}",
        axum::body::to_bytes(response.into_body(), 4096).await?
    );
    assert!(db.registration_intent(id, OWNER_ID).await.is_err());
    assert!(
        db.get_setting(&crate::session_context::key(id))
            .await?
            .is_none()
    );
    assert!(state.hub.session_info(id).is_none());
    Ok(())
}

#[tokio::test]
async fn a_directory_default_that_selects_nothing_keeps_its_reason() -> Result<()> {
    use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
    let fixture = Fixture::with_pins(
        Arc::new(peer_notices::tests::UnusedAgentApi),
        crate::core::Hub::new(),
        "directory-mcp-test",
        None,
        None,
        &["codex=hawk".into()],
    )
    .await;
    let state = &fixture.state;
    let db = store(state)?;
    let (account, _, preset) = tests_support::legacy_variant(state).await?;
    let key = "ssh-ed25519 QUJD";
    db.execute_for_test(&format!("INSERT INTO machines(id,display_name,connection_mode,platform,architecture,status,public_key) VALUES ('hawk','hawk','local','linux','x86_64','offline','{key}') ON CONFLICT(id) DO UPDATE SET public_key=excluded.public_key")).await?;
    let active = |digit: &str| {
        json!({
            "plugin_id":"suger","plugin_version":"0.3.0","plugin_kind":"mcp_server","state":"active",
            "generation_digest":format!("sha256:{}", digit.repeat(64)),
            "contract_fingerprint":format!("sha256:{}", "c".repeat(64)),
        })
    };
    let inventory = json!({
        "plugins":[active("a"), active("b")],
    });
    db.machine_connected("hawk", key, "epoch", "linux", "x86_64", "local", &inventory)
        .await?;
    let (tx, _commands) = tokio::sync::mpsc::unbounded_channel();
    state
        .machine_control
        .install("hawk".into(), "epoch".into(), true, 70, tx);
    let principal = crate::product_auth::ProductPrincipal {
        user_id: OWNER_ID.into(),
        username: "owner".into(),
        role: crate::admin::AdminRole::Owner,
    };
    let defaults = r#"[{"name":"suger","plugin_id":"suger","tools":["suger_read"]}]"#;
    state
        .hub
        .sync_apply_as(
            &crate::server::client_commands::folder_actor(state, &principal),
            "folders",
            "directory".into(),
            "create",
            &json!({"id":"work","name":"Work","defaults":{"mcp_bindings":defaults}}),
        )
        .map_err(anyhow::Error::msg)?;
    for (id, split, expected) in [
        ("ambiguous", Some("hawk"), "several active generations"),
        ("unsupported", None, "single-Machine sessions"),
    ] {
        let session = registration(id, &account, "hawk");
        reserve(
            state,
            &session,
            None,
            Some(&preset.id),
            None,
            CallerKind::PersonInteractive,
            Some((&principal, Some("work"), split)),
        )
        .await
        .map_err(anyhow::Error::msg)?;
        let meta = crate::core::Hub::prepare_session(session);
        db.insert_session(&meta).await?;
        assert!(state.hub.project_persisted_session(meta));
        mcp_bindings::defaults::resolve_at_creation(state, &principal, id, Some("work")).await;
        let frozen = db.frozen_policy(id).await?.unwrap();
        assert_eq!(frozen.maximum.mcp, Some(Vec::new()), "{id}");
        let outcome = mcp_bindings::defaults::observation(&state.hub, id);
        assert_eq!(outcome["state"], "skipped", "{id}: {outcome}");
        let reason = outcome["reason"].as_str().unwrap();
        assert!(reason.contains(expected), "{id}: {reason}");
    }
    Ok(())
}

#[test]
fn a_ceiling_that_discards_every_optional_binding_says_so() {
    let binding = |name: &str| -> crate::mcp_binding::Binding {
        serde_json::from_value(json!({
            "name":name,"tools":["read"],
            "server":{"plugin_id":name,"generation_digest":format!("sha256:{}", "a".repeat(64))},
        }))
        .unwrap()
    };
    let narrowed = |allowed: Vec<crate::mcp_binding::Binding>| {
        let mut selection = mcp_bindings::defaults::Selection {
            bindings: vec![binding("one"), binding("two")],
            ..Default::default()
        };
        let mut signed = Floor::signed("a".repeat(32), selection.bindings.clone()).unwrap();
        let ceiling = Floor::signed("b".repeat(32), allowed).unwrap();
        narrow_optional(&mut signed, &[ceiling], &mut selection);
        (signed.policy.mcp.unwrap().len(), selection.skipped)
    };
    assert_eq!(narrowed(vec![binding("one")]), (1, None));
    let (left, skipped) = narrowed(Vec::new());
    assert_eq!(left, 0);
    assert!(skipped.unwrap().contains("allows none"));
}
