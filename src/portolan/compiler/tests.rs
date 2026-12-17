use super::*;
const ABOUT: &str = "preferences/about/preference.json";
fn about() -> Files {
    BTreeMap::from([(
        ABOUT.into(),
        br#"{"version":1,"kind":"preferences","id":"about","fields":{"usage_order":["a"]}}"#
            .to_vec(),
    )])
}
fn skill(text: &str) -> Files {
    BTreeMap::from([
        (
            "skills/test/skill.json".into(),
            br#"{"version":1,"kind":"skills","id":"test","fields":{"description":"Test"}}"#
                .to_vec(),
        ),
        ("skills/test/SKILL.md".into(), text.as_bytes().to_vec()),
    ])
}
#[test]
fn refuses_each_gate_without_echo() {
    let mut c = Context {
        owner: "o".into(),
        ..Default::default()
    };
    for (bytes, gate) in [
        (vec![0; files::MAX + 1], 2),
        (vec![0xff], 3),
        (b"x\r\n".to_vec(), 3),
        ("e\u{301}".as_bytes().to_vec(), 3),
        (br#"{"a":1,"\u0061":1}"#.to_vec(), 4),
        (b"[]true".to_vec(), 4),
        (b"1e9999".to_vec(), 4),
        (
            br#"{"version":1,"kind":"preferences","id":"about","fields":{"path":true}}"#.to_vec(),
            5,
        ),
    ] {
        assert_eq!(
            validate(&Files::from([(ABOUT.into(), bytes)])).unwrap_err(),
            Error(gate)
        );
    }
    let mut files = skill("body");
    files.remove("skills/test/skill.json");
    assert_eq!(validate(&files).unwrap_err(), Error(1));
    for bad in ["-x", "x--y", "x-", "X", "..", "a/b", "_"] {
        assert!(!files::slug(bad))
    }
    assert_eq!(validate(&skill(" \n---\n")).unwrap_err(), Error(6));
    for s in ["\u{feff}", "\u{85}", "\u{7f}", "\0"] {
        assert_eq!(validate(&skill(s)).unwrap_err(), Error(3));
    }
    for text in ["password=test", "Bearer confidential", "${VAR}", "{{name}}"] {
        assert_eq!(validate(&skill(text)).unwrap_err(), Error(7));
    }
    assert_eq!(plan(&skill("safe"), &c).unwrap_err(), Error(8));
    assert_eq!(plan(&about(), &c).unwrap_err(), Error(9));
    c.writable.insert("preferences/about".into());
    let approved = plan(&about(), &c).unwrap();
    assert_eq!(approved, recheck(&about(), &c, &approved.digest).unwrap());
    c.policy.insert("grant".into(), 2);
    assert_eq!(
        recheck(&about(), &c, &approved.digest).unwrap_err(),
        Error(10)
    );
}
#[test]
fn exact_prose_and_sibling_identity_are_bound() {
    let first = validate(&skill("One")).unwrap();
    assert_ne!(
        first.revision("skills/test"),
        validate(&skill("Two")).unwrap().revision("skills/test")
    );
    assert!(
        first
            .runtime_skill("test")
            .unwrap()
            .contains("name: \"test\"")
    );
    let swapped = skill("Two")
        .into_iter()
        .map(|(k, v)| (k.replace("/test/", "/other/"), v))
        .collect();
    assert_eq!(validate(&swapped).unwrap_err(), Error(5));
}
#[test]
fn pinned_root_rejects_symlinks_and_hardlinks() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::File::open(dir.path()).unwrap();
    let dirpath = dir.path().join("preferences/about");
    std::fs::create_dir_all(&dirpath).unwrap();
    let file = dir.path().join(ABOUT);
    std::fs::write(&file, &about()[ABOUT]).unwrap();
    assert_eq!(files::read(&root).unwrap(), about());
    let outside = tempfile::tempdir().unwrap();
    std::fs::hard_link(&file, outside.path().join("alias")).unwrap();
    assert_eq!(files::read(&root).unwrap_err(), Error(1));
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(outside.path().join("alias"), file).unwrap();
    assert_eq!(files::read(&root).unwrap_err(), Error(1));
}

