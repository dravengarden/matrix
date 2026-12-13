//! Admission and runner recovery share the selected immutable account. A
//! request label is only a reference, never evidence of account authority.
use super::*;
use crate::managed_calls::lifecycle::Record;
use crate::provider_account::ProviderAccountId;

pub const LABEL: &str = "matrix_agent_revision";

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
    Ok(Some(Binding {
        id: id.into(),
        revision,
        provider,
        account: d.account_id.parse().map_err(anyhow::Error::msg)?,
        preset: record.preset.clone(),
        pin: None,
    }))
}
