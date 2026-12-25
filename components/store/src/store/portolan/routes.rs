//! Revisioned maintenance of existing Route candidates. Membership can
//! narrow in original order. P5 remains responsible for new routing choices.
use super::{BlueprintCommit, Edit, StorageBackend, Store, sql};
pub use crate::store::agents::rules::narrowing;
use crate::store::agents::{home, rules};
use anyhow::{Context as _, Result, ensure};
use serde_json::json;
use std::collections::BTreeMap;

pub struct Change<'a> {
    pub id: &'a str,
    pub operation: &'a str,
    pub session: Option<&'a str>,
    pub expected: i64,
    pub commit: BlueprintCommit<'a>,
    pub selected: &'a [String],
    pub overlay: Option<crate::store::reader_floor::RouteOverlay>,
    pub privileged: bool,
    pub pin_heads: bool,
    pub pins: &'a BTreeMap<String, u64>,
}

pub(in crate::store) fn document(
    id: &str,
    ids: &[String],
    overlay: Option<&str>,
) -> Result<String> {
    let dependencies = ids
        .iter()
        .map(|s| format!("agents/{s}"))
        .collect::<Vec<_>>();
    let mut fields = json!({"agent_ids":ids});
    if let Some(raw) = overlay {
        let restriction: crate::store::reader_floor::RouteOverlay = serde_json::from_str(raw)?;
        restriction.validate()?;
        fields["overlay"] = json!(restriction);
    }
    Ok(
        json!({"kind":"routes","id":id,"version":1,"dependencies":dependencies,"fields":fields})
            .to_string(),
    )
}
impl Store {
    pub async fn route_revision(&self, owner: &str, id: &str) -> Result<i64> {
        self.catalog().await?.route_revision(owner, id).await
    }
    pub async fn revise_route(&self, owner: &str, change: Change<'_>) -> Result<()> {
        let guard = self.portolan.admit().await?;
        ensure!(guard.enabled, "capture required");
        let ledger = home::change::Change::NarrowRoute(Box::new(home::change::Narrowed {
            id: change.id.into(),
            expected: change.expected,
            selected: change.selected.to_vec(),
            overlay: change.overlay.clone(),
            pin_heads: change.pin_heads,
            pins: change.pins.clone(),
            from_agent: change.session.is_some(),
            privileged: change.privileged,
        }));
        #[cfg(any(test, feature = "test-support"))]
        home::observed::saw(owner, || ledger.clone());
        let turn = self.change_catalog().await?;
        both!(self, db, {
            let reserve = change.privileged && self.confirmation_reads_main();
            let mut tx = db.portolan_tx("portolan::revise_route", reserve).await?;
            if change.privileged {
                ensure!(change.session.is_none(), "owner required");
                db.confirm_step_up(&mut tx, owner, change.operation, change.commit)
                    .await?;
            }
            let (prior,pinned):(String,Option<String>)=sql::query_as("UPDATE routes SET revision=revision+1 WHERE owner_user_id=$1 AND id=$2 AND revision=$3 AND schema_version IN (1,2) RETURNING agent_ids,pinned_revisions")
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
            if let Some(overlay) = &change.overlay {
                overlay.validate()?;
                let prior: Option<String> = sql::query_scalar(
                    "SELECT overlay FROM routes WHERE owner_user_id=$1 AND id=$2",
                )
                .bind(owner)
                .bind(change.id)
                .fetch_one(&mut *tx)
                .await?;
                rules::narrows_overlay(prior.as_deref(), overlay, change.privileged)?;
                sql::query("UPDATE routes SET overlay=$3,schema_version=2 WHERE owner_user_id=$1 AND id=$2").bind(owner).bind(change.id).bind(serde_json::to_string(overlay)?).execute(&mut *tx).await?;
            }
            let stored: Option<String> =
                sql::query_scalar("SELECT overlay FROM routes WHERE owner_user_id=$1 AND id=$2")
                    .bind(owner)
                    .bind(change.id)
                    .fetch_one(&mut *tx)
                    .await?;
            db.append_portolan(
                &mut tx,
                Edit {
                    owner,
                    operation: change.operation,
                    digest: change.commit.digest,
                    agent_session: change.session,
                    base: Some(change.commit.base),
                    projection: document(change.id, change.selected, stored.as_deref())?,
                    privileged: change.privileged,
                },
            )
            .await?;
            db.commit_catalog(tx, &turn, owner, ledger, &[change.operation])
                .await?;
        });
        self.portolan.notify.notify_one();
        Ok(())
    }
}

