use super::tables::{TABLES, compare, historical};
use super::{authority::*, registry::*};
use crate::{config::Scope, store::preferences};
use regex::Regex;
use serde_json::Value;
use std::collections::BTreeSet;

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
    typed_preferences(&mut all);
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
// This part needs the real configuration registry, including generated entries.
#[test]
fn migrations_are_inventoried() {
    for (db, _) in TABLES {
        for old in historical(db).lines() {
            assert!(lookup(&format!("table.{db}.{old}")).is_none());
        }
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

// The shape of a Rust field does not depend on a particular default instance.
// Follow nested records through Option, maps and vectors, even when absent.
fn typed_fields(out: &mut BTreeSet<String>, source: &str, prefix: &str, ty: &str) {
    let Some((_, tail)) = source.split_once(&format!("pub struct {ty} {{")) else {
        return;
    };
    let body = tail.split_once("\n}").unwrap().0;
    for field in body
        .lines()
        .map(str::trim)
        .filter_map(|line| line.strip_prefix("pub "))
    {
        let (key, kind) = field.split_once(": ").unwrap();
        let path = format!("{prefix}.{key}");
        out.insert(path.clone());
        let nested = if kind.starts_with("Vec<") {
            format!("{path}[]")
        } else if kind.starts_with("BTreeMap<") {
            format!("{path}.*")
        } else {
            path
        };
        for inner in kind
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|s| !s.is_empty())
        {
            typed_fields(out, source, &nested, inner);
        }
    }
}
fn typed_preferences(out: &mut BTreeSet<String>) {
    let source = concat!(
        include_str!("../../components/store/src/store/preferences/skills.rs"),
        include_str!("../../components/provider-sdk/src/delegation_profiles.rs"),
        include_str!("../../components/store/src/superagent.rs"),
        include_str!("../../components/store/src/superagent/patterns.rs")
    );
    for (scope, ty) in [
        ("skills.review", "ReviewSkillConfig"),
        ("skills.delegation", "DelegationSkillConfig"),
        ("superagent.configuration", "Settings"),
    ] {
        typed_fields(out, source, scope, ty);
    }
    for path in [
        "skills.review.tiers.routine[].provider",
        "skills.delegation.codex.web_search",
        "superagent.configuration.sessions.*.mandate",
    ] {
        assert!(out.contains(path));
    }
}
