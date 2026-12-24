//! Replacement is a new binding. Only explicitly selected future references move.
use super::*;
use crate::store::library::agent_folders::chosen;
use crate::store::portolan;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Folders that use an Agent, with their revisions. Not those in the Trash,
/// except to archive it.
pub type Folders = BTreeMap<String, i64>;

#[derive(serde::Serialize, PartialEq, Debug)]
pub struct Inputs {
    pub folders: Folders,
    pub routes: BTreeMap<String, i64>,
    pub aliases: BTreeMap<String, i64>,
    pub automations: BTreeMap<String, String>,
    pub registry: i64,
    pub identity: i64,
    pub revision: i64,
}
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, Default)]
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
    /// For the automations staged for this Agent, with their revisions' IDs.
    pub private: &'a [PrivateRevision],
    pub staged: &'a [String],
}

impl Replacement<'_> {
    fn change(&self) -> home::change::Change {
        home::change::Change::Replace(Box::new(home::change::Replaced {
            adopt: self.adopt,
            source: self.source.into(),
            id: self.id.into(),
            name: self.name.into(),
            slug: self.slug.into(),
            operation: self.operation.into(),
            digest: self.digest.into(),
            definition: self.definition.clone(),
            private: self.private.to_vec(),
            staged: self.staged.to_vec(),
            selected: self.selected.clone(),
            revision: self.inputs.revision,
            aliases: self.inputs.aliases.clone(),
            routes: self.inputs.routes.clone(),
        }))
    }
}

pub(super) fn receipt(
    adopted: bool,
    id: &str,
    slug: &str,
    operation: &str,
    selected: &Selection,
    staged: &[String],
) -> Value {
    json!({"adopted":adopted,"id":id,"slug":slug,"operation_id":operation,"selected":selected,"staged_automation_revisions":staged})
}

