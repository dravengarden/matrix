use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest as _, Sha256};

use crate::server::state::AppState;
use crate::store::eval_facts::{EvalLane, Family};
use crate::store::eval_sources::component_versions;

use super::{
    BATCH, Classify, EvalFact, Result, SourceDecode, Step, Store, StoreUnavailable, commit, cursor,
    now_ms,
};

#[derive(Default, Deserialize, Serialize)]
struct ReleaseCursor {
    known: BTreeMap<String, String>,
    audit_id: i64,
}

pub(super) async fn step(store: &Store, state: &AppState) -> Result<Step> {
    const LANE: &str = "release_marker";
    let mut cursor: ReleaseCursor = cursor(store, LANE).await?;
    let mut facts = Vec::new();
    let mut known = BTreeMap::new();
    let at = now_ms();
    known.insert("controller".to_owned(), controller_version());
    if let Some(path) = state.web_roots.observe() {
        let digest = Sha256::digest(path.as_os_str().as_encoded_bytes());
        known.insert("web".to_owned(), format!("{digest:x}"));
    }
    for machine in store.list_machines().await.classify(StoreUnavailable)? {
        for (component, version) in component_versions(&machine.inventory) {
            known.insert(format!("machine/{}/{}", machine.id, component), version);
        }
    }
    for skill in cowboy::cowboy_skills_catalog::SKILLS {
        known.insert(format!("skill/{}", skill.id), skill.digest());
    }
    for (key, value) in &known {
        if cursor.known.get(key) == Some(value) {
            continue;
        }
        let (component, subject) = key.split_once('/').unwrap_or((key, key));
        let change = if matches!(component, "web" | "skill") {
            "digest"
        } else {
            "version"
        };
        facts.push(marker(at, component, subject, value, change).classify(SourceDecode)?);
    }
    cursor.known = known;
    let rows = store
        .experiment_transitions(cursor.audit_id, i64::from(BATCH))
        .await
        .classify(StoreUnavailable)?;
    for row in &rows {
        cursor.audit_id = row.id;
        if row.action != "update_draft" {
            let value = format!("{}:{}", row.after_revision, row.action);
            facts.push(
                marker(
                    row.ts_ms,
                    "experiment",
                    &row.experiment_id,
                    &value,
                    "transition",
                )
                .classify(SourceDecode)?,
            );
        }
    }
    commit(store, LANE, &cursor, &facts).await?;
    Ok(if rows.len() == usize::from(BATCH) {
        Step::Work
    } else {
        Step::Idle
    })
}

fn controller_version() -> String {
    let version = env!("CARGO_PKG_VERSION");
    // The package version can span multiple immutable Nix builds. Include
    // the deployed binary's store identity when the Controller has one.
    std::env::current_exe()
        .ok()
        .filter(|path| path.starts_with("/nix/store"))
        .map_or_else(
            || version.to_owned(),
            |path| {
                let digest = Sha256::digest(path.as_os_str().as_encoded_bytes());
                format!("{version}+{digest:x}")
            },
        )
}

fn marker(
    at: i64,
    component: &str,
    subject: &str,
    value: &str,
    change: &str,
) -> anyhow::Result<EvalFact> {
    let mut fact = EvalFact::new(
        Family::ReleaseMarker,
        EvalLane::Projector,
        at,
        &(component, subject, value),
    )?;
    fact.dims.extend([
        ("component".into(), json!(component)),
        ("change".into(), json!(change)),
    ]);
    fact.measures.insert("count".into(), 1);
    Ok(fact)
}
