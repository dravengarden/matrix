//! Reviewed Main SQL and session setting access. Keep this std-only so the
//! light suite can include the same check by path when it registers the scan.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[path = "session_state_tests/owners.rs"]
mod owners;

const TABLES: &[&str] = &[
    "sessions",
    "session_agents",
    "session_agent_segments",
    "session_policy_intents",
    "session_turn_completions",
    "session_active_spec",
    "session_native_conversations",
    "session_work",
    "serialized_account_requirements",
    "settings",
];
const ACCESS: &[&str] = &[
    "setting",
    "settings_at",
    "settings_snapshot",
    "with_settings_mut",
    "set_setting",
    "commit_setting_locked",
    "publish_setting",
    "load_settings",
    "get_setting",
    "put_setting",
    "compare_and_put_setting",
    "putsetting",
    "retained_settings",
    "settings",
    "session_setting_id",
    "carrier_key",
    "paid_consent_key",
    "uncertain_key",
    "no_pending_plugin_uninstall",
    "no_purge_blocking_work",
    "lock_session_sqlite",
    "insert_intent",
    "agents_here",
    "pending_registered",
    "main_session_state",
    "resumed_key",
    "sol_delegation_delivery",
];

fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
}

// Relative to either the Store or the integration test package.
fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
}

fn keys() -> BTreeMap<String, String> {
    let src = root().join("components/store/src");
    let defs = std::fs::read_to_string(src.join("model/settings_keys.rs")).unwrap();
    let mut result = BTreeMap::new();
    let mut labels = owners::PREFIXES.split_whitespace();
    for (file, count, kind) in [("session_details", 32, "D"), ("session_binding", 5, "B")] {
        let text = std::fs::read_to_string(src.join(format!("{file}.rs"))).unwrap();
        let list = text
            .split_once("pub const SETTINGS:")
            .unwrap()
            .1
            .split_once("];")
            .unwrap()
            .0;
        let mut n = 0;
        for name in words(list).filter(|v| v.ends_with("_PREFIX")) {
            let literal = defs
                .split_once(&format!("pub const {name}:"))
                .unwrap()
                .1
                .split('"')
                .nth(1)
                .unwrap();
            assert!(
                result
                    .insert(name.to_ascii_lowercase(), literal.to_owned())
                    .is_none()
            );
            n += 1;
            assert!(matches!(labels.next(), Some("2" | "3" | "4")));
            assert_eq!(labels.next().unwrap(), format!("{kind}{n:02}"));
            assert_eq!(labels.next(), Some(literal));
        }
        assert_eq!(n, count, "{file}");
    }
    for key in ["session_context", "session_fork"] {
        assert_eq!(labels.next(), Some("2"));
        assert_eq!(labels.next(), Some("receipt"));
        assert_eq!(labels.next().unwrap(), format!("{key}:"));
        assert!(defs.contains(&format!(
            "pub const {}_PREFIX: &str = \"{key}:\";",
            key.to_ascii_uppercase()
        )));
        result.insert(format!("{key}_prefix"), format!("{key}:"));
    }
    assert_eq!(labels.next(), None);
    result
}

fn sites(source: &str, keys: &BTreeMap<String, String>) -> Vec<String> {
    let mut result = Vec::new();
    let mut scope = "";
    let mut previous = String::new();
    let mut skip = None;
    for line in source.lines() {
        let text = line.trim();
        if let Some(indent) = skip {
            if text == "}" && line.len() == indent + 1 {
                skip = None;
            }
            continue;
        }
        if text.contains("mod ") && text.ends_with("tests {") {
            skip = Some(line.len() - line.trim_start().len());
            continue;
        }
        if text.starts_with("//") || text.starts_with("--") || text.is_empty() {
            continue;
        }
        if let Some((_, rest)) = text.split_once("fn ") {
            scope = words(rest).next().unwrap_or("");
        }
        let lower = text.to_ascii_lowercase();
        let mut kinds = BTreeSet::new();
        let mut prior = previous.as_str();
        for word in words(&lower) {
            if keys.contains_key(word)
                || (ACCESS.contains(&word)
                    && match word {
                        "settings" => {
                            lower.contains("settings.lock")
                                || lower.contains("settings.get(")
                                || lower.contains("settings.insert(")
                                || lower.contains("settings.remove(")
                        }
                        "setting" => lower.contains("setting(") || lower.contains(".setting"),
                        _ => true,
                    })
            {
                kinds.insert(word);
            }
            if TABLES.contains(&word)
                && (matches!(
                    prior,
                    "from"
                        | "join"
                        | "update"
                        | "into"
                        | "on"
                        | "references"
                        | "table"
                        | "main"
                        | "replace"
                        | "ignore"
                ) || lower.contains(&format!("\"{word}\"")))
            {
                kinds.insert(word);
            }
            prior = word;
        }
        if lower.contains("session_") || lower.contains("delegation_task") {
            for (key, literal) in keys {
                if lower.contains(literal) && !lower.contains(&format!("{literal}:")) {
                    kinds.insert(key);
                }
            }
        }
        if (text.contains('"')
            || text.contains('`')
            || text.contains("SELECT")
            || text.contains("FROM")
            || text.contains("UPDATE"))
            && ["from {", "join {", "into {", "update {", "delete from {"]
                .iter()
                .any(|pattern| lower.contains(pattern))
        {
            kinds.insert("dynamic");
        }
        if !kinds.is_empty() {
            result.push(format!(
                "{scope} {} {text}",
                kinds.into_iter().collect::<Vec<_>>().join(",")
            ));
        }
        previous = prior.to_owned();
    }
    result
}

