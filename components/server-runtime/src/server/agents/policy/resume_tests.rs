use super::*;
use crate::server::capability_exposure::test_support::OWNER_ID;
use base64::Engine as _;
use sha2::Digest as _;
use std::sync::Arc;

async fn frozen_session(
    state: &AppState,
    machine: &str,
    id: &str,
    agent: &str,
    account: &str,
) -> Result<()> {
    let db = store(state)?;
    let revision = db
        .agents(OWNER_ID)
        .await?
        .into_iter()
        .find(|(id, _)| id == agent)
        .unwrap()
        .1
        .current_revision;
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let token = state
        .machine_control
        .install(machine.into(), "epoch".into(), false, u16::MAX, tx);
    state.machine_control.mark_managed_resume_supported(&token);
    let floors = inputs(
        state,
        Target {
            owner: OWNER_ID,
            agent,
            revision,
            runtime: machine,
            execution: machine,
            initiated: false,
            credential: None,
            workspace: None,
        },
    )
    .await?;
    db.reserve_session_policy(id, OWNER_ID, agent, revision, &floors)
        .await?;
    let meta = crate::core::Hub::prepare_session(crate::core::SessionRegistration {
        id: id.into(),
        provider: "antigravity".into(),
        provider_version: String::new(),
        provider_generation_digest: String::new(),
        provider_account_id: account.parse().unwrap(),
        provider_auth_generation: None,
        provider_behavior: None,
        machine_id: machine.into(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: None,
        cwd: "/tmp".into(),
        title: id.into(),
        origin: crate::core::SessionOrigin::Api,
        system: false,
        owner_user_id: Some(OWNER_ID.into()),
        owner_username: None,
    });
    db.insert_session(&meta).await?;
    assert!(state.hub.project_persisted_session(meta));
    assert!(current(state, id).await?.is_some());
    Ok(())
}

#[tokio::test]
async fn resume_child_disconnected_floor_waits_unless_parent_or_child_revoked() -> Result<()> {
    use crate::project_placement::RuntimeRestrictions;
    let mut fixture = peer_notices::tests::fixture().await;
    let root = fixture._root.path();
    let state = Arc::get_mut(&mut fixture.state).unwrap();
    let install = |state: &mut AppState, policy| {
        state.supervisor = Arc::new(
            Supervisor::new(
                state.hub.clone(),
                root.to_owned(),
                0,
                state.runtime_router.clone(),
            )
            .with_runtime_restrictions(Arc::new(policy)),
        );
    };
    let bindings = ["antigravity=hawk".into(), "antigravity=ovh".into()];
    install(state, RuntimeRestrictions::parse(&bindings)?);
    let key = crate::machine_auth::MachineIdentity::load_or_create(root)?;
    let blob = base64::engine::general_purpose::STANDARD
        .decode(key.public_key().split_whitespace().nth(1).unwrap())?;
    let digest = format!("{:x}", sha2::Sha256::digest(blob));
    let db = store(state)?;
    let ovh = crate::machine_auth::MachineIdentity::load_or_create(&root.join("ovh"))?;
    let ovh_blob = base64::engine::general_purpose::STANDARD
        .decode(ovh.public_key().split_whitespace().nth(1).unwrap())?;
    db.execute_for_test(&format!(
        "UPDATE machines SET public_key='{}' WHERE id='ovh'",
        ovh.public_key()
    ))
    .await?;
    let token = db.create_machine_enrollment("hawk", "Hawk", 60).await?;
    let enc = base64::engine::general_purpose::STANDARD.encode([9_u8; 32]);
    db.consume_machine_enrollment(&token, key.public_key(), &enc)
        .await?;
    let (agent, account) = tests_support::seed(state, "antigravity").await?;
    let report = crate::config::check_text(
        crate::config::Scope::Service,
        &format!(
            "schema = 1\n[accounts]\nnative_claude_sessions = true\nantigravity_admitted = [\"{account}\"]\n"
        ),
        None,
    );
    state.service_config.reload(&report).unwrap();
    db.backfill_account_groups(OWNER_ID, |name| {
        provider_accounts::metadata::group_method(&state.accounts, name)
    })
    .await?;
    frozen_session(state, "hawk", "resume-parent", &agent, &account).await?;
    frozen_session(state, "ovh", "resume-child", &agent, &account).await?;
    let request = crate::managed_calls::Request::parse(json!({
        "schema":1,"request_id":"resume-call","purpose":"analysis","instruction":"Check",
        "context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"}
    }).to_string().as_bytes()).unwrap();
    let record = serde_json::from_value(json!({
        "schema":1,"call_id":"call-resume","request_id":request.request_id,
        "request_digest":request.digest(),"provider":"codex","purpose":request.purpose,"access":request.access,
        "labels":request.labels,"placement":{"service_id":"svc-1","parent_session_id":"resume-parent","parent_revision":"r1","machine_id":"hawk","workspace_id":"project","cwd":"/tmp"},
        "child_session_id":"resume-child","state":"queued","revision":1,"created_at_ms":1,"updated_at_ms":1
    }))?;
    let record = db.admit_managed_call(&record, &request).await?;
    assert_eq!(resume_child(state, &record).await, Ok(()));
    state.machine_control.disconnect("hawk");
    assert_eq!(resume_child(state, &record).await, Err(RESUME_RETRY));
    assert_eq!(
        admit_dispatch(state, "resume-parent").await,
        Admission::Wait(session_maintenance::MACHINE_CONNECTION_WAIT)
    );
    assert_eq!(
        admit_dispatch(state, "resume-child").await,
        Admission::Ready
    );
    // Disconnect after taking a supported child snapshot. Losing the
    // connection must never turn that observation into a capability denial.
    let control = &state.machine_control;
    let supported = control.connection_protocol_and_resume("ovh");
    control.disconnect("ovh");
    assert_eq!(supported, Some((u16::MAX, true)));
    assert_eq!(control.connection_protocol_and_resume("ovh"), None);
    assert_eq!(resume_child(state, &record).await, Err(RESUME_RETRY));

    // An explicitly unsupported child still takes precedence over the
    // disconnected parent, even at the same protocol version.
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    control.install("ovh".into(), "unsupported".into(), false, u16::MAX, tx);
    assert_eq!(
        control.connection_protocol_and_resume("ovh"),
        Some((u16::MAX, false))
    );
    assert_eq!(resume_child(state, &record).await, Err("policy_refused"));
    let ovh_digest = format!("{:x}", sha2::Sha256::digest(ovh_blob));
    let text = format!(
        r#"version = 1
[machines."{}"]
trusted_tags = ["egress-ovh","ipv4-static","antigravity-runtime"]
ipv4_egress = "40.160.141.233"
floor_file_digest = "{}"
[machines."{digest}"]
trusted_tags = ["antigravity-runtime"]
floor_file_digest = "{}"
[vendor.anthropic]
require_all = ["egress-ovh","ipv4-static"]
require_network = "ipv4_only_v1"
exactly_one_machine = true
[vendor.google.runtime.antigravity]
require_all = ["antigravity-runtime"]
require_network = "ipv4_only_v1"
exactly_one_machine = false
"#,
        ovh_digest,
        "b".repeat(64),
        "c".repeat(64)
    );
    state.machine_control.disconnect("ovh");
    install(
        state,
        RuntimeRestrictions::with_test_inventory(&bindings, &text)?,
    );
    assert!(!state.supervisor.runtime_allowed("antigravity", "hawk"));
    assert!(current(state, "resume-parent").await.is_err());
    assert_eq!(resume_child(state, &record).await, Err(RESUME_RETRY));
    // The installed connection is visible before the first witness ping.
    let reconnect = || {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let token = state.machine_control.install_negotiated(
            "hawk".into(),
            "reconnected".into(),
            false,
            u16::MAX,
            tx,
            Default::default(),
            (false, true),
        );
        assert!(state.machine_control.supports_managed_resume("hawk"));
        (token, rx)
    };
    let (first, _rx) = reconnect();
    assert_eq!(resume_child(state, &record).await, Err(RESUME_RETRY));
    // Failed evidence ends the grace period, even when the child is offline.
    first.finish_initial_witness();
    assert_eq!(resume_child(state, &record).await, Err("policy_refused"));
    // A queued prompt still waits: the enrolled Machine proves its egress
    // again after a route change. Nothing is sent before that.
    assert_eq!(
        admit_dispatch(state, "resume-parent").await,
        Admission::Wait(session_maintenance::EVIDENCE_WAIT)
    );
    assert!(
        state
            .supervisor
            .runtime_evidence_pending("antigravity", "hawk")
    );
    let (second, _rx2) = reconnect();
    first.finish_initial_witness();
    assert!(second.initial_witness_pending());
    assert_eq!(resume_child(state, &record).await, Err(RESUME_RETRY));
    agent_tools::store_session(
        &state.hub,
        "resume-parent",
        Some(json!({"schema":1,"calls":{"enabled":false},"memory":{}})),
    );
    assert_eq!(resume_child(state, &record).await, Err("policy_refused"));
    agent_tools::store_session(&state.hub, "resume-parent", None);
    assert_eq!(resume_child(state, &record).await, Err(RESUME_RETRY));
    install(
        state,
        RuntimeRestrictions::with_test_inventory(
            &bindings,
            &text.replace(&digest, &"f".repeat(64)),
        )?,
    );
    assert_eq!(resume_child(state, &record).await, Err("policy_refused"));
    // A Machine the policy does not enroll can never prove itself.
    assert_eq!(
        admit_dispatch(state, "resume-parent").await,
        Admission::Refused("Session policy refused this message (placement_denied)".into())
    );
    install(
        state,
        RuntimeRestrictions::with_test_inventory(&bindings, &text)?,
    );
    store(state)?.revoke_machine("ovh").await?;
    assert_eq!(resume_child(state, &record).await, Err("policy_refused"));
    assert_eq!(
        admit_dispatch(state, "resume-child").await,
        Admission::Refused("Session policy refused this message (machine_unavailable)".into())
    );
    state.machine_control.disconnect("hawk");
    assert_eq!(resume_child(state, &record).await, Err("policy_refused"));

    // End to end: a send while the Machine reconnects keeps its message and
    // its retry. A refusal would have cleared the wait and raised an error.
    let state = fixture.state.clone();
    let (tx, mut dispatches) = tokio::sync::mpsc::channel(1);
    state.hub.set_dispatch_tx(tx);
    state
        .hub
        .set_status("resume-parent", crate::core::Status::Exited, None);
    state.hub.requeue_prompt(
        "resume-parent",
        "still there?".into(),
        vec![],
        Some("c1".into()),
        None,
        None,
    );
    state.hub.retry_connected_head("resume-parent", None);
    let request = dispatches.try_recv()?;
    background_jobs::dispatch::dispatch_one(Arc::clone(&state), request).await;
    let info = state.hub.session_info("resume-parent").unwrap();
    assert_eq!(info.queue_count, 1);
    assert_eq!(
        session_maintenance::waiting(&state.hub, "resume-parent").map(|(_, reason)| reason),
        Some(session_maintenance::MACHINE_CONNECTION_WAIT.to_owned())
    );
    Ok(())
}

