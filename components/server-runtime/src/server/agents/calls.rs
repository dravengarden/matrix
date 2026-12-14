//! Admission and runner recovery share the selected immutable account. A
//! request label is only a reference, never evidence of account authority.
use super::*;
use crate::managed_calls::lifecycle::Record;
use crate::provider_account::ProviderAccountId;

pub const LABEL: &str = "matrix_agent_revision";
pub const ROUTE_LABEL: &str = "matrix_route";
/// The worker label budget is 256 bytes. The full resolver trace belongs in
/// the Controller receipt, while the call retains the admitted tier and order.
pub fn route_label(route: &Value) -> String {
    json!({"id":route["id"],"revision":route["revision"],"agent_id":route["agent_id"],"agent_revision":route["agent_revision"],"class":route["class"],"why":route["chosen"]}).to_string()
}

tokio::task_local! {
    pub static TARGET: Binding;
}

pub fn account(provider: &str) -> Option<ProviderAccountId> {
    TARGET
        .try_with(|b| (b.provider == provider).then(|| b.account.clone()))
        .ok()
        .flatten()
}

pub fn active() -> Option<Binding> {
    TARGET.try_with(Clone::clone).ok()
}

pub async fn restore(state: &AppState, record: &Record) -> Result<Option<Binding>> {
    let Some(reference) = record.labels.get(LABEL) else {
        return Ok(None);
    };
    let (id, rev) = reference.split_once('/').context("invalid_reference")?;
    let owner = state
        .hub
        .session_owner_user_id(&record.placement.parent_session_id)
        .context("missing_owner")?;
    let revision = rev.parse()?;
    let d = store(state)?
        .agent_revision(&owner, id, revision)
        .await?
        .context("agent_not_found")?;
    let provider = catalog::admit(&state.accounts, &owner, &d)
        .await
        .map_err(anyhow::Error::msg)?;
    ensure!(provider == record.provider, "agent_conflict");
    let account = d.account_id.parse().map_err(anyhow::Error::msg)?;
    ensure!(
        record
            .provider_account_id
            .as_ref()
            .is_none_or(|id| id == &account),
        "agent_conflict"
    );
    agent_initiated_allowed(
        &state.accounts,
        &owner,
        &provider,
        &account,
        CallerKind::AgentInitiated,
    )
    .await
    .map_err(|r| anyhow::anyhow!(r.code))?;
    let mut route: Option<Value> = record
        .labels
        .get(ROUTE_LABEL)
        .map(|raw| serde_json::from_str(raw))
        .transpose()?;
    if let Some(receipt) = &mut route {
        ensure!(
            receipt["agent_id"] == id && receipt["agent_revision"] == revision,
            "invalid_reference"
        );
        // Recover the model from the admitted preset without extending the worker label.
        receipt["model"] = if let Some(preset) = record.preset.as_deref() {
            let manifest = catalog::manifest(state, &provider)?;
            let selected = manifest
                .configuration
                .presets
                .iter()
                .find(|p| p.id == preset || format!("{provider}/{}", p.id) == preset)
                .context("preset_unavailable")?;
            catalog::pair(selected).0
        } else {
            d.model.clone()
        };
    }
    Ok(Some(Binding {
        pair: None,
        route,
        alias: None,
        id: id.into(),
        revision,
        provider,
        account,
        preset: record.preset.clone(),
        pin: None,
    }))
}

#[test]
fn route_admission_fits_the_retained_label_budget() {
    let label = route_label(
        &json!({"id":"@reviewer","revision":i64::MAX,"agent_id":"agt-00000000","agent_revision":i64::MAX,"class":"critical","chosen":{"priority":u64::MAX,"provider_rank":15,"route_rank":15},"why":"large trace".repeat(100)}),
    );
    assert!(crate::managed_calls::valid_labels(&BTreeMap::from([(
        ROUTE_LABEL.to_owned(),
        label
    )])));
}
