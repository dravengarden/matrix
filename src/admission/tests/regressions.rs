use super::*;

#[test]
fn calls_require_the_exact_p7_purpose_action_and_tools_even_after_relaxation() {
    let (mut a, mut i, mut c) = setup();
    i.required_tools = names(&["read"]);
    let p = EffectivePolicy {
        targets: Some(names(&["review"])),
        tools: Some(names(&["calls.start", "read"])),
        actions: Some(names(&["calls"])),
        call_eligibility: Some(names(&[
            "configured:review",
            "context:review",
            "standard:other",
        ])),
        ..Default::default()
    };
    c.floors[0].policy = p.clone();
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Policy);
    i.call_purpose = None;
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Context);
    i.call_purpose = Some(CallPurpose::Context);
    let pinned = a.pair(&i, &c).unwrap().binding;
    for denied in [
        "calls",
        "calls.start",
        "read",
        "context:review",
        "context",
        "review",
    ] {
        c.floors[0].policy.denials = names(&[denied]);
        assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Policy);
    }
    c.floors[0].policy = p.clone();
    c.floors[0].policy.actions = Some(Names::new());
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Policy);
    c.floors[0].policy = p;
    c.floors[0].policy.tools = Some(names(&["read"]));
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Policy);
    c.floors[0].policy = EffectivePolicy::default();
    i.call_purpose = Some(CallPurpose::Image { own_family: true });
    c.floors[0].policy.denials = names(&["self_images"]);
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Policy);
    c.floors[0].policy.denials.clear();
    assert!(a.pair(&i, &c).is_ok());
    a.binding = Some(pinned);
    a.stage = Stage::Effect;
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Policy);
    i.call_purpose = Some(CallPurpose::Context);
    assert!(a.pair(&i, &c).is_ok());
    i.required_tools.insert("write".into());
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Policy);
}

fn hard(kind: HardKind, settled: u64, held: u64, bound: Option<u64>) -> Budget {
    Budget {
        pool: "pool".into(),
        window: "hour".into(),
        dimension: BudgetDimension::HardReservable {
            kind,
            settled,
            held,
            bound,
            limit: 100,
        },
    }
}

#[test]
fn frozen_limits_cover_existing_usage_and_the_full_new_bound() {
    for kind in [HardKind::UsdMicros, HardKind::Concurrency] {
        let (mut a, i, c) = setup();
        let mut pin = a.pair(&i, &c).unwrap().binding;
        if kind == HardKind::Concurrency {
            pin.maximum.concurrency = Some(5)
        } else {
            pin.maximum.spend_micros = Some(5)
        }
        a.binding = Some(pin);
        a.stage = Stage::Effect;
        a.budgets = vec![hard(kind.clone(), 2, 2, Some(1))];
        assert_eq!(a.pair(&i, &c).unwrap().demand[0].checked_total, 5);
        for (settled, held) in [(5, 0), (0, 5), (2, 3)] {
            a.budgets = vec![hard(kind.clone(), settled, held, Some(1))];
            assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Budget);
        }
    }
}

#[test]
fn hard_errors_always_precede_quota_deferral_in_every_order() {
    let mut policy = call();
    policy.remaining_floor_percent = Some(10);
    let observed = Budget {
        pool: "pool".into(),
        window: "hour".into(),
        dimension: BudgetDimension::ObservedWindow {
            sample: None,
            blocked_until: 100,
        },
    };
    let slot = hard(HardKind::Concurrency, 0, 0, Some(1));
    let conflict = Budget {
        dimension: BudgetDimension::ObservedWindow {
            sample: None,
            blocked_until: 99,
        },
        ..observed.clone()
    };
    for (third, expected) in [
        (hard(HardKind::UsdMicros, 50, 50, Some(1)), Refusal::Budget),
        (hard(HardKind::UsdMicros, 0, 0, None), Refusal::UnknownBound),
        (hard(HardKind::Concurrency, 0, 0, None), Refusal::Budget),
        (conflict, Refusal::Budget),
        (slot.clone(), Refusal::Quota),
    ] {
        let mut budgets = [slot.clone(), observed.clone(), third];
        for _ in 0..2 {
            for _ in 0..3 {
                assert_eq!(preview(&policy, &budgets, 0).unwrap_err(), expected);
                budgets.rotate_left(1);
            }
            budgets.reverse();
        }
    }
    let maximum = EffectivePolicy {
        concurrency: Some(1),
        ..Default::default()
    };
    assert_eq!(
        preview_with_limits(
            &policy,
            &[observed, hard(HardKind::Concurrency, 0, 1, Some(1))],
            0,
            &maximum
        ),
        Err(Refusal::Budget)
    );
}

