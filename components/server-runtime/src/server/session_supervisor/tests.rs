use super::*;
use crate::account_controls::AccountState;
use crate::agent_model::Status;
use crate::config::schema::SESSIONS_SUPERVISOR_ENABLED;
use crate::core::QueuedMessage;
use crate::deploy_activator::DeployConsumeClient;
use crate::digest::hex_sha256;
use crate::provider_account::ProviderAccountId;
use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
use crate::server::home_admission_http::{
    self, VerifiedHomeAdmissionOrigin,
    startup::{OpenedHomeAdmission, netmap_fixture, open_from_config_json_with_deploy},
};
use crate::server::peer_notices::tests as peer_fixtures;
use crate::server::provider_accounts::controls;
use crate::store::account_controls::StateChange;
use crate::task_notifications::SUPERVISOR_QUOTA_PREFIX;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode};
use axum::routing::get;
use axum::{Extension, Router};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use matrix_server_auth::deploy_approval::{
    Consumption, ConsumptionConfirmation, fixtures::profile,
};
use serde_json::{Value, json};
use std::path::Path;
use tower::ServiceExt;

const TEST_OWNER_KEY: &str = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEYMV9VFi39S4cMH4XRVUja1BSVlK3Mbzk8ZDfRkLeLMECyUBdXRVhXRpCu9oKkQY05oA99a4VuwUtGA8M244fVg";
const DEPLOY_PATH: &str = "/v1/home/packs/deploy";

struct OfflineDeploy;
impl DeployConsumeClient for OfflineDeploy {
    fn consume(
        &mut self,
        _: &Consumption,
    ) -> cardea_authorization::Result<ConsumptionConfirmation> {
        panic!("unexpected consume")
    }
    fn reconcile(&self, _: &Consumption) -> cardea_authorization::Result<ConsumptionConfirmation> {
        panic!("unexpected reconcile")
    }
}

fn workerd_path() -> std::path::PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("workerd"))
        .find(|path| path.is_file())
        .expect("pinned workerd on PATH")
}

fn supervisor_pack_value() -> Value {
    let mut pack: Value = serde_json::from_str(include_str!(
        "../../../../../contracts/actor-sdk-v1/session-supervisor-pack/session-supervisor.pack.json"
    ))
    .unwrap();
    pack["host_id"] = json!("home");
    pack
}

fn quota_pack_value() -> Value {
    let mut pack: Value = serde_json::from_str(include_str!(
        "../../../../../contracts/actor-sdk-v1/provider-packs/quota-hold.pack.json"
    ))
    .unwrap();
    pack["host_id"] = json!("home");
    pack
}

fn broken_supervisor_pack_value() -> Value {
    let source = r#"export default { async fetch(request) {
        const path = new URL(request.url).pathname;
        if (path === '/healthz') return new Response('ok');
        return new Response('broken', { status: 500 });
    }}"#;
    json!({
        "schema": "dravengarden.matrix.actor-pack/v1",
        "host_id": "home",
        "component_id": COMPONENT,
        "generation_id": hex_sha256(b"broken-supervisor-pack"),
        "origin": "FirstParty",
        "capabilities": ["read"],
        "memory_mb": 64,
        "reader_version": 1,
        "writer_version": 1,
        "module_source": source,
        "skills_manifest": "[]",
        "mcp_bindings": "{}"
    })
}