#[test]
fn impact_compares_merged_fields_and_requires_authorized_deletion() {
    let mut c = Context {
        owner: "o".into(),
        ..Default::default()
    };
    let key = "preferences/about";
    c.writable.insert(key.into());
    c.originals.insert(
        key.into(),
        json!({"fields":{"usage_order":["a"],"machine_order":["one"]}}),
    );
    assert!(plan(&about(), &c).unwrap().impact.is_empty());
    c.originals.get_mut(key).unwrap()["fields"]["usage_order"] = json!(["b"]);
    let diff = plan(&about(), &c).unwrap();
    assert_eq!(
        diff.impact[key]["changes"]["usage_order"]["before"],
        json!(["b"])
    );
    assert!(diff.impact[key]["changes"].get("machine_order").is_none());
    let key = "agents/a";
    let deletion = Resource {
        document: json!({"fields":{"delete":true}}),
        sibling: None,
    };
    c.originals
        .insert(key.into(), json!({"fields":{"name":"A"}}));
    assert!(semantic(key, &deletion, &c).is_err());
    c.human = true;
    assert_eq!(
        semantic(key, &deletion, &c).unwrap().unwrap()["action"],
        "delete"
    );
    c.originals
        .insert("routes/default".into(), json!({"dependencies":[key]}));
    assert!(semantic(key, &deletion, &c).is_err());
}

#[test]
fn agent_admission_is_independent_of_previous_selections() {
    let key = "agents/a";
    let files = Files::from([(
        "agents/a/agent.json".into(),
        br#"{"kind":"agents","id":"a","version":1,"fields":{"name":"renamed"}}"#.to_vec(),
    )]);
    let mut c = Context {
        owner: "owner".into(),
        ..Default::default()
    };
    c.writable.insert(key.into());
    c.policy.insert(key.into(), 1);
    c.resolved.insert(
        key.into(),
        Resolution {
            revision: validate(&files).unwrap().revision(key).unwrap(),
            before: Effects::default(),
            after: Effects::default(),
            bounds: None,
            admissions: BTreeSet::from(["admission/catalog".into()]),
        },
    );
    assert_eq!(plan(&files, &c), Err(Error(9)));
    c.policy.insert("registry".into(), 1);
    assert_eq!(plan(&files, &c), Err(Error(9)));
    c.policy.insert("admission/catalog".into(), 1);
    let approved = plan(&files, &c).unwrap();
    c.policy.insert("registry".into(), 2);
    assert_eq!(recheck(&files, &c, &approved.digest), Err(Error(10)));
}

#[test]
fn policy_profiles_require_complete_registry_projections() {
    let mut v = serde_json::json!({"kind":"resources","version":1,"id":"skl-one","fields":{"definition":{"catalog_ref":"review"},"archived":false,"revision":2}});
    assert!(schema("resources", "skl-one", &v).is_ok());
    for key in ["revision", "definition", "archived"] {
        let mut bad = v.clone();
        let fields = bad["fields"].as_object_mut().unwrap();
        fields.remove(key);
        fields.insert("unknown".into(), Value::Null);
        assert!(schema("resources", "skl-one", &bad).is_err());
        assert_eq!(
            lookup(&format!("resources.{key}")).unwrap().bucket,
            Bucket::B
        );
    }
    v["fields"]["revision"] = Value::from(0);
    assert!(schema("resources", "skl-one", &v).is_err());
}

