//! What the catalog of agents puts into a launch of Claude, written down
//! before the catalog moves. Another text means that a launch changed. Only a
//! new default of the Claude plugin or of the Tools settings may do that.

use std::sync::Arc;

use parking_lot::Mutex;
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;

use super::hub::HubController;
use super::login::{self, MACHINE};
use super::machine::Machine;
use super::{Controller, End};
use crate::agent_model::Status;
use crate::core::{Hub, SessionMeta, SessionOrigin, SessionRegistration};
use crate::machine_control::ConnectionToken;
use crate::machine_protocol::{MachineCommand, MachineEvent};
use crate::mcp_binding::TransportRequest;
use crate::product_auth::ProductPrincipal;
use crate::server::agents::{self, CallerKind, policy, resources};
use crate::server::capability_exposure::test_support::OWNER_ID;
use crate::server::catalog::tests::served;
use crate::server::home_admission_http::startup::OpenedHomeAdmission;
use crate::server::{AppState, agent_tools, client_commands, mcp_bindings, provider_accounts};
use crate::store::policy_profiles::registry::{Resource, Selection};

pub(super) const SESSION: &str = "pinned";
const RECORDED: &str = include_str!("launch.json");
const RECORDED_BOUND: &str = include_str!("launch_bound.json");
/// The folder whose default selects one server.
const FOLDER: &str = "work";

/// What a process has in its own files: the Service configuration and the signed
/// plugin.
fn set_up_files(state: &AppState) -> (String, String) {
    let report = crate::config::check_text(
        crate::config::Scope::Service,
        "schema = 1\n[accounts]\nnative_claude_sessions = true\n",
        None,
    );
    state.service_config.reload(&report).unwrap();
    let raw = include_str!("../../../../../plugins/claude-code/provider.json");
    agents::tests::install_source(&state.provider_catalog, raw).unwrap()
}

/// The signed plugin, the account's metadata and the agent made from them, as
/// a start of the Controller leaves them. Returns the agent of the account and
/// the installed version and digest of the plugin.
pub(super) async fn generate(state: &AppState, account: &str) -> (String, i64, (String, String)) {
    let installed = set_up_files(state);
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
    (id, agent.current_revision, installed)
}

fn owner() -> ProductPrincipal {
    ProductPrincipal {
        user_id: OWNER_ID.into(),
        username: "owner".into(),
        role: crate::admin::AdminRole::Owner,
    }
}

/// Give the agent one Skill and one MCP server, and the owner a folder that
/// selects this server from a plugin of the Machine. The plugin offers more
/// tools than the agent may use. Returns the new revision.
async fn bind(state: &AppState, account: &str, agent: &str, revision: i64) -> i64 {
    let store = state.store.as_ref().unwrap();
    let bound = store.agent_resources(OWNER_ID, agent, revision).await;
    let mut set: Vec<_> = bound.unwrap().into_iter().map(|b| b.selection).collect();
    for resource in [
        json!({"skill":{"catalog_id":"review","summary":"Review","triggers":[],"runtimes":["claude-code"],"requires":["skills.list"]}}),
        json!({"mcp":{"name":"acme","placement":"workspace","transport":"stdio","tools":["acme_read"],"sources":["github"]}}),
    ] {
        let resource: Resource = serde_json::from_value(resource).unwrap();
        let made = store.append_resource_revision(OWNER_ID, &resource, None, false);
        let (id, revision) = made.await.unwrap();
        set.push(Selection {
            id,
            revision,
            constraints: None,
        });
    }
    let adopted = agents::adopt_approved(store, account, agent, revision, &set);
    let adopted = adopted.await.unwrap();

    let inventory = json!({"plugins":[{
        "plugin_id":"acme","plugin_version":"0.3.0","plugin_kind":"mcp_server","state":"active",
        "generation_digest":format!("sha256:{}", "b".repeat(64)),
        "contract_fingerprint":format!("sha256:{}", "c".repeat(64)),
    }]});
    let install = format!("UPDATE machines SET inventory='{inventory}' WHERE id='{MACHINE}'");
    store.execute_for_test(&install).await.unwrap();
    let selected = r#"[{"name":"acme","plugin_id":"acme","tools":["acme_read","acme_write"],"sources":["github","mail"]}]"#;
    let actor = client_commands::folder_actor(state, &owner());
    let folder = json!({"id":FOLDER,"name":"Work","defaults":{"mcp_bindings":selected}});
    state
        .hub
        .sync_apply_as(&actor, "folders", "folder".into(), "create", &folder)
        .unwrap();
    adopted
}