#[test]
fn recovery_cannot_rank_fresh_sites_or_drop_the_verified_cohort() {
    let (mut a, mut i, c) = setup();
    let pin = a.pair(&i, &c).unwrap().binding;
    i.kind = InvocationKind::Recovery;
    let legacy = EffectivePolicy {
        tools: Some(names(&["read", "calls.start"])),
        ..Default::default()
    };
    let row = || CreationRow {
        required_policy_schema: None,
        recorded_legacy: Some(&legacy),
        active_agent: None,
        policy_digest: None,
        policy_snapshot: None,
    };
    assert!(
        RecoveryContext::verify(
            &pin,
            &i,
            CreationRow {
                required_policy_schema: Some(1),
                ..row()
            },
            &floors()
        )
        .is_err()
    );
    for stage in [Stage::Definition, Stage::Placement, Stage::Effect] {
        a.stage = stage;
        a.binding = None;
        a.recovery = None;
        assert_eq!(
            a.evaluate(&i, &[]).explain.refusal_code,
            Some(Refusal::Recovery)
        );
        a.binding = Some(pin.clone());
        assert_eq!(
            a.evaluate(&i, std::slice::from_ref(&c))
                .explain
                .refusal_code,
            Some(Refusal::Recovery)
        );
        a.recovery = Some(RecoveryContext::verify(&pin, &i, row(), &floors()).unwrap());
        if stage == Stage::Definition {
            assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Recovery);
            continue;
        }
        i.required_tools = names(&["read"]);
        assert_eq!(a.pair(&i, &c).unwrap().binding.maximum.tools, legacy.tools);
        i.required_tools = names(&["write"]);
        assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Policy);
        i.required_tools.clear();
        a.binding.as_mut().unwrap().workspace = "changed".into();
        assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Recovery);
    }
}

#[test]
fn p7_recovery_rejects_a_mismatched_snapshot_scope_and_agent() {
    let (mut a, mut i, c) = setup();
    let pin = a.pair(&i, &c).unwrap().binding;
    let scope = Scope {
        owner: "alice".into(),
        session: "s".into(),
        incarnation: 1,
        agent_no: 1,
        agent: "agent".into(),
        revision: 1,
        placement: "Ovh".into(),
    };
    let mut original = floors();
    original[0].policy.denials = names(&["write"]);
    let snapshot = Snapshot::admit(scope.clone(), Default::default(), original).unwrap();
    let (digest, bytes) = snapshot.encode().unwrap();
    let row = || CreationRow {
        required_policy_schema: Some(1),
        recorded_legacy: None,
        active_agent: Some(&scope),
        policy_digest: Some(&digest),
        policy_snapshot: Some(&bytes),
    };
    i.kind = InvocationKind::Recovery;
    i.expected_p7_scope = Some(scope.clone());
    let mut different = pin.clone();
    different.account.owner = "someone".into();
    assert!(RecoveryContext::verify(&different, &i, row(), &floors()).is_err());
    a.recovery = Some(RecoveryContext::verify(&pin, &i, row(), &floors()).unwrap());
    a.binding = Some(pin);
    assert!(a.pair(&i, &c).is_ok());
    i.required_tools = names(&["write"]);
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Policy);
    i.agent = "other".into();
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Recovery);
}