#[test]
fn p10_portolan_b_profiles_round_trip_and_reject_mixed_buckets_and_indirect_widening() {
    use crate::portolan::authority::Decision;
    use crate::portolan::registry::{Activation, Authority, Bucket, lookup};
    use crate::store::p10_management::P10ProfileKind;

    // 1. Registry entries are Bucket B, Bounded, NextExecution; C/H/S/X remain outside Blueprints.
    for key in [
        "placement-profiles",
        "placement-profiles.runtime",
        "call-policies",
        "call-policies.offerings",
        "environment-profiles",
        "environment-profiles.execution",
    ] {
        let s = lookup(key).unwrap();
        assert_eq!(s.bucket, Bucket::B, "{key}");
        assert_eq!(s.authority, Authority::Bounded, "{key}");
        assert_eq!(s.activation, Activation::NextExecution, "{key}");
    }
    assert_eq!(lookup("AccountGrant").unwrap().bucket, Bucket::C);
    assert_eq!(lookup("trusted_machine_tags").unwrap().bucket, Bucket::H);
    assert_eq!(lookup("credential_material").unwrap().bucket, Bucket::S);
    assert_eq!(
        lookup("table.postgres.p10_account_grants").unwrap().bucket,
        Bucket::X
    );

    // 2. Round-trip all three closed P10 Portolan B schemas.
    let placement_wide = json!({
        "runtime": {"required": ["ovh", "hawk"], "preferred": [{"enrollment": "ovh", "weight": 80}], "resources": {"cpu_millis": 2000, "memory_mib": 1024, "slots": 2}},
        "execution": {"required": ["hawk", "falcon"], "preferred": [], "resources": {"cpu_millis": 2000, "memory_mib": 1024, "slots": 2}},
        "descendants": {
            "runtime": {"required": ["ovh", "hawk"], "preferred": [], "resources": {"cpu_millis": 1000, "memory_mib": 512, "slots": 1}},
            "execution": {"required": ["hawk"], "preferred": [], "resources": {"cpu_millis": 1000, "memory_mib": 512, "slots": 1}}
        }
    });
    let placement_narrow = json!({
        "runtime": {"required": ["ovh"], "preferred": [{"enrollment": "ovh", "weight": 80}], "resources": {"cpu_millis": 1000, "memory_mib": 512, "slots": 1}},
        "execution": {"required": ["hawk"], "preferred": [], "resources": {"cpu_millis": 1000, "memory_mib": 512, "slots": 1}},
        "descendants": {
            "runtime": {"required": ["ovh"], "preferred": [], "resources": {"cpu_millis": 1000, "memory_mib": 512, "slots": 1}},
            "execution": {"required": ["hawk"], "preferred": [], "resources": {"cpu_millis": 1000, "memory_mib": 512, "slots": 1}}
        }
    });
    let call_wide = json!({
        "classes": ["interactive", "delegated"],
        "targets": ["codex", "claude"],
        "tiers": ["routine", "high"],
        "risks": ["routine", "high"],
        "efforts": ["medium", "high"],
        "lineages": ["openai", "anthropic"],
        "offerings": ["off-a", "off-b"],
        "max_depth": 3,
        "design_rounds": 3,
        "implementation_rounds": 3,
        "defer_above_used_percent": 90,
        "remaining_floor_percent": 10,
        "max_age_seconds": 600
    });
    let call_narrow = json!({
        "classes": ["interactive"],
        "targets": ["codex"],
        "tiers": ["routine"],
        "risks": ["routine"],
        "efforts": ["medium"],
        "lineages": ["openai"],
        "offerings": ["off-a"],
        "max_depth": 2,
        "design_rounds": 1,
        "implementation_rounds": 1,
        "defer_above_used_percent": 80,
        "remaining_floor_percent": 20,
        "max_age_seconds": 300
    });
    let env_wide = json!({
        "runtime": {
            "classes": ["host_process", "host_confined"],
            "drivers": ["systemd", "firecracker"],
            "isolated": false,
            "mounts": ["workspace", "cache"],
            "network": {"allow": ["api.openai.com", "github.com"], "deny": ["evil.example"], "require": ["no_public_ipv6"]},
            "mediated_egress": false
        },
        "execution": {
            "classes": ["host_process"],
            "drivers": ["systemd"],
            "isolated": false,
            "mounts": ["workspace"],
            "network": {"allow": ["github.com"], "deny": [], "require": []},
            "mediated_egress": false
        }
    });
    let env_narrow = json!({
        "runtime": {
            "classes": ["host_confined"],
            "drivers": ["systemd"],
            "isolated": true,
            "mounts": ["workspace"],
            "network": {"allow": ["api.openai.com"], "deny": ["evil.example", "other.example"], "require": ["no_public_ipv6", "no_inet6_sockets"]},
            "mediated_egress": true
        },
        "execution": {
            "classes": ["host_process"],
            "drivers": ["systemd"],
            "isolated": true,
            "mounts": ["workspace"],
            "network": {"allow": ["github.com"], "deny": ["bad.example"], "require": []},
            "mediated_egress": true
        }
    });

    for (kind, slug, wide, narrow) in [
        (
            P10ProfileKind::PlacementProfile,
            "prod-site",
            &placement_wide,
            &placement_narrow,
        ),
        (
            P10ProfileKind::CallPolicy,
            "review-bounds",
            &call_wide,
            &call_narrow,
        ),
        (
            P10ProfileKind::EnvironmentProfile,
            "confined-env",
            &env_wide,
            &env_narrow,
        ),
    ] {
        let ceilings = p10::test_ceilings();
        let files_narrow = p10::build_p10_files(kind, slug, narrow, &[]).unwrap();
        let cand = validate(&files_narrow).unwrap();
        let key = format!("{}/{slug}", kind.portolan_kind());
        let (before, after, bounds, incomparable) =
            p10::resolve_p10_effects(kind.portolan_kind(), Some(wide), narrow, &ceilings).unwrap();
        assert!(!incomparable);
        let mut ctx = Context {
            owner: "owner-1".into(),
            base: 1,
            human: false,
            ..Default::default()
        };
        p10::record_ceiling_policy(&mut ctx.policy, &ceilings);
        ctx.writable.insert(key.clone());
        ctx.resolved.insert(
            key.clone(),
            Resolution {
                revision: cand.revision(&key).unwrap(),
                before,
                after,
                bounds: Some(bounds),
                admissions: BTreeSet::new(),
            },
        );
        let planned = plan(&files_narrow, &ctx).unwrap();
        assert!(
            !planned.requires_step_up,
            "narrowing must be agent-allowed for {key}"
        );

        // Widening (narrow -> wide) requires Human + fresh Cardea step-up.
        let files_wide = p10::build_p10_files(kind, slug, wide, &[]).unwrap();
        let cand_w = validate(&files_wide).unwrap();
        let (bw, aw, bdw, inc_w) =
            p10::resolve_p10_effects(kind.portolan_kind(), Some(narrow), wide, &ceilings).unwrap();
        assert!(inc_w);
        ctx.incomparable.insert(key.clone());
        ctx.resolved.insert(
            key.clone(),
            Resolution {
                revision: cand_w.revision(&key).unwrap(),
                before: bw,
                after: aw,
                bounds: Some(bdw),
                admissions: BTreeSet::new(),
            },
        );
        let planned_w = plan(&files_wide, &ctx).unwrap();
        assert!(
            planned_w.requires_step_up,
            "widening must require Cardea step-up for {key}"
        );
    }

    // 2b. Authoritative ceilings deny out-of-bounds edits (real Effects::within, no synthetic tags)
    //     and archiving active restrictions always requires human step-up.
    let mut tight_ceilings = p10::test_ceilings();
    tight_ceilings.max_depth = 1;
    tight_ceilings.owner_offerings = BTreeSet::from(["off-1".into()]);
    let files_over =
        p10::build_p10_files(P10ProfileKind::CallPolicy, "review-bounds", &call_wide, &[]).unwrap();
    let cand_over = validate(&files_over).unwrap();
    let (bo, ao, bdo, inco) = p10::resolve_p10_effects(
        "call-policies",
        Some(&call_narrow),
        &call_wide,
        &tight_ceilings,
    )
    .unwrap();
    let mut ctx_over = Context {
        owner: "owner-1".into(),
        base: 1,
        human: true,
        ..Default::default()
    };
    p10::record_ceiling_policy(&mut ctx_over.policy, &tight_ceilings);
    ctx_over
        .writable
        .insert("call-policies/review-bounds".into());
    if inco {
        ctx_over
            .incomparable
            .insert("call-policies/review-bounds".into());
    }
    ctx_over.resolved.insert(
        "call-policies/review-bounds".into(),
        Resolution {
            revision: cand_over.revision("call-policies/review-bounds").unwrap(),
            before: bo,
            after: ao,
            bounds: Some(bdo),
            admissions: BTreeSet::new(),
        },
    );
    assert_eq!(plan(&files_over, &ctx_over).unwrap_err(), Error(9));

    let ceilings = p10::test_ceilings();
    let (ba, aa, bda, inca) =
        p10::resolve_p10_archive_effects("call-policies", &call_narrow, &ceilings).unwrap();
    assert!(inca);
    assert!(!aa.choices.is_subset(&ba.choices));
    assert!(bda.iter().all(|b| aa.choices.is_subset(&b.choices)));

    // 3. Indirect widening (removing required filter or EnvironmentEntry or network.allow) requires step-up!
    let mut indirect_env = env_narrow.clone();
    indirect_env["execution"] = Value::Null;
    let (_, _, _, inc_env) = p10::resolve_p10_effects(
        "environment-profiles",
        Some(&env_narrow),
        &indirect_env,
        &ceilings,
    )
    .unwrap();
    assert!(
        inc_env,
        "removing execution EnvironmentEntry is indirect widening"
    );

    let mut indirect_place = placement_narrow.clone();
    indirect_place["runtime"]["required"] = Value::Null;
    let (_, _, _, inc_place) = p10::resolve_p10_effects(
        "placement-profiles",
        Some(&placement_narrow),
        &indirect_place,
        &ceilings,
    )
    .unwrap();
    assert!(inc_place, "dropping required filter is indirect widening");

    // 4. Reject unknown/host-fact/toleration/approval/secret fields & mixed-bucket patches.
    let mut with_toleration = placement_narrow.clone();
    with_toleration["tolerations"] = json!(["*"]);
    let bad_files = p10::build_p10_files(
        P10ProfileKind::PlacementProfile,
        "bad-tol",
        &with_toleration,
        &[],
    )
    .unwrap();
    assert_eq!(validate(&bad_files).unwrap_err(), Error(5));

    // Mixed-bucket patch (Portolan B + unregistered Bucket C/H path) rejected atomically.
    let mut mixed = p10::build_p10_files(
        P10ProfileKind::PlacementProfile,
        "mixed",
        &placement_narrow,
        &[],
    )
    .unwrap();
    mixed.insert(
        "account-grants/g1/grant.json".into(),
        br#"{"version":1,"kind":"account-grants","id":"g1","fields":{}}"#.to_vec(),
    );
    assert_eq!(validate(&mixed).unwrap_err(), Error(1));

    // R2 #7: Empty owner_offerings denies all non-empty CallPolicy offerings (fail-closed,
    // never copying candidate offerings into bounds).
    let mut empty_owner_ceilings = p10::test_ceilings();
    empty_owner_ceilings.owner_offerings.clear();
    let files_empty_owner = p10::build_p10_files(
        P10ProfileKind::CallPolicy,
        "empty-owner-denied",
        &call_narrow,
        &[],
    )
    .unwrap();
    let cand_empty = validate(&files_empty_owner).unwrap();
    let (be, ae, bde, ince) =
        p10::resolve_p10_effects("call-policies", None, &call_narrow, &empty_owner_ceilings)
            .unwrap();
    let mut ctx_empty = Context {
        owner: "owner-1".into(),
        base: 1,
        human: true,
        ..Default::default()
    };
    p10::record_ceiling_policy(&mut ctx_empty.policy, &empty_owner_ceilings);
    ctx_empty
        .writable
        .insert("call-policies/empty-owner-denied".into());
    if ince {
        ctx_empty
            .incomparable
            .insert("call-policies/empty-owner-denied".into());
    }
    ctx_empty.resolved.insert(
        "call-policies/empty-owner-denied".into(),
        Resolution {
            revision: cand_empty
                .revision("call-policies/empty-owner-denied")
                .unwrap(),
            before: be,
            after: ae,
            bounds: Some(bde),
            admissions: BTreeSet::new(),
        },
    );
    assert_eq!(plan(&files_empty_owner, &ctx_empty).unwrap_err(), Error(9));

    // Empty enrolled machines fails closed (host ceiling unavailable -> Deny).
    let mut empty_host_ceilings = p10::test_ceilings();
    empty_host_ceilings.enrolled_machines.clear();
    assert_eq!(
        p10::resolve_p10_effects(
            "call-policies",
            Some(&call_narrow),
            &call_wide,
            &empty_host_ceilings,
        )
        .unwrap_err(),
        Error(9)
    );
    assert_eq!(
        decide(lookup("AccountGrant").unwrap(), true, None),
        Decision::Deny
    );
}

