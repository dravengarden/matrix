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

#[tokio::test]
async fn policy_profiles_persistent_local_registration_pins_the_requested_preset() -> Result<()> {
    use crate::core::{SessionOrigin, SessionRegistration};
    use crate::server::capability_exposure::test_support::OWNER_ID;
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let db = store(state)?;
    let (account, expected, preset) = tests_support::legacy_variant(state).await?;
    let registration = |id: &str| SessionRegistration {
        id: id.into(),
        provider: "codex".into(),
        provider_account_id: account.parse().unwrap(),
        provider_version: String::new(),
        provider_generation_digest: String::new(),
        provider_auth_generation: None,
        provider_behavior: None,
        machine_id: "local".into(),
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
    };
    let principal = crate::product_auth::ProductPrincipal {
        user_id: OWNER_ID.into(),
        username: "owner".into(),
        role: crate::admin::AdminRole::Owner,
    };
    let name = format!("codex/{}", preset.id);
    let config = json!({"agent":{"preset":name}});
    assert_eq!(automation_preset(&config)?, Some(name.as_str()));
    assert!(automation_preset(&json!({"agent":{"preset":false}})).is_err());
    let parent = registration("local-intent");
    reserve(
        state,
        &parent,
        None,
        Some(&name),
        None,
        CallerKind::PersonInteractive,
        Some((&principal, None)),
    )
    .await
    .map_err(anyhow::Error::msg)?;
    let meta = crate::core::Hub::prepare_session(parent);
    db.insert_session(&meta).await?;
    assert!(state.hub.project_persisted_session(meta.clone()));
    let policy = db.frozen_policy(&meta.id).await?.unwrap();
    assert_eq!(policy.scope().agent, expected);
    assert_eq!(policy.input_id(Input::RuntimeMachine), Some("local"));
    assert_eq!(policy.input_id(Input::WorkspaceMachine), Some("local"));
    assert!(policy.maximum.permits_tool("skills.list"));
    assert_eq!(policy.maximum.mcp, Some(Vec::new()));
    assert!(live::machine_floors(state, "local", "hawk").await.is_err());
    let child = registration("orchestrated");
    reserve_orchestrated(state, &child, &meta)
        .await
        .map_err(anyhow::Error::msg)?;
    let child = crate::core::Hub::prepare_session(child);
    db.insert_session(&child).await?;
    let pinned = db.frozen_policy(&child.id).await?.unwrap();
    assert_eq!(pinned.input_id(Input::Parent), Some(meta.id.as_str()));
    assert_eq!(pinned.scope().agent, expected);
    assert_eq!(pinned.maximum.mcp, Some(Vec::new()));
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
    assert!(resume_child(state, &record).await);
    agent_tools::store_session(
        &state.hub,
        &parent.id,
        Some(json!({"schema":1,"calls":{"enabled":false},"memory":{}})),
    );
    assert!(!resume_child(state, &record).await);
    Ok(())
}
