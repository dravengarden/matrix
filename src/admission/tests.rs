mod p10b2_wiring;
mod p10b_enforcement;
mod p10b_review_regressions;
mod regressions;
mod shadow_parity;
use super::*;
use crate::matrix_policy_floor::tests::{fixture, verified};
use crate::store::policy_profiles::{
    Input,
    snapshot::{Scope, Snapshot},
};
use Condition::Verified as Pass;
use serde_json::json;

fn names(values: &[&str]) -> Names {
    values.iter().map(|s| s.to_string()).collect()
}
fn floors() -> Vec<Floor> {
    use Input::*;
    [
        Global,
        Vendor,
        Identity,
        Credential,
        Grant,
        RuntimeMachine,
        WorkspaceMachine,
        RuntimeCapabilities,
        WorkspaceCapabilities,
        Runtime,
        User,
        Agent,
        Workspace,
    ]
    .into_iter()
    .map(|kind| Floor {
        kind,
        id: format!("{kind:?}"),
        revision: 1,
        policy: EffectivePolicy::default(),
    })
    .collect()
}
fn host(id: &str) -> CandidateSite {
    let expected = ObservationKey {
        enrollment: id.into(),
        challenge: "nonce".into(),
        boot: "boot".into(),
        route: "route".into(),
        policy: 1,
        generation: "g1".into(),
        digest: "digest".into(),
    };
    let site = Site {
        enrollment: id.into(),
        environment: "local".into(),
        class: EnvironmentClass::HostProcess,
        driver: Driver::Systemd,
    };
    let total = Resources {
        cpu_millis: 1000,
        memory_mib: 2048,
        slots: 2,
    };
    let capacity = Capacity {
        total,
        carve_out: Resources::default(),
        ceiling: total,
        reserved: Resources::default(),
        headroom: total,
    };
    CandidateSite {
        facts: HostFacts {
            site,
            taints: vec![],
            ceiling: Some(Network::default()),
            expected: expected.clone(),
            last_sequence: 0,
        },
        status: HostStatus {
            observed: expected,
            sequence: 1,
            timestamp: 0,
            connected: true,
            authenticated: Pass,
            healthy: Pass,
            local_floor: Pass,
            capacity: Some(capacity),
            guarantees: if id == "Ovh" {
                BTreeSet::from([
                    NetworkGuarantee::NoInet6Sockets,
                    NetworkGuarantee::StaticIpv4,
                ])
            } else {
                BTreeSet::from([NetworkGuarantee::NoPublicIpv6])
            },
            evidence: BTreeSet::from([
                Proof::Unit,
                Proof::Network,
                Proof::ReadOnly,
                Proof::CredentialFree,
                Proof::SingleUserFirewall,
            ]),
        },
    }
}
fn pair(provider: Provider, kind: HostKind) -> Candidate {
    let proof = |b| {
        let (v, e) = fixture(provider, kind, b);
        verified(&v, &e).unwrap()
    };
    Candidate {
        runtime: host(&format!("{kind:?}")),
        execution: host("Hawk"),
        controller: proof(Boundary::Controller),
        machine: proof(Boundary::Machine),
        guard_a: Pass,
        guard_b: Pass,
        floors: floors(),
        compatibility: Pass,
    }
}
fn call() -> CallPolicy {
    CallPolicy {
        classes: BTreeSet::from([Initiation::Interactive]),
        targets: names(&["review"]),
        tiers: names(&["routine"]),
        risks: names(&["routine"]),
        efforts: names(&["medium"]),
        lineages: names(&["family"]),
        offerings: names(&["offer"]),
        max_depth: 2,
        design_rounds: 1,
        implementation_rounds: 2,
        defer_above_used_percent: None,
        remaining_floor_percent: None,
        max_age_seconds: None,
    }
}
fn record<T>(value: T) -> Revision<T> {
    Revision {
        version: 1,
        revision: 1,
        owner: "alice".into(),
        value,
    }
}
fn setup() -> (AdmissionEvaluator, InvocationIntent, Candidate) {
    let c = pair(Provider::ClaudeCode, HostKind::Ovh);
    let i = InvocationIntent {
        expected_p7_scope: None,
        required_tools: Names::new(),
        call_purpose: Some(CallPurpose::Standard),
        workload: Roles::default(),
        scope: c.controller.scope().clone(),
        kind: InvocationKind::ImplementationReview,
        root_turn: "turn".into(),
        parent: Some("root".into()),
        agent: "agent".into(),
        route: "route".into(),
        task: "task".into(),
        tier: "routine".into(),
        risk: "routine".into(),
        effort: "medium".into(),
        target: "review".into(),
        lineage: "family".into(),
        offering: "offer".into(),
        workspace: "project".into(),
        depth: 1,
        task_rounds: 0,
        root_rounds: 0,
        placement: PlacementScope {
            runtime: Default::default(),
            execution: Default::default(),
            descendants: Default::default(),
        },
        inherited: Roles::default(),
        restrictions: Restrictions {
            provider: Network::default(),
            account: Network::default(),
            workspace: Default::default(),
            inherited: Default::default(),
            environment: None,
        },
        required_mounts: Default::default(),
        data: Names::new(),
        distinct: true,
    };
    let evaluator = AdmissionEvaluator {
        now: 89,
        stage: Stage::Placement,
        call: record(call()),
        budgets: vec![],
        authority: Pass,
        ancestry: Pass,
        profiles: Pass,
        approval: Pass,
        prior_non_dispatch: Pass,
        binding: None,
        recovery: None,
        reservation: Pass,
    };
    (evaluator, i, c)
}
fn entry() -> EnvironmentEntry {
    EnvironmentEntry {
        classes: BTreeSet::from([EnvironmentClass::HostProcess]),
        drivers: BTreeSet::from([Driver::Systemd]),
        isolated: false,
        mounts: Names::new(),
        network: Network {
            allow: Some(names(&["git", "packages"])),
            ..Default::default()
        },
        mediated_egress: false,
    }
}
#[test]
fn split_keeps_execution_allowlists_off_runtime_browser_and_custody() {
    for (workspace, profile) in [(true, false), (false, true), (true, true)] {
        let (a, mut i, c) = setup();
        if workspace {
            i.restrictions.workspace.execution = entry().network;
        }
        if profile {
            i.restrictions.environment = Some(Roles {
                runtime: None,
                execution: Some(entry()),
            });
        }
        i.inherited.execution.required = Some(names(&["Hawk"]));
        for role in [Role::Runtime, Role::Custody, Role::Browser] {
            assert!(
                i.restrictions
                    .effective(role, &c.runtime, c.controller.floor())
                    .unwrap()
                    .permits(&i.scope.destination)
            );
        }
        let d = a.evaluate(&i, std::slice::from_ref(&c));
        assert_eq!(d.explain.topology, Some(Topology::Split));
        let plan = d.plan.unwrap();
        assert!(!plan.network.execution.permits(&i.scope.destination));
        assert!(plan.network.execution.permits("git"));
        assert!(plan.network.execution.require.is_empty());
        let json = serde_json::to_string(&d.explain).unwrap();
        assert!(!json.contains("nonce") && !json.contains("alice") && !json.contains("digest"));
        i.inherited.runtime.required = Some(names(&["Hawk"]));
        assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Affinity);
        i.inherited.runtime.required = None;
        i.restrictions
            .workspace
            .denied_supply
            .insert(Provider::ClaudeCode);
        assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Workspace);
    }
}
#[test]
fn dual_guards_freshness_and_independent_denial() {
    let (mut a, i, c) = setup();
    assert!(a.pair(&i, &c).is_ok());
    a.now = 90;
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Stale);
    a.now = 0;
    for edit in [
        |c: &mut Candidate| c.guard_a = Condition::Failed,
        |c: &mut Candidate| c.guard_b = Condition::Unknown,
        |c: &mut Candidate| c.runtime.status.local_floor = Condition::Failed,
        |c: &mut Candidate| c.runtime.status.sequence = 0,
        |c: &mut Candidate| c.runtime.status.observed.challenge.clear(),
        |c: &mut Candidate| c.runtime.status.observed.boot.clear(),
        |c: &mut Candidate| c.runtime.status.observed.route.clear(),
        |c: &mut Candidate| c.runtime.status.observed.policy += 1,
        |c: &mut Candidate| c.runtime.status.observed.digest.clear(),
        |c: &mut Candidate| c.runtime.status.connected = false,
        |c: &mut Candidate| c.runtime.facts.site.enrollment = "Hawk".into(),
        |c: &mut Candidate| {
            c.runtime.status.guarantees = BTreeSet::from([NetworkGuarantee::NoPublicIpv6])
        },
        |c: &mut Candidate| c.execution.status.capacity = None,
        |c: &mut Candidate| c.execution.facts.ceiling = None,
        |c: &mut Candidate| c.execution.facts.taints.push(HostTaint::RuntimeOnly),
        |c: &mut Candidate| {
            c.runtime
                .facts
                .taints
                .push(HostTaint::Reserved(WorkloadClass(1.try_into().unwrap())))
        },
        |c: &mut Candidate| c.runtime.facts.taints.push(HostTaint::Draining),
        |c: &mut Candidate| c.compatibility = Condition::Unknown,
        |c: &mut Candidate| c.floors.clear(),
    ] {
        let mut c = pair(Provider::ClaudeCode, HostKind::Ovh);
        edit(&mut c);
        assert!(a.evaluate(&i, &[c]).plan.is_none());
    }
    a.profiles = Condition::Unknown;
    assert_eq!(
        a.evaluate(&i, &[c]).explain.refusal_code,
        Some(Refusal::Context)
    );
}
#[test]
fn driver_table_defaults_to_deny_and_requires_all_fake_receipts() {
    for (driver, class) in [
        (Driver::E2b, EnvironmentClass::Isolate),
        (Driver::CfSandbox, EnvironmentClass::Isolate),
        (Driver::Firecracker, EnvironmentClass::GuestVM),
    ] {
        let (a, i, mut c) = setup();
        c.execution.facts.site.driver = driver;
        c.execution.facts.site.class = class;
        let site = &c.execution.facts.site;
        for role in [Role::Runtime, Role::Custody, Role::Browser] {
            assert!(compatibility(site, role).is_none());
        }
        let required = compatibility(site, Role::Execution).unwrap();
        c.execution.status.evidence.extend(required);
        assert!(a.pair(&i, &c).is_ok());
        for p in required.iter().chain([&Proof::CredentialFree]) {
            c.execution.status.evidence.remove(p);
            assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Driver);
            c.execution.status.evidence.insert(*p);
        }
    }
}
#[test]
fn interactive_colocation_sums_claims_and_reports_local_root() {
    let (a, mut i, _) = setup();
    let c = pair(Provider::Antigravity, HostKind::Hawk);
    i.kind = InvocationKind::Direct;
    i.parent = None;
    i.depth = 0;
    i.distinct = false;
    i.scope = c.controller.scope().clone();
    i.placement.runtime.resources.slots = 1;
    i.placement.execution.resources.slots = 1;
    let p = a.pair(&i, &c).unwrap();
    assert!(p.local_root_residual && p.network.execution.permits("git"));
    i.placement.runtime.resources.slots = 2;
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Capacity);
    i.kind = InvocationKind::Subagent;
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Floor);
}
#[test]
fn rank_only_eligible_pairs_and_pin_effects() {
    let (mut a, mut i, c) = setup();
    let mut other = pair(Provider::ClaudeCode, HostKind::Ovh);
    other.execution = host("Falcon");
    for order in [true, false] {
        let mut sites = [
            pair(Provider::ClaudeCode, HostKind::Ovh),
            pair(Provider::ClaudeCode, HostKind::Ovh),
        ];
        sites[0].execution = host("Falcon");
        if order {
            sites.reverse()
        }
        assert_eq!(
            a.evaluate(&i, &sites).explain.execution.as_deref(),
            Some("Falcon")
        );
    }
    i.placement.execution.preferred.push(Preference {
        enrollment: "Falcon".into(),
        weight: 100,
    });
    other.execution.facts.taints.push(HostTaint::Draining);
    let result = a.evaluate(&i, &[other, c]);
    assert_eq!(result.explain.execution.as_deref(), Some("Hawk"));
    a.stage = Stage::Effect;
    let c = pair(Provider::ClaudeCode, HostKind::Ovh);
    assert!(a.pair(&i, &c).is_err());
    a.binding = Some(result.plan.unwrap().binding);
    assert!(a.pair(&i, &c).is_ok());
    i.scope.epoch += 1;
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Binding);
}

