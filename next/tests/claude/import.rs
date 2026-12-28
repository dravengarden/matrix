// Appended to the authority's rules tests in a disposable build.
#[test]
fn guest_missing_fields() {
    check_import(false);
}

#[test]
fn guest_default_empty_mutant() {
    check_import(true);
}

fn check_import(broken: bool) {
    let mut complete = carried();
    complete.sessions = Some(BTreeMap::from([(
        "s".into(),
        CarriedSession {
            points_used: Some(0),
            unasked: Some(0),
            failed: Some(0),
        },
    )]));
    let all = serde_json::to_value(&complete).unwrap();
    let import = |data| {
        let world = World::empty(policy());
        for step in steps(serde_json::from_value(data).unwrap()) {
            world.hand(1, step).unwrap();
        }
        world.state()
    };
    let full = import(all.clone());
    assert!(full.holds.is_empty() && !full.used.spent && !full.strangers);
    assert!(!full.logins.is_empty() && full.admitted == Some(true));
    let limits = policy();
    for field in all.as_object().unwrap().keys() {
        let mut input = all.clone();
        input.as_object_mut().unwrap().remove(field).unwrap();
        if broken && field == "holds" {
            input["holds"] = serde_json::json!([]);
        }
        let result = import(input);
        let held = |name| result.holds.iter().any(|h| h.reason == name);
        let closed = match field.as_str() {
            "holds" => held("holds_not_told"),
            "usage_limits" => held("usage_limits_not_told"),
            "verification_open" => held("verification_open"),
            "stops_open" => held("stop_orders_open"),
            "admitted" => result.admitted.is_none(),
            "logins" => result.logins.is_empty(),
            "starts_last_hour" => result.starts.len() == limits.limits.starts_per_hour as usize,
            "points_used" => result.used.spent,
            "asides_last_hour" => result.asides.len() == limits.aside.per_hour as usize,
            "aside_unclear" => result.aside_unclear,
            "sessions" => result.strangers,
            _ => panic!("unexamined field {field}"),
        };
        assert!(closed, "missing {field}");
    }
    for field in all["sessions"]["s"].as_object().unwrap().keys() {
        let mut input = all.clone();
        input["sessions"]["s"]
            .as_object_mut()
            .unwrap()
            .remove(field)
            .unwrap();
        let result = import(input);
        let s = &result.sessions["s"];
        let closed = match field.as_str() {
            "points_used" => s.used.spent,
            "unasked" => s.unasked == limits.alone.unasked_in_row,
            "failed" => s.failed > limits.alone.restarts,
            _ => panic!("unexamined session field {field}"),
        };
        assert!(closed, "missing session {field}");
    }
}

// Exercise the cutover limits independently of package admission.
#[test]
fn guest_automatic_budget() {
    budget(false);
}

#[test]
fn guest_other_budget_mutant() {
    budget(true);
}

fn budget(broken: bool) {
    let mut limits = policy();
    let other: serde_json::Value =
        serde_json::from_str(include_str!("../../../host/accounts/codex.json")).unwrap();
    if broken {
        limits.alone = serde_json::from_value(other["alone"].clone()).unwrap();
    } else {
        limits.alone.session.full = 0;
        limits.alone.account.full = 0;
        limits.alone.restarts = 0;
    }
    let mut world = World::with(limits);
    world.worker("a", 1);
    for number in [2, 3] {
        world.time.pass(2 * MINUTE);
        for who in [By::Program, By::Unasked] {
            assert!(
                world.ask(&by(who, turn("a", number, 1))).is_err(),
                "automatic turn allowed"
            );
        }
        if number == 2 {
            restart(&mut world);
            world.time.set(|now| now.up_ms -= 5 * SECOND);
        }
    }
    whole(&world, &turn("a", 4, 1));
    world.time.pass(MINUTE);
    let first = start("b", 5);
    world.send(&first).unwrap();
    world.tell(&first, Reported::Failed);
    world.time.pass(MINUTE);
    assert!(world.ask(&by(By::Program, start("b", 6))).is_err());
    world.ask(&start("b", 6)).unwrap();
}

#[test]
fn guest_scoped_hold() {
    scoped(false);
}

#[test]
fn guest_wrong_key_mutant() {
    scoped(true);
}

fn scoped(broken: bool) {
    let other = "second";
    for (target, unaffected) in [(ACCOUNT, other), (other, ACCOUNT)] {
        let world = World::with(policy());
        world.accounts.open(other, policy(), &[], None).unwrap();
        for step in steps(carried()) {
            world.accounts.handover(other, 1, step).unwrap();
        }
        world.time.pass(11 * MINUTE);
        let attempt = start("s", 1);
        for key in [target, unaffected] {
            assert!(world.accounts.admit(key, &attempt).is_ok());
        }
        let attempt = start("s", 2);
        let key = if broken { ACCOUNT } else { target };
        world.accounts.signal(key, signal("verify")).unwrap();
        assert!(blocked(&world, target, &attempt), "hold missed target");
        assert!(world.accounts.admit(unaffected, &attempt).is_ok());
        let mut restored = world;
        restored.crash();
        restored.accounts.open(other, policy(), &[], None).unwrap();
        restored.accounts.admission(other, Some(true)).unwrap();
        restored.time.pass(11 * MINUTE);
        // A dropped lease can be unknown after restart. Check account scope
        // on a fresh session without retrying that possible start.
        let attempt = start("fresh", 3);
        assert!(blocked(&restored, target, &attempt));
        drop(restored.accounts.admit(unaffected, &attempt).unwrap());
    }
}

fn blocked(world: &World, key: &str, attempt: &Attempt) -> bool {
    world
        .accounts
        .admit(key, attempt)
        .is_err_and(|r| r.why == held("verification"))
}