#[test]
fn effects_and_relaunch_keep_frozen_profile_even_if_removed() {
    for runtime in [true, false] {
        let (mut a, mut i, mut c) = setup();
        let entry = EnvironmentEntry {
            isolated: true,
            mediated_egress: true,
            mounts: names(&["src"]),
            network: Network::default(),
            ..entry()
        };
        let mut profile = EnvironmentProfile::default();
        let selected = if runtime {
            &mut profile.runtime
        } else {
            &mut profile.execution
        };
        *selected = Some(entry.clone());
        let host = if runtime {
            &mut c.runtime
        } else {
            &mut c.execution
        };
        host.status
            .evidence
            .extend([Proof::Isolation, Proof::MediatedEgress]);
        i.restrictions.environment = Some(profile.clone());
        let pinned = a.pair(&i, &c).unwrap().binding;
        let mut wider = pinned.clone();
        wider.environment = EnvironmentProfile::default();
        assert_eq!(
            pinned.relaunch(&wider, &wider.maximum, &Names::new()),
            Err(Refusal::Environment)
        );
        a.binding = Some(pinned);
        i.restrictions.environment = None;
        for stage in [Stage::Placement, Stage::Effect] {
            a.stage = stage;
            assert_eq!(a.pair(&i, &c).unwrap().binding.environment, profile);
            for missing in [Proof::Isolation, Proof::MediatedEgress] {
                let host = if runtime {
                    &mut c.runtime
                } else {
                    &mut c.execution
                };
                host.status.evidence.remove(&missing);
                assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Environment);
                let host = if runtime {
                    &mut c.runtime
                } else {
                    &mut c.execution
                };
                host.status.evidence.insert(missing);
            }
            if runtime {
                i.required_mounts.runtime = names(&["private"])
            } else {
                i.required_mounts.execution = names(&["private"])
            }
            assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Environment);
            i.required_mounts = Roles::default();
        }
        let mut relaxed = entry.clone();
        relaxed.classes.insert(EnvironmentClass::GuestVM);
        relaxed.drivers.insert(Driver::Firecracker);
        relaxed.isolated = false;
        relaxed.mediated_egress = false;
        relaxed.mounts = names(&["private"]);
        i.restrictions.environment = Some(if runtime {
            Roles {
                runtime: Some(relaxed),
                execution: None,
            }
        } else {
            Roles {
                execution: Some(relaxed),
                runtime: None,
            }
        });
        let plan = a.pair(&i, &c).unwrap();
        let role = if runtime {
            Role::Runtime
        } else {
            Role::Execution
        };
        let restricted = plan.binding.environment.get(role).as_ref().unwrap();
        assert!(restricted.mounts.is_empty() && restricted.isolated && restricted.mediated_egress);
        assert_eq!(restricted.classes, entry.classes);
        assert_eq!(restricted.drivers, entry.drivers);
    }
}

#[test]
fn remote_termination_receipts_require_the_original_site_instance_and_epoch() {
    let local = host("Ovh").facts.site;
    let remote = Site {
        class: EnvironmentClass::Isolate,
        driver: Driver::CfSandbox,
        ..local.clone()
    };
    let lease = lease_at(remote.clone());
    assert_eq!(lease.site(), &remote);
    assert_eq!(lease.lost(Some(("Ovh", "new")), None), Lifetime::Fence);
    for receipt in [
        (&local, "remote", 1),
        (&remote, "wrong", 1),
        (&remote, "remote", 2),
    ] {
        assert_eq!(lease.lost(None, Some(receipt)), Lifetime::Fence);
    }
    assert_eq!(
        lease.lost(None, Some((&remote, "remote", 1))),
        Lifetime::Terminated
    );
}

#[test]
fn fresh_status_cannot_resurrect_proofs_issued_for_an_old_route_or_policy() {
    for route in [true, false] {
        let (a, i, mut c) = setup();
        if route {
            c.runtime.facts.expected.route = "changed".into()
        } else {
            c.runtime.facts.expected.policy += 1
        }
        c.runtime.status.observed = c.runtime.facts.expected.clone();
        c.runtime.status.sequence += 1;
        c.runtime.status.timestamp = a.now;
        assert_eq!(c.runtime.ready(a.now), Ok(()));
        assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Binding);
    }
}

