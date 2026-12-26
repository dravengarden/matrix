//! Show account labels and fixed field names. Neither arbitrary JSON keys
//! nor field values (including fingerprints) belong in the public preview.
use super::{REGISTRIES, Rows, owners, parse};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn accounts(doc: &Value) -> BTreeMap<&str, &Value> {
    doc["accounts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|account| Some((account["id"].as_str()?, account)))
        .collect()
}

fn fields(a: &Value, b: &Value, known: &[&'static str]) -> BTreeSet<&'static str> {
    let mut changed = BTreeSet::new();
    for key in [a, b]
        .into_iter()
        .filter_map(Value::as_object)
        .flat_map(|obj| obj.keys())
    {
        if a.get(key) != b.get(key) {
            changed.insert(
                known
                    .iter()
                    .copied()
                    .find(|name| *name == key)
                    .unwrap_or("other"),
            );
        }
    }
    changed
}

fn account_changes(a: &Value, b: &Value) -> Vec<Value> {
    let (left, right) = (accounts(a), accounts(b));
    let mut changes = Vec::new();
    for id in left.keys().chain(right.keys()).collect::<BTreeSet<_>>() {
        let (first, second) = (left.get(id), right.get(id));
        if first == second {
            continue;
        }
        let names = match (first, second) {
            (Some(x), Some(y)) => fields(
                x,
                y,
                &[
                    "label",
                    "provider_id",
                    "enabled",
                    "revoking",
                    "identity_fingerprint",
                    "admission_revision",
                    "browser_enabled",
                    "portable_credentials",
                ],
            ),
            _ => BTreeSet::from(["membership"]),
        };
        changes.push(json!({
            "main_label":first.and_then(|v| v["label"].as_str()),
            "home_label":second.and_then(|v| v["label"].as_str()),
            "fields":names
        }));
    }
    changes
}

pub(super) fn differences(main: &Rows, home: &Rows, lost: &mut Vec<Value>) {
    let (Ok(left), Ok(right)) = (owners(main), owners(home)) else {
        return;
    };
    for (owner, (i, revision)) in left {
        let Some(&(j, other)) = right.get(owner) else {
            continue;
        };
        if main[REGISTRIES][i] == home[REGISTRIES][j] {
            continue;
        }
        let (Ok(a), Ok(b)) = (parse(&main[REGISTRIES][i]), parse(&home[REGISTRIES][j])) else {
            continue;
        };
        if a != b {
            let source = match revision.cmp(&other) {
                std::cmp::Ordering::Greater => "main",
                std::cmp::Ordering::Less => "home",
                std::cmp::Ordering::Equal => "chosen",
            };
            lost.push(json!({"table":REGISTRIES,"main_row":i,"home_row":j,"revision":revision,
                "main_revision":revision,"home_revision":other,"registry_source":source,
                "fields":fields(&a,&b,&["revision","accounts","defaults"]), "accounts":account_changes(&a,&b)}));
        }
    }
}
