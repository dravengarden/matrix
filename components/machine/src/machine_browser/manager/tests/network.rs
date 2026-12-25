use super::*;
use crate::machine_protocol::BROWSER_PER_UNIT_PROTOCOL_VERSION as FLOOR;

const PER_UNIT: &str = "schema = 1\n[browser]\nipv4_per_unit = true\n";
const IPV4: Option<BrowserNetwork> = Some(BrowserNetwork::Ipv4OnlyV1);
const VIEW: Viewport = Viewport {
    width: 1280,
    height: 800,
    scale: 1,
};

async fn survivor(network: Option<BrowserNetwork>) -> Fixture {
    fixture_network(Some(PER_UNIT), Duration::from_secs(600), network).await
}

#[tokio::test]
async fn missing_browser_authorization_reports_policy_denial_before_reuse() {
    let f = survivor(IPV4).await;
    let open = f.manager.open(
        "open",
        f.account.clone(),
        "inst-1".into(),
        Purpose::Tab,
        VIEW,
        (IPV4, PolicyVariant::Default),
    );
    let event = crate::machine_floor::MISSING_POLICY.scope((), open).await;
    assert_eq!(event.state, State::Hibernated);
    assert_eq!(event.reason, Some(Reason::ConfinementUnverified));
    assert!(f.units.terminations().is_empty());
}