#[test]
fn reserved_taints_match_the_trusted_class_of_each_role_independently() {
    let (a, mut i, mut c) = setup();
    let service = WorkloadClass(1.try_into().unwrap());
    let workspace = WorkloadClass(2.try_into().unwrap());
    c.runtime.facts.taints.push(HostTaint::Reserved(service));
    c.execution
        .facts
        .taints
        .push(HostTaint::Reserved(workspace));
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Taint);
    i.workload.runtime = Some(service);
    i.workload.execution = Some(service);
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Taint);
    i.workload.execution = Some(workspace);
    assert!(a.pair(&i, &c).is_ok());
    i.workload.runtime = Some(workspace);
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Taint);
    for role in [Role::Custody, Role::Browser] {
        let check = |class| {
            c.runtime.check(
                role,
                Some(class),
                &i.placement.runtime,
                &i.inherited.runtime,
                None,
                Resources::default(),
            )
        };
        assert!(check(service).is_ok());
        assert_eq!(check(workspace), Err(Refusal::Taint));
    }
}

#[test]
fn p7_recovery_checks_full_request_scope_at_verification_and_reuse() {
    let (mut a, mut i, c) = setup();
    let pin = a.pair(&i, &c).unwrap().binding;
    let expected = Scope {
        owner: "alice".into(),
        session: "requested".into(),
        incarnation: 1,
        agent_no: 1,
        agent: "agent".into(),
        revision: 1,
        placement: "Ovh".into(),
    };
    i.kind = InvocationKind::Recovery;
    a.binding = Some(pin.clone());
    for change in [
        |s: &mut Scope| s.session = "other".into(),
        |s: &mut Scope| s.incarnation += 1,
        |s: &mut Scope| s.agent_no += 1,
        |s: &mut Scope| s.revision += 1,
    ] {
        let mut other = expected.clone();
        change(&mut other);
        // The foreign snapshot and digest are internally consistent.
        let snapshot = Snapshot::admit(other.clone(), Default::default(), floors()).unwrap();
        let (digest, bytes) = snapshot.encode().unwrap();
        let row = || CreationRow {
            required_policy_schema: Some(1),
            recorded_legacy: None,
            active_agent: Some(&other),
            policy_digest: Some(&digest),
            policy_snapshot: Some(&bytes),
        };
        for scope in [None, Some(expected.clone())] {
            i.expected_p7_scope = scope;
            assert_eq!(
                RecoveryContext::verify(&pin, &i, row(), &floors()).unwrap_err(),
                Refusal::Recovery
            );
        }
        i.expected_p7_scope = Some(other.clone());
        a.recovery = Some(RecoveryContext::verify(&pin, &i, row(), &floors()).unwrap());
        for stage in [Stage::Placement, Stage::Effect] {
            a.stage = stage;
            i.expected_p7_scope = Some(other.clone());
            assert!(a.pair(&i, &c).is_ok());
            for scope in [None, Some(expected.clone())] {
                i.expected_p7_scope = scope;
                assert_eq!(
                    a.evaluate(&i, std::slice::from_ref(&c))
                        .explain
                        .refusal_code,
                    Some(Refusal::Recovery)
                );
                assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Recovery);
            }
        }
    }
}

#[test]
fn tools_need_an_explicit_identity_allowed_by_both_current_and_pinned_policy() {
    let (mut a, mut i, mut c) = setup();
    i.kind = InvocationKind::Tool;
    i.call_purpose = None;
    for allowed in [None, Some(Names::new()), Some(names(&["read"]))] {
        c.floors[0].policy.tools = allowed;
        for required in [Names::new(), names(&[""]), names(&[" "])] {
            i.required_tools = required;
            assert_eq!(
                a.evaluate(&i, std::slice::from_ref(&c))
                    .explain
                    .refusal_code,
                Some(Refusal::Policy)
            );
        }
    }
    i.required_tools = names(&["read"]);
    a.binding = Some(a.pair(&i, &c).unwrap().binding);
    a.stage = Stage::Effect;
    c.floors[0].policy.tools = Some(names(&["read", "write"]));
    assert!(a.pair(&i, &c).is_ok());
    i.required_tools.clear();
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Policy);
    i.required_tools = names(&["write"]);
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Policy);
    i.required_tools = names(&["read"]);
    c.floors[0].policy.tools = Some(Names::new());
    assert_eq!(a.pair(&i, &c).unwrap_err(), Refusal::Policy);
}
