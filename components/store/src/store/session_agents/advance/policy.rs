//! Both phases must attest the same destination before changing the active row.
use super::{Result, SessionAgentKey, StorageBackend, Store, Target, ensure, sql};
use crate::store::policy_profiles::snapshot::Snapshot;
use anyhow::Context as _;
use std::{future::Future, pin::Pin};
pub type Resolver = Box<
    dyn Fn(
            Snapshot,
            Target,
            Option<Snapshot>,
        ) -> Pin<Box<dyn Future<Output = Result<Snapshot>> + Send>>
        + Send
        + Sync,
>;

pub(super) struct Verified {
    pub source: (String, String),
    pub destination: (String, String),
    pub agent: String,
    pub revision: i64,
    pub backend: String,
}
impl Store {
    pub fn install_advance_policy(&self, resolver: Resolver) {
        self.advance_policy.get_or_init(|| resolver);
    }
    pub(super) async fn verify_advance(
        &self,
        key: &SessionAgentKey,
        target: &Target,
        planned: Option<(String, String)>,
    ) -> Result<Option<Verified>> {
        const QUERY: &str = "SELECT agent_id,agent_revision,policy_digest,policy_snapshot FROM session_agents WHERE session_id=$1 AND agent_no=$2 AND state='retired'";
        let Some(active) = self.frozen_policy(key.session_id()).await? else {
            return Ok(None);
        };
        let scope = active.scope().clone();
        ensure!(
            scope.agent_no == i32::try_from(key.agent_no())?,
            "wrong active agent"
        );
        let no = i32::try_from(target.identity.agent_no)?;

        macro_rules! read {
            ($db:expr) => {
                sql::query_as(QUERY)
                    .bind(key.session_id())
                    .bind(no)
                    .fetch_optional(&$db.pool)
                    .await?
            };
        }
        let retained: Option<(String, i64, String, String)> = match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        };
        let prior = if let Some((agent, revision, digest, raw)) = retained {
            let mut destination = scope.clone();
            destination.agent_no = no;
            destination.agent = agent;
            destination.revision = revision;
            Some(Snapshot::verify(&destination, &digest, &raw)?)
        } else {
            None
        };
        let prior = if let Some((digest, raw)) = planned {
            let parsed: Snapshot = serde_json::from_str(&raw)?;
            let pinned = Snapshot::verify(parsed.scope(), &digest, &raw)?;
            ensure!(
                prior.as_ref().is_none_or(|old| old == &pinned),
                "retired policy changed"
            );
            Some(pinned)
        } else {
            prior
        };
        let source = active.encode()?;
        let resolver = self
            .advance_policy
            .get()
            .context("missing live policy resolver")?;
        let next = resolver(active.clone(), target.clone(), prior.clone()).await?;
        let dest = next.scope();
        ensure!(
            dest.session == scope.session
                && dest.incarnation == scope.incarnation
                && dest.owner == scope.owner
                && dest.placement == scope.placement
                && dest.agent_no == no
                && prior.as_ref().is_none_or(|p| p == &next),
            "invalid destination scope"
        );
        let mut intersection = next.maximum.clone();
        intersection.restrict(&active.maximum);
        ensure!(
            intersection == next.maximum,
            "advance exceeds frozen maximum"
        );
        let d = self
            .agent_revision(&scope.owner, &dest.agent, dest.revision)
            .await?
            .context("missing destination")?;
        ensure!(
            d.account_id == target.identity.provider_account_id
                && cowboy_provider_sdk::backend::legacy_backend(&target.identity.provider)
                    == Some(&d.backend_id),
            "wrong destination account"
        );
        Ok(Some(Verified {
            source,
            destination: next.encode()?,
            agent: dest.agent.clone(),
            revision: dest.revision,
            backend: d.backend_id,
        }))
    }
    pub async fn commit_agent_advance(
        &self,
        key: &SessionAgentKey,
        op: &str,
        target: &Target,
    ) -> Result<()> {
        if self.frozen_policy(key.session_id()).await?.is_none() {
            return self.commit_verified(key, op, target, None).await;
        }
        let record = self
            .load_agent_advance(key.session_id(), op)
            .await?
            .context("missing advance plan")?;
        ensure!(&record.target == target, "advance target changed");
        if record.phase == "committed" {
            self.frozen_policy(key.session_id()).await?;
            return Ok(());
        }
        let proof = self
            .verify_advance(
                key,
                target,
                Some(record.policy.context("missing planned policy")?),
            )
            .await?;
        self.commit_verified(key, op, target, proof.as_ref()).await
    }
}