// A stable checksum of the ordered sites, including their enclosing symbols.
// A second call in an already reviewed file still requires an inventory change.
fn signature(rows: &[String]) -> String {
    let digest = rows
        .join("\n")
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, c| {
            (h ^ u64::from(c)).wrapping_mul(0x0100_0000_01b3)
        });
    format!("{} {digest:016x}", rows.len())
}

fn visit(dir: &Path, keys: &BTreeMap<String, String>, seen: &mut BTreeMap<String, String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if name == "target"
            || name == "node_modules"
            || name == "third_party"
            || name.starts_with('.')
            || name == "tests"
            || name.ends_with("_tests")
            || name.ends_with("_tests.rs")
            || name == "tests.rs"
            || name == "test_support.rs"
        {
            continue;
        }
        if entry.file_type().unwrap().is_dir() {
            visit(&path, keys, seen);
            continue;
        }
        if !matches!(
            path.extension().and_then(|x| x.to_str()),
            Some("rs" | "sql" | "py" | "ts" | "sh")
        ) {
            continue;
        }
        let relative = path.strip_prefix(root()).unwrap().to_str().unwrap();
        if relative.starts_with("tools/source-scans/")
            || relative.ends_with(".test.ts")
            || relative.ends_with("_test.ts")
        {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let rows = sites(&source, keys);
        if !rows.is_empty() {
            seen.insert(relative.to_owned(), signature(&rows));
        }
    }
}

#[test]
fn every_main_session_access_has_an_owner() {
    let mut expected = BTreeMap::new();
    for line in owners::FILES.lines().filter(|l| !l.is_empty()) {
        let (part, rest) = line.split_once(' ').unwrap();
        assert!(matches!(part, "1" | "2" | "3" | "4" | "5" | "6"), "{line}");
        let (file, stamp) = rest.split_once(' ').unwrap();
        assert!(
            expected
                .insert(file.to_string(), stamp.to_string())
                .is_none(),
            "{file}"
        );
    }
    let mut seen = BTreeMap::new();
    let keys = keys();
    for dir in ["components", "src", "migrations/sqlite", "tools"] {
        visit(&root().join(dir), &keys, &mut seen);
    }
    let changes: Vec<_> = seen
        .keys()
        .chain(expected.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|k| seen.get(*k) != expected.get(*k))
        .map(|k| format!("{k} {:?} -> {:?}", expected.get(k), seen.get(k)))
        .collect();
    assert!(
        changes.is_empty(),
        "Review session SQL and setting access with the owning part:\n{}",
        changes.join("\n")
    );
}

#[test]
fn every_session_setting_access_has_an_owner() {
    let keys = keys();
    for (symbol, literal) in &keys {
        assert!(!sites(symbol, &keys).is_empty());
        assert!(!sites(literal, &keys).is_empty());
    }
    let original = "fn read() { hub.setting(key); }";
    for extra in [
        "hub.setting(other);",
        "hub.set_setting(k,v);",
        "db.get_setting(k);",
        "db.compare_and_put_setting(k,v);",
        "StoreWrite::PutSetting",
        "hub.inner.settings.lock()",
        "use keys::SESSION_TOOLS_PREFIX as X;",
        "SELECT x FROM sessions s",
        "DELETE FROM session_agents",
        "JOIN session_agent_segments g",
        "UPDATE {table} SET x=1",
    ] {
        assert_ne!(
            signature(&sites(original, &keys)),
            signature(&sites(&format!("{original}\n{extra}"), &keys)),
            "{extra}"
        );
    }
}