impl Store {
    /// A restricted route always uses schema two. The previous reader and its
    /// writer both require schema one, including when only pins are edited.
    pub async fn save_agent_route(
        &self,
        owner: &str,
        id: &str,
        route: &crate::store::reader_floor::Route,
    ) -> Result<i64> {
        let guard = self.portolan.admit().await?;
        let ids = &route.agent_ids;
        rules::valid_route(route)?;
        let ledger = home::change::Change::Route {
            id: id.into(),
            route: route.clone(),
        };
        #[cfg(any(test, feature = "test-support"))]
        home::observed::saw(owner, || ledger.clone());
        let turn = self.change_catalog().await?;
        let schema = if route.overlay.is_some() { 2_i64 } else { 1 };
        let next = route.revision.checked_add(1).context("agent_conflict")?;
        both!(self, db, {
            // A previous edit may still be rolling back. SQLite can wait for
            // its writer here, but not when upgrading a snapshot after reads.
            let mut tx = db.policy_write_tx("portolan::save_agent_route").await?;
            let operation = format!("route-{id}-{next}");
            let digest = super::authorization::request().map_or_default(|req| req.digest.clone());
            db.confirm_agent_edit(&mut tx, owner, &operation, &digest)
                .await?;
            for key in ids {
                let current:i64=sql::query_scalar("SELECT current_revision FROM agents WHERE owner_user_id=$1 AND id=$2 AND archived=FALSE AND alias_of IS NULL").bind(owner).bind(key).fetch_optional(&mut *tx).await?.context("agent_not_found")?;
                let pin = match &route.pins {
                    Some(p) => *p.get(key).context("missing_pin")?,
                    None => current,
                };
                let valid:Option<i64>=sql::query_scalar("SELECT revision FROM agent_revisions WHERE owner_user_id=$1 AND agent_id=$2 AND revision=$3 AND schema_version=1").bind(owner).bind(key).bind(pin).fetch_optional(&mut *tx).await?;
                ensure!(valid == Some(pin) && pin <= current, "invalid_pin");
            }
            let query = if route.revision == 0 {
                "INSERT INTO routes(owner_user_id,id,role,class,schema_version,agent_ids,pinned_revisions,overlay,revision) VALUES($1,$2,$3,$4,$5,$6,$7,$8,1) ON CONFLICT DO NOTHING"
            } else {
                "UPDATE routes SET role=$3,class=$4,schema_version=$5,agent_ids=$6,pinned_revisions=$7,overlay=$8,revision=revision+1 WHERE owner_user_id=$1 AND id=$2 AND revision=$9 AND schema_version IN (1,2)"
            };
            let q = sql::query(query)
                .bind(owner)
                .bind(id)
                .bind(&route.role)
                .bind(&route.class)
                .bind(schema)
                .bind(serde_json::to_string(ids)?)
                .bind(route.pins.as_ref().map(serde_json::to_string).transpose()?)
                .bind(
                    route
                        .overlay
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?,
                );
            let q = if route.revision == 0 {
                q
            } else {
                q.bind(route.revision)
            };
            ensure!(
                q.execute(&mut *tx).await?.rows_affected() == 1,
                "agent_conflict"
            );
            if guard.enabled {
                let projection = document(
                    id,
                    ids,
                    route
                        .overlay
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?
                        .as_deref(),
                )?;
                db.append_portolan(
                    &mut tx,
                    Edit {
                        owner,
                        operation: &operation,
                        digest: &digest,
                        agent_session: None,
                        base: None,
                        projection,
                        privileged: true,
                    },
                )
                .await?;
            }
            db.commit_catalog(tx, &turn, owner, ledger, &[&operation])
                .await?;
        });
        self.portolan.notify.notify_one();
        Ok(next)
    }
}

#[test]
fn projection_preserves_the_restriction_and_refuses_unknown_versions() -> Result<()> {
    let ids = vec!["agent".to_owned()];
    let overlay = json!({"version":1,"allowed_models":["small"]});
    let raw = document("coder", &ids, Some(&overlay.to_string()))?;
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&raw)?["fields"]["overlay"],
        overlay
    );
    assert!(
        document(
            "coder",
            &ids,
            Some(r#"{"version":2,"allowed_models":["small"]}"#)
        )
        .is_err()
    );
    Ok(())
}
