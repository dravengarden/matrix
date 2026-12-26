//! Standalone browsers against a scripted Machine: creation, the
//! at-most-once start page, separation from account browsers, eligibility
//! and the deletion fence.
use super::*;
use crate::machine_protocol::machine_browser::{
    Capability, Event, InstanceRef, Reason, State as BrowserState, StateEvent,
};
use crate::machine_protocol::{MachineCommand, MachineEvent};
use crate::provider_account::ProviderAccountId;
use crate::server::provider_accounts::browser::{self as account_browser, coordinator};
use crate::store::provider_accounts::{Change, Mutation, MutationResult};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{mpsc, watch};

const OWNER: &str = "owner";

pub(crate) async fn fixture_state(root: &std::path::Path) -> (Arc<AccountsState>, Store) {
    fixture_with_pins(root, &[]).await
}

async fn fixture_with_pins(root: &std::path::Path, pins: &[String]) -> (Arc<AccountsState>, Store) {
    let store = Store::connect("sqlite::memory:", root.join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let config_path = root.join("service.toml");
    // The account browser gate stays closed: the standalone gate is its own.
    std::fs::write(&config_path, "schema = 1\n[browsers]\nstandalone = true\n").unwrap();
    let config = crate::config::load(crate::config::Scope::Service, &config_path).unwrap();
    let service_config = crate::config::Handle::new(config);
    let hub = Hub::new();
    let runtime_router = RuntimeRouter::new();
    let supervisor = Arc::new(
        Supervisor::new(
            hub.clone(),
            root.to_path_buf(),
            0,
            Arc::clone(&runtime_router),
        )
        .with_runtime_restrictions(Arc::new(
            cowboy::project_placement::RuntimeRestrictions::parse(pins).unwrap(),
        )),
    );
    let machine_control = Arc::new(MachineControl::default());
    let plugin_catalog = Arc::new(crate::plugin_catalog::PluginCatalog::open(root, None).unwrap());
    let provider_catalog = Arc::new(
        crate::provider_catalog::ProviderCatalog::open(root, Arc::clone(&plugin_catalog)).unwrap(),
    );
    let provider_auth = Arc::new(
        crate::provider_service::ProviderAuthService::open(&root.join("provider-auth")).unwrap(),
    );
    let usage = UsageService::with_plugin_catalog(
        Some(store.clone()),
        None,
        Arc::clone(&plugin_catalog),
        Arc::clone(&machine_control),
    )
    .with_config(service_config.clone());
    let (_shutdown_tx, shutdown) = watch::channel(false);
    let state = Arc::new(AccountsState {
        service_id: "service-test".into(),
        service_config_path: config_path,
        service_config,
        hub,
        store: Some(store.clone()),
        supervisor,
        shutdown,
        runtime_router,
        machine_control,
        browsers: coordinator::Coordinator::default(),
        account_controls: Arc::default(),
        plugin_catalog,
        provider_catalog,
        provider_auth,
        provider_auth_sync: Arc::new(provider_auth_sync::Coordinator::default()),
        provider_auth_executors: Arc::new(parking_lot::Mutex::new(HashMap::new())),
        plugin_lifecycle_fences: PluginLifecycleFences::default(),
        usage,
        public_origins: Arc::new(Vec::new()),
        product_auth_enabled: false,
        device_access: Arc::new(crate::client_auth::DeviceAccessSessions::default()),
        product_authentication: Arc::new(crate::auth_plugins::ProductAuthentication::test_default(
            None,
        )),
    });
    account_browser::install_observer(&state);
    (state, store)
}

pub(super) fn capability(max_instances: u32) -> Capability {
    Capability {
        guarded_policy: Some(true),
        plugin_id: "machine-browser".into(),
        plugin_version: "1.0.21".into(),
        generation_digest: "digest".into(),
        available: true,
        reason: None,
        max_instances,
        supports_ipv4_only: Some(true),
        network: None,
    }
}

/// What the scripted Machine saw and how it answers revocations.
#[derive(Default)]
pub(crate) struct Script {
    pub(crate) commands: parking_lot::Mutex<Vec<Command>>,
    revoke_busy: AtomicBool,
}

fn event(instance: InstanceRef, state: BrowserState, reason: Option<Reason>) -> StateEvent {
    StateEvent {
        policy_variant: None,
        request_id: None,
        instance,
        state,
        reason,
        geometry: None,
        scale: None,
        deadline_ms: None,
        attachment_id: None,
        snapshot_generation: None,
        snapshot_at_ms: None,
        profile_revision: Some(1),
        network: None,
        unsaved_state_lost: false,
        observed_at_ms: 1,
    }
}

fn stopped(account_id: ProviderAccountId) -> InstanceRef {
    InstanceRef {
        account_id,
        instance_id: String::new(),
        incarnation: 0,
    }
}

/// Connect a Machine whose browser runtime answers every command.
pub(crate) fn machine(state: &Arc<AccountsState>, id: &str, max_instances: u32) -> Arc<Script> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let connection = state.machine_control.install(
        id.into(),
        "epoch".into(),
        false,
        crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
        tx,
    );
    state
        .browsers
        .connected(&connection, Some(capability(max_instances)));
    let script = Arc::new(Script::default());
    let (state, seen) = (Arc::clone(state), Arc::clone(&script));
    tokio::spawn(async move {
        let mut policies = HashMap::new();
        while let Some(command) = rx.recv().await {
            let MachineCommand::Browser {
                request_id,
                browser,
            } = command
            else {
                continue;
            };
            seen.commands.lock().push(browser.clone());
            if let Command::Open {
                account_id,
                network,
                policy_variant,
                ..
            } = &browser
            {
                policies.insert(account_id.clone(), (*network, *policy_variant));
            }
            let mut reply = match browser {
                Command::Open {
                    account_id,
                    instance_id,
                    ..
                } => event(
                    InstanceRef {
                        account_id,
                        instance_id,
                        incarnation: 1,
                    },
                    BrowserState::Detached,
                    None,
                ),
                Command::Attach {
                    instance,
                    attachment_id,
                    ..
                } => StateEvent {
                    attachment_id: Some(attachment_id),
                    ..event(instance, BrowserState::Attached, None)
                },
                Command::Navigate { instance, .. }
                | Command::Snapshot { instance }
                | Command::Resize { instance, .. } => event(instance, BrowserState::Detached, None),
                Command::Hibernate { instance } => event(
                    instance,
                    BrowserState::Hibernated,
                    Some(Reason::OwnerRequest),
                ),
                Command::Reset { account_id, .. } => event(
                    stopped(account_id),
                    BrowserState::Hibernated,
                    Some(Reason::OwnerRequest),
                ),
                Command::Revoke { account_id, .. } => {
                    let busy = seen.revoke_busy.load(Ordering::SeqCst);
                    event(
                        stopped(account_id),
                        BrowserState::Hibernated,
                        Some(if busy { Reason::Busy } else { Reason::Revoked }),
                    )
                }
                Command::Query { account_id } => {
                    event(stopped(account_id), BrowserState::Hibernated, None)
                }
                _ => continue,
            };
            let (network, policy_variant) = policies
                .get(&reply.instance.account_id)
                .copied()
                .unwrap_or_default();
            if reply.reason == Some(Reason::Revoked) {
                reply.profile_revision = Some(2);
            }
            state.machine_control.record_remote(
                &connection,
                MachineEvent::Browser {
                    browser: Event::State(StateEvent {
                        network,
                        policy_variant,
                        request_id: Some(request_id),
                        ..reply
                    }),
                },
            );
        }
    });
    script
}

