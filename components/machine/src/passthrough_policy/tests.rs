use super::*;
use PeerRpcKind::*;
use PlacementDenial::*;

const POLICY: &str = r#"
host_id = "node-a"
role = "home"
deny_vendors = ["restricted"]
pin_runtime_host = "node-a"
allow_fallback_hosts = []
allow_duplicate_login = false

[[allowed_peer_rpcs]]
from = "runtime_only"
to = "home"
kinds = ["brain_stream", "brain_result", "brain_blob", "hosted_session_mcp_forward"]
"#;

fn policy() -> HostPlacementPolicy {
    toml::from_str(POLICY).unwrap()
}

#[test]
fn placement_schema_is_closed_in_toml_and_json() {
    assert!(toml::from_str::<HostPlacementPolicy>(&format!("unknown = true\n{POLICY}")).is_err());
    assert!(toml::from_str::<HostPlacementPolicy>(&format!("{POLICY}unknown = true")).is_err());
    assert!(toml::from_str::<HostPlacementPolicy>(&POLICY.replace("brain_blob", "other")).is_err());

    let mut value = serde_json::to_value(policy()).unwrap();
    assert_eq!(
        serde_json::from_value::<HostPlacementPolicy>(value.clone()).unwrap(),
        policy()
    );
    value["unknown"] = true.into();
    assert!(serde_json::from_value::<HostPlacementPolicy>(value).is_err());
}

fn login(vendor: &str, existing_binding: bool) -> PlacementRequest<'_> {
    PlacementRequest::Login {
        vendor,
        existing_binding,
    }
}

#[test]
fn pin_allows_only_the_pinned_host_or_an_explicit_fallback() {
    let mut policy = policy();
    let request = login("sample", false);
    assert_eq!(evaluate_placement(&policy, request), Ok(()));
    policy.host_id = "node-b".into();
    assert_eq!(evaluate_placement(&policy, request), Err(HostNotAllowed));
    policy.allow_fallback_hosts.insert("node-c".into());
    assert_eq!(evaluate_placement(&policy, request), Err(HostNotAllowed));
    policy.allow_fallback_hosts.insert("node-b".into());
    assert_eq!(evaluate_placement(&policy, request), Ok(()));
    policy.pin_runtime_host = Some(String::new());
    assert_eq!(evaluate_placement(&policy, request), Err(HostNotAllowed));
}

#[test]
fn duplicate_login_requires_opt_in_and_never_overrides_a_vendor_denial() {
    let mut policy = policy();
    let duplicate = login("sample", true);
    assert_eq!(evaluate_placement(&policy, duplicate), Err(DuplicateLogin));
    policy.allow_duplicate_login = true;
    assert_eq!(evaluate_placement(&policy, duplicate), Ok(()));
    assert_eq!(
        evaluate_placement(&policy, login("restricted", false)),
        Err(VendorDenied)
    );
    assert_eq!(
        evaluate_placement(&policy, login("restricted ", false)),
        Err(InvalidIdentity)
    );
}

