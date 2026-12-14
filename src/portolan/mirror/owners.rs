//! Keep Controller-only owner services out of the Store dependency graph.
use super::*;
use crate::store::{
    portolan::BlueprintCommit, preferences::PreferenceChange, reader_floor::AgentRevision,
};
pub type ServiceResult<'a, T> = std::pin::Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;
pub trait Owners: Sync {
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
    ) -> Result<()> {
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
        c.policy.insert(
            format!("admission/{policy}"),
            account
                .admission_revision
                .unwrap_or(registry.revision)
                .try_into()?,
        );
        Ok(())
    }
}
