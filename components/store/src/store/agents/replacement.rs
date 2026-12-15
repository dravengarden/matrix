//! Replacement is a new binding. Only explicitly selected future references move.
use super::*;
use crate::store::portolan;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(serde::Serialize, PartialEq, Debug)]
pub struct Inputs {
    pub folders: BTreeMap<String, i64>,
    pub routes: BTreeMap<String, i64>,
    pub aliases: BTreeMap<String, i64>,
    pub automations: BTreeMap<String, String>,
    pub registry: i64,
    pub identity: i64,
    pub revision: i64,
}
#[derive(serde::Deserialize, serde::Serialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub folders: Vec<String>,
    pub routes: Vec<String>,
    pub automations: Vec<String>,
}
pub struct Replacement<'a> {
    pub adopt: bool,
    pub owner: &'a str,
    pub source: &'a str,
    pub id: &'a str,
    pub name: &'a str,
    pub slug: &'a str,
    pub operation: &'a str,
    pub digest: &'a str,
    pub inputs: &'a Inputs,
    pub selected: &'a Selection,
    pub definition: &'a AgentRevision,
    pub plans: &'a [Restage],
}

macro_rules! snapshot {
 ($tx:ident,$owner:expr,$source:expr,$account:expr)=>{{
 let revision:i64=sql::query_scalar("SELECT current_revision FROM agents WHERE owner_user_id=$1 AND id=$2 AND archived=FALSE").bind($owner).bind($source).fetch_optional(&mut *$tx).await?.context("agent_conflict")?;
 let registry:i64=sql::query_scalar("SELECT revision FROM provider_account_registries WHERE owner_user_id=$1").bind($owner).fetch_one(&mut *$tx).await?;
 let identity:i64=sql::query_scalar("SELECT i.revision FROM provider_accounts p JOIN entitlements e ON e.owner_user_id=p.owner_user_id AND e.entitlement_id=p.entitlement_id JOIN identities i ON i.owner_user_id=e.owner_user_id AND i.identity_id=e.identity_id WHERE p.owner_user_id=$1 AND p.account_id=$2").bind($owner).bind($account).fetch_one(&mut *$tx).await?;
 let aliases:Vec<(String,i64)>=sql::query_as("SELECT id,current_revision FROM agents WHERE owner_user_id=$1 AND alias_of=$2").bind($owner).bind($source).fetch_all(&mut *$tx).await?;
 let raw:Vec<(String,i64,String)>=sql::query_as("SELECT id,folder_revision,defaults_json FROM session_folders WHERE owner_user_id=$1 AND trashed_at_ms IS NULL").bind($owner).fetch_all(&mut *$tx).await?;
 let mut folders=BTreeMap::new();
 for (id,rev,value) in raw {if serde_json::from_str::<Value>(&value)?["default_agent_id"]==$source {folders.insert(id,rev);}}
 let raw:Vec<(String,i64,String)>=sql::query_as("SELECT id,revision,agent_ids FROM routes WHERE owner_user_id=$1").bind($owner).fetch_all(&mut *$tx).await?;
 let mut routes=BTreeMap::new();
 for (id,rev,value) in raw {if serde_json::from_str::<Vec<String>>(&value)?.iter().any(|a|a==$source) {routes.insert(id,rev);}}
 let automations:Vec<(String,String)>=sql::query_as(crate::store::automations::AGENT_TARGETS).bind($owner).bind($source).fetch_all(&mut *$tx).await?;
 Inputs{folders,routes,aliases:aliases.into_iter().collect(),automations:automations.into_iter().collect(),registry,identity,revision}
 }}
}
impl Store {
    pub async fn replacement_inputs(
        &self,
        owner: &str,
        source: &str,
        account: &str,
    ) -> Result<Inputs> {
        Ok(both!(self, db, {
            let mut tx = sql::begin(&db.pool).await?;
            let inputs = snapshot!(tx, owner, source, account);
            sql::commit(tx).await?;
            inputs
        }))
    }
    pub async fn replacement_receipt(
        &self,
        owner: &str,
        operation: &str,
        digest: &str,
    ) -> Result<Option<Value>> {
        let row: Option<(String, String)> = both!(self, db, {
            sql::query_as("SELECT digest,receipt FROM agent_replacements WHERE owner_user_id=$1 AND operation_id=$2").bind(owner).bind(operation).fetch_optional(&db.pool).await?
        });
        let Some((prior, receipt)) = row else {
            return Ok(None);
        };
        ensure!(prior == digest, "agent_conflict");
        Ok(Some(serde_json::from_str(&receipt)?))
    }
    async fn validate_replacement(&self, r: &Replacement<'_>) -> Result<()> {
        let owner = r.owner;
        let d = r.definition;
        d.validate()?;
        validate_name(owner, r.name)?;
        if r.adopt {
            let existing = self.agent(owner, r.id).await?.context("agent_conflict")?;
            ensure!(
                r.id != r.source
                    && existing.definition == *d
                    && existing.name == r.name
                    && !existing.archived
                    && existing.alias_of.is_none()
                    && existing.current_revision == 1
                    && existing.slug.as_deref() == Some(r.slug),
                "agent_conflict"
            );
            return Ok(());
        }
        ensure!(
            self.proposed_slug(owner, None, d).await? == r.slug,
            "agent_conflict"
        );
        Ok(())
    }
    pub async fn replace_agent(&self, r: Replacement<'_>) -> Result<Value> {
        let guard = self.portolan.admit().await?;
        let owner = r.owner;
        if let Some(receipt) = self
            .replacement_receipt(owner, r.operation, r.digest)
            .await?
        {
            return Ok(receipt);
        }
        self.validate_replacement(&r).await?;
        let d = r.definition;
        let receipt = both!(self, db, {
            let mut tx = db.policy_write_tx("agents::replace_agent").await?;
            db.confirm_agent_edit(&mut tx, owner, r.operation, r.digest)
                .await?;
            db.lock_targets_tx(
                &mut tx,
                owner,
                r.source,
                r.plans,
                Some(&r.selected.automations),
            )
            .await?;
            sql::query(
                "UPDATE provider_account_registries SET revision=revision WHERE owner_user_id=$1",
            )
            .bind(owner)
            .execute(&mut *tx)
            .await?;
            sql::query("UPDATE identities SET revision=revision WHERE owner_user_id=$1")
                .bind(owner)
                .execute(&mut *tx)
                .await?;
            // Serialize against a concurrent PATCH of the source even when
            // no automation currently refers to it.
            let locked = sql::query("UPDATE agents SET current_revision=current_revision WHERE owner_user_id=$1 AND id=$2 AND current_revision=$3 AND archived=FALSE")
                .bind(owner).bind(r.source).bind(r.inputs.revision).execute(&mut *tx).await?;
            ensure!(locked.rows_affected() == 1, "agent_conflict");
            let current = snapshot!(tx, owner, r.source, &d.account_id);
            ensure!(&current == r.inputs, "agent_conflict");
            let mut projections = Vec::new();
            if r.adopt {
                let locked=sql::query("UPDATE agents SET current_revision=current_revision WHERE owner_user_id=$1 AND id=$2 AND current_revision=1 AND generation_key IS NOT NULL AND archived=FALSE AND alias_of IS NULL AND slug=$3 AND name=$4")
                    .bind(owner).bind(r.id).bind(r.slug).bind(r.name).execute(&mut *tx).await?;
                ensure!(locked.rows_affected() == 1, "agent_conflict");
            } else {
                let count=sql::query("INSERT INTO agents(owner_user_id,id,name,slug,current_revision,archived,model_override) VALUES($1,$2,$3,$4,1,FALSE,$5) ON CONFLICT DO NOTHING")
 .bind(owner).bind(r.id).bind(r.name).bind(r.slug).bind(d.model.as_str()).execute(&mut *tx).await?.rows_affected();
                ensure!(count == 1, "agent_conflict");
                sql::query("INSERT INTO agent_revisions(owner_user_id,agent_id,revision,schema_version,payload) VALUES($1,$2,1,1,$3)").bind(owner).bind(r.id).bind(serde_json::to_string(d)?).execute(&mut *tx).await?;
                projections = db.index_resources(&mut tx, owner, r.id, 1, d, None).await?;
            }
            for key in &r.selected.folders {
                let rev = current.folders.get(key).context("agent_conflict")?;
                let raw:String=sql::query_scalar("SELECT defaults_json FROM session_folders WHERE owner_user_id=$1 AND id=$2 AND folder_revision=$3").bind(owner).bind(key).bind(rev).fetch_optional(&mut *tx).await?.context("agent_conflict")?;
                let mut fields: Value = serde_json::from_str(&raw)?;
                fields["default_agent_id"] = json!(r.id);
                fields["_agent_epoch"] = json!(r.id);
                let n=sql::query("UPDATE session_folders SET defaults_json=$4 WHERE owner_user_id=$1 AND id=$2 AND folder_revision=$3").bind(owner).bind(key).bind(rev).bind(fields.to_string()).execute(&mut *tx).await?.rows_affected();
                ensure!(n == 1, "agent_conflict");
            }
            if !r.adopt {
                projections.insert(
                    0,
                    db.policy_projection(&mut tx, owner, r.id, r.name, d)
                        .await?,
                );
            }
            for key in &r.selected.routes {
                let rev = current.routes.get(key).context("agent_conflict")?;
                let (raw,pins,overlay):(String,Option<String>,Option<String>)=sql::query_as("UPDATE routes SET revision=revision+1 WHERE owner_user_id=$1 AND id=$2 AND revision=$3 AND schema_version IN (1,2) RETURNING agent_ids,pinned_revisions,overlay").bind(owner).bind(key).bind(rev).fetch_optional(&mut *tx).await?.context("agent_conflict")?;
                let mut ids: Vec<String> = serde_json::from_str(&raw)?;
                *ids.iter_mut()
                    .find(|s| s.as_str() == r.source)
                    .context("agent_conflict")? = r.id.into();
                ensure!(
                    ids.iter().filter(|id| id.as_str() == r.id).count() == 1,
                    "duplicate_route_agent"
                );
                let mut pins: Option<BTreeMap<String, i64>> =
                    pins.as_deref().map(serde_json::from_str).transpose()?;
                if let Some(map) = &mut pins {
                    map.remove(r.source).context("agent_conflict")?;
                    map.insert(r.id.into(), 1);
                }
                sql::query("UPDATE routes SET agent_ids=$3,pinned_revisions=$4 WHERE owner_user_id=$1 AND id=$2").bind(owner).bind(key).bind(serde_json::to_string(&ids)?).bind(pins.as_ref().map(serde_json::to_string).transpose()?).execute(&mut *tx).await?;
                projections.push(portolan::routes::document(key, &ids, overlay.as_deref())?);
            }
            // lock_targets_tx already checked this exact selected set and every head.
            let staged = db.restage_tx(&mut tx, r.id, 1, r.plans).await?;
            if guard.enabled {
                db.append_replacement_batch(&mut tx, owner, r.operation, r.digest, projections)
                    .await?;
            }
            let receipt = json!({"adopted":r.adopt,"id":r.id,"slug":r.slug,"operation_id":r.operation,"selected":r.selected,"staged_automation_revisions":staged});
            sql::query("INSERT INTO agent_replacements(owner_user_id,operation_id,digest,receipt) VALUES($1,$2,$3,$4)").bind(owner).bind(r.operation).bind(r.digest).bind(receipt.to_string()).execute(&mut *tx).await?;
            sql::commit(tx).await?;
            receipt
        });
        self.portolan.notify.notify_one();
        Ok(receipt)
    }
}
