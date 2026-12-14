//! Only the person-facing HTTP handler can supply the authorization check.
use super::{
    BTreeMap, Group, LINKS, Link, Method, Registry, Result, StorageBackend, Store, ensure, sql,
    verified_groups,
};
use anyhow::Context;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdentityChange {
    pub operation_id: String,
    pub member: String,
    pub primary: String,
    pub member_revision: i64,
    pub primary_revision: i64,
    pub registry_revision: i64,
    pub unlink: bool,
    pub confirmed: bool,
}

impl IdentityChange {
    fn validate<'a>(
        &self,
        groups: &'a BTreeMap<String, Group>,
        edges: &[(String, String)],
    ) -> Result<&'a str> {
        let find = |id: &str| {
            groups
                .values()
                .find(|g| g.identity_id == id && g.linkable)
                .context("invalid identity")
        };
        let member = find(&self.member)?;
        let primary = find(&self.primary)?;
        ensure!(
            member.revision == self.member_revision && primary.revision == self.primary_revision,
            "stale identity"
        );
        ensure!(
            primary.vendor == member.vendor && self.member != self.primary,
            "invalid vendor or identity"
        );
        ensure!(
            member.primary_identity_id.as_ref() == self.unlink.then_some(&self.primary),
            "membership changed"
        );
        for (leaf, root) in edges {
            ensure!(
                root != &self.member && leaf != &self.primary,
                "detach leaves first"
            );
            if root == &self.primary {
                ensure!(find(leaf)?.vendor == primary.vendor, "incomplete group");
            }
        }
        Ok(&primary.vendor)
    }
}

impl Store {
    pub async fn change_identity(
        &self,
        owner: &str,
        change: &IdentityChange,
        person: impl Fn() -> bool,
        method: impl Fn(&str) -> Option<Method>,
    ) -> Result<()> {
        let (begin, lock) = match self.backend {
            StorageBackend::Postgres(_) => ("BEGIN", " FOR UPDATE"),
            StorageBackend::Sqlite(_) => ("BEGIN IMMEDIATE", ""),
        };
        let request = serde_json::to_string(change)?;
        both!(self, db, {
            let mut tx = sql::labeled_begin(&db.pool, begin, "identities::change_identity").await?;
            ensure!(
                person() && change.confirmed && (1..=128).contains(&change.operation_id.len()),
                "confirmation required"
            );
            let raw: String = sql::query_scalar(&format!(
                "SELECT value FROM provider_account_registries WHERE owner_user_id=$1{lock}"
            ))
            .bind(owner)
            .fetch_one(&mut *tx)
            .await?;
            let previous:Option<String>=sql::query_scalar("SELECT request FROM identity_link_operations WHERE owner_user_id=$1 AND operation_id=$2").bind(owner).bind(&change.operation_id).fetch_optional(&mut *tx).await?;
            if let Some(previous) = previous {
                ensure!(request == previous, "operation conflict");
                sql::commit(tx).await?;
                return Ok(());
            }
            let registry: Registry = serde_json::from_str(&raw)?;
            ensure!(
                registry.revision == change.registry_revision,
                "registry changed"
            );
            for (table, key) in [
                ("identities", "identity_id"),
                ("account_metadata", "account_id"),
            ] {
                sql::query(&format!(
                    "SELECT {key} FROM {table} WHERE owner_user_id=$1 ORDER BY {key}{lock}"
                ))
                .bind(owner)
                .fetch_all(&mut *tx)
                .await?;
            }
            let rows: Vec<Link> = sql::query_as(&format!("{LINKS} ORDER BY m.account_id"))
                .bind(owner)
                .fetch_all(&mut *tx)
                .await?;
            let groups = verified_groups(&registry, &rows, &method);
            let edges:Vec<(String,String)>=sql::query_as("SELECT member_identity_id,primary_identity_id FROM identity_links WHERE owner_user_id=$1").bind(owner).fetch_all(&mut *tx).await?;
            let vendor = change.validate(&groups, &edges)?;
            let (before, after) = if change.unlink {
                ensure!(sql::query("DELETE FROM identity_links WHERE owner_user_id=$1 AND member_identity_id=$2 AND primary_identity_id=$3").bind(owner).bind(&change.member).bind(&change.primary).execute(&mut *tx).await?.rows_affected()==1,"missing edge");
                (&change.primary, &change.member)
            } else {
                sql::query("INSERT INTO identity_links(owner_user_id,member_identity_id,primary_identity_id,vendor) VALUES ($1,$2,$3,$4)").bind(owner).bind(&change.member).bind(&change.primary).bind(vendor).execute(&mut *tx).await?;
                (&change.member, &change.primary)
            };
            ensure!(sql::query("UPDATE identities SET revision=revision+1 WHERE owner_user_id=$1 AND identity_id IN ($2,$3)").bind(owner).bind(&change.member).bind(&change.primary).execute(&mut *tx).await?.rows_affected()==2,"missing identity");
            sql::query("INSERT INTO identity_link_operations(owner_user_id,operation_id,actor,request,before_id,after_id,result) VALUES ($1,$2,$1,$3,$4,$5,'committed')").bind(owner).bind(&change.operation_id).bind(request).bind(before).bind(after).execute(&mut *tx).await?;
            sql::commit(tx).await?;
            Ok(())
        })
    }
}

// The registry writer already holds the same owner lock as change_identity.
// One revocation may remove many leaves. Bump each endpoint only once and
// retain the originating revocation operation in each per-edge audit entry.
macro_rules! detach_revoked {
    ($tx:expr, $owner:expr, $account:expr, $operation:expr) => {{
        let removed: Vec<(String, String)> = sql::query_as(
            "DELETE FROM identity_links WHERE owner_user_id=$1 AND EXISTS (
                SELECT 1 FROM identities i WHERE i.owner_user_id=$1 AND i.source_account_id=$2
                AND i.identity_id IN (identity_links.member_identity_id,identity_links.primary_identity_id))
             RETURNING member_identity_id,primary_identity_id"
        ).bind($owner).bind($account).fetch_all(&mut *$tx).await?;
        let mut affected = std::collections::BTreeSet::new();
        for (member, primary) in &removed {
            affected.extend([member, primary]);
            let request = serde_json::json!({
                "revocation_operation_id": $operation, "account_id": $account,
                "member": member, "primary": primary, "unlink": true
            });
            sql::query("INSERT INTO identity_link_operations(owner_user_id,operation_id,actor,request,before_id,after_id,result)
                VALUES ($1,$2,$1,$3,$4,$5,'committed')")
                .bind($owner).bind(crate::model::short_id::mint_m("op"))
                .bind(request.to_string()).bind(primary).bind(member).execute(&mut *$tx).await?;
        }
        for id in affected {
            sql::query("UPDATE identities SET revision=revision+1 WHERE owner_user_id=$1 AND identity_id=$2")
                .bind($owner).bind(id).execute(&mut *$tx).await?;
        }
    }};
}
pub(in crate::store::provider_accounts) use detach_revoked;
