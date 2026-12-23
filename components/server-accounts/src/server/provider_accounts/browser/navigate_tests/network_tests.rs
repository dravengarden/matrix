use super::*;
use crate::machine_protocol::BROWSER_PER_UNIT_PROTOCOL_VERSION as FLOOR;
use crate::machine_protocol::machine_browser::{BrowserNetwork, Capability, Event};

const IPV4: Option<BrowserNetwork> = Some(BrowserNetwork::Ipv4OnlyV1);
const VIEW: Viewport = Viewport {
    width: 1280,
    height: 800,
    scale: 1,
};

fn per_unit(supported: bool) -> Capability {
    Capability {
        network: None,
        supports_ipv4_only: Some(supported),
        ..ipv4_cap()
    }
}

pub(crate) fn claude_source() -> serde_json::Value {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../plugins/claude-code/provider.json"
    )))
    .unwrap()
}

pub(crate) fn package(source: serde_json::Value) -> cowboy_provider_sdk::ProviderPackage {
    let source: cowboy_provider_sdk::StandardProviderSource =
        serde_json::from_value(source).unwrap();
    cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap()
}

pub(crate) async fn enroll(
    state: &AppState,
    store: &Store,
) -> Vec<crate::machine_protocol::PluginInventory> {
    let package = package(claude_source());
    let fingerprint = package.contract_fingerprint.clone();
    let (version, digest) = state.provider_catalog.install_fixture_package(package);
    let other = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../plugins/grok/provider.json"
    ));
    let other = self::package(serde_json::from_str(other).unwrap());
    assert!(other.manifest.runtime.network.is_none());
    let (other_version, other_digest) = state.provider_catalog.install_fixture_package(other);
    let enrollment = store
        .create_machine_enrollment("ovh", "OVH", 60)
        .await
        .unwrap();
    store
        .consume_machine_enrollment(
            &enrollment,
            "ssh-ed25519 QUJD",
            "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=",
        )
        .await
        .unwrap();
    let inventory = json!({"plugins":[
        {"plugin_id":"claude-code","plugin_version":version,"plugin_kind":"agent_provider","generation_digest":digest,"contract_fingerprint":fingerprint,"state":"active"},
        {"plugin_id":"grok","plugin_version":other_version,"plugin_kind":"agent_provider","generation_digest":other_digest,"contract_fingerprint":"f","state":"active"},
        {"plugin_id":"antigravity","plugin_version":"1.0.0","plugin_kind":"agent_provider","generation_digest":"unknown","contract_fingerprint":"f","state":"active"}
    ]});
    store
        .machine_connected(
            "ovh",
            "ssh-ed25519 QUJD",
            "epoch",
            "linux",
            "x86_64",
            "outbound_wss",
            &inventory,
        )
        .await
        .unwrap();
    serde_json::from_value(inventory["plugins"].clone()).unwrap()
}

pub(crate) fn report_plugins(
    state: &AppState,
    connection: &crate::machine_control::ConnectionToken,
    plugins: Vec<crate::machine_protocol::PluginInventory>,
) {
    state.machine_control.record_remote(
        connection,
        MachineEvent::PluginInventory {
            plugins,
            observed_at_ms: 1,
        },
    );
}

pub(crate) async fn change(store: &Store, op: &str, change: Change) -> Option<String> {
    let expected_revision = store.provider_accounts(OWNER).await.unwrap().revision;
    let result = store
        .mutate_browser_shares(
            OWNER,
            op,
            &Mutation {
                expected_revision,
                change,
            },
        )
        .await
        .unwrap();
    let MutationResult::Applied(receipt) = result else {
        panic!("{result:?}")
    };
    receipt.browser_share_id
}

fn event(instance: InstanceRef, network: Option<BrowserNetwork>) -> StateEvent {
    StateEvent {
        policy_variant: None,
        request_id: None,
        instance,
        network,
        state: BrowserState::Detached,
        reason: None,
        geometry: None,
        scale: None,
        deadline_ms: None,
        attachment_id: None,
        snapshot_generation: None,
        snapshot_at_ms: None,
        profile_revision: Some(1),
        unsaved_state_lost: false,
        observed_at_ms: 1,
    }
}