/// The fixture connects only the runtime of the Machine. A policy also asks for
/// this connection, which ends with the receiver.
fn connect_machine(state: &AppState) -> (ConnectionToken, UnboundedReceiver<MachineCommand>) {
    let (sender, commands) = tokio::sync::mpsc::unbounded_channel();
    let control = &state.machine_control;
    let connection = control.install(MACHINE.into(), MACHINE.into(), true, 70, sender);
    (connection, commands)
}

/// The Machine's side of preparing the servers of a launch. Keeps what it was
/// asked to offer.
async fn prepare_servers(
    state: Arc<AppState>,
    connection: ConnectionToken,
    mut commands: UnboundedReceiver<MachineCommand>,
    asked: Arc<Mutex<Vec<Value>>>,
) {
    while let Some(command) = commands.recv().await {
        let MachineCommand::McpTransport {
            request_id,
            request,
        } = command
        else {
            continue;
        };
        let response = match request {
            TransportRequest::PrepareNative { profile } => {
                asked.lock().push(json!(profile));
                let tools: Vec<_> = profile.binding.tools.iter().map(|name| {
                    json!({"name":name,"description":"A tool","inputSchema":{"type":"object"}})
                }).collect();
                json!({
                    "handle":format!("native-{}", "e".repeat(32)),
                    "path":"/private/acme.json","command":mcp_bindings::launch::LOCAL_CLI,
                    "descriptor":{"schema":1,"binding":profile.binding,"epoch":profile.epoch,"server_version":"1.0.0","tools":tools},
                })
            }
            TransportRequest::ConfirmNative { .. } => json!({"confirmed":true}),
            _ => continue,
        };
        let event = MachineEvent::McpTransportResponse {
            request_id,
            response,
        };
        state.machine_control.record_remote(&connection, event);
    }
}

/// The session and what it was made from.
pub(super) struct Registered {
    meta: SessionMeta,
    agent: String,
    revision: i64,
    installed: (String, String),
    asked: Arc<Mutex<Vec<Value>>>,
    _silent: Option<UnboundedReceiver<MachineCommand>>,
}