/// Whether an edit needs the owner, or `None` when it is refused outright.
fn environment_step_up(before: Option<&Value>, after: &Value) -> Option<bool> {
    use crate::store::p10_management::P10ProfileKind;
    let ceilings = p10::test_ceilings();
    let files =
        p10::build_p10_files(P10ProfileKind::ProjectEnvironment, "matrix", after, &[]).unwrap();
    let candidate = validate(&files).ok()?;
    let key = "project-environments/matrix".to_owned();
    let (from, to, bounds, incomparable) =
        p10::resolve_p10_effects("project-environments", before, after, &ceilings).ok()?;
    let mut context = Context {
        owner: "owner-1".into(),
        ..Default::default()
    };
    p10::record_ceiling_policy(&mut context.policy, &ceilings);
    if let Some(before) = before {
        context.originals.insert(
            key.clone(),
            json!({"version": 1, "kind": "project-environments", "id": "matrix", "fields": before}),
        );
    }
    if incomparable {
        context.incomparable.insert(key.clone());
    }
    context.resolved.insert(
        key.clone(),
        Resolution::without_admissions(candidate.revision(&key).unwrap(), from, to, Some(bounds)),
    );
    context.writable.insert(key);
    let plan = plan(&files, &context).ok()?;
    // The reviewed impact covers every changed field, also one left out.
    let touched = |name: &str| {
        before.and_then(|b| b.get(name)).unwrap_or(&Value::Null)
            != after.get(name).unwrap_or(&Value::Null)
    };
    for name in [
        "profile",
        "toolchain",
        "resources",
        "env",
        "access",
        "write",
    ] {
        assert_eq!(
            plan.impact
                .values()
                .any(|impact| !impact["changes"][name].is_null()),
            touched(name),
            "{name}"
        );
    }
    Some(plan.requires_step_up)
}