#[test]
fn pending_recovery_keeps_the_execution_machine_of_its_binding() {
    use crate::execution_environment::{BindingV1, ExecutionBinding, RecoveryV1};
    let previous: BindingV1 = serde_json::from_value(serde_json::json!({
        "schema": 1, "id": "binding", "revision": 1,
        "runtime": {"machine_id": "runtime", "cwd": "/runtime"},
        "environment": {"machine_id": "target", "id": "environment", "incarnation": "incarnation",
            "executor_digest": format!("sha256:{}", "a".repeat(64)), "protocol": 1},
        "workspace": {"id": "project", "worktree_id": "session", "source_path": "/source", "cwd": "/target"},
        "access": "project",
    }))
    .unwrap();
    let bound = ExecutionBinding::from_record(serde_json::to_value(&previous).unwrap());
    let recovery = RecoveryV1 {
        schema: 1,
        phase: "recovering".into(),
        operation_id: "operation".into(),
        previous,
    };
    let recovering = ExecutionBinding::from_record(serde_json::to_value(&recovery).unwrap());
    assert!(recovering.decode().is_err());
    for binding in [bound, recovering] {
        assert_eq!(execution_machine(&binding).as_deref(), Some("target"));
    }
    let unknown = ExecutionBinding::from_record(serde_json::json!({"schema": 99}));
    assert_eq!(execution_machine(&unknown), None);
}