#[tokio::test]
async fn authorized_anthropic_floor_permits_ipv4_default_and_refuses_dual_stack_or_unauthorized() {
    let f = survivor(IPV4).await;
    let root = tempfile::tempdir().unwrap();
    host::tests::synthetic_host(
        root.path(),
        &format!(
            "{}\n{}\n{}\n",
            host::enforce_label(host::BOOTSTRAP_PROFILE),
            host::enforce_label(host::SEALED_PROFILE),
            host::enforce_label(host::SEALED_IPV4_PROFILE),
        ),
    );
    let features = root.path().join("sys/kernel/security/apparmor/features");
    for feature in &f.instance.plan.contract.host_requirements.apparmor_features {
        std::fs::create_dir_all(features.join(feature)).unwrap();
    }

    // Authorized Anthropic floor + IPv4-only Default variant permits reuse.
    let reused = crate::machine_floor::TEST_ADMITTED_VENDOR
        .scope(
            "claude-code",
            f.manager.reopen(
                &f.instance,
                "reuse-ok",
                (IPV4, PolicyVariant::Default),
                root.path(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(reused.state, State::Detached);
    assert_eq!(reused.reason, None);

    // Authorized Anthropic floor still refuses non-IPv4 Default opens.
    let dual_stack = crate::machine_floor::TEST_ADMITTED_VENDOR
        .scope(
            "claude-code",
            f.manager.open(
                "open-dual",
                f.account.clone(),
                "inst-1".into(),
                Purpose::Tab,
                VIEW,
                (None, PolicyVariant::Default),
            ),
        )
        .await;
    assert_eq!(dual_stack.state, State::Hibernated);
    assert_eq!(dual_stack.reason, Some(Reason::ConfinementUnverified));

    // A floor authorizing only another vendor refuses Default even with IPv4.
    let wrong_vendor = crate::machine_floor::TEST_ADMITTED_VENDOR
        .scope(
            "antigravity",
            f.manager.reopen(
                &f.instance,
                "reuse-denied",
                (IPV4, PolicyVariant::Default),
                root.path(),
            ),
        )
        .await
        .unwrap();
    assert_eq!(wrong_vendor.state, State::Hibernated);
    assert_eq!(wrong_vendor.reason, Some(Reason::ConfinementUnverified));
    assert!(f.units.terminations().is_empty());
}

#[tokio::test]
async fn active_p10_open_reuse_preserves_registered_browser_lease() {
    use crate::machine_floor::p10_runtime::{
        TEST_P10_MACHINE_MODE, check_browser_admission, register_browser_lease,
        remove_browser_lease,
    };
    use crate::matrix_policy_floor::EnforcementMode;

    let f = survivor(IPV4).await;
    let instance_id = f.instance.instance_id.clone();
    remove_browser_lease(&instance_id);

    TEST_P10_MACHINE_MODE
        .scope(
            EnforcementMode::Active,
            crate::machine_floor::TEST_ADMITTED_VENDOR.scope("claude-code", async {
                register_browser_lease(&instance_id, &f.instance.unit, true);
                assert!(check_browser_admission(&instance_id, true, true).is_ok());

                // An Open for the matching running instance must not clear the
                // active P10 lease before `reopen` validates reuse (even when
                // the synthetic test host lacks real AppArmor profiles at `/`).
                let event = f
                    .manager
                    .open(
                        "open-reuse",
                        f.account.clone(),
                        instance_id.clone(),
                        Purpose::Tab,
                        VIEW,
                        (IPV4, PolicyVariant::Default),
                    )
                    .await;
                assert_ne!(
                    event.reason,
                    Some(Reason::ConfinementUnverified),
                    "open reuse must not clear the active P10 lease before reopen"
                );
                assert!(
                    check_browser_admission(&instance_id, true, true).is_ok(),
                    "active P10 lease must remain intact after reuse check"
                );
            }),
        )
        .await;

    remove_browser_lease(&instance_id);
}

#[tokio::test]
async fn per_unit_support_requires_enforcement_without_disabling_regular_browsing() {
    let f = survivor(None).await;
    let restricted = survivor(IPV4).await;
    let missing = tempfile::tempdir().unwrap();
    let refused = restricted
        .manager
        .reopen(
            &restricted.instance,
            "reuse",
            (IPV4, PolicyVariant::Default),
            missing.path(),
        )
        .await
        .unwrap();
    assert_eq!(refused.reason, Some(Reason::HostRequirements));
    assert!(restricted.units.terminations().is_empty());
    let mut runtime = plan();
    runtime.contract.host_requirements = host::tests::requirements();
    for (profile, supported) in [
        ("", false),
        ("cowboy-browser-sealed-ipv4 (complain)", false),
        ("cowboy-browser-sealed-ipv4 (enforce)", true),
    ] {
        let root = tempfile::tempdir().unwrap();
        host::tests::synthetic_host(
            root.path(),
            &format!(
                "cowboy-browser-bootstrap (enforce)\ncowboy-browser-sealed (enforce)\n{profile}\n"
            ),
        );
        let cap = f.manager.runtime_capability(runtime.clone(), root.path());
        assert!(cap.available);
        assert_eq!(cap.network, None);
        assert_eq!(cap.supports_ipv4_only, Some(supported));
    }
    assert!(f.manager.survivor_serves(None, true));
    assert!(f.manager.survivor_serves(IPV4, true));
    assert!(!f.manager.survivor_serves(IPV4, false));
    let both = fixture_on(Some(&format!("{PER_UNIT}ipv4_only = true\n"))).await;
    assert!(!both.manager.per_unit);
    assert_eq!(both.manager.enforced_network, IPV4);
    assert!(!both.manager.survivor_serves(None, true));
}

#[tokio::test]
async fn pre_browser_peers_receive_no_survivor_or_supervisor_events() {
    let floor = crate::machine_protocol::MACHINE_BROWSER_PROTOCOL_VERSION;
    for config in [None, Some(PER_UNIT)] {
        let f = fixture_on(config).await;
        let endpoint = reqwest::Url::parse("https://controller.invalid/").unwrap();
        let (old, mut current) = tokio::sync::mpsc::unbounded_channel();
        let _current = f.manager.attach(old, endpoint.clone(), floor);
        assert!(matches!(
            current.try_recv(),
            Ok(MachineEvent::Browser {
                browser: Event::State(_)
            })
        ));
        let (tx, mut legacy) = tokio::sync::mpsc::unbounded_channel();
        let _legacy = f.manager.attach(tx, endpoint, floor - 1);
        f.manager.send_state(f.instance.state(None));
        assert!(matches!(
            legacy.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)
        ));
        assert!(current.try_recv().is_err());
        assert!(f.units.terminations().is_empty());
    }
}

#[tokio::test]
async fn per_unit_announcement_precedes_state_and_legacy_peers_can_only_clean_up() {
    let f = survivor(IPV4).await;
    let manager = &f.manager;
    let endpoint = reqwest::Url::parse("https://controller.invalid/").unwrap();
    assert!(manager.hello_capability().is_none());
    let cap = Capability {
        guarded_policy: Some(true),
        plugin_id: "machine-browser".into(),
        plugin_version: "1".into(),
        generation_digest: "d".into(),
        available: true,
        reason: None,
        max_instances: 1,
        network: None,
        supports_ipv4_only: Some(true),
    };
    let guarded = crate::machine_protocol::machine_browser::POLICY_VARIANT_PROTOCOL;
    for protocol in [guarded - 1, guarded, FLOOR] {
        *manager.hello_capability.lock() = Some(Some(cap.clone()));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let _guard = manager.attach(tx, endpoint.clone(), protocol);
        if protocol == FLOOR {
            let MachineEvent::Browser {
                browser: Event::Capability(sent),
            } = rx.try_recv().unwrap()
            else {
                panic!()
            };
            assert_eq!(sent, cap);
        }
        let MachineEvent::Browser {
            browser: Event::State(state),
        } = rx.try_recv().unwrap()
        else {
            panic!()
        };
        assert_eq!(state.network, if protocol == FLOOR { IPV4 } else { None });
        if protocol < FLOOR {
            let mut observation = f.instance.state(None);
            observation.policy_variant = Some(PolicyVariant::Guarded);
            manager.send_state(observation);
            let MachineEvent::Browser {
                browser: Event::State(sent),
            } = rx.try_recv().unwrap()
            else {
                panic!()
            };
            assert_eq!(
                sent.policy_variant,
                (protocol >= guarded).then_some(PolicyVariant::Guarded)
            );
            assert_eq!(sent.network, None);
            manager.dispatch(
                "open".into(),
                Command::Open {
                    policy_variant: None,
                    account_id: f.account.clone(),
                    instance_id: "inst-1".into(),
                    purpose: Purpose::Tab,
                    viewport: VIEW,
                    network: None,
                },
                protocol,
            );
            assert!(matches!(
                rx.try_recv(),
                Ok(MachineEvent::CommandResult {
                    accepted: false,
                    ..
                })
            ));
            manager.dispatch(
                "query".into(),
                Command::Query {
                    account_id: f.account.clone(),
                },
                protocol,
            );
            let MachineEvent::Browser {
                browser: Event::State(reply),
            } = rx.recv().await.unwrap()
            else {
                panic!()
            };
            assert_eq!(reply.network, None);
        } else {
            // The synthetic Plugin is no longer installed at first poll.
            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(5), rx.recv())
                    .await
                    .unwrap(),
                Some(MachineEvent::Browser {
                    browser: Event::CapabilityLost
                })
            ));
        }
    }
    assert!(f.units.terminations().is_empty());
}