async fn deploy_pack(opened: &OpenedHomeAdmission, pack: &Value, component: Option<&str>) {
    let bytes = pack.to_string();
    let mut body = json!({
        "artifact_base64": STANDARD.encode(&bytes),
        "artifact_digest": hex_sha256(bytes.as_bytes()),
        "release_id": pack["generation_id"],
        "expected_current_digest": Value::Null,
    });
    if let Some(component_id) = component {
        body["component_id"] = json!(component_id);
    }
    let router = home_admission_http::routes()
        .layer(Extension(opened.service.clone()))
        .layer(Extension(VerifiedHomeAdmissionOrigin::LocalLoopback));
    let response = router
        .oneshot(
            Request::post(DEPLOY_PATH)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

async fn open_home_with_packs(
    dir: &Path,
    supervisor_pack: Option<&Value>,
) -> (OpenedHomeAdmission, Vec<u8>) {
    let quota = quota_pack_value();
    let quota_digest = hex_sha256(quota.to_string().as_bytes());
    let mut components = Vec::new();
    if let Some(pack) = supervisor_pack {
        components.push(json!({
            "component_id": COMPONENT,
            "max_memory_mb": 64,
            "first_party_digests": [hex_sha256(pack.to_string().as_bytes())],
        }));
    }
    let cfg = json!({
        "schema": "dravengarden.matrix.home-admission/v1",
        "home_id": "home",
        "state_dir": dir.join("state"),
        "daily_budget_cap_minor": 10,
        "owner_keys": [TEST_OWNER_KEY],
        "netmap_verifier_keys": [netmap_fixture::pin()],
        "pack_runtime": {
            "workerd_binary": workerd_path(),
            "component_id": "quota-hold",
            "max_memory_mb": 128,
            "policy_revision": "policy-1",
            "first_party_digests": [quota_digest],
            "components": components,
        }
    });
    let bytes = serde_json::to_vec(&cfg).unwrap();
    let opened = open_from_config_json_with_deploy(&bytes, Arc::new(|_| Ok(())), |_| {
        Ok((profile(), OfflineDeploy))
    })
    .await
    .unwrap();
    // It works under the storm guard, whether or not a session has moved.
    opened.guard().await;
    deploy_pack(&opened, &quota, None).await;
    if let Some(pack) = supervisor_pack {
        deploy_pack(&opened, pack, Some(COMPONENT)).await;
    }
    (opened, bytes)
}

async fn seed_session(
    fixture: &Fixture,
    id: &str,
    provider: &str,
    account_id: &str,
    queued_prompt_id: Option<&str>,
    status: Status,
) {
    fixture.add(id, provider, false).await;
    let store = fixture.state.store.as_ref().unwrap();
    let mut loaded = store
        .load_all()
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.meta.id == id)
        .unwrap();
    loaded.meta.provider_account_id = ProviderAccountId::try_from(account_id.to_owned()).unwrap();
    loaded.meta.status = status;
    loaded.meta.created_at_ms = Some(1_699_000_000_000);
    if let Some(qid) = queued_prompt_id {
        loaded.queue.push(QueuedMessage {
            id: qid.into(),
            text: "continue work".into(),
            content: Vec::new(),
            cmid: None,
            schedule: None,
            origin: None,
            initiator: None,
            explicit: None,
        });
    }
    peer_fixtures::restore_loaded(&fixture.state.hub, loaded);
}

async fn seed_confirmed_rate_limit(
    state: &Arc<AppState>,
    account_id: &str,
    until_ms: i64,
    now_ms: i64,
) {
    let store = state.store.as_ref().unwrap();
    store
        .set_account_state(&StateChange {
            account_id,
            owner_user_id: OWNER_ID,
            provider_id: "antigravity",
            state: AccountState::RateLimited,
            reason: "rate_limited:gemini",
            until_ms: Some(until_ms),
            expected_revision: None,
            fence: None,
            now_ms,
        })
        .await
        .unwrap()
        .unwrap();
    controls::of(&state.accounts)
        .unwrap()
        .refresh()
        .await
        .unwrap();
}

async fn clear_account_rate_limit(state: &Arc<AppState>, account_id: &str, now_ms: i64) {
    let store = state.store.as_ref().unwrap();
    store
        .set_account_state(&StateChange {
            account_id,
            owner_user_id: OWNER_ID,
            provider_id: "antigravity",
            state: AccountState::Ok,
            reason: "cleared",
            until_ms: None,
            expected_revision: None,
            fence: None,
            now_ms,
        })
        .await
        .unwrap()
        .unwrap();
    controls::of(&state.accounts)
        .unwrap()
        .refresh()
        .await
        .unwrap();
}

async fn seed_usable_agent(state: &AppState, name: &str) -> String {
    use crate::store::provider_accounts::{Change, Mutation, MutationResult};
    use crate::store::reader_floor::AgentRevision;
    let store = state.store.as_ref().unwrap();
    let current = store.provider_accounts(OWNER_ID).await.unwrap();
    let op = format!("op-create-{}", name.replace(' ', "-").to_lowercase());
    let created = store
        .mutate_provider_accounts(
            OWNER_ID,
            &op,
            &Mutation {
                expected_revision: current.revision,
                change: Change::Create {
                    provider_id: "codex".into(),
                    label: name.into(),
                },
            },
        )
        .await
        .unwrap();
    let receipt = match created {
        MutationResult::Applied(receipt) => receipt,
        other => panic!("expected Applied provider account, got {other:?}"),
    };
    let account_id = receipt
        .registry
        .accounts
        .iter()
        .find(|acct| acct.label == name)
        .unwrap()
        .id
        .as_str()
        .to_owned();
    let definition = AgentRevision {
        required_policy_schema: None,
        explicit_empty_tools: false,
        runtime: "codex".into(),
        backend_id: "codex.subscription".into(),
        account_id,
        model: json!("gpt-6.3-astra"),
        effort: json!("medium"),
        unattended_eligible: true,
        override_policy: Default::default(),
        placement: Default::default(),
        tools: Vec::new(),
        mcp_bindings: Vec::new(),
        skills: Vec::new(),
        budgets: Default::default(),
        concurrency: 1,
        roles: Vec::new(),
    };
    store
        .create_agent(OWNER_ID, name, &definition, None)
        .await
        .unwrap()
}

fn set_global_switch(state: &AppState, enabled: bool) {
    let raw = format!("schema = 1\n[sessions]\nsupervisor_enabled = {enabled}\n");
    let report = crate::config::check_text(crate::config::Scope::Service, &raw, None);
    assert!(
        report.is_valid(),
        "invalid config: {}",
        report.render_text()
    );
    let _ = state.service_config.reload(&report);
    assert_eq!(
        state.service_config.get(&SESSIONS_SUPERVISOR_ENABLED),
        enabled
    );
}

fn supervisor_http_router_with_role(
    state: Arc<AppState>,
    user_id: &str,
    role: crate::admin::AdminRole,
    caller: crate::prompt_origin::RequestCaller,
) -> Router {
    let principal = crate::product_auth::ProductPrincipal {
        user_id: user_id.to_owned(),
        username: user_id.to_owned(),
        role,
    };
    let auth = crate::server::AuthenticatedProductRequest {
        principal,
        caller,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    };
    Router::new()
        .route(
            "/api/sessions/{id}/supervisor",
            get(http::get).put(http::set),
        )
        .layer(Extension(auth))
        .with_state(state)
}

fn supervisor_http_router(
    state: Arc<AppState>,
    user_id: &str,
    caller: crate::prompt_origin::RequestCaller,
) -> Router {
    supervisor_http_router_with_role(state, user_id, crate::admin::AdminRole::Operator, caller)
}

async fn call_http(
    router: &Router,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let builder = Request::builder().method(method).uri(path);
    let req = match body {
        Some(value) => builder
            .header("content-type", "application/json")
            .body(Body::from(value.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let resp = router.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 65_536).await.unwrap();
    let parsed = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, parsed)
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn off_by_default_creates_no_actor_and_global_off_disables_all() {
    let fixture = peer_fixtures::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let home_dir = tempfile::tempdir().unwrap();
    let pack = supervisor_pack_value();
    let (opened, _) = open_home_with_packs(home_dir.path(), Some(&pack)).await;
    state.session_supervisor.attach_home(opened.service.clone());

    let now = chrono::Utc::now().timestamp_millis();
    let reset = now + 3_600_000;
    let acct = "11111111-1111-4111-8111-111111111111";
    seed_session(
        &fixture,
        "s-off",
        "antigravity",
        acct,
        Some("q1"),
        Status::Running,
    )
    .await;
    seed_confirmed_rate_limit(state, acct, reset, now).await;

    // Off by default: observe does nothing, creates zero actors, emits zero notifications.
    assert_eq!(
        observe_session_at(state, "s-off", now, false).await,
        ObserveOutcome::OptedOut
    );
    assert_eq!(
        opened
            .service
            .local_state(&actor_id("s-off"))
            .await
            .unwrap(),
        None
    );
    assert!(store.due_intents(i64::MAX, 50).await.unwrap().is_empty());

    // Opt in via HTTP, then flip global off switch -> zero actor, zero notification.
    set_global_switch(state, false);
    store
        .set_session_supervisor_opt_in(OWNER_ID, "s-off", true)
        .await
        .unwrap();
    assert_eq!(
        observe_session_at(state, "s-off", now, false).await,
        ObserveOutcome::GlobalDisabled
    );
    assert_eq!(
        opened
            .service
            .local_state(&actor_id("s-off"))
            .await
            .unwrap(),
        None
    );
    assert!(store.due_intents(i64::MAX, 50).await.unwrap().is_empty());

    let router = supervisor_http_router(
        Arc::clone(state),
        OWNER_ID,
        crate::prompt_origin::RequestCaller::Person,
    );
    let (code, view) = call_http(&router, "GET", "/api/sessions/s-off/supervisor", None).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(view["global_enabled"], false);
    assert_eq!(view["status"], "disabled_globally");
    assert_eq!(
        opened
            .service
            .local_state(&actor_id("s-off"))
            .await
            .unwrap(),
        None
    );

    opened.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_or_broken_pack_degrades_safely_without_breaking_session() {
    let fixture = peer_fixtures::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    seed_session(
        &fixture,
        "s-deg",
        "antigravity",
        "22222222-2222-4222-8222-222222222222",
        Some("q1"),
        Status::Running,
    )
    .await;
    store
        .set_session_supervisor_opt_in(OWNER_ID, "s-deg", true)
        .await
        .unwrap();

    // 1. No Home attached at all.
    assert_eq!(
        observe_session_at(state, "s-deg", now, false).await,
        ObserveOutcome::PackUnavailable
    );

    // 2. Home running only quota-hold (missing session-supervisor component).
    let missing_dir = tempfile::tempdir().unwrap();
    let (missing_home, _) = open_home_with_packs(missing_dir.path(), None).await;
    state
        .session_supervisor
        .attach_home(missing_home.service.clone());
    assert_eq!(
        observe_session_at(state, "s-deg", now, false).await,
        ObserveOutcome::PackUnavailable
    );
    missing_home.shutdown().await.unwrap();

    // 3. Home running a broken session-supervisor Pack (returns HTTP 500).
    let broken_dir = tempfile::tempdir().unwrap();
    let broken = broken_supervisor_pack_value();
    let (broken_home, _) = open_home_with_packs(broken_dir.path(), Some(&broken)).await;
    state
        .session_supervisor
        .attach_home(broken_home.service.clone());
    let router = supervisor_http_router(
        Arc::clone(state),
        OWNER_ID,
        crate::prompt_origin::RequestCaller::Person,
    );
    let (code, view) = call_http(&router, "GET", "/api/sessions/s-deg/supervisor", None).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(view["status"], "unavailable");
    assert_eq!(view["pack_available"], false);
    assert!(store.due_intents(i64::MAX, 50).await.unwrap().is_empty());
    broken_home.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn twelve_sessions_on_one_account_notify_once_and_restart_replay_ended_hold_notify_none() {
    let fixture = peer_fixtures::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let home_dir = tempfile::tempdir().unwrap();
    let pack = supervisor_pack_value();
    let (opened, home_cfg_bytes) = open_home_with_packs(home_dir.path(), Some(&pack)).await;
    state.session_supervisor.attach_home(opened.service.clone());

    let now = chrono::Utc::now().timestamp_millis();
    let reset = now + 3_600_000;
    let acct = "33333333-3333-4333-8333-333333333333";
    seed_usable_agent(state, "Codex Main").await;
    seed_confirmed_rate_limit(state, acct, reset, now).await;

    for i in 0..12 {
        let sid = format!("s-shared-{i:02}");
        seed_session(
            &fixture,
            &sid,
            "antigravity",
            acct,
            Some("q1"),
            Status::Running,
        )
        .await;
        store
            .set_session_supervisor_opt_in(OWNER_ID, &sid, true)
            .await
            .unwrap();
        let outcome = observe_session_at(state, &sid, now, false).await;
        match outcome {
            ObserveOutcome::Observed {
                notice: Some(n), ..
            } => {
                assert_eq!(n.case_kind, "session_quota_hold");
                assert_eq!(n.reset_at_ms, Some(reset));
                assert_eq!(n.usable_agents.len(), 1);
                assert_eq!(n.usable_agents[0].name, "Codex Main");
            }
            other => panic!("expected Case 1 notice for {sid}, got {other:?}"),
        }
    }

    // All 12 sessions share one dedupe key -> exactly ONE notification_intents row.
    let intents = store.due_intents(i64::MAX, 50).await.unwrap();
    assert_eq!(intents.len(), 1);
    let intent = intents[0].clone();
    assert!(intent.dedupe_key.starts_with(SUPERVISOR_QUOTA_PREFIX));
    let rest = intent
        .dedupe_key
        .strip_prefix(SUPERVISOR_QUOTA_PREFIX)
        .unwrap();
    assert!(notification_still_waits(state, &intent, rest));

    // Replay and repeated observation emit zero additional notifications.
    let _ = observe_session_at(state, "s-shared-00", now + 5_000, true).await;
    let _ = observe_session_at(state, "s-shared-00", now + 10_000, false).await;
    assert_eq!(store.due_intents(i64::MAX, 50).await.unwrap().len(), 1);

    // Restart Home: actor state outlives restart, replay emits zero notifications.
    state.session_supervisor.detach_home();
    opened.shutdown().await.unwrap();
    drop(opened);
    let reopened = open_from_config_json_with_deploy(&home_cfg_bytes, Arc::new(|_| Ok(())), |_| {
        Ok((profile(), OfflineDeploy))
    })
    .await
    .unwrap();
    state
        .session_supervisor
        .attach_home(reopened.service.clone());
    assert!(matches!(
        observe_session_at(state, "s-shared-00", now + 15_000, true).await,
        ObserveOutcome::Observed {
            notice: Some(_),
            notified: 0
        }
    ));
    assert_eq!(store.due_intents(i64::MAX, 50).await.unwrap().len(), 1);

    // Ending the hold clears the notice and makes input_still_waits return false.
    clear_account_rate_limit(state, acct, now + 20_000).await;
    assert!(!notification_still_waits(state, &intent, rest));
    assert_eq!(
        observe_session_at(state, "s-shared-00", now + 20_000, false).await,
        ObserveOutcome::Observed {
            notice: None,
            notified: 0
        }
    );

    reopened.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn case2_delegated_child_waiting_ten_minutes_notifies_opted_in_parent_only() {
    let fixture = peer_fixtures::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let home_dir = tempfile::tempdir().unwrap();
    let pack = supervisor_pack_value();
    let (opened, _) = open_home_with_packs(home_dir.path(), Some(&pack)).await;
    state.session_supervisor.attach_home(opened.service.clone());

    let now = chrono::Utc::now().timestamp_millis();
    let reset = now + 3_600_000;
    let child_acct = "44444444-4444-4444-8444-444444444444";
    let parent_acct = "55555555-5555-4555-8555-555555555555";
    seed_session(
        &fixture,
        "parent-on",
        "codex",
        parent_acct,
        None,
        Status::Running,
    )
    .await;
    seed_session(
        &fixture,
        "parent-off",
        "codex",
        parent_acct,
        None,
        Status::Running,
    )
    .await;
    seed_session(
        &fixture,
        "child-exec",
        "antigravity",
        child_acct,
        Some("q-child"),
        Status::Running,
    )
    .await;
    seed_confirmed_rate_limit(state, child_acct, reset, now).await;
    store
        .set_session_supervisor_opt_in(OWNER_ID, "parent-on", true)
        .await
        .unwrap();

    // Watch open for only 9 minutes: stays quiet.
    state.peer_watches.insert_watch_for_test(
        "parent-on",
        OWNER_ID,
        "child-exec",
        "q-child",
        Some("task-1"),
        now - 9 * 60_000,
    );
    state.peer_watches.insert_watch_for_test(
        "parent-off",
        OWNER_ID,
        "child-exec",
        "q-other",
        Some("task-2"),
        now - 15 * 60_000,
    );
    assert_eq!(
        observe_session_at(state, "parent-on", now, false).await,
        ObserveOutcome::Observed {
            notice: None,
            notified: 0
        }
    );
    assert_eq!(
        observe_session_at(state, "parent-off", now, false).await,
        ObserveOutcome::OptedOut
    );
    assert_eq!(
        opened
            .service
            .local_state(&actor_id("parent-off"))
            .await
            .unwrap(),
        None
    );

    // At 10 minutes: opted-in parent shows Case 2 notice and emits 1 owner notification.
    let at_10m = now + 60_000;
    match observe_session_at(state, "parent-on", at_10m, false).await {
        ObserveOutcome::Observed {
            notice: Some(n),
            notified: 1,
        } => {
            assert_eq!(n.case_kind, "delegated_quota_hold");
            assert_eq!(n.delegated_children.len(), 1);
            assert_eq!(n.delegated_children[0].child_session_id, "child-exec");
        }
        other => panic!("expected Case 2 notice at 10m, got {other:?}"),
    }
    assert_eq!(store.due_intents(i64::MAX, 50).await.unwrap().len(), 1);

    opened.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrong_stale_facts_and_claude_cached_usage_are_handled_truthfully() {
    let fixture = peer_fixtures::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let home_dir = tempfile::tempdir().unwrap();
    let pack = supervisor_pack_value();
    let (opened, _) = open_home_with_packs(home_dir.path(), Some(&pack)).await;
    state.session_supervisor.attach_home(opened.service.clone());

    let now = chrono::Utc::now().timestamp_millis();
    let reset = now + 1_800_000;
    let claude_acct = "66666666-6666-4666-8666-666666666666";
    seed_usable_agent(state, "Codex Backup").await;
    seed_session(
        &fixture,
        "s-claude",
        "claude-code",
        claude_acct,
        Some("q1"),
        Status::Busy,
    )
    .await;
    store
        .set_session_supervisor_opt_in(OWNER_ID, "s-claude", true)
        .await
        .unwrap();

    // 1. Stale cached usage (older than 15m) stays unknown -> no notice, no notification.
    {
        let slot = state.usage.native.entry(OWNER_ID, claude_acct);
        let mut entry = slot.data.lock();
        entry.usage = Some(json!({
            "observed_at_ms": now - snapshot::MAX_CACHED_USAGE_AGE_MS - 60_000,
            "rate_limits": {
                "five_hour": { "utilization": 100.0, "resets_at": chrono::DateTime::from_timestamp_millis(reset).unwrap().to_rfc3339() }
            }
        }));
    }
    assert_eq!(
        observe_session_at(state, "s-claude", now, false).await,
        ObserveOutcome::Observed {
            notice: None,
            notified: 0
        }
    );

    // 2. Fresh exhausted cached Claude usage -> Case 1 notice + usable agent, zero provider calls.
    {
        let slot = state.usage.native.entry(OWNER_ID, claude_acct);
        let mut entry = slot.data.lock();
        entry.usage = Some(json!({
            "observed_at_ms": now - 60_000,
            "rate_limits": {
                "five_hour": { "utilization": 100.0, "resets_at": chrono::DateTime::from_timestamp_millis(reset).unwrap().to_rfc3339() }
            }
        }));
    }
    match observe_session_at(state, "s-claude", now, false).await {
        ObserveOutcome::Observed {
            notice: Some(n),
            notified: 1,
        } => {
            assert_eq!(n.case_kind, "session_quota_hold");
            assert_eq!(n.provider_id.as_deref(), Some("claude-code"));
            assert_eq!(n.reset_at_ms, Some(reset));
            assert_eq!(n.usable_agents.len(), 1);
            assert_eq!(n.usable_agents[0].name, "Codex Backup");
        }
        other => panic!("expected Claude cached-usage Case 1 notice, got {other:?}"),
    }

    // 3. Already-expired reset time -> clears notice cleanly.
    assert_eq!(
        observe_session_at(state, "s-claude", reset + 1_000, false).await,
        ObserveOutcome::Observed {
            notice: None,
            notified: 0
        }
    );

    opened.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleted_cleared_and_forked_sessions_behave_safely_and_http_is_owner_only() {
    let fixture = peer_fixtures::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let home_dir = tempfile::tempdir().unwrap();
    let pack = supervisor_pack_value();
    let (opened, _) = open_home_with_packs(home_dir.path(), Some(&pack)).await;
    state.session_supervisor.attach_home(opened.service.clone());

    let now = chrono::Utc::now().timestamp_millis();
    let reset = now + 3_600_000;
    let acct = "77777777-7777-4777-8777-777777777777";
    seed_session(
        &fixture,
        "s-orig",
        "antigravity",
        acct,
        Some("q1"),
        Status::Running,
    )
    .await;
    seed_session(
        &fixture,
        "s-fork",
        "antigravity",
        acct,
        Some("q1"),
        Status::Running,
    )
    .await;
    seed_confirmed_rate_limit(state, acct, reset, now).await;

    // Non-owner and agent callers cannot toggle opt-in.
    let other_router = supervisor_http_router(
        Arc::clone(state),
        "someone-else",
        crate::prompt_origin::RequestCaller::Person,
    );
    let (code, _) = call_http(
        &other_router,
        "PUT",
        "/api/sessions/s-orig/supervisor",
        Some(json!({"enabled": true})),
    )
    .await;
    assert!(matches!(
        code,
        StatusCode::NOT_FOUND | StatusCode::FORBIDDEN
    ));

    let agent_router = supervisor_http_router(
        Arc::clone(state),
        OWNER_ID,
        crate::prompt_origin::RequestCaller::Agent {
            session_id: "s-orig".into(),
        },
    );
    let (code, _) = call_http(
        &agent_router,
        "PUT",
        "/api/sessions/s-orig/supervisor",
        Some(json!({"enabled": true})),
    )
    .await;
    assert_eq!(code, StatusCode::FORBIDDEN);

    // Owner opts in s-orig via HTTP.
    let owner_router = supervisor_http_router(
        Arc::clone(state),
        OWNER_ID,
        crate::prompt_origin::RequestCaller::Person,
    );
    let (code, view) = call_http(
        &owner_router,
        "PUT",
        "/api/sessions/s-orig/supervisor",
        Some(json!({"enabled": true})),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(view["enabled"], true);
    assert_eq!(view["status"], "blocked");
    assert_eq!(view["notice"]["caseKind"], "session_quota_hold");

    // Forked session starts opted out with no actor and no copied case.
    let (code, fork_view) = call_http(
        &owner_router,
        "GET",
        "/api/sessions/s-fork/supervisor",
        None,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(fork_view["enabled"], false);
    assert_eq!(fork_view["status"], "off");
    assert_eq!(
        opened
            .service
            .local_state(&actor_id("s-fork"))
            .await
            .unwrap(),
        None
    );

    // Cleared session bumps clearGen and resets pre-clear notice when queue is empty.
    store
        .execute_for_test(
            "INSERT INTO session_widget_clears (session_id, generation) VALUES ('s-orig', 1)",
        )
        .await
        .unwrap();
    let mut loaded = store
        .load_all()
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.meta.id == "s-orig")
        .unwrap();
    loaded.meta.provider_account_id = ProviderAccountId::try_from(acct.to_owned()).unwrap();
    loaded.queue.clear();
    peer_fixtures::restore_loaded(&state.hub, loaded);
    assert_eq!(
        observe_session_at(state, "s-orig", now + 10_000, false).await,
        ObserveOutcome::Observed {
            notice: None,
            notified: 0
        }
    );
    let actor_state = opened
        .service
        .local_state(&actor_id("s-orig"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(actor_state["clearGen"], 1);
    assert!(actor_state["notice"].is_null());

    // Deleted session produces no actor work, clears cached view, and fails input_still_waits closed.
    assert!(state.hub.delete_session("s-orig"));
    assert_eq!(
        observe_session_at(state, "s-orig", now + 20_000, false).await,
        ObserveOutcome::Ineligible
    );
    assert!(state.session_supervisor.cached_notice("s-orig").is_none());
    let (code, _) = call_http(
        &owner_router,
        "GET",
        "/api/sessions/s-orig/supervisor",
        None,
    )
    .await;
    assert_eq!(code, StatusCode::NOT_FOUND);

    opened.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unchanged_observations_and_get_commit_once_and_fact_change_commits_one_more() {
    let fixture = peer_fixtures::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let home_dir = tempfile::tempdir().unwrap();
    let pack = supervisor_pack_value();
    let (opened, _) = open_home_with_packs(home_dir.path(), Some(&pack)).await;
    state.session_supervisor.attach_home(opened.service.clone());

    let now = chrono::Utc::now().timestamp_millis();
    let reset = now + 3_600_000;
    let acct = "88888888-8888-4888-8888-888888888888";
    seed_session(
        &fixture,
        "s-steady",
        "antigravity",
        acct,
        Some("q1"),
        Status::Running,
    )
    .await;
    store
        .set_session_supervisor_opt_in(OWNER_ID, "s-steady", true)
        .await
        .unwrap();

    // 100 observations of an unchanged session with advancing timestamps and
    // replay flag flips produce exactly ONE ledger turn (`seen_ops` & `log`).
    for i in 0..100_i64 {
        let outcome = observe_session_at(state, "s-steady", now + i * 5_000, i == 0).await;
        assert_eq!(
            outcome,
            ObserveOutcome::Observed {
                notice: None,
                notified: 0,
            }
        );
    }
    assert_eq!(state.session_supervisor.turn_attempts(), 1);
    assert_eq!(opened.ledger_scalar("SELECT count(*) FROM seen_ops"), 1);
    assert_eq!(opened.ledger_scalar("SELECT count(*) FROM log"), 1);

    // Repeated HTTP GETs when nothing changed must never commit to the ledger.
    let router = supervisor_http_router(
        Arc::clone(state),
        OWNER_ID,
        crate::prompt_origin::RequestCaller::Person,
    );
    for _ in 0..5 {
        let (code, view) =
            call_http(&router, "GET", "/api/sessions/s-steady/supervisor", None).await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(view["status"], "watching");
    }
    assert_eq!(state.session_supervisor.turn_attempts(), 1);
    assert_eq!(opened.ledger_scalar("SELECT count(*) FROM seen_ops"), 1);
    assert_eq!(opened.ledger_scalar("SELECT count(*) FROM log"), 1);

    // A real fact change (confirmed rate limit appears) commits exactly one more turn.
    let change_at = now + 600_000;
    seed_confirmed_rate_limit(state, acct, reset, change_at).await;
    match observe_session_at(state, "s-steady", change_at, false).await {
        ObserveOutcome::Observed {
            notice: Some(n),
            notified: 1,
        } => {
            assert_eq!(n.case_kind, "session_quota_hold");
            assert_eq!(n.reset_at_ms, Some(reset));
        }
        other => panic!("expected Case 1 notice after fact change, got {other:?}"),
    }
    assert_eq!(state.session_supervisor.turn_attempts(), 2);
    assert_eq!(opened.ledger_scalar("SELECT count(*) FROM seen_ops"), 2);
    assert_eq!(opened.ledger_scalar("SELECT count(*) FROM log"), 2);

    // Subsequent unchanged observations and GETs serve the cached notice with 0 ledger writes.
    for i in 1..=20_i64 {
        match observe_session_at(state, "s-steady", change_at + i * 5_000, false).await {
            ObserveOutcome::Observed {
                notice: Some(n),
                notified: 0,
            } => assert_eq!(n.case_kind, "session_quota_hold"),
            other => panic!("expected cached Case 1 notice, got {other:?}"),
        }
    }
    let (code, view) = call_http(&router, "GET", "/api/sessions/s-steady/supervisor", None).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(view["status"], "blocked");
    assert_eq!(view["notice"]["caseKind"], "session_quota_hold");
    assert_eq!(state.session_supervisor.turn_attempts(), 2);
    assert_eq!(opened.ledger_scalar("SELECT count(*) FROM seen_ops"), 2);
    assert_eq!(opened.ledger_scalar("SELECT count(*) FROM log"), 2);

    // Passing the reset-time threshold triggers one turn and clears the expired notice.
    assert_eq!(
        observe_session_at(state, "s-steady", reset, false).await,
        ObserveOutcome::Observed {
            notice: None,
            notified: 0,
        }
    );
    assert_eq!(state.session_supervisor.turn_attempts(), 3);
    assert_eq!(opened.ledger_scalar("SELECT count(*) FROM seen_ops"), 3);

    opened.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ten_minute_delegated_threshold_and_usage_staleness_fire_without_fact_change() {
    let fixture = peer_fixtures::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let home_dir = tempfile::tempdir().unwrap();
    let pack = supervisor_pack_value();
    let (opened, _) = open_home_with_packs(home_dir.path(), Some(&pack)).await;
    state.session_supervisor.attach_home(opened.service.clone());

    let now = chrono::Utc::now().timestamp_millis();
    let reset = now + 3_600_000;
    let child_acct = "99999999-9999-4999-8999-999999999999";
    let parent_acct = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    seed_session(
        &fixture,
        "parent-timer",
        "codex",
        parent_acct,
        None,
        Status::Running,
    )
    .await;
    seed_session(
        &fixture,
        "child-timer",
        "antigravity",
        child_acct,
        Some("q-child"),
        Status::Running,
    )
    .await;
    seed_confirmed_rate_limit(state, child_acct, reset, now).await;
    store
        .set_session_supervisor_opt_in(OWNER_ID, "parent-timer", true)
        .await
        .unwrap();

    // Child watch started 9 minutes before `now`.
    let started_at = now - 9 * 60_000;
    state.peer_watches.insert_watch_for_test(
        "parent-timer",
        OWNER_ID,
        "child-timer",
        "q-child",
        Some("task-timer"),
        started_at,
    );

    // Every 5 s from 9m 00s to 9m 55s -> still exactly ONE ledger turn.
    for tick in 0..12_i64 {
        assert_eq!(
            observe_session_at(state, "parent-timer", now + tick * 5_000, false).await,
            ObserveOutcome::Observed {
                notice: None,
                notified: 0,
            }
        );
    }
    assert_eq!(opened.ledger_scalar("SELECT count(*) FROM seen_ops"), 1);

    // At exactly 10m 00s with ZERO fact changes -> threshold fires on time!
    let at_10m = started_at + DELEGATED_QUOTA_WAIT_MS;
    match observe_session_at(state, "parent-timer", at_10m, false).await {
        ObserveOutcome::Observed {
            notice: Some(n),
            notified: 1,
        } => {
            assert_eq!(n.case_kind, "delegated_quota_hold");
            assert_eq!(n.delegated_children[0].waiting_ms, DELEGATED_QUOTA_WAIT_MS);
        }
        other => panic!("expected Case 2 notice at 10m threshold, got {other:?}"),
    }
    assert_eq!(opened.ledger_scalar("SELECT count(*) FROM seen_ops"), 2);

    // Further 5 s polls after 10m stay cached (0 ledger turns) while refreshing waiting_ms in memory.
    for tick in 1..=6_i64 {
        let t = at_10m + tick * 5_000;
        match observe_session_at(state, "parent-timer", t, false).await {
            ObserveOutcome::Observed {
                notice: Some(n),
                notified: 0,
            } => {
                assert_eq!(n.delegated_children[0].waiting_ms, t - started_at);
            }
            other => panic!("expected cached Case 2 notice after 10m, got {other:?}"),
        }
    }
    assert_eq!(opened.ledger_scalar("SELECT count(*) FROM seen_ops"), 2);

    // Cached usage: refreshing observed_at_ms with identical quota facts commits 0 turns,
    // while crossing MAX_CACHED_USAGE_AGE_MS triggers 1 turn and clears the stale notice.
    let claude_acct = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    seed_session(
        &fixture,
        "s-usage-stale",
        "claude-code",
        claude_acct,
        Some("q1"),
        Status::Busy,
    )
    .await;
    store
        .set_session_supervisor_opt_in(OWNER_ID, "s-usage-stale", true)
        .await
        .unwrap();
    let set_usage = |observed_at_ms: i64| {
        let slot = state.usage.native.entry(OWNER_ID, claude_acct);
        let mut entry = slot.data.lock();
        entry.usage = Some(json!({
            "observed_at_ms": observed_at_ms,
            "rate_limits": {
                "five_hour": {
                    "utilization": 100.0,
                    "resets_at": chrono::DateTime::from_timestamp_millis(reset).unwrap().to_rfc3339()
                }
            }
        }));
    };
    set_usage(now);
    assert!(matches!(
        observe_session_at(state, "s-usage-stale", now, false).await,
        ObserveOutcome::Observed {
            notice: Some(_),
            notified: 1,
        }
    ));
    assert_eq!(opened.ledger_scalar("SELECT count(*) FROM seen_ops"), 3);

    // Collector refreshes observed_at_ms 5 m later with same 100% exhaustion -> 0 extra turns.
    set_usage(now + 5 * 60_000);
    assert!(matches!(
        observe_session_at(state, "s-usage-stale", now + 5 * 60_000 + 5_000, false).await,
        ObserveOutcome::Observed {
            notice: Some(_),
            notified: 0,
        }
    ));
    assert_eq!(opened.ledger_scalar("SELECT count(*) FROM seen_ops"), 3);

    // 15 m after the refreshed observation, usage goes stale -> 1 turn clears the notice.
    let stale_at = now + 5 * 60_000 + snapshot::MAX_CACHED_USAGE_AGE_MS + 1;
    assert_eq!(
        observe_session_at(state, "s-usage-stale", stale_at, false).await,
        ObserveOutcome::Observed {
            notice: None,
            notified: 0,
        }
    );
    assert_eq!(opened.ledger_scalar("SELECT count(*) FROM seen_ops"), 4);

    opened.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_turn_retries_with_bounded_exponential_backoff_not_every_5s() {
    let fixture = peer_fixtures::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let home_dir = tempfile::tempdir().unwrap();
    let broken = broken_supervisor_pack_value();
    let (opened, _) = open_home_with_packs(home_dir.path(), Some(&broken)).await;
    state.session_supervisor.attach_home(opened.service.clone());

    let now = chrono::Utc::now().timestamp_millis();
    seed_session(
        &fixture,
        "s-backoff",
        "antigravity",
        "cccccccc-cccc-4ccc-8ccc-cccccccccccc",
        Some("q1"),
        Status::Running,
    )
    .await;
    store
        .set_session_supervisor_opt_in(OWNER_ID, "s-backoff", true)
        .await
        .unwrap();

    // Poll every 5 s for 20 minutes (241 ticks) against a broken Pack.
    // Expected retry offsets from t=0:
    //   #1 at 0s (backoff 15s)
    //   #2 at 15s (backoff 30s -> 45s)
    //   #3 at 45s (backoff 60s -> 105s)
    //   #4 at 105s (backoff 120s -> 225s)
    //   #5 at 225s (backoff 240s -> 465s)
    //   #6 at 465s (backoff capped 300s -> 765s)
    //   #7 at 765s (backoff capped 300s -> 1065s)
    //   #8 at 1065s (backoff capped 300s -> 1365s > 1200s)
    let mut attempt_offsets_secs = Vec::new();
    let mut prev_attempts = state.session_supervisor.turn_attempts();
    for tick in 0..=240_i64 {
        let offset_s = tick * 5;
        assert_eq!(
            observe_session_at(state, "s-backoff", now + offset_s * 1_000, false).await,
            ObserveOutcome::PackUnavailable
        );
        let cur = state.session_supervisor.turn_attempts();
        if cur > prev_attempts {
            attempt_offsets_secs.push(offset_s);
            prev_attempts = cur;
        }
    }
    assert_eq!(
        attempt_offsets_secs,
        vec![0, 15, 45, 105, 225, 465, 765, 1065]
    );
    assert_eq!(opened.ledger_scalar("SELECT count(*) FROM seen_ops"), 0);

    opened.shutdown().await.unwrap();
}

fn slow_supervisor_pack_value(delay_ms: u64) -> Value {
    let mut pack = supervisor_pack_value();
    let source = format!(
        r#"export default {{ async fetch(request) {{
            const path = new URL(request.url).pathname;
            if (path === '/healthz') return new Response('ok');
            const body = await request.json();
            await new Promise((resolve) => setTimeout(resolve, {delay_ms}));
            const snap = body.input;
            const state = {{
                sessionId: snap.sessionId,
                incarnation: snap.incarnation,
                clearGen: snap.clearGen,
                lastSessionRev: snap.sessionRev,
                lastAccountId: snap.accountId ?? null,
                lastAccountControlRev: snap.accountControlRev,
                lastObservedAtMs: snap.nowMs,
                lastObservationApplied: true,
                notice: null,
                notifiedCauses: [],
                pendingNotifications: [],
            }};
            return new Response(JSON.stringify({{
                actorId: body.snapshot.actorId,
                expectedVersion: body.snapshot.version,
                opId: body.op_id,
                state,
                events: [],
                messages: [],
                wakes: [],
                effects: [],
                reservations: [],
                resources: [],
                objects: [],
            }}));
        }}}}"#
    );
    pack["generation_id"] = json!(hex_sha256(format!("slow-supervisor-{delay_ms}").as_bytes()));
    pack["module_source"] = json!(source);
    pack
}

async fn seed_scoped_session(
    fixture: &Fixture,
    id: &str,
    provider: &str,
    account_id: &str,
    model: &str,
    provider_version: &str,
    queued_prompt_id: Option<&str>,
) {
    fixture.add(id, provider, false).await;
    let store = fixture.state.store.as_ref().unwrap();
    let mut loaded = store
        .load_all()
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.meta.id == id)
        .unwrap();
    loaded.meta.provider_account_id = ProviderAccountId::try_from(account_id.to_owned()).unwrap();
    loaded.meta.provider_version = provider_version.to_owned();
    loaded.meta.status = Status::Running;
    loaded.meta.created_at_ms = Some(1_699_000_000_000);
    loaded.config_preferences = json!({ "model": model });
    if let Some(qid) = queued_prompt_id {
        loaded.queue.push(QueuedMessage {
            id: qid.into(),
            text: "continue work".into(),
            content: Vec::new(),
            cmid: None,
            schedule: None,
            origin: None,
            initiator: None,
            explicit: None,
        });
    }
    peer_fixtures::restore_loaded(&fixture.state.hub, loaded);
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finding1_controller_restart_keeps_monotonic_revision_and_never_caches_unapplied_notice() {
    let fixture = peer_fixtures::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let home_dir = tempfile::tempdir().unwrap();
    let pack = supervisor_pack_value();
    let (opened, _) = open_home_with_packs(home_dir.path(), Some(&pack)).await;
    state.session_supervisor.attach_home(opened.service.clone());

    let now = chrono::Utc::now().timestamp_millis();
    let reset = now + 3_600_000;
    let acct_a = "11111111-1111-4111-8111-000000000001";
    let acct_b = "11111111-1111-4111-8111-000000000002";
    seed_session(
        &fixture,
        "s-f1",
        "antigravity",
        acct_a,
        Some("q1"),
        Status::Running,
    )
    .await;
    store
        .set_session_supervisor_opt_in(OWNER_ID, "s-f1", true)
        .await
        .unwrap();

    // Advance session_rev to 3 in the Pack ledger (clear -> hold -> hold cleared -> hold).
    assert!(matches!(
        observe_session_at(state, "s-f1", now, false).await,
        ObserveOutcome::Observed { notice: None, .. }
    ));
    seed_confirmed_rate_limit(state, acct_a, reset, now + 1_000).await;
    assert!(matches!(
        observe_session_at(state, "s-f1", now + 2_000, false).await,
        ObserveOutcome::Observed {
            notice: Some(_),
            ..
        }
    ));
    // Bump acct_a control revision higher than acct_b's will be.
    seed_confirmed_rate_limit(state, acct_a, reset + 60_000, now + 3_000).await;
    assert!(matches!(
        observe_session_at(state, "s-f1", now + 4_000, false).await,
        ObserveOutcome::Observed {
            notice: Some(_),
            ..
        }
    ));

    // Simulate a Controller restart: reset Runtime's in-memory revision counter and caches
    // while keeping the durable Home ledger and Store intact.
    state
        .session_supervisor
        .session_rev
        .store(0, Ordering::Release);
    state.session_supervisor.detach_home();
    state.session_supervisor.attach_home(opened.service.clone());

    // Now clear the hold and observe: MUST apply new cleared facts instead of hitting
    // `ignored_stale_revision` and caching the stale pre-restart notice!
    clear_account_rate_limit(state, acct_a, now + 5_000).await;
    assert_eq!(
        observe_session_at(state, "s-f1", now + 6_000, true).await,
        ObserveOutcome::Observed {
            notice: None,
            notified: 0,
        }
    );
    assert_eq!(state.session_supervisor.cached_notice("s-f1"), None);

    // Switch session to acct_b whose account_control revision (1) is lower than acct_a's (3).
    seed_confirmed_rate_limit(state, acct_b, reset + 120_000, now + 7_000).await;
    let mut loaded = store
        .load_all()
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.meta.id == "s-f1")
        .unwrap();
    loaded.meta.provider_account_id = ProviderAccountId::try_from(acct_b.to_owned()).unwrap();
    loaded.meta.created_at_ms = Some(1_699_000_000_000);
    loaded.queue.push(QueuedMessage {
        id: "q1".into(),
        text: "continue work".into(),
        content: Vec::new(),
        cmid: None,
        schedule: None,
        origin: None,
        initiator: None,
        explicit: None,
    });
    peer_fixtures::restore_loaded(&state.hub, loaded);
    match observe_session_at(state, "s-f1", now + 8_000, false).await {
        ObserveOutcome::Observed {
            notice: Some(n), ..
        } => {
            assert_eq!(n.account_id.as_deref(), Some(acct_b));
        }
        other => panic!("expected acct_b notice after account switch, got {other:?}"),
    }

    // If the actor ledger advances out-of-band (so the next turn is ignored as
    // stale), Rust MUST NOT cache the stale notice against the new cleared facts,
    // and raising the rev floor lets the subsequent observation apply cleanly.
    let meta = state.hub.session_info("s-f1").unwrap().meta;
    let out_of_band = snapshot::build_snapshot(state, &meta, 50, now + 9_000, false)
        .await
        .snapshot;
    opened
        .service
        .component_turn(
            COMPONENT,
            &actor_id("s-f1"),
            "oob-rev-50",
            serde_json::to_value(&out_of_band).unwrap(),
        )
        .await
        .unwrap();
    clear_account_rate_limit(state, acct_b, now + 10_000).await;
    // First observation sends rev < 50 -> Pack returns ignored_stale_revision (lastObservationApplied = false).
    // Rust must NOT cache the stale notice against the cleared fact digest!
    let stale_outcome = observe_session_at(state, "s-f1", now + 11_000, false).await;
    assert!(matches!(
        stale_outcome,
        ObserveOutcome::Observed {
            notice: Some(_),
            ..
        }
    ));
    // Next observation with the SAME cleared facts MUST NOT hit a poisoned cache:
    // it runs with rev = 51 and cleanly clears the notice!
    assert_eq!(
        observe_session_at(state, "s-f1", now + 12_000, false).await,
        ObserveOutcome::Observed {
            notice: None,
            notified: 0,
        }
    );
    assert_eq!(state.session_supervisor.cached_notice("s-f1"), None);

    opened.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finding2_failed_insert_and_crash_before_insert_retry_independently_of_cache_and_replay() {
    let fixture = peer_fixtures::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let home_dir = tempfile::tempdir().unwrap();
    let pack = supervisor_pack_value();
    let (opened, _) = open_home_with_packs(home_dir.path(), Some(&pack)).await;
    state.session_supervisor.attach_home(opened.service.clone());

    let now = chrono::Utc::now().timestamp_millis();
    let reset = now + 3_600_000;
    let acct = "22222222-2222-4222-8222-000000000001";
    seed_session(
        &fixture,
        "s-f2-db",
        "antigravity",
        acct,
        Some("q1"),
        Status::Running,
    )
    .await;
    seed_confirmed_rate_limit(state, acct, reset, now).await;
    store
        .set_session_supervisor_opt_in(OWNER_ID, "s-f2-db", true)
        .await
        .unwrap();

    // Part A: simulate transient DB failure on notification_intents insert.
    store
        .execute_for_test(
            "CREATE TRIGGER fail_notify_insert BEFORE INSERT ON notification_intents \
             BEGIN SELECT RAISE(ABORT, 'simulated_insert_failure'); END",
        )
        .await
        .unwrap();

    match observe_session_at(state, "s-f2-db", now, false).await {
        ObserveOutcome::Observed {
            notice: Some(_),
            notified: 0,
        } => {}
        other => panic!("expected notice with 0 notified during DB outage, got {other:?}"),
    }
    assert!(store.due_intents(i64::MAX, 50).await.unwrap().is_empty());
    assert_eq!(opened.ledger_scalar("SELECT count(*) FROM seen_ops"), 1);

    // Recover DB; before backoff (now + 5s) does not retry yet; at backoff (now + 15s)
    // retries and succeeds EVEN THOUGH facts are unchanged and Pack ledger gets 0 new turns!
    store
        .execute_for_test("DROP TRIGGER fail_notify_insert;")
        .await
        .unwrap();
    assert!(matches!(
        observe_session_at(state, "s-f2-db", now + 5_000, false).await,
        ObserveOutcome::Observed {
            notice: Some(_),
            notified: 0,
        }
    ));
    assert!(store.due_intents(i64::MAX, 50).await.unwrap().is_empty());
    assert!(matches!(
        observe_session_at(state, "s-f2-db", now + INITIAL_FAILURE_BACKOFF_MS, false).await,
        ObserveOutcome::Observed {
            notice: Some(_),
            notified: 1,
        }
    ));
    assert_eq!(store.due_intents(i64::MAX, 50).await.unwrap().len(), 1);
    assert_eq!(opened.ledger_scalar("SELECT count(*) FROM seen_ops"), 1);

    // Part B: simulate crash AFTER Pack turn committed pendingNotifications, BEFORE DB insert.
    let acct_crash = "22222222-2222-4222-8222-000000000002";
    seed_session(
        &fixture,
        "s-f2-crash",
        "antigravity",
        acct_crash,
        Some("q1"),
        Status::Running,
    )
    .await;
    seed_confirmed_rate_limit(state, acct_crash, reset, now).await;
    store
        .set_session_supervisor_opt_in(OWNER_ID, "s-f2-crash", true)
        .await
        .unwrap();
    let meta = state.hub.session_info("s-f2-crash").unwrap().meta;
    let pre_crash_snap = snapshot::build_snapshot(state, &meta, 1, now, false)
        .await
        .snapshot;
    opened
        .service
        .component_turn(
            COMPONENT,
            &actor_id("s-f2-crash"),
            "pre-crash-turn",
            serde_json::to_value(&pre_crash_snap).unwrap(),
        )
        .await
        .unwrap();
    // No DB intent exists yet because we crashed before insert.
    assert_eq!(store.due_intents(i64::MAX, 50).await.unwrap().len(), 1);

    // Controller restarts and replays with is_replay = true -> must recover and insert!
    state
        .session_supervisor
        .session_rev
        .store(0, Ordering::Release);
    state.session_supervisor.detach_home();
    state.session_supervisor.attach_home(opened.service.clone());
    assert!(matches!(
        observe_session_at(state, "s-f2-crash", now + 20_000, true).await,
        ObserveOutcome::Observed {
            notice: Some(_),
            notified: 1,
        }
    ));
    assert_eq!(store.due_intents(i64::MAX, 50).await.unwrap().len(), 2);

    opened.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finding3_start_does_not_block_controller_readiness_on_slow_pack() {
    let fixture = peer_fixtures::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let home_dir = tempfile::tempdir().unwrap();
    let slow_pack = slow_supervisor_pack_value(600);
    let (opened, _) = open_home_with_packs(home_dir.path(), Some(&slow_pack)).await;

    for i in 0..6 {
        let sid = format!("s-f3-{i}");
        seed_session(
            &fixture,
            &sid,
            "antigravity",
            "33333333-3333-4333-8333-000000000001",
            None,
            Status::Running,
        )
        .await;
        store
            .set_session_supervisor_opt_in(OWNER_ID, &sid, true)
            .await
            .unwrap();
    }

    let started = std::time::Instant::now();
    start(state, Some(&opened.service)).await;
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(300),
        "start() blocked Controller readiness for {elapsed:?}"
    );

    // Background replay finishes all 6 sessions asynchronously.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let mut ready = 0;
        for i in 0..6 {
            if opened
                .service
                .local_state(&actor_id(&format!("s-f3-{i}")))
                .await
                .unwrap()
                .is_some()
            {
                ready += 1;
            }
        }
        if ready == 6 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "background replay only completed {ready}/6 sessions"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    state.session_supervisor.detach_home();
    opened.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finding4_get_requires_exact_owner_and_blocks_other_admin() {
    let fixture = peer_fixtures::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let home_dir = tempfile::tempdir().unwrap();
    let pack = supervisor_pack_value();
    let (opened, _) = open_home_with_packs(home_dir.path(), Some(&pack)).await;
    state.session_supervisor.attach_home(opened.service.clone());

    let now = chrono::Utc::now().timestamp_millis();
    let acct = "44444444-4444-4444-8444-000000000001";
    seed_session(
        &fixture,
        "s-f4",
        "antigravity",
        acct,
        Some("q1"),
        Status::Running,
    )
    .await;
    seed_confirmed_rate_limit(state, acct, now + 3_600_000, now).await;
    store
        .set_session_supervisor_opt_in(OWNER_ID, "s-f4", true)
        .await
        .unwrap();

    // 1. A second admin with `AdminRole::Owner` (`sees_every_session() == true`)
    // passes `session_is_visible`, so BOTH GET and PUT actually reach and trigger
    // the exact-owner 403 FORBIDDEN check without observing or mutating preferences.
    let other_owner_principal = crate::product_auth::ProductPrincipal {
        user_id: "other-admin-owner".to_owned(),
        username: "other-admin-owner".to_owned(),
        role: crate::admin::AdminRole::Owner,
    };
    assert!(
        crate::server::session_is_visible(&state.hub, &other_owner_principal, "s-f4"),
        "AdminRole::Owner must see another owner's session via ProductPrincipal::can_see"
    );
    let other_owner_router = supervisor_http_router_with_role(
        Arc::clone(state),
        "other-admin-owner",
        crate::admin::AdminRole::Owner,
        crate::prompt_origin::RequestCaller::Person,
    );
    let (get_code, _) = call_http(
        &other_owner_router,
        "GET",
        "/api/sessions/s-f4/supervisor",
        None,
    )
    .await;
    assert_eq!(get_code, StatusCode::FORBIDDEN);
    let (put_code, _) = call_http(
        &other_owner_router,
        "PUT",
        "/api/sessions/s-f4/supervisor",
        Some(json!({"enabled": false})),
    )
    .await;
    assert_eq!(put_code, StatusCode::FORBIDDEN);
    assert_eq!(state.session_supervisor.turn_attempts(), 0);
    assert_eq!(
        opened.service.local_state(&actor_id("s-f4")).await.unwrap(),
        None
    );
    assert!(
        store
            .session_supervisor_opt_in(OWNER_ID, "s-f4")
            .await
            .unwrap()
    );

    // 2. A non-owner without `AdminRole::Owner` (`AdminRole::Operator`) cannot
    // see another owner's session and stops at `session_is_visible` with 404.
    let other_operator_principal = crate::product_auth::ProductPrincipal {
        user_id: "other-operator".to_owned(),
        username: "other-operator".to_owned(),
        role: crate::admin::AdminRole::Operator,
    };
    assert!(!crate::server::session_is_visible(
        &state.hub,
        &other_operator_principal,
        "s-f4"
    ));
    let other_operator_router = supervisor_http_router(
        Arc::clone(state),
        "other-operator",
        crate::prompt_origin::RequestCaller::Person,
    );
    let (op_get, _) = call_http(
        &other_operator_router,
        "GET",
        "/api/sessions/s-f4/supervisor",
        None,
    )
    .await;
    assert_eq!(op_get, StatusCode::NOT_FOUND);
    let (op_put, _) = call_http(
        &other_operator_router,
        "PUT",
        "/api/sessions/s-f4/supervisor",
        Some(json!({"enabled": false})),
    )
    .await;
    assert_eq!(op_put, StatusCode::NOT_FOUND);
    assert_eq!(state.session_supervisor.turn_attempts(), 0);
    assert_eq!(
        opened.service.local_state(&actor_id("s-f4")).await.unwrap(),
        None
    );

    // 3. The exact session owner succeeds with 200 OK.
    let owner_router = supervisor_http_router(
        Arc::clone(state),
        OWNER_ID,
        crate::prompt_origin::RequestCaller::Person,
    );
    let (owner_code, view) =
        call_http(&owner_router, "GET", "/api/sessions/s-f4/supervisor", None).await;
    assert_eq!(owner_code, StatusCode::OK);
    assert_eq!(view["status"], "blocked");

    opened.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finding5_scoped_rate_limit_fallback_and_cached_usage_respect_quota_group() {
    let fixture = peer_fixtures::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let home_dir = tempfile::tempdir().unwrap();
    let pack = supervisor_pack_value();
    let (opened, _) = open_home_with_packs(home_dir.path(), Some(&pack)).await;
    state.session_supervisor.attach_home(opened.service.clone());

    // Disable accounts.quota_holds so inspect_quota_hold uses the durable RateLimited fallback.
    let raw =
        "schema = 1\n[accounts]\nquota_holds = false\n[sessions]\nsupervisor_enabled = true\n";
    let report = crate::config::check_text(crate::config::Scope::Service, raw, None);
    assert!(report.is_valid(), "{}", report.render_text());
    let _ = state.service_config.reload(&report);

    let now = chrono::Utc::now().timestamp_millis();
    let reset = now + 3_600_000;
    let acct = "55555555-5555-4555-8555-000000000001";
    seed_scoped_session(
        &fixture,
        "s-f5-cg",
        "antigravity",
        acct,
        "claude-opus-5-5",
        "0.2.54",
        Some("q1"),
    )
    .await;
    seed_scoped_session(
        &fixture,
        "s-f5-gem",
        "antigravity",
        acct,
        "gemini-4-neon",
        "0.2.54",
        Some("q1"),
    )
    .await;
    store
        .set_session_supervisor_opt_in(OWNER_ID, "s-f5-cg", true)
        .await
        .unwrap();
    store
        .set_session_supervisor_opt_in(OWNER_ID, "s-f5-gem", true)
        .await
        .unwrap();

    // 1. Durable RateLimited scoped ONLY to gemini must NOT mark claude_gpt as held.
    seed_confirmed_rate_limit(state, acct, reset, now).await;
    assert_eq!(
        observe_session_at(state, "s-f5-cg", now, false).await,
        ObserveOutcome::Observed {
            notice: None,
            notified: 0,
        }
    );
    assert!(matches!(
        observe_session_at(state, "s-f5-gem", now, false).await,
        ObserveOutcome::Observed {
            notice: Some(_),
            notified: 1,
        }
    ));

    // 2. Cached usage with ONLY Gemini Models at 100% must NOT mark claude_gpt as held.
    clear_account_rate_limit(state, acct, now + 5_000).await;
    {
        let slot = state.usage.native.entry(OWNER_ID, acct);
        let mut entry = slot.data.lock();
        entry.usage = Some(json!({
            "observed_at_ms": now + 5_000,
            "rate_limits": {
                "rateLimitsByLimitId": {
                    "0000-gemini-models": {
                        "limitName": "Gemini Models",
                        "primary": { "usedPercent": 100.0, "resetsAt": (reset / 1_000) }
                    },
                    "0100-claude-and-gpt-models": {
                        "limitName": "Claude and GPT models",
                        "primary": { "usedPercent": 12.0, "resetsAt": (reset / 1_000) }
                    }
                }
            }
        }));
    }
    assert_eq!(
        observe_session_at(state, "s-f5-cg", now + 10_000, false).await,
        ObserveOutcome::Observed {
            notice: None,
            notified: 0,
        }
    );
    assert!(matches!(
        observe_session_at(state, "s-f5-gem", now + 10_000, false).await,
        ObserveOutcome::Observed {
            notice: Some(_),
            ..
        }
    ));

    opened.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finding6_usage_and_control_holds_for_one_outage_emit_one_notification_and_recheck() {
    let fixture = peer_fixtures::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let home_dir = tempfile::tempdir().unwrap();
    let pack = supervisor_pack_value();
    let (opened, _) = open_home_with_packs(home_dir.path(), Some(&pack)).await;
    state.session_supervisor.attach_home(opened.service.clone());

    let now = chrono::Utc::now().timestamp_millis();
    // Pick a reset pair straddling a 5-minute rounding midpoint (1 minute apart,
    // rounding into two different 5m buckets yet within the +-10m tolerance).
    let midpoint = ((now + 3_600_000) / 300_000) * 300_000 + 150_000;
    let usage_reset = midpoint - 30_000;
    let control_until = midpoint + 30_000;
    let acct = "66666666-6666-4666-8666-000000000001";
    seed_scoped_session(
        &fixture,
        "s-f6",
        "antigravity",
        acct,
        "gemini-4-neon",
        "0.2.54",
        Some("q1"),
    )
    .await;
    store
        .set_session_supervisor_opt_in(OWNER_ID, "s-f6", true)
        .await
        .unwrap();

    // First observed via cached usage.
    {
        let slot = state.usage.native.entry(OWNER_ID, acct);
        let mut entry = slot.data.lock();
        entry.usage = Some(json!({
            "observed_at_ms": now,
            "rate_limits": {
                "rateLimitsByLimitId": {
                    "0000-gemini-models": {
                        "limitName": "Gemini Models",
                        "primary": { "usedPercent": 100.0, "resetsAt": (usage_reset / 1_000) }
                    }
                }
            }
        }));
    }
    assert!(matches!(
        observe_session_at(state, "s-f6", now, false).await,
        ObserveOutcome::Observed {
            notice: Some(_),
            notified: 1,
        }
    ));
    let intents = store.due_intents(i64::MAX, 50).await.unwrap();
    assert_eq!(intents.len(), 1);
    let intent = intents[0].clone();
    let rest = intent
        .dedupe_key
        .strip_prefix(SUPERVISOR_QUOTA_PREFIX)
        .unwrap();
    assert!(notification_still_waits(state, &intent, rest));

    // Enforced account control arrives for the same outage with 1-minute reset skew.
    seed_confirmed_rate_limit(state, acct, control_until, now + 5_000).await;
    assert!(matches!(
        observe_session_at(state, "s-f6", now + 10_000, false).await,
        ObserveOutcome::Observed {
            notice: Some(_),
            notified: 0,
        }
    ));
    // Must STILL be exactly ONE notification intent, and live recheck must pass
    // both in-process and after clearing in-memory active_outages (restart)!
    assert_eq!(store.due_intents(i64::MAX, 50).await.unwrap().len(), 1);
    assert!(notification_still_waits(state, &intent, rest));
    state.session_supervisor.clear_active_outages_for_test();
    assert!(notification_still_waits(state, &intent, rest));

    opened.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finding7_stale_observer_cannot_restore_opt_in_after_put_disable() {
    let fixture = peer_fixtures::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let home_dir = tempfile::tempdir().unwrap();
    let pack = supervisor_pack_value();
    let (opened, _) = open_home_with_packs(home_dir.path(), Some(&pack)).await;
    state.session_supervisor.attach_home(opened.service.clone());

    let now = chrono::Utc::now().timestamp_millis();
    let acct = "77777777-7777-4777-8777-000000000001";
    seed_session(
        &fixture,
        "s-f7",
        "antigravity",
        acct,
        Some("q1"),
        Status::Running,
    )
    .await;
    seed_confirmed_rate_limit(state, acct, now + 3_600_000, now).await;

    let router = supervisor_http_router(
        Arc::clone(state),
        OWNER_ID,
        crate::prompt_origin::RequestCaller::Person,
    );
    let (code, _) = call_http(
        &router,
        "PUT",
        "/api/sessions/s-f7/supervisor",
        Some(json!({"enabled": true})),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let intent = store.due_intents(i64::MAX, 50).await.unwrap().remove(0);
    let rest = intent
        .dedupe_key
        .strip_prefix(SUPERVISOR_QUOTA_PREFIX)
        .unwrap();
    assert!(notification_still_waits(state, &intent, rest));

    // Observer snapshots opt-ins (with preference revisions) BEFORE PUT disables it.
    let stale_snapshot = store
        .all_session_supervisor_opt_ins_with_revisions()
        .await
        .unwrap();
    let stale_rev = stale_snapshot
        .iter()
        .find(|(owner, _, _)| owner == OWNER_ID)
        .unwrap()
        .1;

    // Owner disables supervision via PUT.
    let (code, _) = call_http(
        &router,
        "PUT",
        "/api/sessions/s-f7/supervisor",
        Some(json!({"enabled": false})),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    assert!(
        !state
            .session_supervisor
            .opted_in_sessions_for(OWNER_ID)
            .contains(&"s-f7".to_owned())
    );

    // Stale observer applies its older snapshot and older single-session read -> MUST NOT put s-f7 back!
    state
        .session_supervisor
        .replace_opt_ins_with_revisions(stale_snapshot);
    assert!(
        !state
            .session_supervisor
            .set_cached_opt_in_at_rev(OWNER_ID, "s-f7", true, stale_rev)
    );
    assert!(
        !state
            .session_supervisor
            .opted_in_sessions_for(OWNER_ID)
            .contains(&"s-f7".to_owned()),
        "stale observer restored opt-in after PUT disabled it"
    );
    assert!(!notification_still_waits(state, &intent, rest));

    opened.shutdown().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finding8_deleting_session_removes_opt_in_and_cleans_orphans() {
    let fixture = peer_fixtures::fixture().await;
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let acct = "88888888-8888-4888-8888-000000000001";
    seed_session(
        &fixture,
        "s-f8-keep",
        "antigravity",
        acct,
        None,
        Status::Running,
    )
    .await;
    seed_session(
        &fixture,
        "s-f8-del",
        "antigravity",
        acct,
        None,
        Status::Running,
    )
    .await;

    store
        .set_session_supervisor_opt_in(OWNER_ID, "s-f8-keep", true)
        .await
        .unwrap();
    store
        .set_session_supervisor_opt_in(OWNER_ID, "s-f8-del", true)
        .await
        .unwrap();
    store
        .set_session_supervisor_opt_in(OWNER_ID, "s-f8-orphan", true)
        .await
        .unwrap();

    // Deleting a session must remove its opt-in immediately in the store.
    store.delete_session("s-f8-del").await.unwrap();
    assert!(
        !store
            .session_supervisor_opt_in(OWNER_ID, "s-f8-del")
            .await
            .unwrap(),
        "deleting session left opt-in behind"
    );
    assert!(
        store
            .session_supervisor_opt_in(OWNER_ID, "s-f8-keep")
            .await
            .unwrap()
    );

    // One-time orphan cleanup prunes pre-existing orphans and is idempotent.
    assert_eq!(
        store
            .prune_orphaned_session_supervisor_opt_ins()
            .await
            .unwrap(),
        1
    );
    assert!(
        !store
            .session_supervisor_opt_in(OWNER_ID, "s-f8-orphan")
            .await
            .unwrap()
    );
    assert!(
        store
            .session_supervisor_opt_in(OWNER_ID, "s-f8-keep")
            .await
            .unwrap()
    );
    assert_eq!(
        store
            .prune_orphaned_session_supervisor_opt_ins()
            .await
            .unwrap(),
        0
    );
}
