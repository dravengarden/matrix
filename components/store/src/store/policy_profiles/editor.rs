//! Limit edits are monotonic. Publishing a revision does not move any Agent.
//! Adoption copies the other pins from the exact revision the editor read.
use super::{
    EffectivePolicy,
    registry::{Resource, Selection},
};
use crate::store::{StorageBackend, Store, observed_sql as sql};
use anyhow::{Context as _, Result, ensure};

impl Store {
    pub async fn profile_head(&self, owner: &str, id: &str) -> Result<(i64, EffectivePolicy)> {
        const QUERY: &str = "SELECT revision,payload,digest,archived FROM policy_profiles WHERE owner_user_id=$1 AND id=$2 ORDER BY revision DESC LIMIT 1";
        macro_rules! read {
            ($db:expr) => {
                sql::query_as(QUERY)
                    .bind(owner)
                    .bind(id)
                    .fetch_optional(&$db.pool)
                    .await?
            };
        }
        let (n, data, digest, archived): (i64, String, String, bool) = match &self.backend {
            StorageBackend::Postgres(db) => read!(db),
            StorageBackend::Sqlite(db) => read!(db),
        }
        .context("profile_missing")?;
        ensure!(
            !archived && crate::digest::hex_sha256(data.as_bytes()) == digest,
            "profile_unavailable"
        );
        let (1, Resource::Profile(p)) = serde_json::from_str::<(u8, Resource)>(&data)? else {
            anyhow::bail!("profile_invalid")
        };
        Ok((n, p))
    }
    /// Use the ordinary Agent writer for a private auto-profile. Its transaction
    /// rechecks the Agent CAS, shared ownership and the exact previous head.
    pub async fn edit_private_profile(
        &self,
        owner: &str,
        id: &str,
        expected: i64,
        agent: &str,
        agent_revision: i64,
        concurrency: u32,
    ) -> Result<i64> {
        let mut current = self.agent(owner, agent).await?.context("agent_not_found")?;
        ensure!(
            current.current_revision == agent_revision && !current.archived,
            "agent_conflict"
        );
        let pins = self.pinned_profiles(owner, agent, agent_revision).await?;
        ensure!(
            pins.len() == 1 && pins[0].id == id && i64::try_from(pins[0].revision)? == expected,
            "resource_conflict"
        );
        ensure!(
            concurrency > 0 && concurrency < current.definition.concurrency,
            "profile_widening"
        );
        current.definition.concurrency = concurrency;
        self.revise_agent(
            owner,
            agent,
            agent_revision,
            &current.name,
            &current.definition,
            false,
        )
        .await?;
        Ok(expected + 1)
    }
    pub async fn narrow_profile(
        &self,
        owner: &str,
        id: &str,
        expected: i64,
        concurrency: u32,
    ) -> Result<i64> {
        let (head, mut policy) = self.profile_head(owner, id).await?;
        ensure!(head == expected, "resource_conflict");
        ensure!(
            concurrency > 0 && policy.concurrency.is_some_and(|n| concurrency < n),
            "profile_widening"
        );
        policy.concurrency = Some(concurrency);
        Ok(self
            .append_resource_revision(
                owner,
                &Resource::Profile(policy),
                Some((id, expected)),
                false,
            )
            .await?
            .1)
    }
    pub async fn adopt_profile(
        &self,
        owner: &str,
        agent: &str,
        expected: i64,
        profile: Selection,
    ) -> Result<i64> {
        let mut set = self
            .agent_resources(owner, agent, expected)
            .await?
            .into_iter()
            .map(|b| b.selection)
            .collect::<Vec<_>>();
        let sole = set.iter().filter(|p| p.id.starts_with("pol-")).count() == 1;
        let selected = set
            .iter_mut()
            .find(|p| p.id == profile.id || sole && p.id.starts_with("pol-"))
            .context("profile_missing")?;
        ensure!(
            profile.id.starts_with("pol-")
                && (profile.id != selected.id || profile.revision > selected.revision)
                && profile
                    .constraints
                    .as_ref()
                    .is_none_or(|c| Some(c) == selected.constraints.as_ref()),
            "resource_conflict"
        );
        selected.id = profile.id;
        selected.revision = profile.revision;
        self.adopt_resources(owner, agent, expected, &set).await
    }
}