pub(super) fn body(operation: &str, machine: &str, start_url: Option<&str>) -> CreateBody {
    CreateBody {
        operation_id: operation.into(),
        label: None,
        machine_id: machine.into(),
        start_url: start_url.map(str::to_owned),
        folder_id: None,
        position: None,
    }
}

pub(super) async fn created(
    state: &AccountsState,
    owner: &str,
    body: CreateBody,
) -> records::StandaloneBrowser {
    match create(state, owner, body).await.unwrap() {
        Mutated::Done(value) => serde_json::from_value(value).unwrap(),
        other => panic!("not created: {other:?}"),
    }
}

pub(super) fn viewport() -> Viewport {
    Viewport {
        width: 1280,
        height: 800,
        scale: 1,
    }
}

async fn add_account(store: &Store) -> ProviderAccountId {
    let rev = store.provider_accounts(OWNER).await.unwrap().revision;
    let MutationResult::Applied(receipt) = store
        .mutate_provider_accounts(
            OWNER,
            "acc-create",
            &Mutation {
                expected_revision: rev,
                change: Change::Create {
                    provider_id: "grok".into(),
                    label: "Fox".into(),
                },
            },
        )
        .await
        .unwrap()
    else {
        panic!("account not created");
    };
    receipt.registry.accounts[0].id.clone()
}

