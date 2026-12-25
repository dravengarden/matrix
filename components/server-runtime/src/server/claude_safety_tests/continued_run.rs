//! "Continue" on a run: a session for its owner with the outcome as a draft.
use std::sync::Arc;

use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use parking_lot::Mutex;
use serde_json::{Value, json};

use super::login::{self, MACHINE};
use crate::admin::AdminRole;
use crate::automations::compute_placement_bound_definition_digest;
use crate::machine_protocol::{MACHINE_PROTOCOL_VERSION, MachineCommand, MachineEvent};
use crate::product_auth::ProductPrincipal;
use crate::prompt_origin::RequestCaller;
use crate::server::agents::tests_support::{allow_named_accounts, package};
use crate::server::automations::api::continue_run;
use crate::server::automations::ledger::tests::{admit, admitted, decide, ledger};
use crate::server::automations::tests::make_cookie_session;
use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
use crate::server::home_admission_http::Automations;
use crate::server::peer_notices::tests::UnusedAgentApi;
use crate::server::{AppState, AuthenticatedProductRequest};
use crate::store::ProductUserSession;
use crate::store::automations::ChallengeAction;
use crate::store::automations::fixtures::{placement, stage_input};

/// A Controller that may run Claude on this Machine, as production says it.
async fn placed() -> (Fixture, Automations) {
    let pins = [format!("claude-code={MACHINE}")];
    let (api, hub) = (Arc::new(UnusedAgentApi), crate::core::Hub::new());
    let mut fixture = Fixture::with_pins(api, hub, "capability-test", None, None, &pins).await;
    let state = Arc::get_mut(&mut fixture.state).unwrap();
    let store = state.store.take().unwrap();
    state.store = Some(store.with_automation_runtime_policy(|_, machine| machine == MACHINE));
    allow_named_accounts(&fixture.state);
    let home = Automations::install(&fixture.state).await;
    (fixture, home)
}

/// What a Machine was asked that is not about a workspace.
type Asked = Arc<Mutex<Vec<String>>>;

/// The Machine of the automations, with this Provider and the project of the run.
async fn machine(
    state: &Arc<AppState>,
    directory: &std::path::Path,
    provider: &str,
) -> (Asked, String) {
    let package = package(provider);
    let contract = package.contract_fingerprint.clone();
    let compatibility = &package.manifest.compatibility;
    let login = compatibility.auth_contract_fingerprint.clone();
    let (version, digest) = state.provider_catalog.install_fixture_package(package);
    let store = state.store.as_ref().unwrap();
    let release = (version.clone(), digest.clone(), login);
    let account = login::sign_in_to(store, directory, provider, release).await;
    let inventory = json!({
        "workspaces": [
            {"id": "ws-main", "display_name": "Main", "canonical_path": "/srv/workspace"},
        ],
        "plugins": [{
            "plugin_id": provider, "plugin_version": version, "generation_digest": digest,
            "contract_fingerprint": contract, "state": "active",
        }],
    });
    let key = store.machine_public_key(MACHINE).await.unwrap().unwrap();
    let mode = "outbound_wss";
    let connected =
        store.machine_connected(MACHINE, &key, "epoch", "linux", "x86_64", mode, &inventory);
    connected.await.unwrap();
    let (sender, mut commands) = tokio::sync::mpsc::unbounded_channel();
    let version = MACHINE_PROTOCOL_VERSION;
    let connection =
        (state.machine_control).install(MACHINE.into(), "epoch".into(), false, version, sender);
    let (asked, state) = (Asked::default(), Arc::clone(state));
    let list = Arc::clone(&asked);
    tokio::spawn(async move {
        while let Some(command) = commands.recv().await {
            let MachineCommand::AdapterRequest {
                adapter,
                payload,
                request_id,
                ..
            } = command
            else {
                list.lock().push(format!("{command:?}"));
                continue;
            };
            assert_eq!(adapter, "workspace");
            let id = payload["session_id"].as_str().unwrap();
            let event = MachineEvent::AdapterResponse {
                request_id,
                accepted: true,
                payload: Some(json!({
                    "source_path": "/srv/workspace", "path": format!("/tasks/{id}"),
                    "revision": "r1", "isolated": true, "created": true,
                })),
                detail: None,
                refusal: None,
            };
            state.machine_control.record_remote(&connection, event);
        }
    });
    (asked, account.as_str().to_owned())
}

/// An approved automation of this Provider and one run of it.
async fn a_run(state: &AppState, provider: &str, account: String) -> (String, String) {
    let ledger = ledger(state);
    let mut input = stage_input(OWNER_ID, "daily", "stage", &json!({"kind": "manual"}));
    input.provider_id = provider.into();
    input.provider_account_id = Some(account);
    input.definition_digest = compute_placement_bound_definition_digest(
        &input.bundle_definition_digest,
        &input.context_tree_digest,
        &placement(&input),
    );
    let staged = ledger.stage_automation_revision(&input).await.unwrap();
    let id = staged.automation.id;
    let approved = decide(ledger, &id, ChallengeAction::Approve).await;
    approved.unwrap();
    let run = admitted(admit(ledger, &id, "run").await.unwrap());
    (id, run.id)
}

async fn click(
    state: &Arc<AppState>,
    (automation, run): &(String, String),
    caller: RequestCaller,
    cookie_session: Option<ProductUserSession>,
) -> (StatusCode, Value) {
    let auth = AuthenticatedProductRequest {
        principal: ProductPrincipal {
            user_id: OWNER_ID.into(),
            username: "owner".into(),
            role: AdminRole::Owner,
        },
        caller,
        cookie_session,
        device_identity: None,
        permissions: state.hub.observe_product_permissions("owner"),
    };
    let path = Path((automation.clone(), run.clone()));
    let response = continue_run(State(Arc::clone(state)), Extension(auth), path).await;
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1 << 20).await;
    (status, serde_json::from_slice(&body.unwrap()).unwrap())
}

fn browser(class: &str) -> Option<ProductUserSession> {
    Some(make_cookie_session("cs", OWNER_ID, class, None, 1))
}

/// It is there for its owner to read and send. No agent worker starts by itself,
/// which for Claude would use the account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_click_is_refused_today() {
    for provider in ["claude-code", "codex"] {
        let (fixture, _home) = placed().await;
        let state = &fixture.state;
        let (asked, account) = machine(state, fixture._root.path(), provider).await;
        let run = a_run(state, provider, account).await;
        let (status, answer) = click(state, &run, RequestCaller::Person, browser("human")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{provider}: {answer}");
        assert!(answer.to_string().contains("not a path"), "{answer}");
        assert!(state.hub.session_list().is_empty() && asked.lock().is_empty());
    }
}

/// Only a person in a browser. An agent, an automation, a program with a token and
/// a browser session of an automation are refused, whatever the Provider.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nobody_but_a_person_in_a_browser_continues_a_run() {
    for provider in ["claude-code", "codex"] {
        let (fixture, _home) = placed().await;
        let state = &fixture.state;
        let (asked, account) = machine(state, fixture._root.path(), provider).await;
        let run = a_run(state, provider, account).await;
        for (caller, cookie) in [
            (RequestCaller::agent("parent"), None),
            (RequestCaller::agent("parent"), browser("human")),
            (RequestCaller::Automation, None),
            (RequestCaller::Automation, browser("automation")),
            (RequestCaller::Person, browser("automation")),
            (RequestCaller::Person, None),
        ] {
            let (status, answer) = click(state, &run, caller, cookie).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{provider}: {answer}");
        }
        assert!(state.hub.session_list().is_empty());
        assert!(asked.lock().is_empty());
    }
}