#[test]
fn agents_may_only_lower_environment_limits() {
    let low = json!({"project": "matrix", "resources": {"memory_mib": 8192, "tasks_max": 1024},
        "env": {"RUST_LOG": "info"}});
    let edit = |change: &dyn Fn(&mut Value)| {
        let mut next = low.clone();
        change(&mut next);
        environment_step_up(Some(&low), &next)
    };
    assert_eq!(edit(&|_| ()), Some(false));
    assert_eq!(
        edit(&|v| v["resources"]["memory_mib"] = json!(4096)),
        Some(false)
    );
    assert_eq!(
        edit(&|v| v["resources"]["cpu_weight"] = json!(50)),
        Some(false)
    );
    for raise in [
        &(|v: &mut Value| v["resources"]["memory_mib"] = json!(8193)) as &dyn Fn(&mut Value),
        // Lowering one limit never pays for raising another.
        &|v| v["resources"] = json!({"memory_mib": 1024, "tasks_max": 1025}),
        &|v| v["profile"] = json!("heavy-build"),
        &|v| v["toolchain"] = json!("host"),
        &|v| v["project"] = json!("other"),
        &|v| v["env"]["RUST_LOG"] = json!("debug"),
        &|v| v["env"] = json!({}),
        &|v| v["env"]["RUST_BACKTRACE"] = json!("1"),
        &|v| v["profile"] = json!("host-admin"),
        &|v| v["access"] = json!(["cloudflare"]),
        &|v| v["write"] = json!(["/srv/m"]),
    ] {
        assert_eq!(edit(raise), Some(true));
    }
    for invalid in [
        &(|v: &mut Value| v["resources"]["memory_mib"] = json!(1)) as &dyn Fn(&mut Value),
        &|v| v["env"]["ANTHROPIC_BASE_URL"] = json!("x"),
        &|v| v["env"]["PATH"] = json!("/x"),
        &|v| v["template"] = json!("x"),
        &|v| v["write"] = json!(["../m"]),
    ] {
        assert_eq!(edit(invalid), None);
    }
}

#[test]
fn omitting_an_environment_field_is_compared_as_its_default() {
    let bare = json!({"project": "matrix"});
    let spelled = json!({"project": "matrix", "profile": "standard", "toolchain": "auto",
        "resources": {"memory_mib": 24576, "cpu_weight": 100, "tasks_max": 32768}, "env": {}});
    let low = json!({"project": "matrix", "resources": {"memory_mib": 8192}});
    // Without a document the project already has the defaults.
    assert_eq!(environment_step_up(None, &bare), Some(false));
    assert_eq!(environment_step_up(None, &low), Some(false));
    assert_eq!(
        environment_step_up(
            None,
            &json!({"project": "matrix", "env": {"RUST_LOG": "info"}})
        ),
        Some(true)
    );
    assert_eq!(environment_step_up(Some(&bare), &spelled), Some(false));
    assert_eq!(environment_step_up(Some(&spelled), &bare), Some(false));
    // Leaving a lowered limit out raises it.
    assert_eq!(environment_step_up(Some(&low), &bare), Some(true));
}
