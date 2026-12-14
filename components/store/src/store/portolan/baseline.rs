//! Compare the entire portable state on every capture start. No Git reads
//! participate in deciding which owner values to preserve.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::collections::BTreeMap;
type Index = BTreeMap<(String, String, String), String>;
fn index(rows: Vec<(String, String)>) -> Result<Index> {
    let mut out = Index::new();
    for (owner, raw) in rows {
        let doc: Value = serde_json::from_str(&raw)?;
        let key = (
            owner,
            doc["kind"].as_str().context("kind")?.into(),
            doc["id"].as_str().context("id")?.into(),
        );
        if doc["deleted"] == true {
            out.remove(&key);
        } else {
            out.insert(key, raw);
        }
    }
    Ok(out)
}
pub(super) fn changes(
    history: Vec<(String, String)>,
    documents: Vec<(String, String)>,
    authorized: bool,
) -> Result<Vec<(String, String)>> {
    let mut previous = index(history)?;
    let mut changes = Vec::new();
    for (key, raw) in index(documents)? {
        if previous.remove(&key).as_ref() != Some(&raw) {
            changes.push((key.0, raw));
        }
    }
    for ((owner, kind, id), _) in previous {
        changes.push((owner, super::tombstone(&kind, &id)));
    }
    ensure!(
        authorized || changes.is_empty(),
        "capture_gap: verify owner state and explicitly reconcile"
    );
    Ok(changes)
}
pub(super) fn defaults(
    settings: Vec<(String, Value)>,
    owner: Option<&str>,
) -> Result<Vec<(String, String)>> {
    let settings: BTreeMap<_, _> = settings.into_iter().collect();
    let mut out = Vec::new();
    let agents = settings
        .keys()
        .filter_map(|key| key.split_once(':').map(|(_, id)| id))
        .collect::<std::collections::BTreeSet<_>>();
    for agent in agents {
        let values =
            super::defaults::keys(agent).map(|k| settings.get(&k).cloned().unwrap_or_default());
        let owner = owner
            .filter(|id| !id.is_empty())
            .context("explicit defaults owner required for existing settings")?;
        out.push((
            owner.into(),
            super::defaults::document(agent, &super::defaults::effective(agent, values)?),
        ));
    }
    Ok(out)
}
#[test]
fn capture_gap_requires_explicit_reconciliation() {
    let state = vec![("a".into(), r#"{"kind":"agents","id":"a"}"#.into())];
    assert!(
        changes(state.clone(), state.clone(), false)
            .unwrap()
            .is_empty()
    );
    assert!(changes(state.clone(), vec![], false).is_err());
    assert_eq!(
        changes(state, vec![], true).unwrap()[0].1,
        super::tombstone("agents", "a")
    );
    assert!(defaults(vec![("agent_tools:codex".into(), Value::Null)], None).is_err());
}