/// `bound`: from an agent with a Skill and a server, in a folder that selects
/// this server.
pub(super) async fn register(controller: &HubController, bound: bool) -> Registered {
    let state = controller.state();
    let store = state.store.as_ref().unwrap();
    let profile = login::profile(store).await;
    let account = profile.account_id.as_str();
    let (agent, mut revision, installed) = generate(state, account).await;
    let (connection, commands) = connect_machine(state);
    let asked = Arc::new(Mutex::new(Vec::new()));
    // Otherwise the Machine stays connected and answers nothing.
    let mut silent = None;
    let (mut version, mut digest) = (profile.provider_version, profile.generation_digest);
    if bound {
        revision = bind(state, account, &agent, revision).await;
        // Only an installed plugin that mounts servers gets one.
        (version, digest) = installed.clone();
        crate::install_controller_hooks();
        mcp_bindings::launch::start(state);
        state.machine_control.mark_local_mcp_supported(&connection);
        let state = Arc::clone(state);
        tokio::spawn(prepare_servers(state, connection, commands, asked.clone()));
    } else {
        silent = Some(commands);
    }
    let registration = SessionRegistration {
        id: SESSION.into(),
        provider: "claude-code".into(),
        provider_version: version,
        provider_generation_digest: digest,
        provider_account_id: profile.account_id.clone(),
        provider_auth_generation: Some(profile.generation),
        provider_behavior: Some(crate::provider::legacy_behavior("claude-code")),
        machine_id: MACHINE.into(),
        workspace_id: bound.then(|| "project".into()),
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
    let owner = owner();
    let folder = bound.then_some((&owner, Some(FOLDER), None));
    policy::reserve(state, &registration, None, None, None, person, folder)
        .await
        .unwrap();
    let mut meta = Hub::prepare_session(registration);
    meta.created_at_ms = Some(1);
    store.insert_session(&meta).await.unwrap();
    assert!(state.hub.project_persisted_session(meta.clone()));
    if bound {
        mcp_bindings::defaults::resolve_at_creation(state, &owner, SESSION, Some(FOLDER)).await;
    }
    // Its first prompt starts the worker, as for any sleeping session.
    state.hub.set_status(SESSION, Status::Exited, None);
    Registered {
        meta,
        agent,
        revision,
        installed,
        asked,
        _silent: silent,
    }
}

async fn recorded(controller: &HubController, machine: &Machine, bound: bool) -> String {
    let Registered {
        meta,
        agent,
        revision,
        installed,
        asked,
        _silent,
    } = register(controller, bound).await;
    let state = controller.state();
    let store = state.store.as_ref().unwrap();
    let profile = login::profile(store).await;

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
    let mut answer = json!({
        "agent": store.agent(OWNER_ID, &agent).await.unwrap().unwrap().definition,
        "resources": store.agent_resources(OWNER_ID, &agent, revision).await.unwrap(),
        "snapshot": snapshot,
        "launch": launch,
        "policy": policy::current(state, SESSION).await.unwrap(),
        "calls": agent_tools::admitted_calls(state, &meta).await,
        "skills": resources::skills(state, OWNER_ID, &meta).await.unwrap(),
    });
    if bound {
        answer["servers"] = json!(*asked.lock());
        answer["selection"] = mcp_bindings::defaults::observation(&state.hub, SESSION);
    }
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
    if bound {
        for pin in snapshot["pins"].as_array().unwrap() {
            let id = pin["id"].as_str().unwrap();
            let name = if id.starts_with("skl-") {
                "SKILL"
            } else {
                "SERVER"
            };
            text = text.replace(id, name);
        }
        let service = asked.lock()[0]["service_id"].to_string();
        text = text.replace(&service, "\"SERVICE\"");
        text = text.replace(&json!(installed.0).to_string(), "\"PLUGIN VERSION\"");
        text = text.replace(&installed.1, "PLUGIN DIGEST");
        text = text.replace(mcp_bindings::launch::LOCAL_CLI, "LOCAL CLI");
    }
    text
}

/// With `moved` the ledger has the catalog before there is an agent.
async fn compare(name: &str, bound: bool, recording: &str, moved: bool) {
    let directory = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let controller = HubController::start(directory.path(), &machine).await;
    let mut home = None;
    if moved {
        home = Some(move_catalog(&controller, directory.path()).await);
    }
    let text = recorded(&controller, &machine, bound).await;
    if let Some(path) = std::env::var_os("CATALOG_ANSWERS") {
        std::fs::write(std::path::Path::new(&path).join(name), &text).unwrap();
    }
    assert_eq!(machine.launches(), 1);
    assert_eq!(machine.delivered().len(), 1);
    controller.end(End::Crash).await;
    drop(home);
    assert!(text == recording, "{text}");
}

async fn move_catalog(controller: &HubController, dir: &std::path::Path) -> OpenedHomeAdmission {
    let store = controller.store();
    let home = served::started(dir, &store).await;
    served::move_to_home(dir, &store, &home).await;
    home
}

#[tokio::test]
async fn a_claude_launch_from_the_catalog_is_unchanged() {
    compare("launch.json", false, RECORDED, false).await;
}

#[tokio::test]
async fn a_claude_launch_with_a_skill_and_a_server_is_unchanged() {
    compare("launch_bound.json", true, RECORDED_BOUND, false).await;
}

/// Byte for byte the launch that was recorded with the tables.
#[tokio::test(flavor = "multi_thread")]
async fn a_claude_launch_is_byte_identical_from_the_ledger() {
    compare("launch-ledger.json", false, RECORDED, true).await;
    compare("launch_bound-ledger.json", true, RECORDED_BOUND, true).await;
}

/// A restart, and then the next prompt. How often anything started at each
/// point, and what the second launch has that differs from the first.
async fn restarted(moved: bool) -> Value {
    let directory = tempfile::tempdir().unwrap();
    let dir = directory.path();
    let machine = Machine::default();
    let controller = HubController::start(dir, &machine).await;
    let mut home = None;
    if moved {
        home = Some(move_catalog(&controller, dir).await);
    }
    recorded(&controller, &machine, false).await;
    machine.finish_all();
    machine.settled().await;
    let first = json!(machine.launched(SESSION));
    let policy = policy::current(controller.state(), SESSION).await.unwrap();
    controller.end(End::Crash).await;
    drop(home);
    machine.lose_workers();

    let state = moved.then(|| crate::server::principal::tests::state(dir));
    let controller = HubController::start_with(dir, &machine, state).await;
    let count = async || (machine.settled().await.len(), machine.launches());
    let idle = count().await;
    assert_eq!(idle, (1, 1), "a start alone starts nothing");
    // The fixture gives this second process new files.
    set_up_files(controller.state());
    let _connected = connect_machine(controller.state());
    let after = policy::current(controller.state(), SESSION).await.unwrap();
    assert_eq!(json!(after), json!(policy));
    controller.submit(SESSION, "second", "Again").await;
    assert!(machine.wait_for(2).await, "{}", controller.explain().await);
    let second = json!(machine.launched(SESSION));
    let fields = second.as_object().unwrap().iter();
    let changed: Vec<_> = fields
        .filter(|(name, value)| first[name.as_str()] != **value)
        .map(|(name, _)| name.clone())
        .collect();
    let used = count().await;
    controller.end(End::Crash).await;
    json!({"idle": idle, "used": used, "changed": changed})
}

/// No launch of Claude is earlier, more frequent or different because the
/// ledger has the catalog, also not after a restart.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_launches_claude_alike_from_the_tables_and_the_ledger() {
    assert_eq!(restarted(true).await, restarted(false).await);
}

