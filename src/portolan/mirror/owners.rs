//! Keep Controller-only owner services out of the Store dependency graph.
use super::*;
use crate::store::{
    portolan::BlueprintCommit, preferences::PreferenceChange, reader_floor::AgentRevision,
};
pub type ServiceResult<'a, T> = std::pin::Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;
pub trait Owners: Sync {
    fn agent_defaults(
        &self,
        current: &AgentRevision,
        fields: &serde_json::Value,
    ) -> Result<AgentRevision>;
    fn admission<'a>(
        &'a self,
        owner: &'a str,
        definition: &'a AgentRevision,
    ) -> ServiceResult<'a, String>;
    fn preferences<'a>(
        &'a self,
        owner: &'a str,
        operation: &'a str,
        change: &'a PreferenceChange,
        commit: BlueprintCommit<'a>,
    ) -> ServiceResult<'a, ()>;
}
impl Mirror {
    pub(super) async fn admission(
        &self,
        caller: &operations::Caller<'_>,
        d: &AgentRevision,
        c: &mut compiler::Context,
    ) -> Result<String> {
        let registry = self.store.provider_accounts(caller.owner).await?;
        let account = registry
            .accounts
            .iter()
            .find(|a| a.id.as_str() == d.account_id && a.enabled && !a.revoking)
            .context("account denied")?;
        let epoch = registry.revision.try_into()?;
        ensure!(
            c.policy
                .insert("registry".into(), epoch)
                .is_none_or(|v| v == epoch),
            "inconsistent registry"
        );
        let policy = caller
            .services
            .context("catalog required")?
            .admission(caller.owner, d)
            .await?;
        let receipt = format!("admission/{policy}");
        c.policy.insert(
            receipt.clone(),
            account
                .admission_revision
                .unwrap_or(registry.revision)
                .try_into()?,
        );
        Ok(receipt)
    }
}

/// Re-pinning may drop tools or skills. Any change to the execution
/// identity, placement, model, budget or other indirect effect stays closed.
pub(super) fn compatible_pin(mut old: AgentRevision, next: &AgentRevision) -> bool {
    if !next.tools.iter().all(|v| old.tools.contains(v))
        || !next.skills.iter().all(|v| old.skills.contains(v))
    {
        return false;
    }
    old.tools.clone_from(&next.tools);
    old.skills.clone_from(&next.skills);
    old == *next
}