async fn expect_open(
    state: &Arc<AccountsState>,
    account: &ProviderAccountId,
    rx: &mut mpsc::UnboundedReceiver<MachineCommand>,
    expected: Option<BrowserNetwork>,
) {
    let (connection, _) = state.machine_control.connection_protocol("ovh").unwrap();
    let reply = async {
        let MachineCommand::Browser {
            request_id,
            browser:
                Command::Open {
                    account_id,
                    instance_id,
                    network,
                    ..
                },
        } = tokio::time::timeout(Duration::from_secs(4), rx.recv())
            .await
            .unwrap()
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(network, expected);
        let mut reply = event(
            InstanceRef {
                account_id,
                instance_id,
                incarnation: 1,
            },
            network,
        );
        reply.request_id = Some(request_id);
        state.machine_control.record_remote(
            &connection,
            MachineEvent::Browser {
                browser: Event::State(reply),
            },
        );
    };
    let open = async {
        open_tab(state, OWNER, account, VIEW, (Some("ovh"), None))
            .await
            .unwrap()
    };
    tokio::join!(open, reply);
}

#[tokio::test]
async fn own_opens_follow_provider_and_shares_stay_restricted_after_antigravity_leaves() {
    let root = tempfile::tempdir().unwrap();
    let (state, store) = restricted_state(
        root.path(),
        &["claude-code=ovh".into(), "antigravity=ovh".into()],
    )
    .await;
    let plugins = enroll(&state, &store).await;
    let claude = add_account(&store, "claude", "claude-code", "Claude").await;
    let ag = add_account(&store, "ag", "antigravity", "Google").await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let connection = state
        .machine_control
        .install("ovh".into(), "epoch".into(), false, FLOOR, tx);
    state.browsers.connected(&connection, Some(per_unit(false)));
    report_plugins(&state, &connection, plugins);
    assert_eq!(
        open_tab(&state, OWNER, &ag, VIEW, (Some("ovh"), None))
            .await
            .unwrap_err(),
        "browser_host_requirements"
    );
    assert!(rx.try_recv().is_err());
    assert_eq!(
        open_tab(&state, OWNER, &claude, VIEW, (Some("ovh"), None))
            .await
            .unwrap_err(),
        "browser_host_requirements"
    );
    assert!(rx.try_recv().is_err());
    state
        .browsers
        .observe_capability(&connection, Some(per_unit(true)));
    expect_open(&state, &ag, &mut rx, IPV4).await;
    let other = add_account(&store, "grok", "grok", "Unrestricted fixture").await;
    expect_open(&state, &other, &mut rx, IPV4).await;
    let id = change(
        &store,
        "create",
        Change::CreateBrowserShare {
            label: "Shared".into(),
        },
    )
    .await
    .unwrap();
    let join = |account: ProviderAccountId| Change::SetBrowserShare {
        member: Member::account(account),
        share_id: Some(id.clone()),
    };
    change(&store, "join-claude", join(claude.clone())).await;
    expect_open(&state, &claude, &mut rx, IPV4).await;
    change(&store, "join-ag", join(ag.clone())).await;
    expect_open(&state, &ag, &mut rx, IPV4).await;
    change(
        &store,
        "leave-ag",
        Change::SetBrowserShare {
            member: Member::account(ag),
            share_id: None,
        },
    )
    .await;
    assert!(
        store
            .browser_shares(OWNER)
            .await
            .unwrap()
            .bindings
            .iter()
            .any(|binding| binding.family == "google")
    );
    expect_open(&state, &claude, &mut rx, IPV4).await;
    let revision = store
        .browser_shares(OWNER)
        .await
        .unwrap()
        .share(&id)
        .unwrap()
        .revision;
    store
        .begin_share_reset(OWNER, (&id, revision), ("ovh", 1), ("reset", 1))
        .await
        .unwrap()
        .unwrap();
    assert!(
        store
            .finish_share_reset(OWNER, (&id, "reset"), true)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        !store
            .browser_shares(OWNER)
            .await
            .unwrap()
            .bindings
            .iter()
            .any(|binding| binding.family == "google")
    );
    expect_open(&state, &claude, &mut rx, IPV4).await;
    state
        .browsers
        .observe_capability(&connection, Some(per_unit(false)));
    assert_eq!(
        open_tab(&state, OWNER, &claude, VIEW, (Some("ovh"), None))
            .await
            .unwrap_err(),
        network::MACHINE_UNSUPPORTED
    );
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn restricted_use_needs_current_capability_and_exact_incarnation_evidence() {
    let root = tempfile::tempdir().unwrap();
    let (state, store) = restricted_state(
        root.path(),
        &["claude-code=ovh".into(), "antigravity=ovh".into()],
    )
    .await;
    let ag = add_account(&store, "ag", "antigravity", "Google").await;
    let resolved = admit(&state, OWNER, &ag).await.unwrap();
    let install = |protocol, cap| {
        let (tx, _rx) = mpsc::unbounded_channel();
        let conn = state
            .machine_control
            .install("ovh".into(), "epoch".into(), false, protocol, tx);
        state.browsers.connected(&conn, Some(cap));
        conn
    };
    let gate = network::gate(&state, &resolved).await.unwrap();
    let old = install(FLOOR - 1, per_unit(true));
    assert!(gate.policy(&state, &old).is_err());
    let legacy = install(48, ipv4_cap());
    assert_eq!(gate.policy(&state, &legacy), Ok(IPV4));
    let conn = install(FLOOR, per_unit(true));
    let target = InstanceRef {
        account_id: ag.clone(),
        instance_id: "inst".into(),
        incarnation: 2,
    };
    let check = || network::admitted_on(&state, &resolved, &conn, &target);
    let report = |network| {
        state
            .browsers
            .observe(&conn, &Event::State(event(target.clone(), network)))
    };
    report(None);
    assert!(check().await.is_err());
    report(IPV4);
    assert_eq!(check().await, Ok(()));
    let cancelled =
        state
            .browsers
            .register_viewer((ag.as_str(), OWNER, ag.as_str()), "viewer", 2, &conn);
    state
        .browsers
        .observe(&conn, &Event::Capability(per_unit(false)));
    assert!(*cancelled.borrow());
    assert!(check().await.is_err());
    state
        .browsers
        .observe(&conn, &Event::Capability(per_unit(true)));
    assert!(check().await.is_err());
    report(IPV4);
    assert_eq!(check().await, Ok(()));
    let mut next = target.clone();
    next.incarnation += 1;
    state
        .browsers
        .observe(&conn, &Event::State(event(next, None)));
    report(IPV4);
    assert!(check().await.is_err());
    let _new = install(FLOOR, per_unit(true));
    assert!(gate.policy(&state, &conn).is_err());
    assert!(check().await.is_err());
}

#[tokio::test]
async fn own_browser_catalog_fallback_requires_confirmed_provider_absence() {
    use crate::machine_protocol::PluginInstallationState as Installation;

    let root = tempfile::tempdir().unwrap();
    let (state, store) = restricted_state(root.path(), &["claude-code=ovh".into()]).await;
    let mut plugin = enroll(&state, &store)
        .await
        .into_iter()
        .find(|plugin| plugin.plugin_id == "claude-code")
        .unwrap();
    let claude = add_account(&store, "claude", "claude-code", "Claude").await;
    let resolved = admit(&state, OWNER, &claude).await.unwrap();
    let gate = network::gate(&state, &resolved).await.unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let conn = state
        .machine_control
        .install("ovh".into(), "epoch".into(), false, FLOOR, tx);
    state.browsers.connected(&conn, Some(per_unit(true)));

    // Only the restricted release is in the catalog. The Machine may
    // still have another generation even when it cannot run that release.
    assert_eq!(
        state.provider_catalog.declares_ipv4_only("claude-code"),
        Some(true)
    );
    plugin.generation_digest = "unknown".into();
    for installation in [
        Installation::Failed,
        Installation::Incompatible,
        Installation::Installing,
        Installation::Uninstalling,
        Installation::Active,
    ] {
        plugin.state = installation;
        report_plugins(&state, &conn, vec![plugin.clone()]);
        assert_eq!(
            gate.policy(&state, &conn),
            Err("browser_machine_unavailable"),
            "{:?}",
            plugin.state
        );
        assert_eq!(
            open_tab(&state, OWNER, &claude, VIEW, (Some("ovh"), None))
                .await
                .unwrap_err(),
            "browser_machine_unavailable"
        );
        assert!(rx.try_recv().is_err());
    }

    plugin.state = Installation::Missing;
    report_plugins(&state, &conn, vec![plugin]);
    expect_open(&state, &claude, &mut rx, IPV4).await;
    report_plugins(&state, &conn, vec![]);
    expect_open(&state, &claude, &mut rx, IPV4).await;
}

#[tokio::test]
async fn own_open_uses_the_selected_connections_generation_and_fences_enqueue() {
    let root = tempfile::tempdir().unwrap();
    let (state, store) = restricted_state(root.path(), &["claude-code=ovh".into()]).await;
    let ordinary = enroll(&state, &store).await;
    let claude = add_account(&store, "claude", "claude-code", "Claude").await;
    let resolved = admit(&state, OWNER, &claude).await.unwrap();
    let connect = |tx| {
        // Reusing even the epoch string must not carry a report across.
        let conn = state
            .machine_control
            .install("ovh".into(), "epoch".into(), false, FLOOR, tx);
        state.browsers.connected(&conn, Some(per_unit(true)));
        conn
    };
    let first = connect(mpsc::unbounded_channel().0);
    report_plugins(&state, &first, ordinary.clone());
    let gate = network::gate(&state, &resolved).await.unwrap();
    assert_eq!(gate.policy(&state, &first), Ok(IPV4));

    let (tx, mut rx) = mpsc::unbounded_channel();
    let next = connect(tx);
    assert!(gate.policy(&state, &first).is_err());
    assert!(gate.policy(&state, &next).is_err());
    let mut legacy = ordinary.clone();
    let plugin = legacy
        .iter_mut()
        .find(|p| p.plugin_id == "claude-code")
        .unwrap();
    let source: cowboy_provider_sdk::StandardProviderSource =
        serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../plugins/claude-code/provider.json"
        )))
        .unwrap();
    let mut manifest = source.compile().unwrap();
    manifest.runtime.network = None;
    (plugin.plugin_version, plugin.generation_digest) = state
        .provider_catalog
        .install_fixture_package(cowboy_provider_sdk::build_package(manifest).unwrap());
    // The durable Machine row still names the ordinary generation.
    report_plugins(&state, &next, legacy.clone());
    assert_eq!(gate.policy(&state, &next), Ok(IPV4));
    expect_open(&state, &claude, &mut rx, IPV4).await;

    // Replacing the Plugin after policy resolution on the same connection
    // also invalidates a pending command under the enqueue lock.
    report_plugins(&state, &next, ordinary);
    let (network, inventory) = gate.selection(&state, &next).unwrap();
    assert_eq!(network, IPV4);
    let inventory = inventory.unwrap();
    report_plugins(&state, &next, legacy);
    let result = state.machine_control.begin_browser_command_on_inventory(
        &next,
        "stale-open",
        Command::Open {
            account_id: claude,
            instance_id: "inst-1".into(),
            purpose: Purpose::Tab,
            viewport: VIEW,
            policy_variant: None,
            network,
        },
        Some(&inventory),
    );
    assert!(result.is_err());
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn fenced_navigation_rechecks_admission_and_removes_both_fences_before_refusal() {
    let root = tempfile::tempdir().unwrap();
    let (state, store) = restricted_state(
        root.path(),
        &["claude-code=ovh".into(), "antigravity=ovh".into()],
    )
    .await;
    let ag = add_account(&store, "ag", "antigravity", "Google").await;
    let (tx, mut rx) = mpsc::unbounded_channel();
    let conn = state
        .machine_control
        .install("ovh".into(), "epoch".into(), false, FLOOR, tx);
    state.browsers.connected(&conn, Some(per_unit(true)));
    for (incarnation, expected) in [
        (1, "browser_host_requirements"),
        (2, "browser_instance_changed"),
        (3, "browser_not_running"),
    ] {
        let target = InstanceRef {
            account_id: ag.clone(),
            instance_id: "inst".into(),
            incarnation,
        };
        state
            .browsers
            .observe_capability(&conn, Some(per_unit(true)));
        state
            .browsers
            .observe(&conn, &Event::State(event(target.clone(), IPV4)));
        let answer = instance_command(
            &state,
            OWNER,
            (&ag, Authority::Launch),
            ("ovh", &target),
            IdentityFence::Expected("own"),
            |instance| {
                // The command is built after initial admission, before the
                // durable write. Change the evidence inside that window.
                if incarnation == 1 {
                    state
                        .browsers
                        .observe_capability(&conn, Some(per_unit(false)));
                } else if incarnation == 2 {
                    let mut newer = instance.clone();
                    newer.incarnation += 1;
                    state
                        .browsers
                        .observe(&conn, &Event::State(event(newer, IPV4)));
                } else {
                    let mut stopping = event(instance.clone(), IPV4);
                    stopping.state = BrowserState::Stopping;
                    state.browsers.observe(&conn, &Event::State(stopping));
                }
                Command::Navigate {
                    instance,
                    url: "https://example.org".into(),
                    attachment_id: None,
                }
            },
            Duration::from_millis(50),
        )
        .await;
        assert_eq!(answer, Err(expected));
        assert!(rx.try_recv().is_err());
        assert!(!state.browsers.has_pending_navigation(OWNER, &ag));
        assert!(
            !store
                .has_pending_browser_navigation(OWNER, &ag, now_ms())
                .await
                .unwrap()
        );
    }
}
