//! R2 rejects any projection it cannot enforce before approval and launch.
use super::*;
use crate::automations::capture::CapturedContextBundle;
use crate::server::agents;
use crate::server::automations::ledger::{Ledger, Restage};
use anyhow::Context as _;

type Failure = (StatusCode, &'static str, String);
fn refused(code: &'static str) -> Failure {
    (
        StatusCode::CONFLICT,
        code,
        "Agent cannot be used for this automation binding".into(),
    )
}

pub(in crate::server) async fn project(
    state: &AppState,
    owner: &str,
    id: Option<&str>,
    bundle: CapturedContextBundle,
    runtime: Option<String>,
) -> Result<
    (
        CapturedContextBundle,
        Option<agents::Binding>,
        Option<String>,
    ),
    Failure,
> {
    let Some(id) = id else {
        return Ok((bundle, None, runtime));
    };
    let b = agents::resolve(state, owner, id, &Value::Null, false)
        .await
        .map_err(refused)?;
    let runtime = checked_runtime(&b, runtime)?;
    let bundle = project_bundle(state, bundle, &b)?;
    Ok((bundle, Some(b), runtime))
}

fn checked_runtime(
    b: &agents::Binding,
    runtime: Option<String>,
) -> Result<Option<String>, Failure> {
    if let (Some(pin), Some(selected)) = (&b.pin, &runtime)
        && pin != selected
    {
        return Err(refused("runtime_policy"));
    }
    Ok(b.pin.clone().or(runtime))
}

fn project_bundle(
    state: &AppState,
    mut bundle: CapturedContextBundle,
    b: &agents::Binding,
) -> Result<CapturedContextBundle, Failure> {
    bundle.spec.agent.preset = None;
    bundle.spec.agent.provider.clone_from(&b.provider);
    bundle.spec.agent.account = Some(b.account.as_str().to_owned());
    let config = serde_json::to_string(&bundle.spec).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            "invalid_automation_bundle",
            e.to_string(),
        )
    })?;
    bundle.files.insert("automation.jsonc".into(), config);
    let bundle = build_canonical_bundle(
        bundle.files,
        ServicePolicy::from_state(state).validation_policy(),
    )
    .map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            "invalid_automation_bundle",
            e.to_string(),
        )
    })?;
    Ok(bundle)
}

pub async fn list_rows(
    store: &Ledger,
    owner: &str,
    automations: Vec<AutomationRecord>,
) -> Vec<Value> {
    let mut rows = vec![];
    for a in automations {
        let mut v = json!(a);
        annotate(
            store,
            owner,
            a.active_revision_id
                .as_deref()
                .or(a.pending_revision_id.as_deref()),
            &mut v,
        )
        .await;
        rows.push(v);
    }
    rows
}

pub async fn annotate(store: &Ledger, owner: &str, revision: Option<&str>, view: &mut Value) {
    if view["state"] == "paused"
        && let Some(id) = view["id"].as_str()
        && let Ok(Some(reason)) = store.pause_reason(id).await
    {
        view["pause_reason"] = json!(reason);
    }
    let Some(revision) = revision else { return };
    match store.automation_agent_source(owner, revision).await {
        Ok(Some((id, source))) => {
            let current = store.agent(owner, &id).await;
            view["agent_changed"] = json!(
                current
                    .ok()
                    .flatten()
                    .is_none_or(|a| a.current_revision != source)
            );
            view["agent_id"] = json!(id);
            view["agent_revision"] = json!(source);
        }
        Ok(None) => {}
        Err(error) => tracing::warn!(%error,%revision,"unreadable automation snapshot"),
    }
}

/// Rebuild from the exact current capture. No browser challenge is consumed
/// here. `Ledger::restage` compares every head before it stages any of them.
pub(in crate::server) async fn restage_plans(
    state: &AppState,
    owner: &str,
    b: &agents::Binding,
) -> anyhow::Result<Vec<Restage>> {
    replacement_plans(state, owner, &b.id, b, None).await
}
pub(in crate::server) async fn replacement_plans(
    state: &AppState,
    owner: &str,
    source: &str,
    b: &agents::Binding,
    selected: Option<&[String]>,
) -> anyhow::Result<Vec<Restage>> {
    let mut plans = vec![];
    let Some(db) = state.automations.ledger_or_none()? else {
        return Ok(plans);
    };
    for (automation, head) in db.automation_agent_targets(owner, source).await? {
        if selected.is_some_and(|ids| !ids.contains(&automation)) {
            continue;
        }
        let prior = db
            .executable_automation_revision(&head)
            .await?
            .context("agent_conflict")?;
        anyhow::ensure!(
            prior.owner_user_id == owner && prior.automation_id == automation,
            "agent_conflict"
        );
        let files = serde_json::from_str(&prior.context_files_json)?;
        let bundle =
            build_canonical_bundle(files, ServicePolicy::from_state(state).validation_policy())?;
        let bundle =
            project_bundle(state, bundle, b).map_err(|(_, code, _)| anyhow::anyhow!(code))?;
        let prepared = PreparedBundle {
            bundle,
            binding: Some(b),
            runtime: b.pin.clone().or(Some(prior.runtime_machine_id)),
            operation_id: format!("agent-edit-{}-{}-{}", b.id, b.revision, head),
            staged_by_session_id: None,
            caller_placement: None,
        };
        let input = prepare_stage(state, owner, &automation, prepared)
            .await
            .map_err(|(_, code, _)| anyhow::anyhow!(code))?;
        plans.push(Restage { head, input });
    }
    Ok(plans)
}