fn rpc(kind: PeerRpcKind, forward: Option<McpForward<'_>>) -> PlacementRequest<'_> {
    PlacementRequest::PeerRpc {
        peer_id: "node-b",
        peer_role: NodeRole::RuntimeOnly,
        kind,
        forward,
    }
}

#[test]
fn malformed_vendor_or_fallback_invalidates_the_entire_policy() {
    for invalid in ["", " ", " sample", "sample ", "node-b\t"] {
        let mut bad_vendor = policy();
        bad_vendor.deny_vendors.insert(invalid.into());
        let mut bad_fallback = policy();
        bad_fallback.allow_fallback_hosts.insert("node-c".into());
        bad_fallback.allow_fallback_hosts.insert(invalid.into());

        for malformed in [bad_vendor, bad_fallback] {
            for request in [login("sample", false), rpc(BrainStream, None)] {
                assert_eq!(
                    evaluate_placement(&malformed, request),
                    Err(InvalidIdentity)
                );
            }
        }
    }
}

#[test]
fn runtime_rpc_ceiling_cannot_be_relaxed_by_configuration() {
    let mut policy = policy();
    for kind in [BrainStream, BrainResult, BrainBlob] {
        assert_eq!(evaluate_placement(&policy, rpc(kind, None)), Ok(()));
    }
    for kind in [HomeAdmin, Exec, Deploy] {
        policy.allowed_peer_rpcs[0].kinds.insert(kind);
        assert_eq!(
            evaluate_placement(&policy, rpc(kind, None)),
            Err(RpcNotAllowed)
        );
    }
}

#[test]
fn peer_rules_require_matching_direction_and_kind() {
    let mut policy = policy();
    let request = rpc(BrainStream, None);
    policy.allowed_peer_rpcs[0].from = NodeRole::Client;
    assert_eq!(evaluate_placement(&policy, request), Err(RpcNotAllowed));
    policy.allowed_peer_rpcs[0].from = NodeRole::RuntimeOnly;
    policy.allowed_peer_rpcs[0].to = NodeRole::Client;
    assert_eq!(evaluate_placement(&policy, request), Err(RpcNotAllowed));
    policy.allowed_peer_rpcs[0].to = NodeRole::Home;
    policy.allowed_peer_rpcs[0].kinds.remove(&BrainStream);
    assert_eq!(evaluate_placement(&policy, request), Err(RpcNotAllowed));
}

#[test]
fn runtime_only_host_has_no_ingress() {
    let mut policy = policy();
    policy.role = NodeRole::RuntimeOnly;
    policy.allowed_peer_rpcs[0].from = NodeRole::Home;
    policy.allowed_peer_rpcs[0].to = NodeRole::RuntimeOnly;
    let request = PlacementRequest::PeerRpc {
        peer_id: "node-b",
        peer_role: NodeRole::Home,
        kind: BrainStream,
        forward: None,
    };
    assert_eq!(evaluate_placement(&policy, request), Err(RpcNotAllowed));
}

#[test]
fn forwarding_requires_the_home_grant_for_this_caller_session_and_scope() {
    let mut policy = policy();
    let grant = HomeValidatedGrant {
        caller_id: "node-b",
        session_id: "session-1",
        scope: "read",
    };
    let forward = McpForward {
        session_id: "session-1",
        scope: "read",
        grant: Some(grant),
    };
    let request = rpc(HostedSessionMcpForward, Some(forward));
    assert_eq!(evaluate_placement(&policy, request), Ok(()));
    for candidate in [
        None,
        Some(McpForward {
            grant: None,
            ..forward
        }),
        Some(McpForward {
            grant: Some(HomeValidatedGrant {
                caller_id: "node-c",
                ..grant
            }),
            ..forward
        }),
        Some(McpForward {
            session_id: "session-2",
            ..forward
        }),
        Some(McpForward {
            scope: "write",
            ..forward
        }),
    ] {
        assert_eq!(
            evaluate_placement(&policy, rpc(HostedSessionMcpForward, candidate)),
            Err(MissingOrMismatchedGrant)
        );
    }
    policy.allowed_peer_rpcs.clear();
    assert_eq!(evaluate_placement(&policy, request), Err(RpcNotAllowed));
}

fn accepted_launch() -> PassthroughBaseline {
    PassthroughBaseline {
        executable_digest: "binary-1".into(),
        uid: 1001,
        state_root: "/state".into(),
        unit_name: "runtime.service".into(),
        unit_properties: [
            ("RestrictAddressFamilies".into(), "AF_UNIX AF_INET".into()),
            ("UnsetEnvironment".into(), "HTTP_PROXY".into()),
        ]
        .into(),
        apparmor_profile: "confined".into(),
        argv: vec!["--first".into(), "--second".into()],
        env_fingerprint: "env-1".into(),
        egress_profile: "route-a".into(),
        observed_egress: "192.0.2.1 via eth0".into(),
        initial_instructions_digest: "instructions-1".into(),
        mcp_tool_schema_digest: "tools-1".into(),
    }
}

#[test]
fn exact_launch_passes_and_each_single_field_change_fails() {
    let expected = accepted_launch();
    let check = PassthroughEquivalenceCheck {
        expected: &expected,
    };
    assert_eq!(
        check.compare(&expected.clone()),
        EquivalenceReport {
            passed: true,
            diffs: vec![]
        }
    );
    type Change = (&'static str, fn(&mut PassthroughBaseline));
    let changes: [Change; 12] = [
        ("executable_digest", |b| b.executable_digest.push('2')),
        ("uid", |b| b.uid += 1),
        ("state_root", |b| b.state_root.push('/')),
        ("unit_name", |b| b.unit_name.push('2')),
        ("unit_properties", |b| {
            b.unit_properties
                .insert("RestrictAddressFamilies".into(), "AF_UNIX".into());
        }),
        ("apparmor_profile", |b| b.apparmor_profile.clear()),
        ("argv", |b| b.argv.reverse()),
        ("env_fingerprint", |b| b.env_fingerprint.push('2')),
        ("egress_profile", |b| b.egress_profile.push('2')),
        ("observed_egress", |b| {
            b.observed_egress = "192.0.2.2 via eth0".into()
        }),
        ("initial_instructions_digest", |b| {
            b.initial_instructions_digest.clear()
        }),
        ("mcp_tool_schema_digest", |b| {
            b.mcp_tool_schema_digest.clear()
        }),
    ];
    for (field, change) in changes {
        let mut actual = expected.clone();
        change(&mut actual);
        assert_eq!(
            check.compare(&actual),
            EquivalenceReport {
                passed: false,
                diffs: vec![FieldDiff { field }]
            }
        );
    }
}

#[test]
fn removed_unit_property_and_changed_route_fail_with_the_same_unit_and_profile() {
    let expected = accepted_launch();
    let mut actual = expected.clone();
    actual.unit_properties.remove("UnsetEnvironment");
    actual.observed_egress = "192.0.2.1 via eth1".into();
    let report = compare_passthrough_baseline(&expected, &actual);
    assert!(!report.passed);
    assert_eq!(
        report.diffs,
        [
            FieldDiff {
                field: "unit_properties"
            },
            FieldDiff {
                field: "observed_egress"
            }
        ]
    );
}

#[test]
fn multiple_changes_report_only_field_names_in_declaration_order() {
    let expected = accepted_launch();
    let mut actual = expected.clone();
    actual.argv.push("private-argument".into());
    actual.uid += 1;
    let report = compare_passthrough_baseline(&expected, &actual);
    assert!(!report.passed);
    assert_eq!(
        report.diffs,
        [FieldDiff { field: "uid" }, FieldDiff { field: "argv" }]
    );
    assert!(
        !serde_json::to_string(&report)
            .unwrap()
            .contains("private-argument")
    );
}
