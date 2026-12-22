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

fn supervisor_http_router(
    state: Arc<AppState>,
    user_id: &str,
    caller: crate::prompt_origin::RequestCaller,
) -> Router {
    let principal = crate::product_auth::ProductPrincipal {
        user_id: user_id.to_owned(),
        username: "owner".into(),
        role: crate::admin::AdminRole::Operator,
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