/// A prompt whose policy cannot be checked is refused. Nothing sends it later,
/// not when the ledger can be read again and not after another start.
#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_catalog_refuses_and_sends_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let dir = directory.path();
    let machine = Machine::default();
    let controller = HubController::start(dir, &machine).await;
    let home = move_catalog(&controller, dir).await;
    recorded(&controller, &machine, false).await;
    machine.finish_all();
    machine.settled().await;
    assert_eq!(machine.delivered().len(), 1);
    controller.end(End::Release).await;
    drop(home);

    served::damage(dir);
    let state = crate::server::principal::tests::state(dir);
    let controller = HubController::start_with(dir, &machine, Some(state.clone())).await;
    assert_eq!(
        controller.store().catalog_domain_place().await,
        crate::store::DomainPlace::Unreadable
    );
    controller.submit(SESSION, "second", "Again").await;
    assert_eq!(machine.settled().await.len(), 1);
    let why = controller.explain().await;
    assert!(why.contains("Session policy unavailable"), "{why}");
    served::mend(dir);
    tokio::time::sleep(std::time::Duration::from_millis(1_200)).await;
    let store = controller.store();
    let read = async || {
        store
            .agents(OWNER_ID)
            .await
            .is_ok_and(|all| !all.is_empty())
    };
    for _ in 0..500 {
        if read().await {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(!store.agents(OWNER_ID).await.unwrap().is_empty());
    assert_eq!(machine.settled().await.len(), 1);
    // It waits in the queue for a person.
    assert_eq!(controller.seen(SESSION, "Again"), (1, 0, 0));
    controller.end(End::Crash).await;

    let controller = HubController::start_with(dir, &machine, Some(state)).await;
    assert_eq!(machine.settled().await.len(), 1);
    controller.end(End::Crash).await;
}

/// A ledger from an older backup lacks the Agent of a Claude session. The
/// session is refused, and does not start later by itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_whose_agent_the_restored_ledger_lacks_sends_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let dir = directory.path();
    let machine = Machine::default();
    let controller = HubController::start(dir, &machine).await;
    let home = move_catalog(&controller, dir).await;
    let state = crate::server::principal::tests::state(dir);
    let (file, old) = (state.join("home.sqlite3"), dir.join("old.sqlite3"));
    crate::actor_ledger::Connection::open(&file)
        .unwrap()
        .execute("VACUUM INTO ?", [old.to_str().unwrap()])
        .unwrap();
    recorded(&controller, &machine, false).await;
    machine.finish_all();
    assert_eq!(machine.settled().await.len(), 1);
    controller.end(End::Release).await;
    drop(home);

    for end in ["home.sqlite3", "home.sqlite3-wal", "home.sqlite3-shm"] {
        let _ = std::fs::remove_file(state.join(end));
    }
    std::fs::copy(&old, &file).unwrap();
    let controller = HubController::start_with(dir, &machine, Some(state.clone())).await;
    let difference = controller.store().catalog_difference().await.unwrap();
    let loses = &difference.unwrap()["home"]["loses"];
    assert_eq!(loses["bound_sessions"], 1);
    controller.submit(SESSION, "second", "Again").await;
    assert_eq!(machine.settled().await.len(), 1);
    let why = controller.explain().await;
    assert!(why.contains("catalog_differs_after_restore"), "{why}");
    assert_eq!(controller.seen(SESSION, "Again"), (1, 0, 0));
    controller.end(End::Crash).await;

    let controller = HubController::start_with(dir, &machine, Some(state)).await;
    assert_eq!(machine.settled().await.len(), 1);
    controller.end(End::Crash).await;
}