#[tokio::test]
async fn policy_replacement_publishes_only_flushed_snapshots_in_both_directions() {
    for (old, new, flushed) in [(IPV4, None, true), (None, IPV4, true), (IPV4, None, false)] {
        let mut f = survivor(old).await;
        f.units.make_stoppable("cowboy-browser-inst-1");
        let dir = f.manager.account_dir(&f.account).unwrap();
        let open = f.manager.open(
            "reopen",
            f.account.clone(),
            "inst-1".into(),
            Purpose::Tab,
            VIEW,
            (new, PolicyVariant::Default),
        );
        let stop = copy_on_stop(&mut f.launcher, &f.units, &dir, flushed);
        let (answer, ()) = tokio::join!(open, stop);
        assert_eq!(f.units.terminations().len(), 1);
        let record = state_file::read_control(&dir).unwrap();
        if flushed {
            let restored = snapshot::current_snapshot(&dir, &record).unwrap();
            assert_eq!(
                std::fs::read_to_string(restored.join("Cookies")).unwrap(),
                "marker"
            );
            // The fixture has no runtime installed for the next start.
            assert_eq!(answer.reason, Some(Reason::NotAvailable));
        } else {
            assert!(record.current_generation.is_none());
            assert!(answer.unsaved_state_lost);
            assert_eq!(answer.reason, Some(Reason::Failed));
        }
    }
}

async fn copy_on_stop(
    launcher: &mut tokio::net::UnixStream,
    units: &FakeUnits,
    dir: &Path,
    flushed: bool,
) {
    let command = confirmation::next_command(launcher).await;
    assert_eq!(command["command"], "stop");
    assert!(units.terminations().is_empty());
    let generation = command["snapshot_generation"].as_u64().unwrap();
    let staged = state_file::staging_root(dir).join(state_file::generation_name(generation));
    std::fs::write(staged.join("Cookies"), "marker").unwrap();
    let reply = serde_json::json!({"id":command["id"],"ok":true,"graceful":flushed,"snapshot":{"bytes":6,"entries":1}});
    launcher
        .write_all(format!("{reply}\n").as_bytes())
        .await
        .unwrap();
}

#[tokio::test]
async fn force_all_startup_preserves_a_crash_consistent_copy_and_reports_unsaved_state() {
    let mut f = fixture_on(Some("schema = 1\n[browser]\nipv4_only = true\n")).await;
    assert!(!f.manager.survivor_serves(f.instance.network, true));
    f.manager.slot(&f.account).instance.lock().take();
    f.units.make_stoppable("cowboy-browser-inst-1");
    let dir = f.manager.account_dir(&f.account).unwrap();
    let (event, ()) = tokio::join!(
        f.manager.stop_unproven_survivor(&f.instance),
        copy_on_stop(&mut f.launcher, &f.units, &dir, false),
    );
    assert_eq!(event.state, State::Hibernated);
    assert_eq!(event.reason, Some(Reason::Superseded));
    assert!(event.unsaved_state_lost);
    assert_eq!(f.units.terminations().len(), 1);
    let record = state_file::read_control(&dir).unwrap();
    assert_eq!(event.snapshot_generation, record.current_generation);
    let restored = snapshot::current_snapshot(&dir, &record).unwrap();
    assert_eq!(
        std::fs::read_to_string(restored.join("Cookies")).unwrap(),
        "marker"
    );
}
