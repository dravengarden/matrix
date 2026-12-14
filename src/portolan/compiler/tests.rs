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
