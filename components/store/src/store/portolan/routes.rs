//! Revisioned maintenance of existing Route candidates. Membership can
//! narrow in original order. P5 remains responsible for new routing choices.
use super::{BlueprintCommit, Edit, StorageBackend, Store, sql};
use anyhow::{Result, ensure};
use serde_json::json;
use std::collections::BTreeMap;

pub struct Change<'a> {
    pub id: &'a str,
    pub operation: &'a str,
    pub session: Option<&'a str>,
    pub expected: i64,
    pub commit: BlueprintCommit<'a>,
    pub selected: &'a [String],
    pub pin_heads: bool,
    pub pins: &'a BTreeMap<String, u64>,
}

pub(super) fn document(id: &str, ids: &[String]) -> String {
    let dependencies = ids
        .iter()
        .map(|s| format!("agents/{s}"))
        .collect::<Vec<_>>();
    json!({"kind":"routes","id":id,"version":1,"dependencies":dependencies,"fields":{"agent_ids":ids}}).to_string()
}
pub fn narrowing(before: &[String], after: &[String]) -> bool {
    let mut iter = before.iter();
    !after.is_empty() && after.iter().all(|item| iter.any(|prior| prior == item))
}

impl Store {
    pub async fn route_revision(&self, owner: &str, id: &str) -> Result<i64> {
        Ok(both!(self, db, {
            sql::query_scalar("SELECT revision FROM routes WHERE owner_user_id=$1 AND id=$2")
                .bind(owner)
                .bind(id)
                .fetch_one(&db.pool)
                .await?
        }))
    }
    pub async fn revise_route(&self, owner: &str, change: Change<'_>) -> Result<()> {
        let guard = self.portolan.admit().await?;
        ensure!(guard.enabled, "capture required");
        both!(self, db, {
            let mut tx = sql::begin(&db.pool).await?;
            let (prior,pinned):(String,Option<String>)=sql::query_as("UPDATE routes SET revision=revision+1 WHERE owner_user_id=$1 AND id=$2 AND revision=$3 AND schema_version=1 RETURNING agent_ids,pinned_revisions")
 .bind(owner).bind(change.id).bind(change.expected).fetch_one(&mut *tx).await?;
            let before: Vec<String> = serde_json::from_str(&prior)?;
            ensure!(narrowing(&before, change.selected), "route widening");
            ensure!(
                !change.pin_heads || change.session.is_none(),
                "owner required"
            );
            let previous: Option<BTreeMap<String, i64>> =
                pinned.as_deref().map(serde_json::from_str).transpose()?;
            let mut pins = BTreeMap::new();
            for id in change.selected {
                let rev:i64=sql::query_scalar("SELECT current_revision FROM agents WHERE owner_user_id=$1 AND id=$2 AND archived=FALSE")
 .bind(owner).bind(id).fetch_one(&mut *tx).await?;
                let rev = if change.pin_heads {
                    rev
                } else {
                    previous
                        .as_ref()
                        .and_then(|p| p.get(id))
                        .copied()
                        .unwrap_or(rev)
                };
                let present:Option<i64>=sql::query_scalar("SELECT revision FROM agent_revisions WHERE owner_user_id=$1 AND agent_id=$2 AND revision=$3").bind(owner).bind(id).bind(rev).fetch_optional(&mut *tx).await?;
                ensure!(present == Some(rev), "dangling route pin");
                ensure!(
                    change.pins.get(&format!("agents/{id}")) == Some(&u64::try_from(rev)?),
                    "route pin changed"
                );
                pins.insert(id, rev);
            }
            ensure!(
                pins.len() == change.selected.len(),
                "duplicate route candidate"
            );
            sql::query("UPDATE routes SET agent_ids=$3,pinned_revisions=$4 WHERE owner_user_id=$1 AND id=$2")
 .bind(owner).bind(change.id).bind(serde_json::to_string(change.selected)?).bind(serde_json::to_string(&pins)?)
 .execute(&mut *tx).await?;
            db.append_portolan(
                &mut tx,
                Edit {
                    owner,
                    operation: change.operation,
                    digest: change.commit.digest,
                    agent_session: change.session,
                    base: Some(change.commit.base),
                    projection: document(change.id, change.selected),
                    privileged: false,
                },
            )
            .await?;
            sql::commit(tx).await?;
        });
        self.portolan.notify.notify_one();
        Ok(())
    }
}