#[test]
fn versioned_blueprints_are_closed_scoped_and_bounded() {
    let (_, i, _) = setup();
    let placement = record(i.placement);
    let bytes = serde_json::to_vec(&placement).unwrap();
    assert_eq!(
        placement_profile(&bytes, "alice", 1, Resources::default()).unwrap(),
        placement
    );
    for key in [
        "toleration",
        "taints",
        "floor",
        "owner_grant",
        "credentials",
        "observations",
        "reservations",
        "trust",
    ] {
        let mut doc = json!(placement);
        doc["value"]["runtime"][key] = json!("*");
        assert!(
            placement_profile(
                &serde_json::to_vec(&doc).unwrap(),
                "alice",
                1,
                Resources::default()
            )
            .is_err()
        );
    }
    let environment = record(Roles {
        runtime: None,
        execution: Some(entry()),
    });
    let mut doc = json!(environment);
    doc["value"].as_object_mut().unwrap().remove("runtime");
    let bytes = serde_json::to_vec(&doc).unwrap();
    assert_eq!(
        environment_profile(&bytes, "alice", 1).unwrap(),
        environment
    );
    doc["value"]["execution"]["network"]["secret"] = json!("x");
    assert!(environment_profile(&serde_json::to_vec(&doc).unwrap(), "alice", 1).is_err());
    let mut policy = record(call());
    let bytes = serde_json::to_vec(&policy).unwrap();
    assert_eq!(call_policy(&bytes, "alice", 1, &call()).unwrap(), policy);
    assert!(call_policy(&bytes, "bob", 1, &call()).is_err());
    assert!(call_policy(&bytes, "alice", 2, &call()).is_err());
    policy.value.design_rounds += 1;
    assert!(call_policy(&serde_json::to_vec(&policy).unwrap(), "alice", 1, &call()).is_err());
}
#[test]
fn recovery_never_downgrades_missing_p7_evidence() {
    let mut original = floors();
    original[0].policy.tools = Some(names(&["read"]));
    let scope = Scope {
        owner: "alice".into(),
        session: "s".into(),
        incarnation: 1,
        agent_no: 1,
        agent: "agent".into(),
        revision: 1,
        placement: "Ovh".into(),
    };
    let snapshot = Snapshot::admit(scope.clone(), Default::default(), original).unwrap();
    let (digest, bytes) = snapshot.encode().unwrap();
    let row = || CreationRow {
        required_policy_schema: None,
        recorded_legacy: Some(&snapshot.maximum),
        active_agent: None,
        policy_digest: None,
        policy_snapshot: None,
    };
    assert!(recover(None, &floors()).is_err());
    assert!(
        recover(
            Some(CreationRow {
                recorded_legacy: None,
                ..row()
            }),
            &floors()
        )
        .is_err()
    );
    assert_eq!(recover(Some(row()), &floors()).unwrap(), snapshot.maximum);
    let p7 = || CreationRow {
        required_policy_schema: Some(1),
        active_agent: Some(&scope),
        policy_digest: Some(&digest),
        policy_snapshot: Some(&bytes),
        ..row()
    };
    assert_eq!(recover(Some(p7()), &floors()).unwrap(), snapshot.maximum);
    for damaged in [
        CreationRow {
            required_policy_schema: Some(2),
            ..p7()
        },
        CreationRow {
            active_agent: None,
            ..p7()
        },
        CreationRow {
            policy_digest: None,
            ..p7()
        },
        CreationRow {
            policy_snapshot: None,
            ..p7()
        },
        CreationRow {
            policy_snapshot: Some("{}"),
            ..p7()
        },
        CreationRow {
            policy_digest: Some("wrong"),
            ..p7()
        },
    ] {
        assert_eq!(
            recover(Some(damaged), &floors()).unwrap_err(),
            Refusal::Recovery
        );
    }
}
fn lease() -> LeaseEpoch {
    lease_at(host("Ovh").facts.site)
}
fn lease_at(site: Site) -> LeaseEpoch {
    LeaseEpoch::start(
        site,
        1,
        LeaseInstance {
            instance: "remote".into(),
            boot: "a".into(),
            driver_release: "1".into(),
            floor_digest: "digest".into(),
            admission: "a".into(),
        },
        0,
        200,
    )
}
#[test]
fn controller_outage_does_not_revoke_existing_work_local_failure_latches() {
    let mut l = lease();
    for now in [30, 60, 90, 120] {
        assert_eq!(l.renew(now, "a", 1, Pass, 300), Lifetime::Continue)
    }
    assert_eq!(l.deadline, 200);
    assert_eq!(
        l.renew(121, "a", 1, Condition::Failed, 300),
        Lifetime::Fence
    );
    assert_eq!(l.renew(122, "a", 1, Pass, 300), Lifetime::Fence);
    assert_eq!(lease().renew(90, "a", 1, Pass, 200), Lifetime::Fence);
    assert_eq!(lease().renew(1, "a", 2, Pass, 200), Lifetime::Fence);
    assert_eq!(lease().renew(1, "b", 1, Pass, 200), Lifetime::Fence);

    // Late ticks beyond 30s scheduled cadence (31s, 45s) renew cleanly while < deadline;
    // reaching deadline (90s or authority_expiry) or backward clock fences immediately.
    let mut jitter = lease();
    assert_eq!(jitter.renew(31, "a", 1, Pass, 200), Lifetime::Continue);
    assert_eq!(jitter.deadline, 121);
    assert_eq!(jitter.renew(76, "a", 1, Pass, 200), Lifetime::Continue);
    assert_eq!(jitter.deadline, 166);
    assert_eq!(jitter.renew(165, "a", 1, Pass, 200), Lifetime::Continue);
    assert_eq!(jitter.deadline, 200);
    assert_eq!(jitter.renew(200, "a", 1, Pass, 200), Lifetime::Fence);
    assert_eq!(lease().renew(89, "a", 1, Pass, 200), Lifetime::Continue);
    let mut back = lease();
    assert_eq!(back.renew(40, "a", 1, Pass, 200), Lifetime::Continue);
    assert_eq!(back.renew(39, "a", 1, Pass, 200), Lifetime::Fence);
}
#[test]
fn reboot_termination_requires_exact_site_and_preserves_frozen_maximum() {
    let (a, i, c) = setup();
    let mut binding = a.pair(&i, &c).unwrap().binding;
    let site = &binding.sites.runtime;
    assert_eq!(lease().lost(None, None), Lifetime::Fence);
    assert_eq!(lease().lost(Some(("Hawk", "b")), None), Lifetime::Fence);
    assert_eq!(lease().lost(Some(("Ovh", "b")), None), Lifetime::Terminated);
    let remote = Site {
        driver: Driver::E2b,
        class: EnvironmentClass::Isolate,
        ..site.clone()
    };
    assert_eq!(
        lease_at(remote.clone()).lost(Some(("Ovh", "b")), None),
        Lifetime::Fence
    );
    assert_eq!(
        lease_at(remote.clone()).lost(None, Some((&remote, "remote", 1))),
        Lifetime::Terminated
    );
    let mut relaxed = binding.clone();
    binding.maximum.tools = Some(names(&["read", "list"]));
    let current = EffectivePolicy {
        tools: Some(names(&["list", "write"])),
        ..Default::default()
    };
    assert_eq!(
        binding
            .relaunch(&relaxed, &current, &names(&["list"]))
            .unwrap()
            .tools,
        Some(names(&["list"]))
    );
    assert!(
        binding
            .relaunch(&relaxed, &current, &names(&["write"]))
            .is_err()
    );
    relaxed.workspace = "elsewhere".into();
    assert!(binding.relaunch(&relaxed, &current, &Names::new()).is_err());
}
#[test]
fn observed_windows_never_create_spend_holds_and_never_override_a_hard_limit() {
    let mut p = call();
    let slot = Budget {
        pool: "pool".into(),
        window: "active".into(),
        dimension: BudgetDimension::HardReservable {
            kind: HardKind::Concurrency,
            limit: 1,
            settled: 0,
            held: 0,
            bound: Some(1),
        },
    };
    let sample = Sample {
        at: 1,
        stale: false,
        used_percent: 79,
        window: "hour".into(),
        pool: "pool".into(),
    };
    let window = |sample| Budget {
        pool: "pool".into(),
        window: "hour".into(),
        dimension: BudgetDimension::ObservedWindow {
            sample,
            blocked_until: 0,
        },
    };
    assert_eq!(
        preview(&p, &[slot.clone(), window(None)], 1000)
            .unwrap()
            .len(),
        1
    );
    p.defer_above_used_percent = Some(80);
    for s in [
        None,
        Some(Sample {
            used_percent: 80,
            ..sample.clone()
        }),
        Some(Sample {
            stale: true,
            ..sample.clone()
        }),
        Some(Sample {
            pool: "other".into(),
            ..sample.clone()
        }),
    ] {
        assert_eq!(
            preview(&p, &[slot.clone(), window(s)], 901).unwrap_err(),
            Refusal::Quota
        )
    }
    let valid = window(Some(sample));
    assert_eq!(
        preview(&p, &[slot.clone(), valid.clone()], 902).unwrap_err(),
        Refusal::Quota
    );
    assert_eq!(
        preview(&p, &[slot.clone(), slot.clone(), valid.clone()], 901)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        preview(&p, std::slice::from_ref(&valid), 901).unwrap_err(),
        Refusal::Budget
    );
    for (held, bound, code) in [
        (0, None, Refusal::UnknownBound),
        (1, Some(1), Refusal::Budget),
        (u64::MAX, Some(1), Refusal::Budget),
    ] {
        let usd = Budget {
            pool: "owner".into(),
            window: "day".into(),
            dimension: BudgetDimension::HardReservable {
                kind: HardKind::UsdMicros,
                limit: 1,
                settled: 0,
                held,
                bound,
            },
        };
        assert_eq!(
            preview(&p, &[slot.clone(), valid.clone(), usd], 901).unwrap_err(),
            code
        )
    }
    assert_eq!(usd_micros(1, 1).unwrap(), 1);
    assert!(usd_micros(u64::MAX, u64::MAX).is_err());
}
#[test]
fn context_and_current_approvals_cannot_be_replaced_by_fallback() {
    let (mut a, mut i, c) = setup();
    i.kind = InvocationKind::DesignReview;
    i.root_rounds = 1;
    assert_eq!(a.context(&i), Err(Refusal::ReviewLimit));
    i.kind = InvocationKind::ImplementationReview;
    assert_eq!(a.context(&i), Ok(()));
    i.kind = InvocationKind::Fallback;
    a.prior_non_dispatch = Condition::Unknown;
    assert_eq!(a.context(&i), Err(Refusal::Approval));
    a.prior_non_dispatch = Pass;
    i.lineage.clear();
    assert_eq!(a.context(&i), Err(Refusal::Lineage));
    i.lineage = "family".into();
    a.ancestry = Condition::Unknown;
    assert_eq!(a.evaluate(&i, &[c]).explain.decision, Decision::Deny);
}