#[tokio::test]
async fn a_standalone_browser_opens_on_its_machine_and_navigates_its_start_page_once() {
    let root = tempfile::tempdir().unwrap();
    let (state, _store) = fixture_state(root.path()).await;
    let script = machine(&state, "ovh", 1);
    let row = created(
        &state,
        OWNER,
        body("op-1", "ovh", Some("https://example.com/")),
    )
    .await;
    assert!(records::browser_id_valid(&row.browser_id));
    assert_eq!(row.label, "Browser 1");
    let key = lifecycle::key_of(OWNER, &row.browser_id);

    let opened = lifecycle::open(&state, OWNER, &row.browser_id, viewport())
        .await
        .unwrap();
    assert_eq!(
        opened["state"]["instance"]["browser_id"],
        row.browser_id.as_str()
    );
    assert_eq!(opened["start_page"], "navigated");
    assert!(!opened.to_string().contains(key.as_str()));
    let reopened = lifecycle::open(&state, OWNER, &row.browser_id, viewport())
        .await
        .unwrap();
    assert!(reopened.get("start_page").is_none());
    let commands = script.commands.lock().clone();
    let navigations = commands
        .iter()
        .filter(|command| matches!(command, Command::Navigate { .. }))
        .count();
    assert_eq!(navigations, 1);
    // Every open names the browser key and no network policy.
    assert!(commands.iter().all(|command| match command {
        Command::Open {
            account_id,
            network,
            ..
        } => account_id == &key && network.is_none(),
        _ => true,
    }));
}

#[tokio::test]
async fn standalone_and_account_browsers_never_resolve_each_other() {
    let root = tempfile::tempdir().unwrap();
    let (state, store) = fixture_state(root.path()).await;
    let _script = machine(&state, "ovh", 1);
    let account = add_account(&store).await;
    let row = created(&state, OWNER, body("op-1", "ovh", None)).await;
    let key = lifecycle::key_of(OWNER, &row.browser_id);
    // The account browser routes never reach a standalone key.
    assert_eq!(
        account_browser::authorize(&state, OWNER, &key, account_browser::Authority::Stop)
            .await
            .err(),
        Some("account_unavailable")
    );
    // The standalone routes never reach an account, a key or another owner.
    for id in [account.as_str(), key.as_str(), "brw-zzzzzz"] {
        assert_eq!(
            lifecycle::owned(&state, OWNER, id).await.err(),
            Some("browser_not_found")
        );
    }
    assert_eq!(
        lifecycle::owned(&state, "other", &row.browser_id)
            .await
            .err(),
        Some("browser_not_found")
    );
    // No standalone placement is an account placement.
    assert!(
        store
            .browser_placements(OWNER, &key)
            .await
            .unwrap()
            .is_empty()
    );
}