macro_rules! snapshot {
 ($tx:ident,$owner:expr,$source:expr,$account:expr,$held:expr)=>{{
 let revision:i64=sql::query_scalar("SELECT current_revision FROM agents WHERE owner_user_id=$1 AND id=$2 AND archived=FALSE").bind($owner).bind($source).fetch_optional(&mut *$tx).await?.context("agent_conflict")?;
 let registry:i64=sql::query_scalar("SELECT revision FROM provider_account_registries WHERE owner_user_id=$1").bind($owner).fetch_one(&mut *$tx).await?;
 let identity:i64=sql::query_scalar("SELECT i.revision FROM provider_accounts p JOIN entitlements e ON e.owner_user_id=p.owner_user_id AND e.entitlement_id=p.entitlement_id JOIN identities i ON i.owner_user_id=e.owner_user_id AND i.identity_id=e.identity_id WHERE p.owner_user_id=$1 AND p.account_id=$2").bind($owner).bind($account).fetch_one(&mut *$tx).await?;
 let aliases:Vec<(String,i64)>=sql::query_as("SELECT id,current_revision FROM agents WHERE owner_user_id=$1 AND alias_of=$2").bind($owner).bind($source).fetch_all(&mut *$tx).await?;
 ensure_place_of_folders!(&mut *$tx,$held);
 let folders=if let Some(held)=$held {Folders::clone(held)} else {
 let raw:Vec<(String,i64,String)>=sql::query_as("SELECT id,folder_revision,defaults_json FROM session_folders WHERE owner_user_id=$1 AND trashed_at_ms IS NULL").bind($owner).fetch_all(&mut *$tx).await?;
 let mut folders=Folders::new();
 for (id,rev,value) in raw {if serde_json::from_str::<Value>(&value)?["default_agent_id"]==$source {folders.insert(id,rev);}}
 folders
 };
 let raw:Vec<(String,i64,String)>=sql::query_as("SELECT id,revision,agent_ids FROM routes WHERE owner_user_id=$1").bind($owner).fetch_all(&mut *$tx).await?;
 let mut routes=BTreeMap::new();
 for (id,rev,value) in raw {if serde_json::from_str::<Vec<String>>(&value)?.iter().any(|a|a==$source) {routes.insert(id,rev);}}
 Inputs{folders,routes,aliases:aliases.into_iter().collect(),automations:BTreeMap::new(),registry,identity,revision}
 }}
}
impl Store {
    /// The caller adds the automations.
    pub async fn replacement_inputs(
        &self,
        owner: &str,
        source: &str,
        account: &str,
    ) -> Result<Inputs> {
        let held = self.folders_using(owner, source).await?;
        let held = held.as_ref();
        let _copy = self.catalog_copy().await?;
        Ok(both!(self, db, {
            let mut tx = sql::begin(&db.pool).await?;
            let inputs = snapshot!(tx, owner, source, account, held);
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
        let row = self.catalog().await?.replacement(owner, operation).await?;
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
        rules::validate_name(owner, r.name)?;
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
        let Some(home) = self.library_writer().await? else {
            return Box::pin(noting(self.replace_agent_noted(r, None))).await;
        };
        let (owner, operation, digest) = (r.owner, r.operation, r.digest);
        let change = Change {
            owner: owner.into(),
            operation: operation.into(),
            digest: digest.into(),
            request: Request::Replace {
                source: r.source.into(),
                folders: chosen(&r.selected.folders, &r.inputs.folders),
            },
        };
        let earlier = self.replacement_receipt(owner, operation, digest);
        let decide =
            async |held: Folders| Box::pin(noting(self.replace_agent_noted(r, Some(&held)))).await;
        Box::pin(self.with_held_folders(&home, change, earlier, decide)).await
    }

    /// With `held` the library has the folders. It holds them, and writes them
    /// afterwards.
    async fn replace_agent_noted(
        &self,
        r: Replacement<'_>,
        held: Option<&Folders>,
    ) -> Result<Value> {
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
        let turn = self.change_catalog().await?;
        let receipt = both!(self, db, {
            let mut tx = db.policy_write_tx("agents::replace_agent").await?;
            db.confirm_agent_edit(&mut tx, owner, r.operation, r.digest)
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
            let mut current = snapshot!(tx, owner, r.source, &d.account_id, held);
            // The caller holds the automations' lock and checked these.
            current.automations.clone_from(&r.inputs.automations);
            ensure!(&current == r.inputs, "agent_conflict");
            let change = r.change();
            #[cfg(any(test, feature = "test-support"))]
            home::observed::saw(owner, || change.clone());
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
                if held.is_some() {
                    continue;
                }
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
                let (ids, pins) = rules::replaced_member(&raw, pins.as_deref(), r.source, r.id)?;
                sql::query("UPDATE routes SET agent_ids=$3,pinned_revisions=$4 WHERE owner_user_id=$1 AND id=$2").bind(owner).bind(key).bind(serde_json::to_string(&ids)?).bind(pins.as_ref().map(serde_json::to_string).transpose()?).execute(&mut *tx).await?;
                projections.push(portolan::routes::document(key, &ids, overlay.as_deref())?);
            }
            db.insert_private_tx(&mut tx, owner, r.id, r.private)
                .await?;
            if guard.enabled {
                db.append_replacement_batch(&mut tx, owner, r.operation, r.digest, projections)
                    .await?;
            }
            let receipt = receipt(r.adopt, r.id, r.slug, r.operation, r.selected, r.staged);
            sql::query("INSERT INTO agent_replacements(owner_user_id,operation_id,digest,receipt) VALUES($1,$2,$3,$4)").bind(owner).bind(r.operation).bind(r.digest).bind(receipt.to_string()).execute(&mut *tx).await?;
            let owes_folders = held.is_none();
            db.commit_catalog_owing(tx, &turn, owner, change, &[r.operation], owes_folders)
                .await?;
            receipt
        });
        self.portolan.notify.notify_one();
        Ok(receipt)
    }

    /// What a replacement of `agent` has decided: the digest of its request, and
    /// the new Agent. This waits for one that still runs, also in another
    /// connection, and for a change of `agent` itself, such as archiving it.
    /// One that has not begun is not seen: only its own process knows of it.
    ///
    /// # Errors
    /// When it cannot be read. Then nothing is known.
    pub async fn settled_replacement(
        &self,
        owner: &str,
        operation: &str,
        agent: &str,
    ) -> Result<Option<(String, String)>> {
        let _turn = self.change_catalog().await?;
        let row: Option<(String, String)> = both!(self, db, {
            let mut tx = db.policy_write_tx("agents::settled_replacement").await?;
            // The first lock that a replacement takes.
            sql::query(
                "UPDATE provider_account_registries SET revision=revision WHERE owner_user_id=$1",
            )
            .bind(owner)
            .execute(&mut *tx)
            .await?;
            // The one that every archiving takes.
            sql::query("UPDATE agents SET current_revision=current_revision WHERE owner_user_id=$1 AND id=$2")
                .bind(owner)
                .bind(agent)
                .execute(&mut *tx)
                .await?;
            let row = sql::query_as(
                "SELECT digest,receipt FROM agent_replacements WHERE owner_user_id=$1 AND operation_id=$2",
            )
            .bind(owner)
            .bind(operation)
            .fetch_optional(&mut *tx)
            .await?;
            sql::commit(tx).await?;
            row
        });
        row.map(|(digest, receipt)| {
            let receipt: Value = serde_json::from_str(&receipt)?;
            let agent = receipt["id"].as_str().context("a receipt names no agent")?;
            Ok((digest, agent.to_owned()))
        })
        .transpose()
    }
}