#[test]
fn descendants_only_inherit_matching_predicates_and_frozen_network_cannot_expand() {
    let (mut a, mut i, c) = setup();
    i.placement.runtime.required = Some(names(&["Ovh"]));
    i.placement.descendants.execution.required = Some(names(&["Hawk", "Falcon"]));
    i.inherited.execution.required = Some(names(&["Hawk"]));
    let child = i.placement.for_child(&i.inherited);
    assert_eq!(child.runtime.required, None);
    assert_eq!(child.execution.required, Some(names(&["Hawk"])));
    i.restrictions.workspace.execution.allow = Some(names(&["git"]));
    a.binding = Some(a.pair(&i, &c).unwrap().binding);
    i.restrictions.workspace.execution.allow = None;
    a.stage = Stage::Effect;
    let plan = a.pair(&i, &c).unwrap();
    assert!(!plan.network.execution.permits("new"));
    i.restrictions.workspace.execution.deny.insert("git".into());
    assert!(!a.pair(&i, &c).unwrap().network.execution.permits("git"));
}

#[test]
fn scheduled_quota_blocks_defer_and_current_hard_caps_still_require_bounds() {
    let (mut a, mut i, _) = setup();
    let mut c = pair(Provider::ClaudeCode, HostKind::Ovh);
    i.kind = InvocationKind::Automation;
    i.scope.initiation = Initiation::Automation;
    a.call.value.classes.insert(Initiation::Automation);
    let signed = |b| {
        let (v, mut e) = fixture(Provider::ClaudeCode, HostKind::Ovh, b);
        e.scope.initiation = Initiation::Automation;
        e.approved_revision = Some(1);
        verified(&v, &e).unwrap()
    };
    c.controller = signed(Boundary::Controller);
    c.machine = signed(Boundary::Machine);
    a.call.value.defer_above_used_percent = Some(50);
    assert_eq!(
        a.evaluate(&i, std::slice::from_ref(&c)).explain.decision,
        Decision::Defer
    );
    a.call.value.defer_above_used_percent = None;
    c.floors[0].policy.spend_micros = Some(1);
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::UnknownBound);
    a.stage = Stage::Definition;
    assert!(a.pair(&i, &c).unwrap().demand.is_empty());
}