/// The profile stays only where something of the account can still run.
#[tokio::test]
async fn a_profile_of_an_account_stays_where_an_agent_can_still_run() {
    let root = tempfile::tempdir().unwrap();
    let (state, store) = fixture_state(root.path()).await;
    let far = machine(&state, "far", 1);
    let near = machine(&state, "near", 1);
    let account = add_account(&store).await;
    for place in ["far", "near"] {
        let placement = format!(
            "INSERT INTO browser_placements(owner_user_id,account_id,machine_id,instance_id,\
             profile_revision,last_open_ms) VALUES('{OWNER}','{}','{place}','{place}',0,1)",
            account.as_str()
        );
        store.execute_for_test(&placement).await.unwrap();
    }
    let revision = store.provider_accounts(OWNER).await.unwrap().revision;
    let revoke = Mutation {
        expected_revision: revision,
        change: Change::BeginRevocation { id: account },
    };
    let begun = store.mutate_provider_accounts(OWNER, "revoke", &revoke);
    assert!(matches!(begun.await.unwrap(), MutationResult::Applied(_)));
    let unknown = crate::server::provider_accounts::UNKNOWN_SESSION;
    let known = r#"[{"session_id":"one","agent_nos":[2],"machine_id":"far"}]"#;
    let ended = format!(
        "INSERT INTO provider_account_agent_stops(owner_user_id,operation_id,session_id,\
         agent_no,value) VALUES('{OWNER}','revoke','one',2,'{}')",
        r#"{"kind":"retired","exit":{"tree_exited":true,"stops_settled":true,"admission_released":true}}"#
    );
    let sessions = |sessions: &str| {
        format!(
            "UPDATE provider_account_operations SET \
             result=json_set(result,'$.revocation.sessions',json('{sessions}')) \
             WHERE operation_id='revoke'"
        )
    };
    let waits = |machine: &str, reason: &str| {
        serde_json::json!({"machine": machine, "state": "pending", "evidence": null,
            "reason": reason})
    };
    // This pass could not read the subagents: the next one asks again.
    let none = store.execute_for_test(&sessions("[]")).await;
    none.unwrap();
    let results = account_browser::revocation::run(&state, OWNER, "revoke", false).await;
    let unread = "browser_waits_for_unknown_subagents";
    let all = [waits("far", unread), waits("near", unread)];
    assert_eq!(results.unwrap(), all);
    let unnamed = "browser_waits_for_unknown_agents";
    let agent = "browser_waits_for_session_agent";
    for (change, asked, waiting) in [
        (
            sessions(unknown),
            [0, 0],
            vec![waits("far", unnamed), waits("near", unnamed)],
        ),
        (sessions(known), [0, 1], vec![waits("far", agent)]),
        // The answer of the other one was not noted, as it is not enrolled: it is asked again.
        (ended, [1, 2], vec![]),
    ] {
        store.execute_for_test(&change).await.unwrap();
        let results = account_browser::revocation::run(&state, OWNER, "revoke", true)
            .await
            .unwrap();
        let count = [&far, &near].map(|script| script.commands.lock().len());
        assert_eq!(count, asked, "{change}");
        let mut results = results;
        results.retain(|one| !one["reason"].is_null());
        assert_eq!(results, waiting, "{change}");
    }
}

#[tokio::test]
async fn creation_needs_the_gate_and_a_machine_with_a_browser_slot() {
    let root = tempfile::tempdir().unwrap();
    let (state, _store) = fixture_state(root.path()).await;
    let _zero = machine(&state, "zero", 0);
    let _ovh = machine(&state, "ovh", 1);
    assert_eq!(lifecycle::capable_machines(&state), vec!["ovh".to_owned()]);
    assert_eq!(
        create(&state, OWNER, body("op-1", "zero", None))
            .await
            .err(),
        Some("browser_machine_unavailable")
    );
    assert_eq!(
        create(
            &state,
            OWNER,
            body("op-2", "ovh", Some("http://example.com/"))
        )
        .await
        .err(),
        Some("invalid_start_url")
    );
    created(&state, OWNER, body("op-3", "ovh", None)).await;
}

