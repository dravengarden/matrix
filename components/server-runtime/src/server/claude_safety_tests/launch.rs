//! What the catalog of agents puts into a launch of Claude, written down
//! before the catalog moves. Another text means that a launch changed. Only a
//! new default of the Claude plugin or of the Tools settings may do that.

use serde_json::{Value, json};

use super::hub::HubController;
use super::login::{self, MACHINE};
use super::machine::Machine;
use super::{Controller, End};
use crate::agent_model::Status;
use crate::core::{Hub, SessionOrigin, SessionRegistration};
use crate::server::agents::{self, CallerKind, policy, resources};
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::server::{AppState, agent_tools, provider_accounts};

const SESSION: &str = "pinned";
const RECORDED: &str = include_str!("launch.json");

/// The signed plugin, the account's metadata and the agent made from them, as
/// a start of the Controller leaves them. Returns the agent of the account.
async fn generate(state: &AppState, account: &str) -> (String, i64) {
    let report = crate::config::check_text(
        crate::config::Scope::Service,
        "schema = 1\n[accounts]\nnative_claude_sessions = true\n",
        None,
    );
    state.service_config.reload(&report).unwrap();
    let raw = include_str!("../../../../../plugins/claude-code/provider.json");
    agents::tests::install_source(&state.provider_catalog, raw).unwrap();
    let store = state.store.as_ref().unwrap();
    agents::startup(state).await;
    store
        .backfill_account_groups(OWNER_ID, |name| {
            provider_accounts::metadata::group_method(&state.accounts, name)
        })
        .await
        .unwrap();
    agents::startup(state).await;
    let agents = store.agents(OWNER_ID).await.unwrap();
    let mut found = agents
        .into_iter()
        .filter(|(_, agent)| agent.definition.account_id == account);
    let (id, agent) = found.next().expect("the account has an agent");
    (id, agent.current_revision)
}

async fn recorded(controller: &HubController, machine: &Machine) -> String {
    let state = controller.state();
    let store = state.store.as_ref().unwrap();
    let profile = login::profile(store).await;
    let (agent, revision) = generate(state, profile.account_id.as_str()).await;
    let (sender, _commands) = tokio::sync::mpsc::unbounded_channel();
    state
        .machine_control
        .install(MACHINE.into(), MACHINE.into(), true, 70, sender);
    let registration = SessionRegistration {
        id: SESSION.into(),
        provider: "claude-code".into(),
        provider_version: profile.provider_version,
        provider_generation_digest: profile.generation_digest,
        provider_account_id: profile.account_id.clone(),
        provider_auth_generation: Some(profile.generation),
        provider_behavior: Some(crate::provider::legacy_behavior("claude-code")),
        machine_id: MACHINE.into(),
        workspace_id: None,
        workspace_name: None,
        workspace_source_path: None,
        execution_binding: None,
        cwd: "/tasks/matrix".into(),
        title: SESSION.into(),
        origin: SessionOrigin::Api,
        system: false,
        owner_user_id: Some(OWNER_ID.into()),
        owner_username: None,
    };
    let person = CallerKind::PersonInteractive;
    policy::reserve(state, &registration, None, None, None, person, None)
        .await
        .unwrap();
    let mut meta = Hub::prepare_session(registration);
    meta.created_at_ms = Some(1);
    store.insert_session(&meta).await.unwrap();
    assert!(state.hub.project_persisted_session(meta.clone()));
    // Its first prompt starts the worker, as for any sleeping session.
    state.hub.set_status(SESSION, Status::Exited, None);

    let snapshot = store.frozen_policy(SESSION).await.unwrap().unwrap();
    assert_eq!(
        (&snapshot.scope().agent, snapshot.scope().revision),
        (&agent, revision)
    );
    let (digest, text) = snapshot.encode().unwrap();
    assert_eq!(digest, crate::digest::hex_sha256(text.as_bytes()));
    let snapshot: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(snapshot.to_string().len(), text.len());

    controller.submit(SESSION, "first", "Hello").await;
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    let mut launch = json!(machine.launched(SESSION));
    // From the plugin and the registration, not from the catalog.
    let behavior = launch["provider_behavior"].take();
    assert_eq!(behavior, json!(meta.provider_behavior));
    let answer = json!({
        "agent": store.agent(OWNER_ID, &agent).await.unwrap().unwrap().definition,
        "resources": store.agent_resources(OWNER_ID, &agent, revision).await.unwrap(),
        "snapshot": snapshot,
        "launch": launch,
        "policy": policy::current(state, SESSION).await.unwrap(),
        "calls": agent_tools::admitted_calls(state, &meta).await,
        "skills": resources::skills(state, OWNER_ID, &meta).await.unwrap(),
    });
    let mut text = serde_json::to_string_pretty(&answer).unwrap() + "\n";
    // Names in place of the IDs and keys that every run makes anew.
    let inputs = snapshot["inputs"].as_array().unwrap();
    let input = |kind: &str| inputs.iter().find(|row| row["kind"] == kind).unwrap();
    for (value, name) in [
        (json!(agent), "AGENT"),
        (json!(profile.account_id), "ACCOUNT"),
        (input("profile")["id"].clone(), "PROFILE"),
        (input("identity")["id"].clone(), "IDENTITY"),
        (input("grant")["id"].clone(), "ENTITLEMENT"),
        (input("signed")["id"].clone(), "EPOCH"),
        (input("runtime_machine")["revision"].clone(), "MACHINE KEY"),
    ] {
        text = text.replace(&value.to_string(), &json!(name).to_string());
    }
    text
}

#[tokio::test]
async fn a_claude_launch_from_the_catalog_is_unchanged() {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    let text = recorded(&controller, &machine).await;
    if let Some(path) = std::env::var_os("CATALOG_ANSWERS") {
        std::fs::write(std::path::Path::new(&path).join("launch.json"), &text).unwrap();
    }
    assert_eq!(machine.launches(), 1);
    assert_eq!(machine.delivered().len(), 1);
    controller.end(End::Crash).await;
    assert!(text == RECORDED, "{text}");
}
