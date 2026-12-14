use super::{authority::*, registry::*};
use crate::{config::Scope, store::preferences};
use regex::Regex;
use serde_json::Value;
use std::{collections::BTreeSet, fs, path::Path};

fn compare(actual: BTreeSet<String>, manifest: &str) {
    let expected: BTreeSet<_> = manifest.lines().map(String::from).collect();
    assert_eq!(expected.len(), manifest.lines().count());
    assert_eq!(actual, expected);
    let mut missing = expected;
    assert!(missing.pop_first().is_some());
    assert_ne!(missing, actual);
}
fn fields(out: &mut BTreeSet<String>, prefix: &str, value: &Value) {
    if let Some(obj) = value.as_object() {
        for (key, v) in obj {
            let path = format!("{prefix}.{key}");
            out.insert(path.clone());
            fields(out, &path, v);
        }
    }
}
#[test]
fn surfaces_are_exhaustive() {
    for (scope, manifest) in [
        (Scope::Service, include_str!("service.txt")),
        (Scope::Device, include_str!("device.txt")),
    ] {
        let keys: BTreeSet<_> = scope.fields().iter().map(|f| f.key.to_owned()).collect();
        assert_eq!(keys.len(), scope.fields().len());
        compare(keys, manifest);
        let cards = crate::config::json_schema(scope);
        compare(
            cards["fields"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f["key"].as_str().unwrap().into())
                .collect(),
            manifest,
        );
    }
    let mut all = BTreeSet::new();
    for scope in preferences::schema()["scopes"].as_object().unwrap().keys() {
        if scope == "code" {
            all.insert("code.directory".into());
            continue;
        }
        let mut defaults = preferences::defaults(scope).unwrap().values;
        if scope == "skills" {
            defaults = preferences::skills::defaults();
            defaults["delegation"]["keep"] = Value::Null;
            defaults["delegation"]["codex"] = Value::Null;
        }
        fields(&mut all, scope, &defaults);
        if let Some(schema) = preferences::schema()["scopes"][scope]["fields"].as_object() {
            for name in schema.keys() {
                all.insert(format!("{scope}.{name}"));
            }
        }
    }
    compare(all, include_str!("preferences.txt"));
    let source = include_str!("../../components/store/src/model/settings_keys.rs");
    let pattern = Regex::new(r#"pub\s+const\s+\w+:\s*&str\s*=\s*"([^"]+)""#).unwrap();
    let keys: BTreeSet<_> = pattern.captures_iter(source).map(|c| c[1].into()).collect();
    assert_eq!(keys.len(), pattern.captures_iter(source).count());
    compare(keys, include_str!("settings.txt"));
    for s in REGISTRY.values() {
        if matches!(s.bucket, Bucket::S | Bucket::X) {
            assert!(matches!(s.card, Card::Unavailable(_)))
        }
        assert_eq!(lookup(&s.key).unwrap().key, s.key);
    }
}
fn tables(sql: &str) -> BTreeSet<String> {
    let comments = Regex::new(r"(?s:/\*.*?\*/)|--[^\n]*|'(?:''|[^'])*'").unwrap();
    let ddl=Regex::new(r#"(?i)\b(?:create\s+table\s+(?:if\s+not\s+exists\s+)?|alter\s+table\s+\S+\s+rename\s+to\s+)(?:"([^"]+)"|\x60([^\x60]+)\x60|\[([^\]]+)\]|(\w+))"#).unwrap();
    ddl.captures_iter(&comments.replace_all(sql, " "))
        .map(|c| {
            c.iter()
                .skip(1)
                .flatten()
                .next()
                .unwrap()
                .as_str()
                .to_owned()
        })
        .collect()
}
#[test]
fn migrations_are_inventoried() {
    assert_eq!(
        tables(
            "CREATE TABLE IF NOT EXISTS \"a b\" (id int); -- create table ghost\nALTER TABLE x RENAME TO [z];"
        ),
        BTreeSet::from(["a b".into(), "z".into()])
    );
    for (db, manifest) in TABLES {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("migrations")
            .join(if db == "postgres" { "" } else { db });
        let sql = fs::read_dir(root)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "sql"))
            .map(|p| fs::read_to_string(p).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        compare(tables(&sql), manifest);
    }
}
#[test]
fn widening_requires_human_and_never_promotes_custody() {
    let empty = Effects::default();
    let mut full = empty.clone();
    full.choices.insert("paid".into());
    let s = lookup("agent_tools:codex").unwrap();
    assert_eq!(
        decide(s, true, Some((&empty, &full, [&full; 3]))),
        Decision::RequireHumanStepUp
    );
    assert_eq!(
        decide(s, true, Some((&full, &empty, [&full; 3]))),
        Decision::Allowed
    );
    assert_eq!(
        decide(s, true, Some((&empty, &full, [&full, &empty, &full]))),
        Decision::Deny
    );
    for k in [
        "device.auth.pinned_custody_allowed",
        "service.accounts.native_claude_login",
        "cowboy.permissions",
        "AccountGrant",
        "skills.perf",
    ] {
        assert_eq!(
            decide(lookup(k).unwrap(), true, Some((&full, &empty, [&full; 3]))),
            Decision::Deny
        );
    }
    assert!(lookup("unknown").is_none());
}