#[tokio::test]
async fn deletion_stays_fenced_until_the_machine_confirms_the_revocation() {
    let root = tempfile::tempdir().unwrap();
    let (state, store) = fixture_state(root.path()).await;
    let script = machine(&state, "ovh", 1);
    let row = created(&state, OWNER, body("op-1", "ovh", None)).await;
    let Mutated::Done(_) = store
        .begin_standalone_browser_delete(
            OWNER,
            ("op-del", "h"),
            (&row.browser_id, row.revision),
            50,
        )
        .await
        .unwrap()
    else {
        panic!("fence not raised");
    };
    // A deleting browser is never opened again.
    assert_eq!(
        lifecycle::open(&state, OWNER, &row.browser_id, viewport())
            .await
            .err(),
        Some("browser_deleting")
    );
    script.revoke_busy.store(true, Ordering::SeqCst);
    assert_eq!(
        lifecycle::drive_delete(&state, OWNER, &row.browser_id).await,
        Err("browser_delete_pending")
    );
    assert!(
        lifecycle::owned(&state, OWNER, &row.browser_id)
            .await
            .is_ok()
    );
    script.revoke_busy.store(false, Ordering::SeqCst);
    lifecycle::reconcile(&state).await;
    assert_eq!(
        lifecycle::owned(&state, OWNER, &row.browser_id).await.err(),
        Some("browser_not_found")
    );
    let expected = records::revoke_operation_id(OWNER, &row.browser_id, 50);
    let key = lifecycle::key_of(OWNER, &row.browser_id);
    assert!(script.commands.lock().iter().any(|command| matches!(
        command,
        Command::Revoke { account_id, operation_id } if account_id == &key && operation_id == &expected
    )));
}

#[tokio::test]
async fn ovh_standalone_launch_and_reuse_require_ipv4_evidence() {
    use crate::machine_protocol::machine_browser::BrowserNetwork;
    let root = tempfile::tempdir().unwrap();
    let (state, _) = fixture_with_pins(root.path(), &["claude-code=ovh".into()]).await;
    let script = machine(&state, "ovh", 1);
    let row = created(&state, OWNER, body("ovh-open", "ovh", None)).await;
    let open = || lifecycle::open(&state, OWNER, &row.browser_id, viewport());
    let (connection, _) = state.machine_control.connection_protocol("ovh").unwrap();
    let mut cap = capability(1);
    cap.supports_ipv4_only = Some(false);
    state.browsers.observe_capability(&connection, Some(cap));
    assert_eq!(open().await.unwrap_err(), destination::UNAVAILABLE);
    assert!(script.commands.lock().is_empty());
    state
        .browsers
        .observe_capability(&connection, Some(capability(1)));
    open().await.unwrap();
    assert!(matches!(
        script.commands.lock().first(),
        Some(Command::Open {
            network: Some(BrowserNetwork::Ipv4OnlyV1),
            policy_variant: None,
            ..
        })
    ));
    let key = lifecycle::key_of(OWNER, &row.browser_id);
    destination::running(&state, &connection, &key).unwrap();
    let mut obs = state.browsers.state_on("ovh", key.as_str()).unwrap();
    obs.event.network = None;
    state.browsers.record_authoritative(&connection, &obs.event);
    assert_eq!(
        destination::running(&state, &connection, &key),
        Err(destination::UNAVAILABLE)
    );
    assert_eq!(open().await.unwrap_err(), destination::UNAVAILABLE);
    assert_eq!(script.commands.lock().len(), 1);
}
