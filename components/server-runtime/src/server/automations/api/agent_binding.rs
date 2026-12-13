//! R2 rejects any projection it cannot enforce before approval and launch.
use super::*;
use crate::automations::capture::CapturedContextBundle;
use crate::server::agents;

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
    mut bundle: CapturedContextBundle,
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
    if b.preset.is_some() || bundle.spec.agent.preset.is_some() {
        return Err(refused("automation_binding_refused"));
    }
    if let (Some(pin), Some(selected)) = (&b.pin, &runtime)
        && pin != selected
    {
        return Err(refused("runtime_policy"));
    }
    let runtime = b.pin.clone().or(runtime);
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
    Ok((bundle, Some(b), runtime))
}

pub(super) async fn annotate(
    store: &crate::store::Store,
    owner: &str,
    revision: Option<&str>,
    view: &mut Value,
) {
    let Some(revision) = revision else { return };
    match store.automation_binding(owner, revision).await {
        Ok(Some(b)) => {
            let current = store.agent(owner, &b.agent_id).await;
            view["agent_changed"] = json!(
                current
                    .ok()
                    .flatten()
                    .is_none_or(|a| a.current_revision != b.agent_revision)
            );
            view["agent_id"] = json!(b.agent_id);
            view["agent_revision"] = json!(b.agent_revision);
        }
        Ok(None) => {}
        Err(error) => tracing::warn!(%error,%revision,"unreadable automation snapshot"),
    }
}
